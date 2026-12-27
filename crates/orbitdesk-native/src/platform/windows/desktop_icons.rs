//! Idempotent Native Desktop Icon Hide/Show with Crash-Recovery Guard.
//!
//! Uses `IFolderView2::GetCurrentFolderFlags / SetCurrentFolderFlags(FWF_NOICONS)` as primary
//! mechanism, with `Progman / WorkerW -> SHELLDLL_DefView -> SysListView32` (`ShowWindow`)
//! fallback.
//!
//! SAFETY RULE: Always writes `%LOCALAPPDATA%\OrbitDesk\state\session-guard.json` atomically
//! BEFORE hiding native desktop icons, and marks `dirty: false` when restored.

use std::ffi::c_void;

use windows::core::{w, IUnknown, Interface, GUID, HRESULT, VARIANT};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    IFolderView2, IShellWindows, ShellWindows, CSIDL_DESKTOP, FWF_NOICONS, SID_STopLevelBrowser,
    SWC_DESKTOP, SWFO_NEEDDISPATCH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOW,
};

use crate::platform::{session_guard, PlatformError};

/// Standard frozen IID for `IShellBrowser` (`{000214E2-0000-0000-C000-000000000046}`).
const IID_ISHELL_BROWSER: GUID = GUID::from_u128(0x000214E2_0000_0000_C000_000000000046);

struct ComStaGuard(bool);

impl ComStaGuard {
    fn init() -> Self {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            Self(hr.is_ok())
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn require_active_canvas(host_pid: u32) -> Result<(), PlatformError> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if host_pid == std::process::id() {
        return Ok(());
    }
    // The settings process cannot infer the host's pause state from its own snapshot.
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("OrbitDeskNativeCanvas"), w!("OrbitDesk Canvas")) {
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == host_pid && IsWindowVisible(hwnd).as_bool() {
                return Ok(());
            }
        }
    }
    Err(PlatformError::new("CANVAS_UNAVAILABLE", "请先启动主程序并恢复桌面接管"))
}

#[test]
fn sidecar_cannot_hide_without_a_visible_host_canvas() {
    assert!(require_active_canvas(u32::MAX).is_err());
    // Host startup and resume run before the canvas is shown.
    assert!(require_active_canvas(std::process::id()).is_ok());
}

/// A request to show icons is always available, even without a running host.
pub fn set_native_desktop_icons_hidden(hidden: bool) -> Result<bool, PlatformError> {
    let (_lock, mut state) = match session_guard::locked() {
        Ok(value) => value,
        Err(e) if !hidden => {
            apply_verified(false)?;
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    if hidden {
        state.require_ready()?;
        require_active_canvas(state.pid)?;
        if !state.native_icons_hidden_by_app {
            state.original_icons_hidden = is_native_desktop_icons_hidden()?;
            if state.original_icons_hidden {
                // Already hidden by the user. No takeover and no automatic Show on exit.
                return Ok(true);
            }
            state.native_icons_hidden_by_app = true;
            state.save()?;
        }
        state.require_ready()?;
    }
    apply_verified(hidden)?;
    if !hidden && state.native_icons_hidden_by_app {
        state.native_icons_hidden_by_app = false;
        state.save()?;
    }
    Ok(hidden)
}

pub(crate) fn apply_verified(hidden: bool) -> Result<(), PlatformError> {
    let folder = set_via_folder_view2(hidden);
    if !hidden || folder.is_err() {
        // A fallback hide must be undone even when the primary method now succeeds.
        set_via_syslistview32(hidden)?;
    }
    let actual = is_native_desktop_icons_hidden()?;
    if actual != hidden {
        return Err(PlatformError::new("ICON_VERIFY", "桌面图标状态与请求不一致"));
    }
    Ok(())
}

/// Explorer being unavailable is not evidence that the desktop is visible.
pub fn is_native_desktop_icons_hidden() -> Result<bool, PlatformError> {
    if get_folder_view2_flags().is_ok_and(|flags| flags & FWF_NOICONS.0 as u32 != 0) {
        return Ok(true);
    }
    let lv = find_desktop_syslistview32().ok_or_else(|| {
        PlatformError::new("DESKTOP_LISTVIEW_NOT_FOUND", "找不到桌面图标窗口")
    })?;
    unsafe { Ok(!IsWindowVisible(lv).as_bool()) }
}

fn with_desktop_folder_view2<T, F>(f: F) -> Result<T, PlatformError>
where
    F: FnOnce(&IFolderView2) -> Result<T, PlatformError>,
{
    let _com = ComStaGuard::init();
    unsafe {
        let shell_windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)
            .map_err(|e| PlatformError::new("SHELL_WINDOWS", format!("IShellWindows: {e}")))?;

        let vt_loc = VARIANT::from(CSIDL_DESKTOP as i32);
        let vt_empty = VARIANT::default();
        let mut hwnd_out: i32 = 0;

        let dispatch = shell_windows
            .FindWindowSW(
                &vt_loc,
                &vt_empty,
                SWC_DESKTOP,
                &mut hwnd_out,
                SWFO_NEEDDISPATCH,
            )
            .map_err(|e| PlatformError::new("FIND_DESKTOP_SW", format!("FindWindowSW: {e}")))?;

        let service_provider: IServiceProvider = dispatch
            .cast()
            .map_err(|e| PlatformError::new("COM_CAST", format!("IServiceProvider: {e}")))?;

        // Query IShellBrowser via IServiceProvider::QueryService using its frozen COM IID
        let mut browser_raw: *mut c_void = std::ptr::null_mut();
        let hr: HRESULT = (service_provider.vtable().QueryService)(
            service_provider.as_raw(),
            &SID_STopLevelBrowser,
            &IID_ISHELL_BROWSER,
            &mut browser_raw,
        );
        if hr.is_err() || browser_raw.is_null() {
            return Err(PlatformError::new(
                "SHELL_BROWSER",
                format!("QueryService(IShellBrowser) failed: {hr:?}"),
            ));
        }
        // Wrap in IUnknown so Release() is guaranteed on drop
        let browser_unk = IUnknown::from_raw(browser_raw);

        // IShellBrowser::QueryActiveShellView is frozen at vtable slot 15
        // (0..2 IUnknown, 3..4 IOleWindow, 5..14 IShellBrowser methods, 15 QueryActiveShellView)
        type QueryActiveShellViewFn =
            unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
        let vtbl_ptr = *(browser_unk.as_raw() as *const *const usize);
        let query_active_view: QueryActiveShellViewFn =
            std::mem::transmute(*vtbl_ptr.add(15));

        let mut shell_view_raw: *mut c_void = std::ptr::null_mut();
        let view_hr = query_active_view(browser_unk.as_raw(), &mut shell_view_raw);
        if view_hr.is_err() || shell_view_raw.is_null() {
            return Err(PlatformError::new(
                "SHELL_VIEW",
                format!("QueryActiveShellView failed: {view_hr:?}"),
            ));
        }
        let shell_view_unk = IUnknown::from_raw(shell_view_raw);

        let folder_view: IFolderView2 = shell_view_unk
            .cast()
            .map_err(|e| PlatformError::new("FOLDER_VIEW2", format!("IFolderView2: {e}")))?;

        f(&folder_view)
    }
}

fn get_folder_view2_flags() -> Result<u32, PlatformError> {
    with_desktop_folder_view2(|fv2| unsafe {
        fv2.GetCurrentFolderFlags()
            .map_err(|e| PlatformError::new("GET_FOLDER_FLAGS", format!("{e}")))
    })
}

fn set_via_folder_view2(hidden: bool) -> Result<(), PlatformError> {
    with_desktop_folder_view2(|fv2| unsafe {
        let mask = FWF_NOICONS.0 as u32;
        let current = fv2
            .GetCurrentFolderFlags()
            .map_err(|e| PlatformError::new("GET_FOLDER_FLAGS", format!("{e}")))?;
        let currently_hidden = (current & mask) != 0;
        if currently_hidden == hidden {
            return Ok(());
        }
        let desired = if hidden { mask } else { 0 };
        fv2.SetCurrentFolderFlags(mask, desired)
            .map_err(|e| PlatformError::new("SET_FOLDER_FLAGS", format!("{e}")))
    })
}

/// Locate `SHELLDLL_DefView -> SysListView32` under `Progman` or a `WorkerW` host.
pub fn find_desktop_syslistview32() -> Option<HWND> {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if !progman.is_invalid() {
                if let Ok(def_view) =
                    FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None)
                {
                    if !def_view.is_invalid() {
                        if let Ok(lv) =
                            FindWindowExW(def_view, HWND::default(), w!("SysListView32"), None)
                        {
                            if !lv.is_invalid() {
                                return Some(lv);
                            }
                        }
                    }
                }
            }
        }

        // Fallback: enumerate top-level WorkerW windows looking for SHELLDLL_DefView
        unsafe extern "system" fn enum_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let out = &mut *(lparam.0 as *mut Option<HWND>);
            if let Ok(def_view) = FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), None)
            {
                if !def_view.is_invalid() {
                    if let Ok(lv) =
                        FindWindowExW(def_view, HWND::default(), w!("SysListView32"), None)
                    {
                        if !lv.is_invalid() {
                            *out = Some(lv);
                            return BOOL(0);
                        }
                    }
                }
            }
            BOOL(1)
        }

        let mut found: Option<HWND> = None;
        let _ = EnumWindows(
            Some(enum_workerw),
            LPARAM(&mut found as *mut Option<HWND> as isize),
        );
        found
    }
}

fn set_via_syslistview32(hidden: bool) -> Result<(), PlatformError> {
    let lv = find_desktop_syslistview32().ok_or_else(|| {
        PlatformError::new(
            "DESKTOP_LISTVIEW_NOT_FOUND",
            "Could not locate desktop SysListView32 window",
        )
    })?;

    unsafe {
        let _ = ShowWindow(lv, if hidden { SW_HIDE } else { SW_SHOW });
        let _ = InvalidateRect(lv, None, true);
    }
    Ok(())
}
