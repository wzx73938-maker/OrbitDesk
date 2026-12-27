//! Wait for this exact host session and recover only its recorded changes.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use orbitdesk_native::{logging, platform::session_guard::process};
    use std::process::ExitCode;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [pid_flag, pid, session_flag, session] = args.as_slice() else {
        return ExitCode::from(2);
    };
    let Ok(pid) = pid.parse::<u32>() else { return ExitCode::from(2) };
    if pid_flag != "--pid" || session_flag != "--session" || session.is_empty() {
        return ExitCode::from(2);
    }
    match process::watch(pid, session) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            logging::log_error(&format!("Guard failed: {e}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {}
