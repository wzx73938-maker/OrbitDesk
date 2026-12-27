//! Fullscreen occlusion, maximized-window detection & battery power monitor.

use std::ffi::c_void;

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, IsZoomed,
};

use crate::platform::PowerOcclusionSnapshot;

pub fn query_power_and_occlusion() -> PowerOcclusionSnapshot {
    let on_battery = is_on_battery();

    // 1. Check Windows shell user notification state (Direct3D fullscreen / presentation / busy)
    if let Some(reason) = check_user_notification_state() {
        return PowerOcclusionSnapshot {
            is_fullscreen_occluded: true,
            on_battery,
            reason,
        };
    }

    // 2. Check whether the foreground window covers its entire monitor (excluding desktop/OrbitDesk)
    if let Some(reason) = check_foreground_fullscreen() {
        return PowerOcclusionSnapshot {
            is_fullscreen_occluded: true,
            on_battery,
            reason,
        };
    }

    PowerOcclusionSnapshot {
        is_fullscreen_occluded: false,
        on_battery,
        reason: if on_battery {
            "battery".to_string()
        } else {
            "active".to_string()
        },
    }
}

/// Returns `true` when the user is viewing the Windows desktop (`Progman`/`WorkerW`),
/// interacting with our own `orbitdesk.exe` windows, or when there is no foreground window.
/// Returns `false` when any other application (Chrome, Edge, VS Code, Office, Explorer, etc.) is active.
pub fn is_desktop_or_orbitdesk_foreground() -> bool {
    unsafe {
        let fg: HWND = GetForegroundWindow();
        if fg.0.is_null() {
            return true;
        }

        let mut fg_pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == std::process::id() {
            return true;
        }

        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(fg, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(class_name.as_str(), "Progman" | "WorkerW") {
                return true;
            }
        }
        false
    }
}

/// Detect whether any visible, non-cloaked (`DWMWA_CLOAKED == 0`), non-OrbitDesk, non-shell
/// top-level window is currently maximized (`IsZoomed`).
pub fn is_any_window_maximized() -> bool {
    struct SearchCtx {
        own_pid: u32,
        found: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool()
        {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.own_pid {
            return BOOL(1);
        }

        // Skip DWM-cloaked UWP/virtual-desktop windows
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        // Skip native desktop / shell windows
        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return BOOL(1);
            }
        }

        ctx.found = true;
        BOOL(0)
    }

    let mut ctx = SearchCtx {
        own_pid: std::process::id(),
        found: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut ctx as *mut SearchCtx as isize),
        );
    }
    ctx.found
}

fn is_on_battery() -> bool {
    unsafe {
        let mut status = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut status).is_ok() {
            // ACLineStatus == 0 means Offline (running on battery)
            return status.ACLineStatus == 0;
        }
    }
    false
}

fn check_user_notification_state() -> Option<String> {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN {
                return Some("d3d-fullscreen".to_string());
            }
            if state == QUNS_BUSY {
                return Some("fullscreen-busy".to_string());
            }
            if state == QUNS_PRESENTATION_MODE {
                return Some("presentation-mode".to_string());
            }
        }
    }
    None
}

fn check_foreground_fullscreen() -> Option<String> {
    unsafe {
        let fg: HWND = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return None;
        }

        // Ignore our own OrbitDesk process windows
        let mut fg_pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == std::process::id() {
            return None;
        }

        // Ignore native desktop / shell windows
        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(fg, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return None;
            }
        }

        // Obtain DWM extended frame bounds, falling back to GetWindowRect
        let mut win_rect = RECT::default();
        let dwm_res = DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut win_rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        );
        if dwm_res.is_err() && GetWindowRect(fg, &mut win_rect).is_err() {
            return None;
        }

        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut mi).as_bool() {
            return None;
        }

        let mon = mi.rcMonitor;
        // Tolerance of 2px for borderless fullscreen windows
        let covers_monitor = win_rect.left <= mon.left + 2
            && win_rect.top <= mon.top + 2
            && win_rect.right >= mon.right - 2
            && win_rect.bottom >= mon.bottom - 2;

        if covers_monitor {
            Some("fullscreen-window".to_string())
        } else {
            None
        }
    }
}
