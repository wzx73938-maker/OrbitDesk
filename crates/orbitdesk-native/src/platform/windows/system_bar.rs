//! Windows 10 / 11 System Taskbar Beautification Module (Tier-1 Safe + Tier-2 Guarded).
//!
//! Tier 1 (Default Zero-Injection, 100% Safe):
//! - Snapshots original auto-hide state via `SHAppBarMessage(ABM_GETSTATE)` once before modifying
//!   and persists `taskbar_modified_by_app` + `original_taskbar_autohide` in `session-guard.json`.
//! - Supports `AutoHide` via `SHAppBarMessage(ABM_SETSTATE, ABS_AUTOHIDE)` and exact restoration.
//! - On Win10 / Win11 `< 22621`, applies `SetWindowCompositionAttribute` (`WCA_ACCENT_POLICY`)
//!   across `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` HWNDs.
//!
//! Tier 2 (Guarded Experimental Mode for Win11 >= 22621):
//! - Scans running processes via `CreateToolhelp32Snapshot` for `TranslucentTB.exe`, `windhawk.exe`,
//!   `ExplorerPatcher`, and `StartAllBack`. If ANY conflict is running, cleanly refuses Tier 2 and
//!   auto-degrades to Tier 1 with a clear `degraded_reason`.
//! - Applies ONLY safe, reversible DWM (`DWMWA_SYSTEMBACKDROP_TYPE`, `DWMWA_WINDOW_CORNER_PREFERENCE`,
//!   `DWMWA_BORDER_COLOR`) and `SetWindowCompositionAttribute` calls on taskbar HWNDs — NEVER
//!   injecting unstable raw XAML visual-tree pointer hooks that could crash `explorer.exe` on
//!   Windows 11 Build 26100/26200!
//! - `restore_system_bar()` restores tracked `ACCENT_DISABLED`, default DWM attributes, and
//!   the pre-OrbitDesk `SHAppBarMessage` auto-hide state.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

use once_cell::sync::Lazy;
use windows::core::{s, w};
use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWCP_DEFAULT, DWMWCP_ROUND, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW};

use crate::platform::{
    session_guard, PlatformError, SessionGuardState,
};
use crate::schema::{SystemBarCapabilities, SystemBarConfig, SystemBarStyleMode};

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

const DWMSBT_AUTO: u32 = 0;
const DWMSBT_NONE: u32 = 1;
const DWMSBT_MAINWINDOW: u32 = 2;
const DWMSBT_TRANSIENTWINDOW: u32 = 3;

const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;
const DWMWA_COLOR_DEFAULT_VALUE: u32 = 0xFFFF_FFFF;

#[repr(C)]
#[allow(non_snake_case)]
struct OsVersionInfoExW {
    dwOSVersionInfoSize: u32,
    dwMajorVersion: u32,
    dwMinorVersion: u32,
    dwBuildNumber: u32,
    dwPlatformId: u32,
    szCSDVersion: [u16; 128],
    wServicePackMajor: u16,
    wServicePackMinor: u16,
    wSuiteMask: u16,
    wProductType: u8,
    wReserved: u8,
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct WindowsVersionInfo {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

#[derive(Debug, Default)]
struct SystemBarRuntimeState {
    experimental_tap_active: bool,
    degraded_reason: Option<String>,
}

static BAR_STATE: Lazy<Mutex<SystemBarRuntimeState>> =
    Lazy::new(|| Mutex::new(SystemBarRuntimeState::default()));

fn lock_bar_state() -> MutexGuard<'static, SystemBarRuntimeState> {
    BAR_STATE.lock().unwrap_or_else(|e| e.into_inner())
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

/// Detect real Windows OS build number via `ntdll!RtlGetVersion` (bypasses manifest lies).
pub fn detect_windows_version() -> WindowsVersionInfo {
    unsafe {
        let Ok(ntdll) = GetModuleHandleA(s!("ntdll.dll")) else {
            return WindowsVersionInfo {
                major: 10,
                minor: 0,
                build: 0,
            };
        };
        let Some(proc_addr) = GetProcAddress(ntdll, s!("RtlGetVersion")) else {
            return WindowsVersionInfo {
                major: 10,
                minor: 0,
                build: 0,
            };
        };
        type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoExW) -> i32;
        let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc_addr);
        let mut info: OsVersionInfoExW = std::mem::zeroed();
        info.dwOSVersionInfoSize = std::mem::size_of::<OsVersionInfoExW>() as u32;
        if rtl_get_version(&mut info) == 0 {
            WindowsVersionInfo {
                major: info.dwMajorVersion,
                minor: info.dwMinorVersion,
                build: info.dwBuildNumber,
            }
        } else {
            WindowsVersionInfo {
                major: 10,
                minor: 0,
                build: 0,
            }
        }
    }
}

/// Detect running third-party taskbar modifiers (`TranslucentTB`, `Windhawk`, `ExplorerPatcher`, `StartAllBack`).
pub fn detect_taskbar_conflicts() -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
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
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..nul]).to_lowercase();

                    let label = if exe == "translucenttb.exe" {
                        Some("TranslucentTB")
                    } else if exe == "windhawk.exe" {
                        Some("Windhawk")
                    } else if exe.contains("explorerpatcher") || exe == "ep_dwm.exe" {
                        Some("ExplorerPatcher")
                    } else if exe.contains("startallback") {
                        Some("StartAllBack")
                    } else {
                        None
                    };

                    if let Some(name) = label {
                        let s = name.to_string();
                        if !found.contains(&s) {
                            found.push(s);
                        }
                    }

                    if Process32NextW(snap_guard.0, &mut entry).is_err() {
                        break;
                    }
                }
            }
        }
    }
    found.sort();
    found
}

/// Enumerate primary `Shell_TrayWnd` and all multi-monitor `Shell_SecondaryTrayWnd` HWNDs.
fn find_all_taskbar_hwnds() -> Vec<HWND> {
    let mut hwnds = Vec::new();
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !primary.is_invalid() {
                hwnds.push(primary);
            }
        }

        let mut prev = HWND::default();
        loop {
            match FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), None) {
                Ok(h) if !h.is_invalid() => {
                    hwnds.push(h);
                    prev = h;
                }
                _ => break,
            }
        }
    }
    hwnds
}

fn primary_taskbar() -> Result<HWND, PlatformError> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
        .map_err(|e| PlatformError::new("TASKBAR_UNAVAILABLE", e.to_string()))
}

fn query_taskbar_autohide() -> Result<bool, PlatformError> {
    let tray = primary_taskbar()?;
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: tray,
        ..Default::default()
    };
    let flags = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) };
    if tray != primary_taskbar()? {
        return Err(PlatformError::new("TASKBAR_CHANGED", "任务栏正在重启"));
    }
    Ok(flags & ABS_AUTOHIDE as usize != 0)
}

fn set_taskbar_autohide(enable: bool) -> Result<(), PlatformError> {
    if query_taskbar_autohide()? == enable { return Ok(()); }
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: primary_taskbar()?,
        lParam: LPARAM(if enable { ABS_AUTOHIDE as isize } else { 0 }),
        ..Default::default()
    };
    if unsafe { SHAppBarMessage(ABM_SETSTATE, &mut abd) } == 0
        || query_taskbar_autohide()? != enable {
        return Err(PlatformError::new("TASKBAR_VERIFY", "任务栏自动隐藏状态未生效"));
    }
    Ok(())
}

/// Parse `#RRGGBB` + opacity (0.0..1.0) into Windows ABGR `u32` (`0xAABBGGRR`).
fn parse_tint_abgr(hex: &str, opacity: f64) -> u32 {
    let clean = hex.trim().trim_start_matches('#');
    let (r, g, b) = if clean.is_ascii() && clean.len() == 6 {
        let r = u8::from_str_radix(&clean[0..2], 16).unwrap_or(12);
        let g = u8::from_str_radix(&clean[2..4], 16).unwrap_or(18);
        let b = u8::from_str_radix(&clean[4..6], 16).unwrap_or(34);
        (r, g, b)
    } else {
        (12u8, 18u8, 34u8)
    };
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    (alpha << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

fn set_window_composition_accent(
    hwnd: HWND, accent_state: u32, accent_flags: u32, abgr: u32,
) -> Result<(), PlatformError> {
    let failure = || PlatformError::new("TASKBAR_ACCENT", "任务栏合成效果未生效");
    unsafe {
        let user32 = GetModuleHandleA(s!("user32.dll")).map_err(|_| failure())?;
        type Wca = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;
        let set: Wca = std::mem::transmute(
            GetProcAddress(user32, s!("SetWindowCompositionAttribute")).ok_or_else(failure)?
        );
        let mut policy = AccentPolicy {
            accent_state, accent_flags, gradient_color: abgr, animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        if !set(hwnd, &mut data).as_bool() { return Err(failure()); }
        let get: Wca = std::mem::transmute(
            GetProcAddress(user32, s!("GetWindowCompositionAttribute")).ok_or_else(failure)?
        );
        policy.accent_state = u32::MAX;
        if !get(hwnd, &mut data).as_bool() || policy.accent_state != accent_state {
            return Err(failure());
        }
    }
    Ok(())
}

fn apply_swca_style(mode: &SystemBarStyleMode, tint_color: &str, opacity: f64) -> Result<(), PlatformError> {
    let (accent, flags, color) = match mode {
        SystemBarStyleMode::Clear => (ACCENT_ENABLE_TRANSPARENTGRADIENT, 2, 0),
        SystemBarStyleMode::Acrylic =>
            (ACCENT_ENABLE_ACRYLICBLURBEHIND, 2, parse_tint_abgr(tint_color, opacity.clamp(0.15, 0.92))),
        SystemBarStyleMode::Mica =>
            (ACCENT_ENABLE_BLURBEHIND, 2, parse_tint_abgr(tint_color, (opacity * 0.65).clamp(0.12, 0.78))),
        SystemBarStyleMode::FloatingCapsule =>
            (ACCENT_ENABLE_ACRYLICBLURBEHIND, 2, parse_tint_abgr(tint_color, opacity.clamp(0.25, 0.9))),
        _ => (ACCENT_DISABLED, 0, 0),
    };
    let mut result = Ok(());
    for hwnd in taskbars()? {
        result = result.and(set_window_composition_accent(hwnd, accent, flags, color));
    }
    result
}

fn taskbars() -> Result<Vec<HWND>, PlatformError> {
    let primary = primary_taskbar()?;
    let handles = find_all_taskbar_hwnds();
    if !handles.contains(&primary) {
        return Err(PlatformError::new("TASKBAR_CHANGED", "任务栏正在重启"));
    }
    Ok(handles)
}

fn apply_dwm(mode: &SystemBarStyleMode, capsule: bool) -> Result<(), PlatformError> {
    let backdrop = match mode {
        SystemBarStyleMode::Clear => DWMSBT_NONE,
        SystemBarStyleMode::Acrylic | SystemBarStyleMode::FloatingCapsule => DWMSBT_TRANSIENTWINDOW,
        SystemBarStyleMode::Mica => DWMSBT_MAINWINDOW,
        _ => DWMSBT_AUTO,
    };
    let corner = if capsule || matches!(mode, SystemBarStyleMode::FloatingCapsule) {
        DWMWCP_ROUND
    } else { DWMWCP_DEFAULT };
    let border = if matches!(mode, SystemBarStyleMode::Clear) {
        DWMWA_COLOR_NONE_VALUE
    } else { DWMWA_COLOR_DEFAULT_VALUE };
    let mut result = Ok(());
    for hwnd in taskbars()? {
        for (attr, value) in [
            (DWMWA_SYSTEMBACKDROP_TYPE, backdrop),
            (DWMWA_WINDOW_CORNER_PREFERENCE, corner.0 as u32),
            (DWMWA_BORDER_COLOR, border),
        ] {
            let mut actual = !value;
            let len = std::mem::size_of::<u32>() as u32;
            unsafe {
                if DwmSetWindowAttribute(hwnd, attr, std::ptr::from_ref(&value).cast(), len).is_err()
                    || DwmGetWindowAttribute(hwnd, attr, std::ptr::from_mut(&mut actual).cast(), len).is_err()
                    || actual != value {
                    result = Err(PlatformError::new("TASKBAR_DWM", format!("无法验证任务栏属性 {}", attr.0)));
                }
            }
        }
    }
    result
}

fn restore_visuals(state: &SessionGuardState) -> Result<(), PlatformError> {
    let mut result = Ok(());
    if state.taskbar_visuals.unwrap_or(true) {
        result = apply_swca_style(&SystemBarStyleMode::Native, "", 0.0);
    }
    if state.taskbar_dwm.unwrap_or_else(|| detect_windows_version().build >= 22621) {
        result = result.and(apply_dwm(&SystemBarStyleMode::Native, false));
    }
    result
}

/// Apply configured taskbar style (using `config.mode`).
pub fn apply_system_bar_style(config: &SystemBarConfig) -> Result<(), PlatformError> {
    apply_system_bar_style_with_mode(config, &config.mode)
}

/// Apply taskbar style with a dynamically selected effective mode (used by `dynamic_on_maximized`).
pub fn apply_system_bar_style_with_mode(
    config: &SystemBarConfig,
    effective_mode: &SystemBarStyleMode,
) -> Result<(), PlatformError> {
    if !config.enabled || matches!(effective_mode, SystemBarStyleMode::Native) {
        return restore_system_bar();
    }

    let (_lock, mut state) = session_guard::locked()?;
    state.require_ready()?;
    let visuals = !matches!(effective_mode, SystemBarStyleMode::AutoHide);
    let build = detect_windows_version().build;
    let dwm = visuals && (build == 0 || build >= 22621);
    if dwm {
        let reason = if !config.experimental_visual_tree_mod {
            Some("Windows 11 22621+ 任务栏由 XAML 合成，已保持安全模式，可选用自动隐藏".to_owned())
        } else {
            let conflicts = detect_taskbar_conflicts();
            (!conflicts.is_empty()).then(|| format!("检测到 {} 正在运行，已降级为安全模式", conflicts.join(" / ")))
        };
        if reason.is_some() {
            restore_recorded(&mut state)?;
            lock_bar_state().degraded_reason = reason;
            return Ok(());
        }
    }

    if !state.taskbar_modified_by_app {
        state.original_taskbar_autohide = query_taskbar_autohide()?;
        state.taskbar_modified_by_app = true;
    } else if !visuals {
        restore_visuals(&state)?;
    } else {
        set_taskbar_autohide(state.original_taskbar_autohide)?;
    }
    state.taskbar_visuals = Some(visuals);
    state.taskbar_dwm = Some(dwm);
    state.save()?;
    state.require_ready()?;
    let result = if visuals {
        apply_swca_style(effective_mode, &config.tint_color, config.opacity).and_then(|_| {
            if dwm { apply_dwm(effective_mode, config.floating_capsule) } else { Ok(()) }
        })
    } else {
        set_taskbar_autohide(true)
    };
    if let Err(e) = result {
        restore_recorded(&mut state)?;
        return Err(e);
    }
    let mut runtime = lock_bar_state();
    runtime.experimental_tap_active = dwm;
    runtime.degraded_reason = None;
    Ok(())
}

pub(crate) fn restore_verified(state: &SessionGuardState) -> Result<(), PlatformError> {
    // Always attempt auto-hide even if a separate visual attribute fails.
    restore_visuals(state).and(set_taskbar_autohide(state.original_taskbar_autohide))?;
    *lock_bar_state() = SystemBarRuntimeState::default();
    Ok(())
}

fn restore_recorded(state: &mut SessionGuardState) -> Result<(), PlatformError> {
    if state.taskbar_modified_by_app {
        restore_verified(state)?;
        state.taskbar_modified_by_app = false;
        state.save()?;
    }
    *lock_bar_state() = SystemBarRuntimeState::default();
    Ok(())
}

pub fn restore_system_bar() -> Result<(), PlatformError> {
    let (_lock, mut state) = session_guard::locked()?;
    restore_recorded(&mut state)
}

/// Report live Windows build, Tier-1/Tier-2 capability, active conflict detection, and degradation info.
pub fn get_system_bar_capabilities() -> SystemBarCapabilities {
    let ver = detect_windows_version();
    let os_label = if ver.build >= 22000 {
        format!("Windows 11 (Build {})", ver.build)
    } else if ver.build > 0 {
        format!("Windows 10 (Build {})", ver.build)
    } else {
        "Windows".to_string()
    };

    let conflicts = detect_taskbar_conflicts();
    let st = lock_bar_state();

    SystemBarCapabilities {
        os_label,
        os_build: ver.build,
        supports_zero_inject_acrylic: ver.build > 0 && ver.build < 22621,
        experimental_tap_available: true,
        experimental_tap_active: st.experimental_tap_active,
        detected_conflicts: conflicts,
        degraded_reason: st.degraded_reason.clone(),
    }
}
