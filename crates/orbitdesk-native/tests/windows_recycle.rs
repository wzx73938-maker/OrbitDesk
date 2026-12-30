//! Run only in a disposable Explorer session. Never empty the system Recycle Bin.
#![cfg(windows)]
use orbitdesk_native::platform::windows::recycle_bin::{move_to_trash, query_trash_stats, restore_record};
use orbitdesk_native::schema::TrashedItemRecord;
use orbitdesk_native::state::AppState;
use std::{env, fs, path::Path};

fn recycle(path: &Path) -> TrashedItemRecord {
    let mut results = move_to_trash(&[path.to_str().unwrap().to_owned()]);
    assert_eq!(results.len(), 1);
    let result = results.pop().unwrap();
    assert!(result.success, "{result:?}");
    assert!(!path.exists());
    let record = result.record.unwrap();
    assert!(record.file_id.is_some() && record.recycle_id.is_some());
    record
}

#[test]
#[ignore = "Requires a disposable Windows guest with Explorer and a dedicated test profile"]
fn windows_same_name_versions_and_history() {
    assert_eq!(env::var("ORBITDESK_DISPOSABLE_GUEST").as_deref(), Ok("1"));
    let root = env::temp_dir().join(format!("OrbitDesk-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    env::set_var("APPDATA", root.join("Roaming"));
    env::set_var("LOCALAPPDATA", root.join("Local"));
    // The Rust test harness cannot relaunch itself as the host's --cache-icons worker.
    let platform = orbitdesk_native::platform::create_platform_adapter();
    for entry in platform.scan_desktop_entries().unwrap() {
        platform.ensure_icon_cached(&entry.path, 64).unwrap();
    }
    let state = AppState::initialize();
    let count = query_trash_stats().unwrap().item_count;
    assert!(state.trash_record(None).is_none());
    let a = root.join("one").join("同名 file.txt");
    let b = root.join("two").join("同名 file.txt");
    fs::create_dir(a.parent().unwrap()).unwrap();
    fs::create_dir(b.parent().unwrap()).unwrap();
    fs::write(&a, b"first version").unwrap();
    fs::write(&b, b"other folder").unwrap();
    let first = recycle(&a);
    let other = recycle(&b);
    fs::write(&a, b"second version").unwrap();
    let second = recycle(&a);
    assert_ne!(first.recycle_id, second.recycle_id);
    state.record_trashed_items(vec![second.clone(), other.clone(), first.clone()]).unwrap();
    let state = AppState::initialize();
    assert_eq!(state.trash_record(None).unwrap().id, second.id);
    let selected = state.trash_record(Some(&first.id)).unwrap();
    assert!(restore_record(&selected).unwrap().restored);
    state.remove_restored_history_entry(&first.id).unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"first version");
    assert!(!b.exists());
    assert!(state.trash_record(Some(&first.id)).is_none());
    assert!(state.trash_record(Some(&second.id)).is_some());
    assert!(restore_record(&second).is_err());
    assert_eq!(fs::read(&a).unwrap(), b"first version");
    fs::rename(&a, root.join("saved-first.txt")).unwrap();
    assert!(restore_record(&first).is_err());
    assert!(!a.exists());
    for (record, expected) in [(&second, "second version"), (&other, "other folder")] {
        assert!(restore_record(record).unwrap().restored);
        assert_eq!(fs::read_to_string(&record.original_path).unwrap(), expected);
        state.remove_restored_history_entry(&record.id).unwrap();
    }
    assert!(AppState::initialize().trash_record(None).is_none());
    println!("PASS same name, separate folders, two versions, occupied destination, replay, history restart");
    let folder = root.join("nested");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("sub/sample.txt"), b"contents").unwrap();
    let rec = recycle(&folder);
    assert!(rec.is_directory);
    assert!(restore_record(&rec).unwrap().restored);
    assert_eq!(fs::read(folder.join("sub/sample.txt")).unwrap(), b"contents");
    let results = move_to_trash(&[
        root.join("missing.txt").to_str().unwrap().to_owned(),
        b.to_str().unwrap().to_owned(),
    ]);
    assert!(!results[0].success && results[0].record.is_none());
    assert!(results[1].success);
    assert!(restore_record(results[1].record.as_ref().unwrap()).unwrap().restored);
    assert_eq!(fs::read(b).unwrap(), b"other folder");
    assert_eq!(query_trash_stats().unwrap().item_count, count);
    let audit = orbitdesk_native::platform::read_audit_log_entries_newest_first(30);
    for (action, expected) in [("trash_recycled", 5), ("trash_restored", 5), ("trash_blocked", 1)] {
        assert_eq!(audit.iter().filter(|e| e.action == action).count(), expected, "{action}");
    }
    println!("PASS nested folder, mixed results, audit counts and original recycle count");

    // Let Explorer restore a single uniquely named disposable file independently.
    let leaf = format!("qa-{}", uuid::Uuid::new_v4());
    let path = root.join(&leaf);
    fs::write(&path, "external").unwrap();
    let external = recycle(&path);
    let result = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$bin=(New-Object -ComObject Shell.Application).Namespace(10); \
             $items=@($bin.Items() | Where-Object Name -eq $env:ORBITDESK_TEST_LEAF); \
             if ($items.Count -ne 1) { exit 2 }; $items[0].InvokeVerb('undelete')"])
        .env("ORBITDESK_TEST_LEAF", &leaf)
        .status().unwrap();
    assert!(result.success());
    for _ in 0..50 {
        if path.exists() { break; }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert!(restore_record(&external).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert_eq!(query_trash_stats().unwrap().item_count, count);
    println!("PASS external Shell restore and stale receipt rejection");
}

#[test]
#[ignore = "Opens a native confirmation dialog on a disposable desktop only"]
fn clear_confirmation_defaults_to_no() {
    use orbitdesk_native::ui::tray_and_menus::confirm_empty_trash;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, PostMessageW, SendMessageW, IDNO, WM_COMMAND, WM_USER,
    };
    assert_eq!(env::var("ORBITDESK_DISPOSABLE_GUEST").as_deref(), Ok("1"));
    let probe = std::thread::spawn(|| {
        for _ in 0..160 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            unsafe {
                if let Ok(hwnd) = FindWindowW(w!("#32770"), w!("清空回收站确认 — OrbitDesk")) {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid == std::process::id() {
                        // DM_GETDEFID returns the default button in the low word.
                        let button = SendMessageW(hwnd, WM_USER, WPARAM(0), LPARAM(0)).0 & 0xffff;
                        PostMessageW(hwnd, WM_COMMAND, WPARAM(IDNO.0 as usize), LPARAM(0)).unwrap();
                        return button;
                    }
                }
            }
        }
        panic!("Confirmation missing");
    });
    assert!(!confirm_empty_trash(HWND::default(), 1));
    assert_eq!(probe.join().unwrap(), IDNO.0 as isize);
}
