//! Win32 Desktop-Layer Pinning, PerMonitorV2 Monitor Enumeration, Compact Canvas Bounds,
//! DWM Styling & Win+D Hook.

use std::ffi::c_void;
use std::sync::Mutex;

use once_cell::sync::Lazy;
use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, GetClassNameW, GetMessageW, GetWindow, GetWindowLongPtrW,
    IsWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, GW_HWNDPREV, HWND_BOTTOM, MSG, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
    WINDOWPOS, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_WINDOWPOSCHANGING,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::platform::PlatformError;
use crate::schema::{
    AnchorMorphology, CanvasViewportOrigin, MonitorAnchorCoord, MonitorDescriptor, OrbitDeskConfig,
};

const SUBCLASS_ID_DESKTOP_PIN: usize = 0x4F52_4254; // 'ORBT'
const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;
const BLACKHOLE_LOGICAL_SIZE: f64 = 320.0;
const BLACKHOLE_LOGICAL_MARGIN: f64 = 24.0;
const RESIZE_HYSTERESIS_PX: i32 = 4;

static PINNED_HWNDS: Lazy<Mutex<Vec<isize>>> = Lazy::new(|| Mutex::new(Vec::new()));
static WIN_D_HOOK_STARTED: Lazy<Mutex<bool>> = Lazy::new(|| Mutex::new(false));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PhysicalRect {
    pub fn differs_significantly(&self, other: &Self) -> bool {
        (self.x - other.x).abs() > RESIZE_HYSTERESIS_PX
            || (self.y - other.y).abs() > RESIZE_HYSTERESIS_PX
            || (self.width - other.width).abs() > RESIZE_HYSTERESIS_PX
            || (self.height - other.height).abs() > RESIZE_HYSTERESIS_PX
    }
}

/// Enumerate all physical monitors using `EnumDisplayMonitors` + `GetMonitorInfoW` + `GetDpiForMonitor`.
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

/// Apply DWM no-round / no-border styling and `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` (removing `WS_EX_APPWINDOW`).
pub fn style_desktop_overlay_window(hwnd_raw: isize) -> Result<(), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.is_invalid() {
        return Err(PlatformError::new("INVALID_HWND", "HWND is null"));
    }

    unsafe {
        // 1. Strip Win11 DWM rounded corners & thin border
        let corner_pref = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const c_void,
            std::mem::size_of_val(&corner_pref) as u32,
        );

        let border_color: u32 = DWMWA_COLOR_NONE_VALUE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_color as *const _ as *const c_void,
            std::mem::size_of_val(&border_color) as u32,
        );

        // 2. Apply WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, remove WS_EX_APPWINDOW
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let updated = (ex_style | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) & !WS_EX_APPWINDOW.0;
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated as isize);
    }

    Ok(())
}

/// Position `canvas-primary` strictly to the primary monitor's physical `rcWork` (eliminating
/// fractional DPI rounding gaps on displays like 2560x1600 @ 175%!).
pub fn position_canvas_primary_to_work_area(
    hwnd_raw: isize,
    primary: &MonitorDescriptor,
) -> Result<(), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.is_invalid() {
        return Err(PlatformError::new("INVALID_HWND", "canvas-primary HWND is null"));
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            primary.work_x,
            primary.work_y,
            primary.work_width,
            primary.work_height,
            SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
    Ok(())
}

fn resolve_coord_css(pt: &MonitorAnchorCoord, monitor_css_w: f64, monitor_css_h: f64) -> (f64, f64) {
    (
        pt.x_ratio * monitor_css_w + pt.offset_x,
        pt.y_ratio * monitor_css_h + pt.offset_y,
    )
}

/// Compute the compact (or full-work-area) bounding box for `canvas-primary` in CSS pixels and
/// exact physical pixels on the primary monitor.
pub fn compute_canvas_bounds(
    config: &OrbitDeskConfig,
    primary: &MonitorDescriptor,
    edit_mode: bool,
    paused: bool,
) -> (CanvasViewportOrigin, PhysicalRect) {
    let scale = primary.scale_factor.max(1.0);
    let monitor_css_w = (primary.work_width as f64) / scale;
    let monitor_css_h = (primary.work_height as f64) / scale;

    let full_rect = PhysicalRect {
        x: primary.work_x,
        y: primary.work_y,
        width: primary.work_width.max(1),
        height: primary.work_height.max(1),
    };
    let full_origin = CanvasViewportOrigin {
        x: 0.0,
        y: 0.0,
        monitor_width: monitor_css_w,
        monitor_height: monitor_css_h,
        is_compacted: false,
    };

    let should_compact = config.performance.compact_canvas_bounds
        && config.desktop.onboarding_completed
        && !edit_mode
        && !paused;

    if !should_compact {
        return (full_origin, full_rect);
    }

    let mut union_x0 = f64::INFINITY;
    let mut union_y0 = f64::INFINITY;
    let mut union_x1 = f64::NEG_INFINITY;
    let mut union_y1 = f64::NEG_INFINITY;
    let mut has_any_anchor = false;

    for anchor in &config.anchors {
        if !anchor.enabled {
            continue;
        }
        if !anchor.monitor_id.is_empty()
            && anchor.monitor_id != primary.id
            && anchor.monitor_id != "primary"
        {
            continue;
        }

        let (ax0, ay0, ax1, ay1) = match anchor.morphology {
            AnchorMorphology::Rope => {
                let (mut min_x, mut max_x, mut min_y, mut max_y) =
                    if anchor.anchor_points.is_empty() {
                        (monitor_css_w * 0.14, monitor_css_w * 0.86, 0.0, 0.0)
                    } else {
                        let (mut lx, mut rx, mut ty, mut by) = (
                            f64::INFINITY,
                            f64::NEG_INFINITY,
                            f64::INFINITY,
                            f64::NEG_INFINITY,
                        );
                        for pt in &anchor.anchor_points {
                            let (px, py) = resolve_coord_css(pt, monitor_css_w, monitor_css_h);
                            lx = lx.min(px);
                            rx = rx.max(px);
                            ty = ty.min(py);
                            by = by.max(py);
                        }
                        (lx, rx, ty, by)
                    };
                if min_x > max_x {
                    std::mem::swap(&mut min_x, &mut max_x);
                }
                if min_y > max_y {
                    std::mem::swap(&mut min_y, &mut max_y);
                }
                let rope_width = (max_x - min_x).abs().max(240.0);
                let sag_px = rope_width * anchor.morphology_config.rope_sag.unwrap_or(0.24) * 0.85;
                (
                    min_x - 130.0,
                    min_y - 30.0,
                    max_x + 130.0,
                    max_y + sag_px + 170.0,
                )
            }
            AnchorMorphology::Branch => {
                let (rx, ry) = anchor
                    .anchor_points
                    .first()
                    .map(|pt| resolve_coord_css(pt, monitor_css_w, monitor_css_h))
                    .unwrap_or((monitor_css_w, monitor_css_h * 0.34));
                let branch_len = anchor.morphology_config.branch_length_px.unwrap_or(230.0);
                let pad = branch_len + 140.0;
                (rx - pad, ry - pad, rx + pad, ry + pad)
            }
            AnchorMorphology::Orbit => {
                let (cx, cy) = anchor
                    .anchor_points
                    .first()
                    .map(|pt| resolve_coord_css(pt, monitor_css_w, monitor_css_h))
                    .unwrap_or((monitor_css_w * 0.15, monitor_css_h * 0.78));
                let orbit_r = anchor.morphology_config.orbit_radius_px.unwrap_or(92.0);
                let pad = orbit_r + 130.0;
                (cx - pad, cy - pad, cx + pad, cy + pad)
            }
        };

        has_any_anchor = true;
        union_x0 = union_x0.min(ax0);
        union_y0 = union_y0.min(ay0);
        union_x1 = union_x1.max(ax1);
        union_y1 = union_y1.max(ay1);
    }

    if !has_any_anchor {
        union_x0 = 0.0;
        union_y0 = 0.0;
        union_x1 = 320.0_f64.min(monitor_css_w);
        union_y1 = 200.0_f64.min(monitor_css_h);
    }

    // Clamp cleanly to [0, monitor_css_w] x [0, monitor_css_h]
    let mut x0 = union_x0.clamp(0.0, monitor_css_w);
    let mut y0 = union_y0.clamp(0.0, monitor_css_h);
    let mut x1 = union_x1.clamp(0.0, monitor_css_w);
    let mut y1 = union_y1.clamp(0.0, monitor_css_h);

    // Enforce minimum 320x200 CSS px
    let min_w = 320.0_f64.min(monitor_css_w);
    let min_h = 200.0_f64.min(monitor_css_h);
    if x1 - x0 < min_w {
        let cx = (x0 + x1) * 0.5;
        x0 = (cx - min_w * 0.5).clamp(0.0, (monitor_css_w - min_w).max(0.0));
        x1 = (x0 + min_w).min(monitor_css_w);
    }
    if y1 - y0 < min_h {
        let cy = (y0 + y1) * 0.5;
        y0 = (cy - min_h * 0.5).clamp(0.0, (monitor_css_h - min_h).max(0.0));
        y1 = (y0 + min_h).min(monitor_css_h);
    }

    // Convert to exact physical pixels relative to primary rcWork
    let phys_off_x = (x0 * scale).floor().clamp(0.0, primary.work_width as f64) as i32;
    let phys_off_y = (y0 * scale).floor().clamp(0.0, primary.work_height as f64) as i32;
    let phys_right = (x1 * scale).ceil().clamp(0.0, primary.work_width as f64) as i32;
    let phys_bottom = (y1 * scale).ceil().clamp(0.0, primary.work_height as f64) as i32;

    let phys_x = primary.work_x + phys_off_x;
    let phys_y = primary.work_y + phys_off_y;
    let phys_w = (phys_right - phys_off_x).max(1);
    let phys_h = (phys_bottom - phys_off_y).max(1);

    let rect = PhysicalRect {
        x: phys_x,
        y: phys_y,
        width: phys_w,
        height: phys_h,
    };

    // Align CSS viewport origin strictly to the quantized physical top-left pixel
    let origin = CanvasViewportOrigin {
        x: (phys_off_x as f64) / scale,
        y: (phys_off_y as f64) / scale,
        monitor_width: monitor_css_w,
        monitor_height: monitor_css_h,
        is_compacted: true,
    };

    (origin, rect)
}

/// Compute compact/full bounds and call `SetWindowPos` on `canvas-primary` ONLY if the physical
/// target rect changed by more than 4px (preventing resize thrashing).
pub fn compute_and_apply_canvas_bounds(
    hwnd_raw: isize,
    config: &OrbitDeskConfig,
    primary: &MonitorDescriptor,
    edit_mode: bool,
    paused: bool,
    prev_rect: Option<PhysicalRect>,
) -> Result<(CanvasViewportOrigin, PhysicalRect, bool), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.is_invalid() {
        return Err(PlatformError::new("INVALID_HWND", "canvas-primary HWND is null"));
    }

    let (origin, target_rect) = compute_canvas_bounds(config, primary, edit_mode, paused);

    let should_apply = match prev_rect {
        None => true,
        Some(prev) => target_rect.differs_significantly(&prev),
    };

    if should_apply {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                target_rect.x,
                target_rect.y,
                target_rect.width,
                target_rect.height,
                SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
        Ok((origin, target_rect, true))
    } else {
        let kept_rect = prev_rect.unwrap_or(target_rect);
        let scale = primary.scale_factor.max(1.0);
        let kept_origin = CanvasViewportOrigin {
            x: ((kept_rect.x - primary.work_x) as f64) / scale,
            y: ((kept_rect.y - primary.work_y) as f64) / scale,
            monitor_width: origin.monitor_width,
            monitor_height: origin.monitor_height,
            is_compacted: origin.is_compacted,
        };
        Ok((kept_origin, kept_rect, false))
    }
}

/// Position `blackhole` to `320x320` logical (scaled by primary DPI to physical px) near bottom-right of `rcWork`.
pub fn position_blackhole_window(
    hwnd_raw: isize,
    primary: &MonitorDescriptor,
) -> Result<(), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.is_invalid() {
        return Err(PlatformError::new("INVALID_HWND", "blackhole HWND is null"));
    }
    let scale = primary.scale_factor.max(1.0);
    let phys_size = (BLACKHOLE_LOGICAL_SIZE * scale).round() as i32;
    let phys_margin = (BLACKHOLE_LOGICAL_MARGIN * scale).round() as i32;
    let x = primary.work_x + primary.work_width - phys_size - phys_margin;
    let y = primary.work_y + primary.work_height - phys_size - phys_margin;

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            x.max(primary.work_x),
            y.max(primary.work_y),
            phys_size,
            phys_size,
            SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
    Ok(())
}

/// Show a desktop-layer window without stealing focus or activating it.
pub fn show_window_no_activate(hwnd_raw: isize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if !hwnd.is_invalid() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSENDCHANGING,
            );
        }
    }
}

/// Pin a window to the desktop layer using `SetWindowSubclass` (`WM_WINDOWPOSCHANGING` -> `HWND_BOTTOM`)
/// and register it for `Win+D` Z-order recovery via `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`.
pub fn pin_window_to_desktop_layer(hwnd_raw: isize) -> Result<(), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.is_invalid() {
        return Err(PlatformError::new("INVALID_HWND", "Cannot pin null HWND"));
    }

    style_desktop_overlay_window(hwnd_raw)?;

    unsafe {
        let _ = SetWindowSubclass(
            hwnd,
            Some(desktop_pin_subclass_proc),
            SUBCLASS_ID_DESKTOP_PIN,
            0,
        );

        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }

    if let Ok(mut list) = PINNED_HWNDS.lock() {
        if !list.contains(&hwnd_raw) {
            list.push(hwnd_raw);
        }
    }

    ensure_win_d_hook_running();
    Ok(())
}

/// Window subclass procedure keeping OrbitDesk windows pinned to `HWND_BOTTOM` so they never
/// jump over normal application windows when clicked or interacted with.
unsafe extern "system" fn desktop_pin_subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uidsubclass: usize,
    _dwrefdata: usize,
) -> LRESULT {
    if umsg == WM_WINDOWPOSCHANGING && lparam.0 != 0 {
        let wp = &mut *(lparam.0 as *mut WINDOWPOS);
        wp.hwndInsertAfter = HWND_BOTTOM;
        wp.flags &= !SWP_NOZORDER;
    }
    DefSubclassProc(hwnd, umsg, wparam, lparam)
}

/// Ensure the background WinEvent hook thread (`EVENT_SYSTEM_FOREGROUND`) is active to
/// re-assert OrbitDesk windows right above `Progman` / `WorkerW` whenever the user presses `Win+D`.
fn ensure_win_d_hook_running() {
    let Ok(mut started) = WIN_D_HOOK_STARTED.lock() else {
        return;
    };
    if *started {
        return;
    }
    *started = true;

    std::thread::Builder::new()
        .name("orbitdesk-win-d-hook".to_string())
        .spawn(|| unsafe {
            let hook: HWINEVENTHOOK = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.is_invalid() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .ok();
}

unsafe extern "system" fn foreground_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND || hwnd.is_invalid() {
        return;
    }

    let mut class_buf = [0u16; 128];
    let len = GetClassNameW(hwnd, &mut class_buf);
    if len <= 0 {
        return;
    }
    let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
    if class_name == "Progman" || class_name == "WorkerW" {
        reassert_pinned_windows_above_desktop(hwnd);
    }
}

/// Re-assert all pinned OrbitDesk windows directly above the desktop (`Progman`/`WorkerW`)
/// after `Win+D` / Show Desktop raises the desktop window.
pub fn reassert_pinned_windows_above_desktop(desktop_hwnd: HWND) {
    let hwnds: Vec<isize> = PINNED_HWNDS
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    if hwnds.is_empty() {
        return;
    }

    unsafe {
        // Find the window immediately above the desktop shell window so inserting AFTER it
        // places OrbitDesk right on top of Progman/WorkerW without covering normal apps.
        let target_desktop = if !desktop_hwnd.is_invalid() {
            desktop_hwnd
        } else {
            FindWindowW(w!("Progman"), None).unwrap_or_default()
        };

        let insert_after = if !target_desktop.is_invalid() {
            match GetWindow(target_desktop, GW_HWNDPREV) {
                Ok(prev) if !prev.is_invalid() => prev,
                _ => HWND_BOTTOM,
            }
        } else {
            HWND_BOTTOM
        };

        for raw in hwnds {
            let hwnd = HWND(raw as *mut c_void);
            if !hwnd.is_invalid() && IsWindow(hwnd).as_bool() {
                let _ = SetWindowPos(
                    hwnd,
                    insert_after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                );
            }
        }
    }
}
