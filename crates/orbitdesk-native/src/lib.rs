//! OrbitDesk Pure-Rust Native Desktop Host Library (ZERO WebView2, ZERO DX12 Driver Overhead).

pub mod engine;
pub mod logging;
pub mod platform;
pub mod schema;
pub mod state;
#[cfg(target_os = "windows")]
pub mod ui;

/// Main entry point invoked by `orbitdesk.exe`.
pub fn run() {
    // A cache worker never owns the desktop, guard, panic recovery or single-instance mutex.
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--cache-icons")) {
        ui::app::run_icon_worker();
        return;
    }

    // 0. Install global panic hook FIRST so even an unexpected panic restores desktop/taskbar & logs
    logging::install_panic_hook();

    // 1. Handle emergency CLI recovery flags first (`--restore-all` / `--restore-desktop`)
    //    so `--restore-all` ALWAYS runs even if an instance is currently alive!
    if handle_cli_restore_flags() {
        return;
    }

    // 2. Single-instance mutual exclusion guard (NEVER spawn duplicate overlays or tray icons)
    #[cfg(target_os = "windows")]
    let _single_instance_guard = match platform::windows::single_instance::acquire_single_instance()
    {
        platform::windows::single_instance::SingleInstanceOutcome::Acquired(guard) => Some(guard),
        platform::windows::single_instance::SingleInstanceOutcome::AlreadyRunning => {
            logging::log_info("OrbitDesk already running; waking existing instance");
            let _ = platform::windows::single_instance::wake_existing_native_host();
            return;
        }
        platform::windows::single_instance::SingleInstanceOutcome::Error(err) => {
            logging::log_warn(&format!(
                "Single-instance mutex acquisition failed: {err}"
            ));
            return;
        }
    };

    // 3. Spawn out-of-process crash & forced-kill guard (`orbitdesk-guard.exe --pid <pid>`)
    #[cfg(windows)]
    spawn_crash_guard_process();

    // 4. Run the pure-Win32 native desktop host (ZERO WebView2)
    #[cfg(target_os = "windows")]
    {
        ui::app::run_native_host();
    }
}

/// Handle `--restore-all` / `--restore-desktop` CLI arguments and return `true` to exit cleanly.
pub fn handle_cli_restore_flags() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let wants_restore = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--restore-all") || a.eq_ignore_ascii_case("--restore-desktop")
    });
    if wants_restore {
        if let Err(e) = platform::emergency_restore() {
            logging::log_error(&format!("Emergency recovery failed: {e}"));
            eprintln!("{e}");
            std::process::exit(1);
        }
        return true;
    }
    false
}

/// Only a guard that has opened the host handle and acknowledged this session can enable takeover.
#[cfg(windows)]
pub fn spawn_crash_guard_process() {
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};
    let Ok(exe) = std::env::current_exe() else { return };
    let mut command = std::process::Command::new(exe.with_file_name("orbitdesk-guard.exe"));
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = match platform::session_guard::process::start(command) {
        Ok(child) => child,
        Err(e) => {
            logging::log_warn(&format!("Guard unavailable: {e}"));
            return;
        }
    };
    let launched = Instant::now();
    while !platform::guard_ready() {
        if launched.elapsed() >= Duration::from_secs(2) || matches!(child.try_wait(), Ok(Some(_))) {
            logging::log_warn("Guard did not acknowledge startup in time");
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::spawn(move || {
        if let Ok(status) = child.wait() {
            logging::log_warn(&format!("Guard exited unexpectedly: {status}"));
            if let Err(e) = platform::session_guard::restore_owned() {
                logging::log_error(&format!("Guard loss recovery failed: {e}"));
            }
        }
    });
}
