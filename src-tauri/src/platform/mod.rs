use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::schema::{
    AnchorSourceType, AuditLogEntry, MonitorDescriptor, RestoreTrashResult, SystemBarCapabilities,
    SystemBarConfig, TrashOutcome, TrashStats,
};

pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

/// OS-agnostic representation of a single file/shortcut discovered on the user's native desktop.
#[derive(Debug, Clone)]
pub struct DesktopEntry {
    pub label: String,
    pub path: String,
    pub source_type: AnchorSourceType,
    pub is_public: bool,
}

/// Extracted RGBA icon bitmap (straight alpha, 4 bytes per pixel).
#[derive(Debug, Clone)]
pub struct RgbaIcon {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Snapshot of system fullscreen occlusion and battery state for low-power hibernation.
#[derive(Debug, Clone, Default)]
pub struct PowerOcclusionSnapshot {
    pub is_fullscreen_occluded: bool,
    pub on_battery: bool,
    pub reason: String,
}

#[path = "../../../crates/shared/session_guard.rs"]
pub mod session_guard;
pub use session_guard::{emergency_restore, guard_ready, read_session_guard, SessionGuardState};

/// Unified platform error type.
#[derive(Debug, Clone)]
pub struct PlatformError {
    pub code: &'static str,
    pub message: String,
}

impl PlatformError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for PlatformError {}

impl From<PlatformError> for String {
    fn from(value: PlatformError) -> Self {
        value.to_string()
    }
}

/// Cross-platform abstraction separating OrbitDesk's core engine from OS-specific APIs
/// (Win32/COM on Windows, Cocoa/AppKit/NSFileManager on macOS).
pub trait PlatformAdapter: Send + Sync {
    fn platform_name(&self) -> &'static str;

    /// Enumerate physical monitors and their work areas (DPI-aware physical pixels).
    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, PlatformError>;

    /// Return real desktop directory paths to watch (user Desktop + public Desktop).
    fn desktop_watch_dirs(&self) -> Result<Vec<PathBuf>, PlatformError>;

    /// Read-only scan of native desktop files/shortcuts without moving or modifying any file.
    fn scan_desktop_entries(&self) -> Result<Vec<DesktopEntry>, PlatformError>;

    /// Extract and cache a high-resolution straight-RGBA PNG icon, returning the cache key (SHA-256 hex).
    fn ensure_icon_cached(&self, path: &str, size_px: u32) -> Result<String, PlatformError>;

    /// Launch a file, shortcut, folder, or URL using the OS shell.
    fn launch_item(&self, path: &str, args: Option<&str>) -> Result<(), PlatformError>;

    /// Safely move files/folders to the OS Recycle Bin / Trash. NEVER permanently deletes!
    fn move_to_trash(&self, paths: &[String]) -> Vec<TrashOutcome>;

    /// Query Recycle Bin item count and total size.
    fn query_trash_stats(&self) -> Result<TrashStats, PlatformError>;

    /// Open the OS Recycle Bin / Trash folder in Explorer / Finder.
    fn open_trash_folder(&self) -> Result<(), PlatformError>;

    /// Empty the OS Recycle Bin (with standard OS confirmation dialog).
    fn empty_trash(&self) -> Result<(), PlatformError>;

    /// Restore a recently trashed item back to its original path (best effort via OS Recycle Bin).
    fn restore_record(
        &self,
        record: &crate::schema::TrashedItemRecord,
    ) -> Result<RestoreTrashResult, PlatformError>;

    /// Hide or show native desktop icons idempotently, updating session-guard.json atomically.
    fn set_native_desktop_icons_hidden(&self, hidden: bool) -> Result<bool, PlatformError>;

    /// Query whether native desktop icons are currently hidden.
    fn is_native_desktop_icons_hidden(&self) -> Result<bool, PlatformError>;

    /// Query launch-at-startup registration state.
    fn get_launch_at_startup(&self) -> bool;

    /// Enable or disable launch-at-startup registration.
    fn set_launch_at_startup(&self, enabled: bool) -> Result<bool, PlatformError>;

    /// Apply system bar styling (Tier-1 default safe mode or guarded Tier-2 experimental mode).
    fn apply_system_bar_style(&self, config: &SystemBarConfig) -> Result<(), PlatformError>;

    /// Query system bar capabilities, OS build, detected third-party conflicts, and degradation status.
    fn get_system_bar_capabilities(&self) -> SystemBarCapabilities;

    /// Restore system bar styling and auto-hide state to the pre-OrbitDesk snapshot.
    fn restore_system_bar(&self) -> Result<(), PlatformError>;

    /// Restore system bar and native desktop icons unconditionally (exit / emergency restore).
    fn restore_all_system_state(&self) -> Result<(), PlatformError>;

    /// Sample fullscreen occlusion and battery state for auto-hibernation.
    fn query_power_and_occlusion(&self) -> PowerOcclusionSnapshot;

    /// Return whether any normal non-OrbitDesk window is currently maximized on any monitor.
    fn is_any_window_maximized(&self) -> bool;

    /// Read structured BlackHole security audit log entries (newest-first).
    fn read_security_audit_log(&self, limit: usize) -> Vec<AuditLogEntry>;

    /// Query live process memory diagnostics:
    /// `(app_private_mb, webview_total_private_mb, webview_total_working_set_mb, process_count)`.
    fn query_process_diagnostics(&self) -> (f64, f64, f64, usize);

    /// Check whether a process ID is currently alive (used for crash self-heal).
    fn is_process_alive(&self, pid: u32) -> bool;
}

/// Factory creating the active OS `PlatformAdapter`.
pub fn create_platform_adapter() -> Arc<dyn PlatformAdapter> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsPlatformAdapter::new())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(macos::MacOsPlatformAdapter::new())
    }
}

/// Resolve `%APPDATA%\OrbitDesk` (roaming config directory).
pub fn config_root_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("OrbitDesk")
}

/// Resolve `%LOCALAPPDATA%\OrbitDesk` (local cache, logs, session guard).
pub fn local_data_root_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("OrbitDesk")
}

pub fn icon_cache_dir() -> PathBuf {
    local_data_root_dir().join("icon-cache")
}

pub fn logs_dir() -> PathBuf {
    local_data_root_dir().join("logs")
}

pub fn session_guard_path() -> PathBuf {
    local_data_root_dir().join("state").join("session-guard.json")
}

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Atomically move `src` onto `dst` with overwrite (`MoveFileExW` on Windows with 3-attempt
/// backoff retry `15ms / 40ms / 80ms` against transient AV/sharing locks).
/// Never invokes any file deletion API.
pub fn move_file_replace_atomic(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use ::windows::core::PCWSTR;
        use ::windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };

        let src_wide: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_wide: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        const BACKOFF_MS: [u64; 3] = [15, 40, 80];
        let mut last_err: Option<std::io::Error> = None;

        for attempt in 0..=BACKOFF_MS.len() {
            let res = unsafe {
                MoveFileExW(
                    PCWSTR(src_wide.as_ptr()),
                    PCWSTR(dst_wide.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            match res {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        format!("MoveFileExW attempt {} failed: {e}", attempt + 1),
                    ));
                    if let Some(&delay_ms) = BACKOFF_MS.get(attempt) {
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::Other, "MoveFileExW failed")
        }))
    }

    #[cfg(not(target_os = "windows"))]
    {
        std::fs::rename(src, dst)
    }
}

/// Append a rolling diagnostic line into `%LOCALAPPDATA%\OrbitDesk\logs\orbitdesk.log`
/// with hard rotation at 512 KB (`orbitdesk.log` -> `orbitdesk.log.1`, total `< 1 MB`).
pub fn append_rolling_app_log(level: &str, message: &str) {
    const MAX_LOG_BYTES: u64 = 512 * 1024;
    let dir = logs_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let log_path = dir.join("orbitdesk.log");
    let ts = chrono::Utc::now().to_rfc3339();
    let pid = std::process::id();
    let sanitized = message.replace('\r', " ").replace('\n', " | ");
    let line = format!("[{ts}] [{level}] [pid={pid}] [settings] {sanitized}\n");

    let cur_len = std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
    if cur_len > 0 && cur_len.saturating_add(line.len() as u64) >= MAX_LOG_BYTES {
        let rotated = dir.join("orbitdesk.log.1");
        let _ = move_file_replace_atomic(&log_path, &rotated);
    }

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

/// Write a file atomically via a collision-free `<file>.<pid>.<seq>.tmp` sibling:
/// 1) Create unique temp file (prevents `orbitdesk.exe` vs `orbitdesk-settings.exe` collision).
/// 2) `write_all` + `file.sync_all()` (`FlushFileBuffers`), then close handle before rename.
/// 3) Replace target atomically via `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`
///    with 3-attempt backoff retry (15ms, 40ms, 80ms).
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let pid = std::process::id();
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("orbitdesk.dat"));
    tmp_name.push(format!(".{pid}.{seq}.tmp"));
    let tmp_path = path.with_file_name(tmp_name);

    {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }

    move_file_replace_atomic(&tmp_path, path)
}

/// Parse `%LOCALAPPDATA%\OrbitDesk\logs\blackhole-audit.jsonl` newest-first, supporting both
/// canonical `AuditLogEntry` records and legacy `BlackHoleAuditEntry` JSONL rows.
pub fn read_audit_log_entries_newest_first(limit: usize) -> Vec<AuditLogEntry> {
    let cap = limit.clamp(1, 500);
    let path = logs_dir().join("blackhole-audit.jsonl");
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for (idx, line) in content.lines().rev().enumerate() {
        if entries.len() >= cap {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<AuditLogEntry>(trimmed) {
            entries.push(entry);
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let ts = val
                .get("ts")
                .or_else(|| val.get("timestamp"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let op_id = val
                .get("opId")
                .or_else(|| val.get("id"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("audit-{idx}"));
            let item_path = val
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let file_name = val
                .get("fileName")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    Path::new(&item_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&item_path)
                        .to_string()
                });
            let size_bytes = val
                .get("sizeBytes")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let action = val
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let detail = val
                .get("detail")
                .or_else(|| val.get("blockedReason"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            entries.push(AuditLogEntry {
                ts,
                op_id,
                path: item_path,
                file_name,
                size_bytes,
                action,
                detail,
            });
        }
    }
    entries
}
