//! Pure-Win32 Monitor Enumeration, PerMonitorV2 DPI & Process Memory Diagnostics.
//!
//! ZERO Tauri / ZERO WebView2 dependency.

use std::collections::{HashMap, HashSet, VecDeque};

use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use crate::platform::PlatformError;
use crate::schema::MonitorDescriptor;

/// Enumerate all physical monitors using `EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor`.
/// Returns exact physical `rcWork` coordinates and PerMonitorV2 `scale_factor` (e.g. `1.75` at 175% DPI).
pub fn list_monitors() -> Result<Vec<MonitorDescriptor>, PlatformError> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let monitors = &mut *(data.0 as *mut Vec<MonitorDescriptor>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut _).as_bool() {
            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let scale_factor = (dpi_x.max(96) as f64) / 96.0;

            let nul_pos = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let device_name = String::from_utf16_lossy(&info.szDevice[..nul_pos]);
            let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY == 1
            let rc = info.monitorInfo.rcWork;

            let sanitized_id = device_name
                .trim_start_matches("\\\\.\\")
                .to_lowercase()
                .replace('\\', "-");
            let id = if is_primary {
                "primary".to_string()
            } else if sanitized_id.is_empty() {
                format!("display-{}", monitors.len() + 1)
            } else {
                sanitized_id
            };

            monitors.push(MonitorDescriptor {
                id,
                name: if device_name.is_empty() {
                    format!("Monitor {}", monitors.len() + 1)
                } else {
                    device_name
                },
                is_primary,
                scale_factor,
                work_x: rc.left,
                work_y: rc.top,
                work_width: (rc.right - rc.left).max(1),
                work_height: (rc.bottom - rc.top).max(1),
            });
        }
        BOOL(1)
    }

    let mut monitors: Vec<MonitorDescriptor> = Vec::new();
    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorDescriptor> as isize;
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_proc), LPARAM(ptr));
    }

    // Ensure primary monitor is always first
    monitors.sort_by_key(|m| !m.is_primary);

    if monitors.is_empty() {
        monitors.push(MonitorDescriptor {
            id: "primary".to_string(),
            name: "Primary Display".to_string(),
            is_primary: true,
            scale_factor: 1.0,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1080,
        });
    }

    Ok(monitors)
}

/// Release unused heap pages once after the renderer drops its idle caches.
pub fn trim_self_working_set() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };
    let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    unsafe {
        let _ = HeapSetInformation(
            HANDLE::default(),
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&options).cast()),
            std::mem::size_of_val(&options),
        );
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Query `(private_bytes, working_set_bytes)` for a single process ID via `K32GetProcessMemoryInfo`.
fn query_single_process_mem_bytes(pid: u32) -> Option<(u64, u64)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
            .or_else(|_| OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid))
            .ok()?;
        let handle_guard = OwnedHandle(handle);

        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };

        let ok = K32GetProcessMemoryInfo(
            handle_guard.0,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .as_bool();

        if ok {
            Some((counters.PrivateUsage as u64, counters.WorkingSetSize as u64))
        } else {
            None
        }
    }
}

/// Enumerate `(root_pid, descendant_webview_pids)` using `CreateToolhelp32Snapshot`.
/// In Pure-Rust native mode, `descendant_webview_pids` is empty (ZERO WebView2!).
fn collect_process_tree_pids() -> (u32, Vec<u32>) {
    let root_pid = std::process::id();
    let mut children_by_ppid: HashMap<u32, Vec<(u32, String)>> = HashMap::new();

    unsafe {
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let snap_guard = OwnedHandle(snapshot);
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap_guard.0, &mut entry).is_ok() {
                loop {
                    let nul = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_lower = String::from_utf16_lossy(&entry.szExeFile[..nul]).to_lowercase();
                    children_by_ppid
                        .entry(entry.th32ParentProcessID)
                        .or_default()
                        .push((entry.th32ProcessID, exe_lower));

                    if Process32NextW(snap_guard.0, &mut entry).is_err() {
                        break;
                    }
                }
            }
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    visited.insert(root_pid);
    queue.push_back(root_pid);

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

    (root_pid, webview_pids)
}

/// Query live process memory diagnostics:
/// `(app_private_mb, webview_total_private_mb, webview_total_working_set_mb, process_count)`.
pub fn query_process_diagnostics() -> (f64, f64, f64, usize) {
    let (root_pid, webview_pids) = collect_process_tree_pids();

    let (app_priv_bytes, _) = query_single_process_mem_bytes(root_pid).unwrap_or((0, 0));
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
        round2(app_priv_bytes as f64 / BYTES_PER_MB),
        round2(wv_priv_bytes as f64 / BYTES_PER_MB),
        round2(wv_ws_bytes as f64 / BYTES_PER_MB),
        1 + wv_counted,
    )
}
