//! Win32 Single-Instance Mutual Exclusion Guard (`CreateMutexW`) & Existing-Instance Wakeup.
//!
//! Ensures `orbitdesk.exe` NEVER spawns duplicate desktop overlays or duplicate system tray icons,
//! while allowing emergency CLI recovery flags (`--restore-all`) to execute before mutex acquisition.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};

/// Named Win32 session-local mutex shared across all `orbitdesk.exe` instances for this user.
pub const SINGLE_INSTANCE_MUTEX_NAME: PCWSTR = w!("Local\\OrbitDesk_NativeHost_SingleInstance_v1");

/// Window message posted by a second launched `orbitdesk.exe` to wake the existing
/// `OrbitDeskNativeCanvas` window and display a friendly tray notice.
pub const WM_APP_SHOW_WELCOME_OR_WAKE: u32 = WM_APP + 205;

/// RAII wrapper around the Win32 named mutex `HANDLE`.
/// Automatically calls `CloseHandle` when `orbitdesk.exe` exits.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    fn new(handle: HANDLE) -> Self {
        Self { handle }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = HANDLE::default();
        }
    }
}

/// Result of attempting to acquire the single-instance mutex.
pub enum SingleInstanceOutcome {
    /// Mutex acquired cleanly; keep the guard alive for the entire host lifetime.
    Acquired(SingleInstanceGuard),
    /// Another `orbitdesk.exe` instance already owns the named mutex.
    AlreadyRunning,
    /// Unexpected OS error creating the mutex (caller should log & continue gracefully).
    Error(String),
}

/// Acquire the global OrbitDesk native host single-instance mutex.
pub fn acquire_single_instance() -> SingleInstanceOutcome {
    acquire_named_mutex(SINGLE_INSTANCE_MUTEX_NAME)
}

/// Acquire a caller-specified named Win32 mutex with RAII cleanup on duplicate detection.
pub fn acquire_named_mutex(name: PCWSTR) -> SingleInstanceOutcome {
    unsafe {
        match CreateMutexW(None, false, name) {
            Ok(handle) if !handle.is_invalid() => {
                let guard = SingleInstanceGuard::new(handle);
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    // Dropping `guard` immediately closes our duplicate handle (zero leak!).
                    drop(guard);
                    SingleInstanceOutcome::AlreadyRunning
                } else {
                    SingleInstanceOutcome::Acquired(guard)
                }
            }
            Ok(_) => SingleInstanceOutcome::Error(
                "CreateMutexW returned an invalid mutex handle".to_string(),
            ),
            Err(e) => SingleInstanceOutcome::Error(format!("CreateMutexW failed: {e}")),
        }
    }
}

/// Locate the running `OrbitDeskNativeCanvas` window and notify it to show a friendly
/// already-running tray notice without spawning a duplicate host.
pub fn wake_existing_native_host() -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(w!("OrbitDeskNativeCanvas"), w!("OrbitDesk Canvas")) else {
            return false;
        };
        if hwnd.is_invalid() {
            return false;
        }
        PostMessageW(hwnd, WM_APP_SHOW_WELCOME_OR_WAKE, WPARAM(0), LPARAM(0)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[test]
    fn single_instance_mutex_blocks_duplicate_and_releases_on_drop() {
        let unique = format!(
            "Local\\OrbitDesk_SingleInstance_Test_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        );
        let wide: Vec<u16> = OsStr::new(&unique)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let name = PCWSTR(wide.as_ptr());

        // 1. First acquire succeeds
        let first_guard = match acquire_named_mutex(name) {
            SingleInstanceOutcome::Acquired(g) => g,
            SingleInstanceOutcome::AlreadyRunning => {
                panic!("fresh unique mutex should not already exist")
            }
            SingleInstanceOutcome::Error(e) => panic!("CreateMutexW failed unexpectedly: {e}"),
        };

        // 2. Second acquire while first guard is alive reports AlreadyRunning
        assert!(matches!(
            acquire_named_mutex(name),
            SingleInstanceOutcome::AlreadyRunning
        ));

        // 3. Dropping first guard releases the named mutex so a third acquire succeeds
        drop(first_guard);
        assert!(matches!(
            acquire_named_mutex(name),
            SingleInstanceOutcome::Acquired(_)
        ));
    }
}
