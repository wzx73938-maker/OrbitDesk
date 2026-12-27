//! One recovery journal and lock for the native host, settings and watchdog.
//! Hold the lock across owner checks, Shell calls, readback and atomic persistence.
use super::{session_guard_path, write_file_atomic, PlatformError};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionGuardState {
    pub dirty: bool,
    pub pid: u32,
    pub guard_pid: u32,
    pub session_id: String,
    pub host_started: u64,
    pub guard_started: u64,
    pub updated_at: String,
    pub native_icons_hidden_by_app: bool,
    pub original_icons_hidden: bool,
    pub taskbar_modified_by_app: bool,
    pub original_taskbar_autohide: bool,
    // None identifies v0.2.1 journals that did not distinguish visual modifications.
    pub taskbar_visuals: Option<bool>,
    pub taskbar_dwm: Option<bool>,
}

fn load() -> Result<Option<SessionGuardState>, PlatformError> {
    match std::fs::read_to_string(session_guard_path()) {
        Ok(data) => serde_json::from_str(data.trim_start_matches('\u{feff}'))
            .map(Some).map_err(|e| PlatformError::new("GUARD_PARSE", e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PlatformError::new("GUARD_READ", e.to_string())),
    }
}

pub fn read_session_guard() -> Option<SessionGuardState> {
    load().ok().flatten()
}

fn lock() -> Result<File, PlatformError> {
    let path = session_guard_path().with_extension("lock");
    let failure = |e: std::io::Error| PlatformError::new("GUARD_LOCK", e.to_string());
    std::fs::create_dir_all(path.parent().unwrap()).map_err(failure)?;
    let file = File::options().create(true).truncate(false).read(true).write(true)
        .open(path).map_err(failure)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < Duration::from_secs(3) =>
                std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(PlatformError::new("GUARD_LOCK", e.to_string())),
        }
    }
}

pub(crate) fn locked() -> Result<(File, SessionGuardState), PlatformError> {
    let lock = lock()?;
    Ok((lock, load()?.unwrap_or_default()))
}

impl SessionGuardState {
    pub(crate) fn save(&mut self) -> Result<(), PlatformError> {
        self.dirty = self.native_icons_hidden_by_app || self.taskbar_modified_by_app;
        self.updated_at = chrono::Utc::now().to_rfc3339();
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| PlatformError::new("GUARD_SERIALIZE", e.to_string()))?;
        write_file_atomic(&session_guard_path(), &bytes)
            .map_err(|e| PlatformError::new("GUARD_WRITE", e.to_string()))
    }

    fn owns(&self, pid: u32, session: &str) -> bool {
        !session.is_empty() && self.pid == pid && self.session_id == session
    }

    #[cfg(windows)]
    pub(crate) fn host_alive(&self) -> bool {
        self.host_started != 0 && process::matches(self.pid, self.host_started, "orbitdesk.exe")
    }

    pub(crate) fn require_ready(&self) -> Result<(), PlatformError> {
        #[cfg(windows)]
        if !self.session_id.is_empty() && self.guard_started != 0 && self.host_alive()
            && process::matches(self.guard_pid, self.guard_started, "orbitdesk-guard.exe") {
            return Ok(());
        }
        Err(PlatformError::new("GUARD_UNAVAILABLE", "主程序与本次会话的守护进程尚未就绪，已阻止接管"))
    }

    fn recover(&mut self, emergency: bool,
        icons: impl FnOnce(bool) -> Result<(), PlatformError>,
        bar: impl FnOnce(&Self) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let mut errors = Vec::new();
        if emergency || self.native_icons_hidden_by_app {
            match icons(!emergency && self.original_icons_hidden) {
                Ok(()) => self.native_icons_hidden_by_app = false,
                Err(e) => errors.push(format!("图标 {e}")),
            }
        }
        if self.taskbar_modified_by_app {
            match bar(self) {
                Ok(()) => self.taskbar_modified_by_app = false,
                Err(e) => errors.push(format!("任务栏 {e}")),
            }
        }
        self.dirty = self.native_icons_hidden_by_app || self.taskbar_modified_by_app;
        if errors.is_empty() { Ok(()) }
        else { Err(PlatformError::new("RESTORE_FAILED", errors.join(" / "))) }
    }

    #[cfg(windows)]
    fn restore(&mut self, emergency: bool) -> Result<(), PlatformError> {
        use super::windows::{desktop_icons, system_bar};
        let pending = self.dirty || self.native_icons_hidden_by_app || self.taskbar_modified_by_app;
        let result = self.recover(emergency, desktop_icons::apply_verified, system_bar::restore_verified);
        if pending {
            self.save()?;
        }
        result
    }
}

pub fn guard_ready() -> bool {
    read_session_guard().is_some_and(|state| state.require_ready().is_ok())
}

pub fn emergency_restore() -> Result<(), PlatformError> {
    #[cfg(windows)]
    match locked() {
        Ok((_lock, mut state)) => state.restore(true),
        Err(e) => {
            // A damaged/inaccessible journal must never disable the explicit Show command.
            super::windows::desktop_icons::apply_verified(false)?;
            Err(e)
        }
    }
    #[cfg(not(windows))]
    super::create_platform_adapter().restore_all_system_state()
}

#[cfg(windows)]
pub(crate) fn restore_owned() -> Result<(), PlatformError> {
    let (_lock, mut state) = locked()?;
    if state.pid == std::process::id() && state.host_started != 0
        && process::matches(state.pid, state.host_started, "orbitdesk.exe") {
        state.restore(false)?;
    }
    Ok(())
}

#[cfg(windows)]
pub mod process {
    use super::*;
    use ::windows::core::PWSTR;
    use ::windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use ::windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    use std::os::windows::ffi::OsStringExt;

    struct Process(HANDLE, u64);
    impl Drop for Process {
        fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
    }

    fn open(pid: u32, name: &str) -> Option<Process> {
        let expected = std::env::current_exe().ok()?.with_file_name(name);
        unsafe {
            let mut process = Process(OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid
            ).ok()?, 0);
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).ok()?;
            let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
            if !dunce::simplified(&path).as_os_str().eq_ignore_ascii_case(dunce::simplified(&expected).as_os_str()) {
                return None;
            }
            let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
            GetProcessTimes(process.0, &mut start, &mut end, &mut kernel, &mut user).ok()?;
            process.1 = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
            (WaitForSingleObject(process.0, 0) == WAIT_TIMEOUT).then_some(process)
        }
    }

    pub(super) fn matches(pid: u32, started: u64, name: &str) -> bool {
        open(pid, name).is_some_and(|p| p.1 == started)
    }

    fn mismatch() -> PlatformError {
        PlatformError::new("GUARD_OWNER", "进程或会话不匹配")
    }

    // The child cannot acknowledge the session until the parent has saved its exact child PID.
    pub fn start(mut command: std::process::Command) -> Result<std::process::Child, PlatformError> {
        let (_lock, mut state) = locked()?;
        let pid = std::process::id();
        let host = open(pid, "orbitdesk.exe").ok_or_else(mismatch)?;
        if state.pid != pid && matches(state.pid, state.host_started, "orbitdesk.exe") {
            return Err(mismatch());
        }
        state.restore(false)?;
        let session_id = uuid::Uuid::new_v4().to_string();
        let child = command.arg("--pid").arg(pid.to_string()).arg("--session").arg(&session_id)
            .spawn().map_err(|e| PlatformError::new("GUARD_SPAWN", e.to_string()))?;
        let mut new_state = SessionGuardState {
            pid, session_id, guard_pid: child.id(), host_started: host.1, ..Default::default()
        };
        new_state.save()?;
        Ok(child)
    }

    pub fn watch(pid: u32, session: &str) -> Result<(), PlatformError> {
        let parent = {
            let (_lock, mut state) = locked()?;
            if !state.owns(pid, session) || state.guard_pid != std::process::id() {
                return Err(mismatch());
            }
            let parent = open(pid, "orbitdesk.exe").filter(|p| p.1 == state.host_started)
                .ok_or_else(mismatch)?;
            state.guard_started = open(state.guard_pid, "orbitdesk-guard.exe").ok_or_else(mismatch)?.1;
            state.save()?;
            parent
        };
        if unsafe { WaitForSingleObject(parent.0, INFINITE) } != WAIT_OBJECT_0 {
            return Err(PlatformError::new("GUARD_WAIT", "无法等待主程序退出"));
        }
        // Explorer can be temporarily unavailable during a shell restart.
        for attempt in 0..4 {
            let result = {
                let (_lock, mut state) = locked()?;
                if !state.owns(pid, session) || state.guard_pid != std::process::id() {
                    return Ok(());
                }
                state.restore(false)
            };
            if result.is_ok() || attempt == 3 { return result; }
            std::thread::sleep(Duration::from_millis(300));
        }
        unreachable!()
    }
}
#[cfg(test)]
mod session_guard_tests {
    use super::*;

    #[test]
    fn session_guard_persists_owner_and_original_desktop() {
        let record = serde_json::json!({
            "pid": 12, "guardPid": 34, "sessionId": "a", "originalIconsHidden": true,
            "hostStarted": 123, "guardStarted": 456
        });
        let state: SessionGuardState = serde_json::from_value(record.clone()).unwrap();
        let saved = serde_json::to_value(state).unwrap();
        for (key, expected) in record.as_object().unwrap() {
            assert_eq!(&saved[key], expected, "lost {key}");
        }
    }
    #[test]
    fn stale_or_unacknowledged_guard_cannot_take_over() {
        let mut state = SessionGuardState {
            pid: std::process::id(),
            session_id: "new".into(),
            host_started: 1,
            ..Default::default()
        };
        assert!(!state.owns(state.pid, "old"));
        assert!(!state.owns(state.pid + 1, "new"));
        assert!(state.owns(state.pid, "new"));
        assert!(state.require_ready().is_err());
        state.guard_pid = state.pid;
        state.guard_started = 1;
        // A pair of live PIDs alone does not prove a valid host and child.
        assert!(state.require_ready().is_err());
    }

    #[test]
    fn partial_failure_preserves_only_the_failed_action_for_retry() {
        for icons_fail in [true, false] {
            let mut state = SessionGuardState {
                native_icons_hidden_by_app: true, taskbar_modified_by_app: true,
                original_taskbar_autohide: true, dirty: true, ..Default::default()
            };
            let fail = || Err(PlatformError::new("VERIFY", "readback mismatch"));
            let result = state.recover(false,
                |hidden| {
                    assert!(!hidden);
                    if icons_fail { fail() } else { Ok(()) }
                },
                |snapshot| {
                    assert!(snapshot.original_taskbar_autohide);
                    if icons_fail { Ok(()) } else { fail() }
                });
            assert!(result.is_err() && state.dirty);
            assert_eq!(state.native_icons_hidden_by_app, icons_fail);
            assert_eq!(state.taskbar_modified_by_app, !icons_fail);
            state.recover(false,
                |_| { assert!(icons_fail); Ok(()) },
                |_| { assert!(!icons_fail); Ok(()) }).unwrap();
            assert!(!state.dirty);
        }
    }

    #[test]
    fn normal_recovery_preserves_user_preference_emergency_forces_show() {
        let mut state = SessionGuardState {
            native_icons_hidden_by_app: true, original_icons_hidden: true, ..Default::default()
        };
        state.recover(false, |hidden| { assert!(hidden); Ok(()) }, |_| panic!()).unwrap();
        state.recover(false, |_| panic!(), |_| panic!()).unwrap();
        state.recover(true, |hidden| { assert!(!hidden); Ok(()) }, |_| panic!()).unwrap();
    }
}
