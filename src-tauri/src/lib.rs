//! OrbitDesk On-Demand Control Center Sidecar (`orbitdesk-settings.exe`).
//!
//! Phase 4 Architecture:
//! - Desktop rendering, system tray, global shortcuts, crash-guard (`orbitdesk-guard.exe`),
//!   and power/occlusion hibernation ALL run in the pure-Rust native host (`orbitdesk.exe`)
//!   with 0 WebView2 processes resident on the desktop.
//! - This binary hosts ONLY the single on-demand `settings` window, sharing
//!   `%APPDATA%\OrbitDesk\orbitdesk.config.json` atomically with `orbitdesk.exe`.
//! - Closing the Settings window exits `orbitdesk-settings.exe` and all of its WebView2 child
//!   processes cleanly (0 Chromium processes) WITHOUT restoring/disrupting the live native
//!   desktop session managed by `orbitdesk.exe`.

pub mod commands;
pub mod platform;
pub mod schema;
pub mod state;

use tauri::{Manager, RunEvent};

use crate::commands::sync_webview_memory_level;
use crate::platform::icon_cache_dir;
use crate::state::AppState;

pub fn run() {
    // Emergency CLI recovery flags: `--restore-all` / `--restore-desktop`
    if handle_cli_restore_flags() {
        return;
    }

    // Single-Instance Focus Guard (Windows): prevent duplicate `msedgewebview2.exe` process trees
    #[cfg(target_os = "windows")]
    let _single_instance_guard = match acquire_settings_single_instance() {
        Some(guard) => guard,
        None => std::process::exit(0),
    };

    let app_state = AppState::initialize();

    let builder = tauri::Builder::default()
        .manage(app_state)
        .register_uri_scheme_protocol("orbiticon", |_ctx, request| {
            serve_orbiticon_response(request.uri().path())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::sync_desktop_now,
            commands::auto_classify_desktop,
            commands::launch_item,
            commands::trash_files,
            commands::restore_last_trashed,
            commands::open_trash_folder,
            commands::empty_trash,
            commands::query_trash_stats,
            commands::set_native_icons_hidden,
            commands::set_paused_takeover,
            commands::set_edit_mode,
            commands::complete_onboarding,
            commands::set_theme,
            commands::update_config,
            commands::update_canvas_hit_regions,
            commands::set_launch_at_startup,
            commands::apply_system_bar_config,
            commands::restore_system_bar,
            commands::get_security_audit_log,
            commands::export_config_json,
            commands::import_config_json,
            commands::reset_config_to_defaults,
            commands::get_diagnostics,
            commands::open_settings_window,
            commands::launch_native_host,
            commands::request_graceful_exit,
        ])
        .setup(|app| {
            let handle = app.handle();
            if let Some(state) = app.try_state::<AppState>() {
                let perf = state.performance_config();
                sync_webview_memory_level(handle, perf.low_memory_web_view);
            }
            // Expose the window only after WebView setup can handle an immediate close.
            if let Some(win) = app.get_webview_window("settings") {
                win.show()?;
                let _ = win.set_focus();
            }
            Ok(())
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building OrbitDesk Control Center application");

    // IMPORTANT (Phase 4): Do NOT call `restore_system_state_on_exit()` on normal Settings close!
    // The pure-Rust native host (`orbitdesk.exe`) remains active on the desktop.
    // Closing the Settings window only exits `orbitdesk-settings.exe` cleanly -> 0 Chromium processes.
    app.run(|_app_handle, event| match event {
        RunEvent::ExitRequested { .. } | RunEvent::Exit => {}
        _ => {}
    });
}

/// Handle `--restore-all` / `--restore-desktop` CLI arguments and exit immediately with code 0.
fn handle_cli_restore_flags() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let wants_restore = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--restore-all") || a.eq_ignore_ascii_case("--restore-desktop")
    });
    if wants_restore {
        if let Err(err) = crate::platform::emergency_restore() {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return true;
    }
    false
}

#[cfg(target_os = "windows")]
struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

/// Acquire named mutex `Local\OrbitDesk_Settings_SingleInstance_v1` so only one Control Center
/// instance (and its WebView2 tree) exists at a time. If already running, restore and focus the
/// existing `"OrbitDesk 控制中心"` window and return `None` so caller exits with code `0`.
#[cfg(target_os = "windows")]
fn acquire_settings_single_instance() -> Option<SingleInstanceGuard> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    unsafe {
        let handle = match CreateMutexW(
            None,
            false,
            w!("Local\\OrbitDesk_Settings_SingleInstance_v1"),
        ) {
            Ok(h) => h,
            Err(_) => return Some(SingleInstanceGuard(HANDLE::default())),
        };

        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if let Ok(existing) = FindWindowW(PCWSTR::null(), w!("OrbitDesk 控制中心")) {
                if !existing.is_invalid() {
                    let _ = ShowWindow(existing, SW_RESTORE);
                    let _ = SetForegroundWindow(existing);
                }
            }
            return None;
        }

        Some(SingleInstanceGuard(handle))
    }
}

/// Serve cached PNG icons from `%LOCALAPPDATA%\OrbitDesk\icon-cache\` via `orbiticon` protocol.
fn serve_orbiticon_response(raw_path: &str) -> tauri::http::Response<Vec<u8>> {
    let trimmed = raw_path.trim_start_matches('/');
    // Strict filename validation: only `[a-zA-Z0-9_-]+\.png`
    let is_safe_name = trimmed.ends_with(".png")
        && trimmed.len() > 4
        && trimmed.len() <= 128
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !trimmed.contains("..")
        && trimmed[..trimmed.len() - 4]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');

    if is_safe_name {
        let file_path = icon_cache_dir().join(trimmed);
        if let Ok(bytes) = std::fs::read(&file_path) {
            return tauri::http::Response::builder()
                .status(200)
                .header("Content-Type", "image/png")
                .header("Access-Control-Allow-Origin", "*")
                .header("Cache-Control", "public, max-age=3600")
                .body(bytes)
                .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
        }
    }

    tauri::http::Response::builder()
        .status(404)
        .header("Access-Control-Allow-Origin", "*")
        .body(Vec::new())
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}
