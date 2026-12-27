//! Global Panic Hook & `<1 MB` Rolling File Logger (`%LOCALAPPDATA%\OrbitDesk\logs\orbitdesk.log`).
//!
//! - Hard rotation at 512 KB (`orbitdesk.log` -> `orbitdesk.log.1` via atomic `MoveFileExW`
//!   overwrite — NEVER calls any permanent delete API!). Total log disk usage stays `< 1 MB`.
//! - Attempt to recover this process's recorded modifications on panic.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, Once};

use once_cell::sync::Lazy;

use crate::platform::{create_platform_adapter, logs_dir, move_file_replace_atomic};

/// Hard single-file rotation threshold: 512 KB (`orbitdesk.log` + `orbitdesk.log.1` < 1 MB).
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

static LOG_MUTEX: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static PANIC_HOOK_ONCE: Once = Once::new();

/// Install the global process panic hook once at startup.
///
pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|panic_info| {
            // 1. Restore system state FIRST — wrapped in catch_unwind to prevent aborting before log
            let _ = std::panic::catch_unwind(|| {
                let platform = create_platform_adapter();
                if let Err(e) = platform.restore_all_system_state() {
                    log_error(&format!("Panic recovery failed: {e}"));
                }
            });

            // 2. Format and persist panic diagnostics to rolling log
            let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };

            let location = panic_info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "unknown location".to_string());

            let _ = std::panic::catch_unwind(move || {
                let thread_name = std::thread::current()
                    .name()
                    .unwrap_or("unnamed")
                    .to_string();

                log_line(
                    "PANIC",
                    &format!("thread={thread_name} location={location} message={payload}"),
                );
            });
        }));
    });
}

pub fn log_info(message: &str) {
    log_line("INFO", message);
}

pub fn log_warn(message: &str) {
    log_line("WARN", message);
}

pub fn log_error(message: &str) {
    log_line("ERROR", message);
}

fn log_line(level: &str, message: &str) {
    let _guard = LOG_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let log_path = logs_dir().join("orbitdesk.log");
    let ts = chrono::Utc::now().to_rfc3339();
    let pid = std::process::id();
    let sanitized = message.replace('\r', " ").replace('\n', " | ");
    let line = format!("[{ts}] [{level}] [pid={pid}] {sanitized}\n");
    let _ = write_rolling_log_to(&log_path, MAX_LOG_BYTES, &line);
}

/// Append `line` to `log_path`, rotating to `<log_path>.1` atomically whenever the active file
/// would reach or exceed `max_bytes`. Uses zero delete APIs (`MoveFileExW` atomic overwrite).
pub(crate) fn write_rolling_log_to(
    log_path: &Path,
    max_bytes: u64,
    line: &str,
) -> std::io::Result<()> {
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let current_len = std::fs::metadata(log_path).map(|m| m.len()).unwrap_or(0);
    let incoming_len = line.len() as u64;
    if current_len > 0 && current_len.saturating_add(incoming_len) >= max_bytes {
        let mut rotated_name = log_path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| std::ffi::OsString::from("orbitdesk.log"));
        rotated_name.push(".1");
        let rotated_path = log_path.with_file_name(rotated_name);
        // Atomic overwrite rotation: keeps total size strictly < 2 * max_bytes (< 1 MB)
        let _ = move_file_replace_atomic(log_path, &rotated_path);
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    file.write_all(line.as_bytes())?;
    let _ = file.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_log_rotates_and_stays_under_limit() {
        let unique = format!(
            "orbitdesk-log-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        );
        let dir = std::env::temp_dir().join(unique);
        let log_path = dir.join("orbitdesk.log");
        let rotated_path = dir.join("orbitdesk.log.1");

        // Use a small 2 KB threshold to verify exact rotation semantics cleanly
        let threshold = 2048u64;
        let payload = "A".repeat(400) + "\n";

        for _ in 0..15 {
            write_rolling_log_to(&log_path, threshold, &payload)
                .expect("rolling log write should succeed");
        }

        let active_len = std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        let rotated_len = std::fs::metadata(&rotated_path)
            .map(|m| m.len())
            .unwrap_or(0);

        assert!(active_len > 0 && active_len < threshold);
        assert!(rotated_len > 0 && rotated_len < threshold);
        assert!(active_len + rotated_len < threshold * 2);
    }
}
