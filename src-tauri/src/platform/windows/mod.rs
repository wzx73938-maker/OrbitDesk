//! Windows PlatformAdapter aggregating all modular Win32/COM implementations.

pub mod desktop_icons;
#[allow(dead_code)]
pub mod desktop_layer;
pub mod icons;
#[allow(dead_code)]
pub mod power_monitor;
pub mod recycle_bin;
pub mod system_bar;
pub mod webview_perf;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, WAIT_OBJECT_0};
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

const STARTUP_REG_RUN_KEY: windows::core::PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_REG_VALUE_NAME: windows::core::PCWSTR = w!("OrbitDesk");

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
        let mut val_type = REG_VALUE_TYPE::default();
        let mut buf = [0u8; 1024];
        let mut buf_len = buf.len() as u32;
        let exists = RegQueryValueExW(
            hkey,
            STARTUP_REG_VALUE_NAME,
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut buf_len),
        )
        .is_ok()
            && val_type == REG_SZ
            && buf_len > 2;
        let _ = RegCloseKey(hkey);
        exists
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

        let result = if enabled {
            // Phase 4: always register the primary pure-Rust `orbitdesk.exe` sibling binary
            // for Windows startup rather than the on-demand `orbitdesk-settings.exe` sidecar.
            let current_exe = std::env::current_exe()
                .map_err(|e| PlatformError::new("STARTUP_EXE_PATH", format!("{e}")))?;
            let target_exe = current_exe
                .parent()
                .map(|dir| dir.join("orbitdesk.exe"))
                .filter(|candidate| {
                    candidate.is_file()
                        || current_exe
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.eq_ignore_ascii_case("orbitdesk-settings.exe"))
                            .unwrap_or(false)
                })
                .unwrap_or(current_exe);
            let cmd = format!("\"{}\"", target_exe.to_string_lossy());
            let wide = to_wide_null(&cmd);
            let byte_slice = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(hkey, STARTUP_REG_VALUE_NAME, 0, REG_SZ, Some(byte_slice))
                .ok()
                .map_err(|e| PlatformError::new("STARTUP_REG_SET", format!("{e}")))
        } else {
            let status = RegDeleteValueW(hkey, STARTUP_REG_VALUE_NAME);
            if status.is_ok() || status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(PlatformError::new(
                    "STARTUP_REG_DELETE",
                    format!("{status:?}"),
                ))
            }
        };

        let _ = RegCloseKey(hkey);
        result?;
        Ok(query_startup_registry_enabled())
    }
}

impl PlatformAdapter for WindowsPlatformAdapter {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, PlatformError> {
        desktop_layer::list_monitors()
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
        webview_perf::query_process_diagnostics()
    }

    fn is_process_alive(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                Ok(handle) => {
                    let wait = WaitForSingleObject(handle, 0);
                    let _ = CloseHandle(handle);
                    wait != WAIT_OBJECT_0
                }
                Err(_) => false,
            }
        }
    }
}
