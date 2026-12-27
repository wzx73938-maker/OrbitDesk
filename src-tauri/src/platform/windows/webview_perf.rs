//! WebView2 Memory Optimization + Phase 4 Dual-Process Diagnostics & Host Lifecycle (Windows).
//!
//! Phase 4 Architecture:
//! - `orbitdesk.exe` is the pure-Rust native Win32 desktop host (0 WebView2 children, ~5-15 MB).
//! - `orbitdesk-settings.exe` is this on-demand Tauri Control Center window.
//! - `query_process_diagnostics()` reports:
//!   `(native_host_private_mb, settings_webview_private_mb, settings_webview_working_set_mb, settings_webview_count)`
//!   so the Diagnostics tab accurately displays the pure-Rust host footprint separately from
//!   the temporary WebView2 memory of this Settings window (which drops to 0 on window close).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    PROCESS_VM_READ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

static LOW_MEMORY_APPLIED: AtomicBool = AtomicBool::new(false);

pub fn is_low_memory_applied() -> bool {
    LOW_MEMORY_APPLIED.load(Ordering::SeqCst)
}

/// Apply `ICoreWebView2_19::SetMemoryUsageTargetLevel(LOW | NORMAL)` to a single WebView2 window.
pub fn apply_low_memory_target(win: &WebviewWindow, low: bool) {
    let _ = win.with_webview(move |wv| {
        let controller = wv.controller();
        unsafe {
            if let Ok(core_wv) = controller.CoreWebView2() {
                if let Ok(wv19) = windows_core::Interface::cast::<ICoreWebView2_19>(&core_wv) {
                    let level = if low {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    };
                    if wv19.SetMemoryUsageTargetLevel(level).is_ok() {
                        LOW_MEMORY_APPLIED.store(low, Ordering::SeqCst);
                    }
                }
            }
        }
    });
}

/// Apply low-memory mode to the on-demand `settings` WebView2 window.
pub fn apply_memory_level_to_settings_window(app: &AppHandle, low: bool) {
    if !low {
        LOW_MEMORY_APPLIED.store(false, Ordering::SeqCst);
    }
    if let Some(win) = app.get_webview_window("settings") {
        apply_low_memory_target(&win, low);
    }
}

/// Snapshot all running processes: returns `(native_host_pids, settings_webview_pids)`.
/// - `native_host_pids`: all running `orbitdesk.exe` processes (excluding self PID).
/// - `settings_webview_pids`: all descendant `msedgewebview2.exe` processes of this settings process.
fn collect_phase4_process_groups() -> (Vec<u32>, Vec<u32>) {
    let self_pid = std::process::id();
    let mut children_by_ppid: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
    let mut native_host_pids: Vec<u32> = Vec::new();

    unsafe {
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_lower = String::from_utf16_lossy(&entry.szExeFile[..nul]).to_lowercase();

                    if exe_lower == "orbitdesk.exe" && entry.th32ProcessID != self_pid {
                        native_host_pids.push(entry.th32ProcessID);
                    }

                    children_by_ppid
                        .entry(entry.th32ParentProcessID)
                        .or_default()
                        .push((entry.th32ProcessID, exe_lower));

                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    visited.insert(self_pid);
    queue.push_back(self_pid);

    let mut webview_pids: Vec<u32> = Vec::new();
    while let Some(pid) = queue.pop_front() {
        if let Some(children) = children_by_ppid.get(&pid) {
            for (child_pid, exe_name) in children {
                if visited.insert(*child_pid) {
                    queue.push_back(*child_pid);
                    if exe_name == "msedgewebview2.exe" {
                        webview_pids.push(*child_pid);
                    }
                }
            }
        }
    }

    (native_host_pids, webview_pids)
}

/// Return PIDs of any currently running pure-Rust `orbitdesk.exe` desktop host processes.
pub fn find_native_host_pids() -> Vec<u32> {
    collect_phase4_process_groups().0
}

/// Close only the verified sibling that owns this session. The host and guard
/// must be able to finish their own recovery before the control center exits.
pub fn terminate_native_host_gracefully() -> Result<(), String> {
    use crate::platform::session_guard;
    let state = session_guard::locked().map_err(|e| e.to_string())?.1;
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("OrbitDeskNativeCanvas"), w!("OrbitDesk Canvas")) {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != state.pid || !state.host_alive() {
                return Err("无法核实主程序身份，请从对应的托盘菜单退出".into());
            }
            PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())?;
        }
    }
    for _ in 0..40 {
        if !state.host_alive() {
            let latest = session_guard::locked().map_err(|e| e.to_string())?.1;
            if latest.session_id != state.session_id {
                return Err("桌面会话已经更换，请重新检查".into());
            }
            if !latest.dirty && !latest.native_icons_hidden_by_app && !latest.taskbar_modified_by_app {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("未能确认主程序退出和桌面恢复，请检查托盘或运行 orbitdesk.exe --restore-all".into())
}

/// Locate the sibling `orbitdesk.exe` native desktop host (with dev-workspace fallback).
fn resolve_native_host_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;

    // 1. Standard production / bundled layout: sibling `orbitdesk.exe`
    let sibling = dir.join("orbitdesk.exe");
    if sibling.is_file() {
        return Some(sibling);
    }

    // 2. Local development layout: `src-tauri/target/{release,debug}/orbitdesk-settings.exe`
    //    -> `crates/orbitdesk-native/target/{release,debug}/orbitdesk.exe`
    if let Some(repo_root) = dir.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
        for profile in ["release", "debug"] {
            let candidate = repo_root
                .join("crates")
                .join("orbitdesk-native")
                .join("target")
                .join(profile)
                .join("orbitdesk.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Launch the pure-Rust `orbitdesk.exe` desktop host if it is not already running.
/// Returns `Ok(true)` if newly launched, `Ok(false)` if already running.
pub fn launch_native_host_process() -> Result<bool, String> {
    if !find_native_host_pids().is_empty() {
        return Ok(false);
    }

    let host_exe = resolve_native_host_exe().ok_or_else(|| {
        "未找到 orbitdesk.exe 桌面宿主程序，请确认安装包或编译产物完整".to_string()
    })?;

    Command::new(&host_exe)
        .spawn()
        .map_err(|e| format!("启动 orbitdesk.exe 失败: {e}"))?;

    Ok(true)
}

/// Trim paged working set across `orbitdesk-settings.exe` and its descendant WebView2 processes.
#[allow(dead_code)]
pub fn trim_process_tree_working_set() {
    let self_pid = std::process::id();
    let (_, webview_pids) = collect_phase4_process_groups();
    let mut all_pids = Vec::with_capacity(1 + webview_pids.len());
    all_pids.push(self_pid);
    all_pids.extend(webview_pids);

    for pid in all_pids {
        unsafe {
            let handle_res =
                OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, false, pid).or_else(
                    |_| {
                        OpenProcess(
                            PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                            false,
                            pid,
                        )
                    },
                );
            if let Ok(handle) = handle_res {
                let _ = K32EmptyWorkingSet(handle);
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Query live Phase 4 memory diagnostics:
/// returns `(native_host_private_mb, settings_webview_private_mb, settings_webview_working_set_mb, settings_webview_process_count)`.
///
/// - `native_host_private_mb`: Private Usage (MB) of the running pure-Rust `orbitdesk.exe` host (~5-15 MB),
///   or `0.0` if `orbitdesk.exe` is not currently running.
/// - `settings_webview_*`: Private Usage and Working Set (MB) of this temporary Settings window's
///   descendant `msedgewebview2.exe` processes (drops to 0 MB / 0 processes when Settings is closed).
pub fn query_process_diagnostics() -> (f64, f64, f64, usize) {
    let (native_host_pids, webview_pids) = collect_phase4_process_groups();

    let mut native_host_priv_bytes: u64 = 0;
    for pid in native_host_pids {
        if let Some((priv_b, _)) = query_single_process_mem_bytes(pid) {
            native_host_priv_bytes = native_host_priv_bytes.saturating_add(priv_b);
        }
    }

    let mut wv_priv_bytes: u64 = 0;
    let mut wv_ws_bytes: u64 = 0;
    let mut wv_counted: usize = 0;

    for pid in webview_pids {
        if let Some((priv_b, ws_b)) = query_single_process_mem_bytes(pid) {
            wv_priv_bytes = wv_priv_bytes.saturating_add(priv_b);
            wv_ws_bytes = wv_ws_bytes.saturating_add(ws_b);
            wv_counted += 1;
        }
    }

    const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
    let round2 = |v: f64| (v * 100.0).round() / 100.0;

    (
        round2(native_host_priv_bytes as f64 / BYTES_PER_MB),
        round2(wv_priv_bytes as f64 / BYTES_PER_MB),
        round2(wv_ws_bytes as f64 / BYTES_PER_MB),
        wv_counted,
    )
}

fn query_single_process_mem_bytes(pid: u32) -> Option<(u64, u64)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
            .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid))
            .ok()?;

        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };

        let ok = K32GetProcessMemoryInfo(
            handle,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .as_bool();

        let _ = CloseHandle(handle);

        if ok {
            Some((counters.PrivateUsage as u64, counters.WorkingSetSize as u64))
        } else {
            None
        }
    }
}
