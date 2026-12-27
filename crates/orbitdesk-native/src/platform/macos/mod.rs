//! macOS PlatformAdapter stub.
//!
//! Planned native Cocoa / AppKit / CoreGraphics mappings for macOS support:
//! - Desktop layer pinning: `NSWindow.level = CGWindowLevelForKey(.desktopIconWindow)` +
//!   `collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle]`
//! - Monitor enumeration: `NSScreen.screens` with `visibleFrame` and `backingScaleFactor`
//! - Hit-test passthrough: `NSWindow.ignoresMouseEvents` toggled via `NSEvent.mouseLocation`
//! - Safe Trash / Recycle Bin: `NSFileManager.default.trashItem(at:resultingItemURL:)`
//!   (never `removeItem`, preserving Finder "Put Back" metadata!)
//! - Icon extraction: `NSWorkspace.shared.icon(forFile:)` rendered to `NSBitmapImageRep` RGBA
//! - Launch items: `NSWorkspace.shared.open(_:)`
//! - Launch at startup: `~/Library/LaunchAgents/com.orbitdesk.app.plist` (or `SMAppService.mainApp`)
//! - Native desktop icons toggle: `defaults write com.apple.finder CreateDesktop -bool false`
//!   (guarded by `session-guard.json` and restored on exit)
//! - Power & fullscreen occlusion: `IOPSCopyPowerSourcesInfo` + `CGWindowListCopyWindowInfo`

use std::path::PathBuf;

use crate::platform::{
    read_audit_log_entries_newest_first, DesktopEntry, PlatformAdapter, PlatformError,
    PowerOcclusionSnapshot,
};
use crate::schema::{
    AuditLogEntry, MonitorDescriptor, RestoreTrashResult, SystemBarCapabilities, SystemBarConfig,
    TrashOutcome, TrashStats,
};

#[derive(Debug, Default)]
pub struct MacOsPlatformAdapter;

impl MacOsPlatformAdapter {
    pub fn new() -> Self {
        Self
    }
}

impl PlatformAdapter for MacOsPlatformAdapter {
    fn platform_name(&self) -> &'static str {
        "macos"
    }

    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, PlatformError> {
        // Cocoa stub: NSScreen.screens -> visibleFrame * backingScaleFactor
        Ok(vec![MonitorDescriptor {
            id: "display-primary".to_string(),
            name: "Primary Display".to_string(),
            is_primary: true,
            scale_factor: 2.0,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1080,
        }])
    }

    fn desktop_watch_dirs(&self) -> Result<Vec<PathBuf>, PlatformError> {
        // NSFileManager.default.urls(for: .desktopDirectory, in: .userDomainMask)
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Ok(vec![home.join("Desktop")])
    }

    fn scan_desktop_entries(&self) -> Result<Vec<DesktopEntry>, PlatformError> {
        Ok(Vec::new())
    }

    fn ensure_icon_cached(&self, _path: &str, _size_px: u32) -> Result<String, PlatformError> {
        // NSWorkspace.shared.icon(forFile:) -> PNG cache
        Ok(String::new())
    }

    fn launch_item(&self, _path: &str, _args: Option<&str>) -> Result<(), PlatformError> {
        Err(PlatformError::new(
            "UNSUPPORTED_OS",
            "macOS NSWorkspace launch is stubbed on this build",
        ))
    }

    fn move_to_trash(&self, paths: &[String]) -> Vec<TrashOutcome> {
        // NSFileManager.default.trashItem(at:resultingItemURL:)
        paths
            .iter()
            .map(|p| TrashOutcome {
                path: p.clone(),
                file_name: std::path::Path::new(p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(p)
                    .to_string(),
                success: false,
                blocked_reason: Some("macOS Trash adapter is stubbed in this build".to_string()),
                record: None,
            })
            .collect()
    }

    fn query_trash_stats(&self) -> Result<TrashStats, PlatformError> {
        Ok(TrashStats::default())
    }

    fn open_trash_folder(&self) -> Result<(), PlatformError> {
        Err(PlatformError::new(
            "UNSUPPORTED_OS",
            "macOS Trash open is stubbed on this build",
        ))
    }

    fn empty_trash(&self) -> Result<(), PlatformError> {
        Err(PlatformError::new(
            "UNSUPPORTED_OS",
            "macOS empty trash is stubbed on this build",
        ))
    }

    fn restore_record(
        &self,
        _record: &crate::schema::TrashedItemRecord,
    ) -> Result<RestoreTrashResult, PlatformError> {
        Ok(RestoreTrashResult {
            restored: false,
            file_name: None,
            message: "macOS Trash restore is stubbed in this build".to_string(),
        })
    }

    fn set_native_desktop_icons_hidden(&self, _hidden: bool) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn is_native_desktop_icons_hidden(&self) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn get_launch_at_startup(&self) -> bool {
        // Planned: check `~/Library/LaunchAgents/com.orbitdesk.app.plist`
        false
    }

    fn set_launch_at_startup(&self, _enabled: bool) -> Result<bool, PlatformError> {
        // Planned: write or remove `~/Library/LaunchAgents/com.orbitdesk.app.plist`
        Ok(false)
    }

    fn apply_system_bar_style(&self, _config: &SystemBarConfig) -> Result<(), PlatformError> {
        Ok(())
    }

    fn get_system_bar_capabilities(&self) -> SystemBarCapabilities {
        SystemBarCapabilities {
            os_label: "macOS".to_string(),
            os_build: 0,
            supports_zero_inject_acrylic: false,
            experimental_tap_available: false,
            experimental_tap_active: false,
            detected_conflicts: Vec::new(),
            degraded_reason: Some("macOS Dock styling is not enabled in this build".to_string()),
        }
    }

    fn restore_system_bar(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn restore_all_system_state(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn query_power_and_occlusion(&self) -> PowerOcclusionSnapshot {
        PowerOcclusionSnapshot::default()
    }

    fn is_any_window_maximized(&self) -> bool {
        false
    }

    fn read_security_audit_log(&self, limit: usize) -> Vec<AuditLogEntry> {
        read_audit_log_entries_newest_first(limit)
    }

    fn query_process_diagnostics(&self) -> (f64, f64, f64, usize) {
        (0.0, 0.0, 0.0, 1)
    }

    fn is_process_alive(&self, _pid: u32) -> bool {
        false
    }
}
