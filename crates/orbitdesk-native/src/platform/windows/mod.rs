//! Windows PlatformAdapter aggregating all pure-Win32/COM implementations (ZERO WebView2).

pub mod desktop_icons;
pub mod icons;
pub mod monitors;
pub mod power_monitor;
pub mod recycle_bin;
pub mod single_instance;
pub mod system_bar;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

use crate::platform::{
    read_audit_log_entries_newest_first, DesktopEntry, PlatformAdapter,
    PlatformError, PowerOcclusionSnapshot,
};
use crate::schema::{
    AuditLogEntry, MonitorDescriptor, RestoreTrashResult, SystemBarCapabilities, SystemBarConfig,
    TrashOutcome, TrashStats,
};

const STARTUP_REG_RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_REG_VALUE_NAME: PCWSTR = w!("OrbitDesk");

#[derive(Debug, Default)]
pub struct WindowsPlatformAdapter;

impl WindowsPlatformAdapter {
    pub fn new() -> Self {
        Self
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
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

fn query_startup_registry_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_REG_RUN_KEY,
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let key_guard = OwnedRegKey(hkey);
        let mut val_type = REG_VALUE_TYPE::default();
        let mut buf = [0u8; 1024];
        let mut buf_len = buf.len() as u32;
        RegQueryValueExW(
            key_guard.0,
            STARTUP_REG_VALUE_NAME,
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut buf_len),
        )
        .is_ok()
            && val_type == REG_SZ
            && buf_len > 2
    }
}

fn update_startup_registry(enabled: bool) -> Result<bool, PlatformError> {
    unsafe {
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_REG_RUN_KEY,
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| PlatformError::new("STARTUP_REG_OPEN", format!("{e}")))?;
        let key_guard = OwnedRegKey(hkey);

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| PlatformError::new("STARTUP_EXE_PATH", format!("{e}")))?;
            let cmd = format!("\"{}\"", exe.to_string_lossy());
            let wide = to_wide_null(&cmd);
            let byte_slice = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(
                key_guard.0,
                STARTUP_REG_VALUE_NAME,
                0,
                REG_SZ,
                Some(byte_slice),
            )
            .ok()
            .map_err(|e| PlatformError::new("STARTUP_REG_SET", format!("{e}")))?;
        } else {
            let status = RegDeleteValueW(key_guard.0, STARTUP_REG_VALUE_NAME);
            if !status.is_ok() && status != ERROR_FILE_NOT_FOUND {
                return Err(PlatformError::new(
                    "STARTUP_REG_DELETE",
                    format!("{status:?}"),
                ));
            }
        }

        drop(key_guard);
        Ok(query_startup_registry_enabled())
    }
}

impl PlatformAdapter for WindowsPlatformAdapter {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, PlatformError> {
        monitors::list_monitors()
    }

    fn desktop_watch_dirs(&self) -> Result<Vec<PathBuf>, PlatformError> {
        icons::desktop_watch_dirs()
    }

    fn scan_desktop_entries(&self) -> Result<Vec<DesktopEntry>, PlatformError> {
        icons::scan_desktop_entries()
    }

    fn ensure_icon_cached(&self, path: &str, size_px: u32) -> Result<String, PlatformError> {
        icons::ensure_icon_cached(path, size_px)
    }

    fn launch_item(&self, path: &str, args: Option<&str>) -> Result<(), PlatformError> {
        icons::launch_item(path, args)
    }

    fn move_to_trash(&self, paths: &[String]) -> Vec<TrashOutcome> {
        recycle_bin::move_to_trash(paths)
    }

    fn query_trash_stats(&self) -> Result<TrashStats, PlatformError> {
        recycle_bin::query_trash_stats()
    }

    fn open_trash_folder(&self) -> Result<(), PlatformError> {
        recycle_bin::open_trash_folder()
    }

    fn empty_trash(&self) -> Result<(), PlatformError> {
        recycle_bin::empty_trash()
    }

    fn restore_record(
        &self,
        record: &crate::schema::TrashedItemRecord,
    ) -> Result<RestoreTrashResult, PlatformError> {
        recycle_bin::restore_record(record)
    }

    fn set_native_desktop_icons_hidden(&self, hidden: bool) -> Result<bool, PlatformError> {
        desktop_icons::set_native_desktop_icons_hidden(hidden)
    }

    fn is_native_desktop_icons_hidden(&self) -> Result<bool, PlatformError> {
        desktop_icons::is_native_desktop_icons_hidden()
    }

    fn get_launch_at_startup(&self) -> bool {
        query_startup_registry_enabled()
    }

    fn set_launch_at_startup(&self, enabled: bool) -> Result<bool, PlatformError> {
        update_startup_registry(enabled)
    }

    fn apply_system_bar_style(&self, config: &SystemBarConfig) -> Result<(), PlatformError> {
        system_bar::apply_system_bar_style(config)
    }

    fn get_system_bar_capabilities(&self) -> SystemBarCapabilities {
        system_bar::get_system_bar_capabilities()
    }

    fn restore_system_bar(&self) -> Result<(), PlatformError> {
        system_bar::restore_system_bar()
    }

    fn restore_all_system_state(&self) -> Result<(), PlatformError> {
        crate::platform::session_guard::restore_owned()
    }

    fn query_power_and_occlusion(&self) -> PowerOcclusionSnapshot {
        power_monitor::query_power_and_occlusion()
    }

    fn is_any_window_maximized(&self) -> bool {
        power_monitor::is_any_window_maximized()
    }

    fn read_security_audit_log(&self, limit: usize) -> Vec<AuditLogEntry> {
        read_audit_log_entries_newest_first(limit)
    }

    fn query_process_diagnostics(&self) -> (f64, f64, f64, usize) {
        monitors::query_process_diagnostics()
    }

    fn is_process_alive(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                Ok(handle) => {
                    let guard = OwnedHandle(handle);
                    WaitForSingleObject(guard.0, 0) != WAIT_OBJECT_0
                }
                Err(_) => false,
            }
        }
    }
}
