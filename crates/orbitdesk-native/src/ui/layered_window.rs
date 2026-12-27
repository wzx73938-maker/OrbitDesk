//! Pure-Rust Win32 Per-Pixel-Alpha Layered Surface (`UpdateLayeredWindow`),
//! Desktop-Layer Z-Order Pinning (`HWND_BOTTOM` + `Win+D` Hook), and Real COM `IDropTarget`
//! for External Explorer OLE Drag-and-Drop (`CF_HDROP`).
//!
//! KEY ADVANTAGES:
//! - Pixels with `alpha == 0` are 100% natively click-through by Windows DWM (ZERO polling!).
//! - Zero Direct3D12 / WebView2 driver overhead.
//! - Real COM `IDropTarget` works natively on `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use once_cell::sync::Lazy;
use windows::core::{implement, w, Result as WinResult};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, POINTL, SIZE};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWCP_DONOTROUND, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ,
};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetClassNameW, GetWindow, IsWindow, SetWindowPos, UpdateLayeredWindow,
    EVENT_SYSTEM_FOREGROUND, GW_HWNDPREV, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, ULW_ALPHA, WINDOWPOS, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;

static PINNED_HWNDS: Lazy<Mutex<Vec<isize>>> = Lazy::new(|| Mutex::new(Vec::new()));

/// Enable PerMonitorV2 DPI awareness before creating any Win32 window.
pub fn enable_per_monitor_v2_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Strip Win11 DWM rounded corners & thin border from a desktop-layer overlay window.
pub fn strip_dwm_frame(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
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
    }
}

/// Register a window for `Win+D` Z-order recovery and pin it to `HWND_BOTTOM`.
pub fn register_pinned_hwnd(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let raw = hwnd.0 as isize;
    if let Ok(mut list) = PINNED_HWNDS.lock() {
        if !list.contains(&raw) {
            list.push(raw);
        }
    }
    unsafe {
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
}

/// Clamp `WM_WINDOWPOSCHANGING` to `HWND_BOTTOM` so desktop overlays never cover normal apps.
pub fn clamp_windowpos_to_bottom(lparam: LPARAM) {
    if lparam.0 == 0 {
        return;
    }
    unsafe {
        let wp = &mut *(lparam.0 as *mut WINDOWPOS);
        wp.hwndInsertAfter = HWND_BOTTOM;
        wp.flags &= !SWP_NOZORDER;
    }
}

/// Install `EVENT_SYSTEM_FOREGROUND` WinEvent hook on the current GUI message thread (0 extra threads!).
pub struct WinDForegroundHook {
    hook: HWINEVENTHOOK,
}

impl WinDForegroundHook {
    pub fn install() -> Self {
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        Self { hook }
    }
}

impl Drop for WinDForegroundHook {
    fn drop(&mut self) {
        if !self.hook.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
        }
    }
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

/// Re-assert all pinned OrbitDesk windows immediately above `Progman` / `WorkerW`
/// (e.g. after `Win+D` or `TaskbarCreated`).
pub fn reassert_pinned_windows_above_desktop(desktop_hwnd: HWND) {
    let hwnds: Vec<isize> = PINNED_HWNDS
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    if hwnds.is_empty() {
        return;
    }

    unsafe {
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

/// RAII guard guaranteeing `SelectObject` always restores the previous `HGDIOBJ`
/// before any `DeleteObject` or early return.
struct SelectedGdiObj {
    hdc: HDC,
    prev: HGDIOBJ,
}

impl SelectedGdiObj {
    unsafe fn select(hdc: HDC, obj: HGDIOBJ) -> Self {
        let prev = SelectObject(hdc, obj);
        Self { hdc, prev }
    }
}

impl Drop for SelectedGdiObj {
    fn drop(&mut self) {
        if !self.hdc.is_invalid() && !self.prev.is_invalid() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
        }
    }
}

/// Persistent 32-bit DIB backing surface for zero-copy Direct-Into-DIB `UpdateLayeredWindow` blits.
pub struct LayeredSurface {
    hdc: HDC,
    hbitmap: HBITMAP,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl LayeredSurface {
    pub fn new() -> Self {
        let hdc = unsafe { CreateCompatibleDC(None) };
        Self {
            hdc,
            hbitmap: HBITMAP::default(),
            bits: std::ptr::null_mut(),
            width: 0,
            height: 0,
        }
    }

    /// Release the 32-bit DIB backing store during deep sleep / display change to reclaim Private Bytes.
    /// Windows DWM retains the last presented `UpdateLayeredWindow` image visibly on screen.
    pub fn release_backing_store(&mut self) {
        if !self.hbitmap.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.hbitmap.0));
            }
            self.hbitmap = HBITMAP::default();
            self.bits = std::ptr::null_mut();
            self.width = 0;
            self.height = 0;
        }
    }

    fn ensure_size(&mut self, width: i32, height: i32) -> bool {
        if width <= 0 || height <= 0 || self.hdc.is_invalid() {
            return false;
        }
        if !self.hbitmap.is_invalid() && self.width == width && self.height == height {
            return true;
        }
        self.release_backing_store();
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // Top-down 32-bit BGRA DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            match CreateDIBSection(self.hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bmp.is_invalid() && !bits.is_null() => {
                    self.hbitmap = bmp;
                    self.bits = bits as *mut u8;
                    self.width = width;
                    self.height = height;
                    true
                }
                _ => false,
            }
        }
    }

    /// Direct-Into-DIB rendering & presentation (ZERO separate `Pixmap` allocation!):
    /// 1) Ensures the SINGLE 32-bit DIBSection matches `(width, height)`.
    /// 2) Zero-clears the DIB, wraps it in `tiny_skia::PixmapMut::from_bytes`, and invokes `draw`.
    /// 3) Swizzles premultiplied RGBA -> premultiplied BGRA in-place (clamping `R,G,B <= A`).
    /// 4) Calls `UpdateLayeredWindow(ULW_ALPHA)` with RAII `SelectObject` restoration.
    pub fn render_and_present<F>(
        &mut self,
        hwnd: HWND,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        draw: F,
    ) where
        F: FnOnce(&mut tiny_skia::PixmapMut<'_>),
    {
        if hwnd.is_invalid() || width <= 0 || height <= 0 || !self.ensure_size(width, height) {
            return;
        }
        let Some(byte_len) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return;
        };

        unsafe {
            let dib_slice = std::slice::from_raw_parts_mut(self.bits, byte_len);
            dib_slice.fill(0);

            {
                let Some(mut pixmap_mut) =
                    tiny_skia::PixmapMut::from_bytes(dib_slice, width as u32, height as u32)
                else {
                    return;
                };
                draw(&mut pixmap_mut);
            }

            // In-place premultiplied RGBA -> premultiplied BGRA swizzle + strict R,G,B <= A clamp
            for px in dib_slice.chunks_exact_mut(4) {
                let a = px[3];
                let r = px[0].min(a);
                let g = px[1].min(a);
                let b = px[2].min(a);
                px[0] = b;
                px[1] = g;
                px[2] = r;
                px[3] = a;
            }

            self.present_current_dib(hwnd, x, y, width, height);
        }
    }

    /// Blit a premultiplied RGBA buffer to `hwnd` via `UpdateLayeredWindow(ULW_ALPHA)`.
    #[allow(dead_code)]
    pub fn present_premul_rgba(
        &mut self,
        hwnd: HWND,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        premul_rgba: &[u8],
    ) {
        if hwnd.is_invalid() || !self.ensure_size(width, height) {
            return;
        }
        let expected_len = (width as usize) * (height as usize) * 4;
        if premul_rgba.len() < expected_len {
            return;
        }

        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, expected_len);
            for (s, d) in premul_rgba[..expected_len]
                .chunks_exact(4)
                .zip(dst.chunks_exact_mut(4))
            {
                let a = s[3];
                d[0] = s[2].min(a); // B
                d[1] = s[1].min(a); // G
                d[2] = s[0].min(a); // R
                d[3] = a; // A
            }
            self.present_current_dib(hwnd, x, y, width, height);
        }
    }

    unsafe fn present_current_dib(&self, hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
        let _selected = SelectedGdiObj::select(self.hdc, HGDIOBJ(self.hbitmap.0));
        let pt_dst = POINT { x, y };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&pt_dst),
            Some(&size),
            self.hdc,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
    }
}

impl Default for LayeredSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.release_backing_store();
        if !self.hdc.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

/// Hover feedback mode for COM `IDropTarget` registration.
///
/// NOTE: On actual `Drop`, BOTH modes always return `DROPEFFECT_NONE` to the drag source so
/// Explorer / third-party apps NEVER delete or move the source file on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OleDropMode {
    /// Black Hole trash target: shows move/copy affordance during hover; OrbitDesk runs 5-check safe `move_to_trash`.
    Trash,
    /// Desktop canvas physics-anchor target: shows link/copy affordance during hover; OrbitDesk adds read-only projection reference.
    ProjectLink,
}

/// Event delivered by a COM `IDropTarget` registered on an OrbitDesk layered window.
#[derive(Debug, Clone)]
pub enum OleDropEvent {
    DragEnter {
        file_count: usize,
        screen_x: i32,
        screen_y: i32,
    },
    DragOver {
        file_count: usize,
        screen_x: i32,
        screen_y: i32,
    },
    DragLeave,
    Drop {
        paths: Vec<String>,
        screen_x: i32,
        screen_y: i32,
    },
}

type OleDropCallback = Arc<dyn Fn(OleDropEvent) + Send + Sync>;

#[implement(IDropTarget)]
struct LayeredDropTarget {
    callback: OleDropCallback,
    mode: OleDropMode,
    last_count: Mutex<usize>,
}

fn extract_hdrop_paths(data_obj: Option<&IDataObject>) -> Vec<String> {
    let Some(obj) = data_obj else {
        return Vec::new();
    };
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };

    unsafe {
        let Ok(mut medium) = obj.GetData(&fmt) else {
            return Vec::new();
        };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let mut paths = Vec::new();
        if !hdrop.0.is_null() {
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            for idx in 0..count {
                let needed = DragQueryFileW(hdrop, idx, None);
                if needed > 0 {
                    let mut buf = vec![0u16; (needed + 1) as usize];
                    let written = DragQueryFileW(hdrop, idx, Some(&mut buf));
                    if written > 0 {
                        let s = String::from_utf16_lossy(&buf[..written as usize]);
                        if !s.is_empty() {
                            paths.push(s);
                        }
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
        paths
    }
}

fn pick_hover_effect(allowed: DROPEFFECT, mode: OleDropMode) -> DROPEFFECT {
    match mode {
        OleDropMode::Trash => {
            if (allowed & DROPEFFECT_MOVE).0 != 0 {
                DROPEFFECT_MOVE
            } else if (allowed & DROPEFFECT_COPY).0 != 0 {
                DROPEFFECT_COPY
            } else if (allowed & DROPEFFECT_LINK).0 != 0 {
                DROPEFFECT_LINK
            } else {
                DROPEFFECT_NONE
            }
        }
        OleDropMode::ProjectLink => {
            if (allowed & DROPEFFECT_LINK).0 != 0 {
                DROPEFFECT_LINK
            } else if (allowed & DROPEFFECT_COPY).0 != 0 {
                DROPEFFECT_COPY
            } else if (allowed & DROPEFFECT_MOVE).0 != 0 {
                DROPEFFECT_MOVE
            } else {
                DROPEFFECT_NONE
            }
        }
    }
}

impl IDropTarget_Impl for LayeredDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let paths = extract_hdrop_paths(pdataobj);
        let count = paths.len();
        if let Ok(mut g) = self.last_count.lock() {
            *g = count;
        }
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if count > 0 {
                    pick_hover_effect(*pdweffect, self.mode)
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if count > 0 {
            (self.callback)(OleDropEvent::DragEnter {
                file_count: count,
                screen_x: pt.x,
                screen_y: pt.y,
            });
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let count = self.last_count.lock().map(|g| *g).unwrap_or(0);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if count > 0 {
                    pick_hover_effect(*pdweffect, self.mode)
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if count > 0 {
            (self.callback)(OleDropEvent::DragOver {
                file_count: count,
                screen_x: pt.x,
                screen_y: pt.y,
            });
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        if let Ok(mut g) = self.last_count.lock() {
            *g = 0;
        }
        (self.callback)(OleDropEvent::DragLeave);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let paths = extract_hdrop_paths(pdataobj);
        if let Ok(mut g) = self.last_count.lock() {
            *g = 0;
        }
        // SAFETY: Always report DROPEFFECT_NONE back to the drag source so Explorer/apps
        // NEVER attempt to move or delete the source file themselves!
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = DROPEFFECT_NONE;
            }
        }
        if !paths.is_empty() {
            (self.callback)(OleDropEvent::Drop {
                paths,
                screen_x: pt.x,
                screen_y: pt.y,
            });
        } else {
            (self.callback)(OleDropEvent::DragLeave);
        }
        Ok(())
    }
}

/// RAII registration of COM `IDropTarget` on `hwnd` (requires `OleInitialize` on the same STA thread).
pub struct OleDropRegistration {
    hwnd: HWND,
    registered: bool,
}

impl OleDropRegistration {
    pub fn register<F>(hwnd: HWND, callback: F) -> Self
    where
        F: Fn(OleDropEvent) + Send + Sync + 'static,
    {
        Self::register_with_mode(hwnd, OleDropMode::Trash, callback)
    }

    pub fn register_with_mode<F>(hwnd: HWND, mode: OleDropMode, callback: F) -> Self
    where
        F: Fn(OleDropEvent) + Send + Sync + 'static,
    {
        let target: IDropTarget = LayeredDropTarget {
            callback: Arc::new(callback),
            mode,
            last_count: Mutex::new(0),
        }
        .into();

        let registered = unsafe { RegisterDragDrop(hwnd, &target).is_ok() };
        Self { hwnd, registered }
    }
}

impl Drop for OleDropRegistration {
    fn drop(&mut self) {
        if self.registered && !self.hwnd.is_invalid() {
            unsafe {
                let _ = RevokeDragDrop(self.hwnd);
            }
        }
    }
}
