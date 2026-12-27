//! Windows Recycle Bin operations. Reject incomplete preflight checks and require
//! a per-item receipt. A Shell request alone does not establish the final outcome.

use std::ffi::{c_void, OsStr};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use windows::core::{w, IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{
    E_ABORT, E_ACCESSDENIED, E_NOINTERFACE, E_POINTER, HANDLE, HWND, MAX_PATH, S_OK, WIN32_ERROR,
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesW, GetVolumeNameForVolumeMountPointW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_SFUIObject, FOLDERID_Desktop, FOLDERID_PublicDesktop,
    FOLDERID_RecycleBinFolder, FileOperation, IContextMenu, IEnumShellItems, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Vtbl, IShellItem, IShellItem2,
    SHCreateItemFromParsingName, SHEmptyRecycleBinW, SHGetKnownFolderItem, SHGetKnownFolderPath,
    SHQueryRecycleBinW, ShellExecuteW, CMF_NORMAL, CMINVOKECOMMANDINFO, FOFX_RECYCLEONDELETE,
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, KF_FLAG_DEFAULT,
    SEE_MASK_FLAG_NO_UI, SHQUERYRBINFO, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, HMENU, SW_SHOWNORMAL};

use crate::platform::{logs_dir, PlatformError};
use crate::schema::{RestoreTrashResult, TrashOutcome, TrashStats, TrashedItemRecord};

/// `DRIVE_FIXED` constant (3) from WinBase.h
const DRIVE_FIXED_TYPE: u32 = 3;
const FILE_ATTRIBUTE_OFFLINE_FLAG: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG: u32 = 0x0040_0000;

/// `FMTID_Displaced`: `{9B174B33-40FF-11d2-A27E-00C04FC30871}`
const FMTID_DISPLACED: GUID = GUID::from_u128(0x9B174B33_40FF_11D2_A27E_00C04FC30871);
const PKEY_DISPLACED_FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_DISPLACED,
    pid: 2,
};
const PKEY_DISPLACED_DATE: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_DISPLACED,
    pid: 3,
};

struct ComStaGuard(bool);

impl ComStaGuard {
    fn init() -> Self {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            Self(hr.is_ok())
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct OwnedMenu(HMENU);

impl Drop for OwnedMenu {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyMenu(self.0);
            }
        }
    }
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

struct CoTaskMemGuard(*mut c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0 as *const c_void));
            }
        }
    }
}

struct FileOpAdviseGuard<'a> {
    file_op: &'a IFileOperation,
    cookie: u32,
}

impl Drop for FileOpAdviseGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.file_op.Unadvise(self.cookie);
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn to_extended_path_str(path: &str) -> String {
    if path.starts_with("\\\\?\\") || path.starts_with("\\\\") {
        return path.to_string();
    }
    let wide_len: usize = OsStr::new(path).encode_wide().count();
    if wide_len >= 248 {
        let normalized = path.replace('/', "\\");
        let bytes = normalized.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return format!("\\\\?\\{normalized}");
        }
    }
    path.to_string()
}

fn to_extended_wide_null(path: &str) -> Vec<u16> {
    let ext = to_extended_path_str(path);
    to_wide_null(&ext)
}

fn is_path_under_public_desktop(clean_path: &str) -> bool {
    let norm = normalize_compare_path(clean_path);
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, None) {
            let _guard = CoTaskMemGuard(pwstr.0 as *mut c_void);
            if let Ok(s) = pwstr.to_string() {
                let pub_root = normalize_compare_path(&s);
                return norm.starts_with(&format!("{pub_root}\\"));
            }
        }
    }
    false
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BlackHoleAuditEntry {
    timestamp: String,
    action: &'static str,
    path: String,
    file_name: String,
    is_directory: bool,
    size_bytes: u64,
    success: bool,
    blocked_reason: Option<String>,
}

fn append_audit_log(entry: &BlackHoleAuditEntry) {
    let dir = logs_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("blackhole-audit.jsonl");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        if let Ok(line) = serde_json::to_string(entry) {
            let _ = writeln!(file, "{line}");
        }
    }
}

type DeleteReceipt = Option<Result<(String, String), String>>;

/// Manual COM implementation of `IFileOperationProgressSink` using `IFileOperationProgressSink_Vtbl`.
/// Veto operations lacking the recycle flag, then check the actual result separately.
#[repr(C)]
struct SafeRecycleProgressSink {
    vtbl: *const IFileOperationProgressSink_Vtbl,
    ref_count: AtomicU32,
    aborted_non_recycle: Arc<AtomicBool>,
    receipt: Arc<Mutex<DeleteReceipt>>,
}

impl SafeRecycleProgressSink {
    const VTABLE: IFileOperationProgressSink_Vtbl = IFileOperationProgressSink_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: Self::query_interface,
            AddRef: Self::add_ref,
            Release: Self::release,
        },
        StartOperations: Self::ok_0,
        FinishOperations: Self::ok_hr,
        PreRenameItem: Self::ok_rename_pre,
        PostRenameItem: Self::ok_rename_post,
        PreMoveItem: Self::ok_move_pre,
        PostMoveItem: Self::ok_move_post,
        PreCopyItem: Self::ok_move_pre,
        PostCopyItem: Self::ok_move_post,
        PreDeleteItem: Self::pre_delete_item,
        PostDeleteItem: Self::post_delete_item,
        PreNewItem: Self::ok_rename_pre,
        PostNewItem: Self::ok_new_post,
        UpdateProgress: Self::ok_progress,
        ResetTimer: Self::ok_0,
        PauseTimer: Self::ok_0,
        ResumeTimer: Self::ok_0,
    };

    unsafe fn into_interface(
        aborted_non_recycle: Arc<AtomicBool>,
        receipt: Arc<Mutex<DeleteReceipt>>,
    ) -> IFileOperationProgressSink {
        let boxed = Box::new(Self {
            vtbl: &Self::VTABLE,
            ref_count: AtomicU32::new(1),
            aborted_non_recycle,
            receipt,
        });
        let raw = Box::into_raw(boxed) as *mut c_void;
        IFileOperationProgressSink::from_raw(raw)
    }

    unsafe extern "system" fn query_interface(
        this: *mut c_void,
        iid: *const GUID,
        interface: *mut *mut c_void,
    ) -> HRESULT {
        if interface.is_null() {
            return E_POINTER;
        }
        *interface = std::ptr::null_mut();
        if iid.is_null() {
            return E_NOINTERFACE;
        }
        let target = *iid;
        if target == IUnknown::IID || target == IFileOperationProgressSink::IID {
            *interface = this;
            Self::add_ref(this);
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        let me = &*(this as *const Self);
        me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let me = &*(this as *const Self);
        let prev = me.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut Self));
        }
        prev.saturating_sub(1)
    }

    unsafe extern "system" fn pre_delete_item(
        this: *mut c_void,
        dwflags: u32,
        _psiitem: *mut c_void,
    ) -> HRESULT {
        // The flag requests recycling. It is not proof that recycling succeeded.
        let me = &*(this as *const Self);
        let recycle_flag = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
        if (dwflags & recycle_flag) == 0 {
            me.aborted_non_recycle.store(true, Ordering::SeqCst);
            return E_ABORT;
        }
        S_OK
    }

    unsafe extern "system" fn post_delete_item(
        this: *mut c_void,
        _dwflags: u32,
        psiitem: *mut c_void,
        hrdelete: HRESULT,
        psinewlycreated: *mut c_void,
    ) -> HRESULT {
        let me = &*(this as *const Self);
        let result = if hrdelete.is_err() {
            Err(format!("单项回收失败 ({hrdelete:?})，请核对系统回收站"))
        } else {
            IShellItem::from_raw_borrowed(&psiitem)
                .and_then(|item| shell_string(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?))
                .and_then(|source| {
                    // PostDeleteItem returns a filesystem item, not the virtual Recycle Bin item.
                    let dest = IShellItem::from_raw_borrowed(&psinewlycreated)?;
                    Some((source, shell_string(dest.GetDisplayName(SIGDN_FILESYSPATH).ok()?)?))
                })
                .ok_or_else(|| UNCONFIRMED.to_string())
        };
        if let Ok(mut slot) = me.receipt.lock() {
            // One DeleteItem is queued. Multiple callbacks make the receipt ambiguous.
            *slot = Some(if slot.is_some() { Err(UNCONFIRMED.to_string()) } else { result });
        }
        S_OK
    }

    unsafe extern "system" fn ok_0(_this: *mut c_void) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_hr(_this: *mut c_void, _hr: HRESULT) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_rename_pre(
        _this: *mut c_void,
        _dwflags: u32,
        _psiitem: *mut c_void,
        _psznewname: PCWSTR,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_rename_post(
        _this: *mut c_void,
        _dwflags: u32,
        _psiitem: *mut c_void,
        _psznewname: PCWSTR,
        _hr: HRESULT,
        _psinew: *mut c_void,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_move_pre(
        _this: *mut c_void,
        _dwflags: u32,
        _psiitem: *mut c_void,
        _psidest: *mut c_void,
        _psznewname: PCWSTR,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_move_post(
        _this: *mut c_void,
        _dwflags: u32,
        _psiitem: *mut c_void,
        _psidest: *mut c_void,
        _psznewname: PCWSTR,
        _hr: HRESULT,
        _psinew: *mut c_void,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_new_post(
        _this: *mut c_void,
        _dwflags: u32,
        _psidest: *mut c_void,
        _psznewname: PCWSTR,
        _psztemplate: PCWSTR,
        _attrs: u32,
        _hr: HRESULT,
        _psinew: *mut c_void,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn ok_progress(_this: *mut c_void, _total: u32, _sofar: u32) -> HRESULT {
        S_OK
    }
}

/// Safely move a batch of paths to the Windows Recycle Bin.
/// Each item runs independently on a clean STA COM thread so one blocked path never aborts valid items.
pub fn move_to_trash(paths: &[String]) -> Vec<TrashOutcome> {
    let owned_paths = paths.to_vec();
    // Run on a dedicated STA thread so COM apartment is guaranteed clean
    std::thread::spawn(move || {
        let _com = ComStaGuard::init();
        owned_paths
            .iter()
            .map(|raw| recycle_single_item(raw))
            .collect()
    })
    .join()
    .unwrap_or_else(|_| {
        paths
            .iter()
            .map(|p| TrashOutcome {
                path: p.clone(),
                file_name: extract_file_name(p),
                success: false,
                blocked_reason: Some("Recycle Bin worker thread failed".to_string()),
                record: None,
            })
            .collect()
    })
}

fn extract_file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string()
}

fn shell_source_path(path: &Path) -> String {
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    let original = path.to_string_lossy();
    if original.contains('~') && !original.starts_with(r"\\") && path.is_absolute() {
        let wide = to_extended_wide_null(&original);
        let mut buf = vec![0u16; 32768];
        let len = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf)) } as usize;
        if len > 0 && len < buf.len() {
            let long = String::from_utf16_lossy(&buf[..len]);
            return dunce::simplified(Path::new(&long)).to_string_lossy().into_owned();
        }
    }
    original.into_owned()
}

fn recycle_single_item(raw_path: &str) -> TrashOutcome {
    let trimmed = raw_path.trim();
    // Strip verbatim `\\?\` prefix via dunce::simplified BEFORE passing to Shell APIs!
    let simplified_buf = dunce::simplified(Path::new(trimmed)).to_path_buf();
    // Explorer expands 8.3 components before reporting a deleted item's source.
    // Expand before deletion, while the leaf still exists. Do not follow links.
    let clean_path = shell_source_path(&simplified_buf);
    let file_name = extract_file_name(&clean_path);

    // Pre-flight check 1..5
    let (is_dir, size_bytes) = match run_preflight_safety_gate(&clean_path, trimmed) {
        Ok(meta) => meta,
        Err(reason) => {
            append_audit_log(&BlackHoleAuditEntry {
                timestamp: chrono::Utc::now().to_rfc3339(),
                action: "trash_blocked",
                path: clean_path.clone(),
                file_name: file_name.clone(),
                is_directory: false,
                size_bytes: 0,
                success: false,
                blocked_reason: Some(reason.clone()),
            });
            return TrashOutcome {
                path: clean_path,
                file_name,
                success: false,
                blocked_reason: Some(reason),
                record: None,
            };
        }
    };

    // Execute via IFileOperation + SafeRecycleProgressSink
    match execute_ifileoperation_recycle(&clean_path) {
        Ok((recycle_id, file_id)) => {
            let now = chrono::Utc::now().to_rfc3339();
            let record = TrashedItemRecord {
                id: uuid::Uuid::new_v4().to_string(),
                original_path: clean_path.clone(),
                file_name: file_name.clone(),
                is_directory: is_dir,
                size_bytes,
                trashed_at: now.clone(),
                recycle_id: Some(recycle_id),
                file_id: Some(file_id),
                icon_cache_key: None,
            };
            append_audit_log(&BlackHoleAuditEntry {
                timestamp: now,
                action: "trash_recycled",
                path: clean_path.clone(),
                file_name: file_name.clone(),
                is_directory: is_dir,
                size_bytes,
                success: true,
                blocked_reason: None,
            });
            TrashOutcome {
                path: clean_path,
                file_name,
                success: true,
                blocked_reason: None,
                record: Some(record),
            }
        }
        Err(reason) => {
            append_audit_log(&BlackHoleAuditEntry {
                timestamp: chrono::Utc::now().to_rfc3339(),
                action: "trash_failed",
                path: clean_path.clone(),
                file_name: file_name.clone(),
                is_directory: is_dir,
                size_bytes,
                success: false,
                blocked_reason: Some(reason.clone()),
            });
            TrashOutcome {
                path: clean_path,
                file_name,
                success: false,
                blocked_reason: Some(reason),
                record: None,
            }
        }
    }
}

/// 5-Check Pre-Flight Safety Gate (returns `(is_directory, size_bytes)` if safe to recycle).
fn run_preflight_safety_gate(clean_path: &str, raw_path: &str) -> Result<(bool, u64), String> {
    if clean_path.is_empty() || clean_path.contains('\0') || !Path::new(clean_path).is_absolute() {
        return Err("路径无效，已拦截".to_string());
    }

    // CHECK 1: Block virtual CLSID paths (`::{...}`), drive roots (`C:\`), and protected system/user roots.
    if clean_path.starts_with("::{")
        || clean_path.contains("::{")
        || raw_path.starts_with("::{")
    {
        return Err("虚拟系统项 / CLSID 路径已拦截，不能移入回收站".to_string());
    }

    // CHECK 3 (early): Block UNC network paths (`\\server\share`)
    if clean_path.starts_with("\\\\") || raw_path.starts_with("\\\\?\\UNC\\") {
        return Err("网络共享路径 (UNC) 会绕过回收站直接永久删除，已安全拦截".to_string());
    }

    let normalized_lower = normalize_compare_path(clean_path);
    if is_drive_root(&normalized_lower) {
        return Err("磁盘根目录受严格保护，禁止移入回收站".to_string());
    }

    if is_protected_system_or_user_root(&normalized_lower) {
        return Err("受保护的系统目录或用户根目录，禁止移入回收站".to_string());
    }

    // CHECK 2: Inspect attributes WITHOUT dereferencing `.lnk` or reparse points (`FILE_ATTRIBUTE_REPARSE_POINT`).
    // Supports long paths (`>260` chars) via extended `\\?\` prefix.
    let wide_ext = to_extended_wide_null(clean_path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide_ext.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return Err("目标文件或文件夹不存在，或无权访问".to_string());
    }

    let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    reject_unsafe_attributes(attrs)?;

    // CHECK 3 (drive type): Must be DRIVE_FIXED (blocks removable USB/network/CD-ROM that permanently delete!)
    let root_drive = extract_drive_root(clean_path)
        .ok_or_else(|| "仅允许回收本地固定磁盘上的文件".to_string())?;
    let wide_root = to_wide_null(&root_drive);
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide_root.as_ptr())) };
    if drive_type != DRIVE_FIXED_TYPE {
        return Err(format!(
            "非固定磁盘 ({root_drive}) 不支持回收站保护（会永久删除），已安全拦截"
        ));
    }

    // CHECK 4 & 5: only a missing setting permits using the default estimate.
    let guid = get_volume_guid(&root_drive)
        .ok_or_else(|| "无法识别磁盘卷，不能核验回收站策略".to_string())?;
    let policy = query_bitbucket_volume_policy(&guid)?;
    if policy.nuke_on_delete.unwrap_or(0) != 0 {
        return Err(format!("磁盘 {root_drive} 已关闭回收站，已拦截"));
    }
    let capacity = match policy.max_capacity_mb {
        Some(mb) => u64::from(mb) * 1024 * 1024,
        None => estimate_default_recycle_capacity_bytes(&root_drive),
    };
    let threshold = capacity / 10 * 9;
    if threshold == 0 {
        return Err("回收站配额为零或无法估算，已拦截".to_string());
    }
    let ext_path = to_extended_path_str(clean_path);
    let size = if is_dir {
        compute_dir_size_no_follow(Path::new(&ext_path), 0, threshold)?
    } else {
        let meta = std::fs::symlink_metadata(&ext_path).map_err(size_error)?;
        reject_unsafe_attributes(meta.file_attributes())?;
        checked_size(meta.len(), threshold)?
    };
    Ok((is_dir, size))
}

fn normalize_compare_path(p: &str) -> String {
    let mut s = p.replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

fn is_drive_root(norm_lower: &str) -> bool {
    let b = norm_lower.as_bytes();
    (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || (b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
}

fn extract_drive_root(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        Some(format!("{drive}:\\"))
    } else {
        None
    }
}

fn is_protected_system_or_user_root(norm_lower: &str) -> bool {
    let mut protected: Vec<String> = Vec::new();
    for env_var in [
        "SYSTEMROOT",
        "WINDIR",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "USERPROFILE",
        "PUBLIC",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Ok(val) = std::env::var(env_var) {
            protected.push(normalize_compare_path(&val));
        }
    }

    // Protect real Desktop root (including OneDrive Desktop) & Public Desktop root
    unsafe {
        for folder_id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
            if let Ok(pwstr) = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) {
                let _guard = CoTaskMemGuard(pwstr.0 as *mut c_void);
                if let Ok(s) = pwstr.to_string() {
                    protected.push(normalize_compare_path(&s));
                }
            }
        }
    }

    // Also protect `C:\Users` and `C:\Windows\System32`
    if let Some(sys_drive) = std::env::var("SYSTEMDRIVE").ok() {
        protected.push(normalize_compare_path(&format!("{sys_drive}\\Users")));
        protected.push(normalize_compare_path(&format!(
            "{sys_drive}\\Windows\\System32"
        )));
    }

    for root in &protected {
        if norm_lower == root {
            return true;
        }
        // Also block anything inside SystemRoot/Windows or Program Files roots directly?
        // Only exact roots + Windows directory subtree to avoid accidental OS damage.
        if (root.ends_with("\\windows") || root.ends_with("\\system32"))
            && norm_lower.starts_with(&format!("{root}\\"))
        {
            return true;
        }
    }
    false
}

fn reject_unsafe_attributes(attrs: u32) -> Result<(), String> {
    if attrs & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE_FLAG
        | FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG) != 0 {
        return Err("包含重解析点或云占位项，无法安全核算大小，请使用资源管理器".into());
    }
    Ok(())
}

fn size_error(err: std::io::Error) -> String {
    format!("无法完整读取文件大小，已拦截，请使用资源管理器 ({err})")
}

fn checked_size(size: u64, threshold: u64) -> Result<u64, String> {
    if size >= threshold {
        return Err("大小达到回收站配额或默认估算值的 90%，已拦截".into());
    }
    Ok(size)
}

fn compute_dir_size_no_follow(dir: &Path, depth: usize, threshold: u64) -> Result<u64, String> {
    if depth > 32 {
        return Err("目录过深，无法完整核算大小，请使用资源管理器".into());
    }
    let mut total = 0;
    for entry in std::fs::read_dir(dir).map_err(size_error)? {
        let path = entry.map_err(size_error)?.path();
        let meta = std::fs::symlink_metadata(&path).map_err(size_error)?;
        reject_unsafe_attributes(meta.file_attributes())?;
        total += if meta.is_dir() {
            compute_dir_size_no_follow(&path, depth + 1, threshold - total)?
        } else {
            checked_size(meta.len(), threshold - total)?
        };
    }
    Ok(total)
}

fn get_volume_guid(drive_root: &str) -> Option<String> {
    let wide_root = to_wide_null(drive_root);
    let mut buf = [0u16; MAX_PATH as usize];
    unsafe {
        if GetVolumeNameForVolumeMountPointW(PCWSTR(wide_root.as_ptr()), &mut buf).is_ok() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let vol = String::from_utf16_lossy(&buf[..len]);
            // Format: `\\?\Volume{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}\`
            if let (Some(start), Some(end)) = (vol.find('{'), vol.find('}')) {
                if end > start {
                    return Some(vol[start..=end].to_string());
                }
            }
        }
    }
    None
}

#[derive(Default)]
struct BitBucketPolicy {
    nuke_on_delete: Option<u32>,
    max_capacity_mb: Option<u32>,
}

fn registry_value_present(status: WIN32_ERROR) -> Result<bool, String> {
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        _ => Err(format!("读取回收站策略失败，已拦截 ({})", status.0)),
    }
}

fn query_bitbucket_volume_policy(volume_guid: &str) -> Result<BitBucketPolicy, String> {
    let subkey = format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume\\{volume_guid}"
    );
    let wide_subkey = to_wide_null(&subkey);
    let mut policy = BitBucketPolicy::default();

    unsafe {
        let mut hkey = HKEY::default();
        if registry_value_present(RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        ))?
        {
            let key_guard = OwnedRegKey(hkey);
            policy.nuke_on_delete = query_reg_dword(key_guard.0, "NukeOnDelete")?;
            policy.max_capacity_mb = query_reg_dword(key_guard.0, "MaxCapacity")?;
        }
    }

    Ok(policy)
}

unsafe fn query_reg_dword(hkey: HKEY, name: &str) -> Result<Option<u32>, String> {
    let wide_name = to_wide_null(name);
    let mut val: u32 = 0;
    let mut val_size = std::mem::size_of::<u32>() as u32;
    let mut val_type = REG_VALUE_TYPE::default();
    if !registry_value_present(RegQueryValueExW(
        hkey,
        PCWSTR(wide_name.as_ptr()),
        None,
        Some(&mut val_type),
        Some(&mut val as *mut u32 as *mut u8),
        Some(&mut val_size),
    ))? {
        return Ok(None);
    }
    if val_type != REG_DWORD || val_size != 4 {
        return Err(format!("回收站策略 {name} 格式无效，已拦截"));
    }
    Ok(Some(val))
}

fn estimate_default_recycle_capacity_bytes(drive_root: &str) -> u64 {
    let wide = to_wide_null(drive_root);
    let mut free_avail: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;
    unsafe {
        if GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total_bytes),
            Some(&mut total_free),
        )
        .is_ok()
            && total_bytes > 0
        {
            // Windows default heuristic: 10% for first 40GB + 5% above 40GB
            let forty_gb: u64 = 40 * 1024 * 1024 * 1024;
            if total_bytes <= forty_gb {
                return total_bytes / 10;
            } else {
                return (forty_gb / 10) + ((total_bytes - forty_gb) / 20);
            }
        }
    }
    0
}

fn format_recycle_hresult_error(clean_path: &str, hr: HRESULT, fallback: &str) -> String {
    // 0x80070005 == E_ACCESSDENIED, 0x80270007 == COPYENGINE_E_ACCESS_DENIED_SRC
    let code = hr.0 as u32;
    let access_denied = hr == E_ACCESSDENIED
        || code == 0x8007_0005
        || code == 0x8027_0007
        || code == 0x8027_0006;
    if access_denied {
        if is_path_under_public_desktop(clean_path) {
            return "权限不足：该项位于公共桌面 (Public Desktop)，需要管理员权限才能移入回收站".to_string();
        }
        return "权限不足 (ERROR_ACCESS_DENIED)：当前非管理员权限无法移入回收站".to_string();
    }
    fallback.to_string()
}

const UNCONFIRMED: &str = "回收结果未确认，请核对原位置和系统回收站，勿自动重试";

fn confirmed_recycle(aborted: windows::core::Result<bool>, receipt: DeleteReceipt) -> Result<(String, String), String> {
    match aborted {
        Err(_) => Err(UNCONFIRMED.into()),
        Ok(true) => Err("系统已中止或取消回收，请核对原位置和系统回收站".into()),
        Ok(false) => receipt.unwrap_or_else(|| Err(UNCONFIRMED.into())),
    }
}

fn file_identity(path: &str) -> Option<String> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(to_extended_path_str(path)).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info).ok()? };
    Some(format!("{:08x}-{:08x}{:08x}", info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

fn execute_ifileoperation_recycle(clean_path: &str) -> Result<(String, String), String> {
    let file_id = file_identity(clean_path).ok_or_else(|| "无法确认文件标识，已拦截".to_string())?;
    let wide = to_wide_null(clean_path);
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
            .map_err(|e| {
                format_recycle_hresult_error(
                    clean_path,
                    e.code(),
                    &format!("无法定位系统文件项: {e}"),
                )
            })?;

        let file_op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|e| format!("无法初始化系统回收服务 (IFileOperation): {e}"))?;

        // Mandatory safe flags: recycle on delete + allow undo + want nuke warning + silent
        let flags = FOFX_RECYCLEONDELETE
            | FOF_ALLOWUNDO
            | FOF_WANTNUKEWARNING
            | FOF_SILENT
            | FOF_NOCONFIRMATION;
        file_op
            .SetOperationFlags(flags)
            .map_err(|e| format!("SetOperationFlags 失败: {e}"))?;

        let aborted = Arc::new(AtomicBool::new(false));
        let receipt = Arc::new(Mutex::new(None));
        let sink = SafeRecycleProgressSink::into_interface(
            Arc::clone(&aborted),
            Arc::clone(&receipt),
        );

        let cookie = file_op
            .Advise(&sink)
            .map_err(|e| format!("IFileOperation::Advise 失败: {e}"))?;
        let _advise_guard = FileOpAdviseGuard {
            file_op: &file_op,
            cookie,
        };

        file_op.DeleteItem(&item, None).map_err(|e| {
            format_recycle_hresult_error(
                clean_path,
                e.code(),
                &format!("加入回收队列失败: {e}"),
            )
        })?;

        let perform_res = file_op.PerformOperations();
        let any_aborted = file_op
            .GetAnyOperationsAborted()
            .map(|b| b.as_bool());

        if aborted.load(Ordering::SeqCst) {
            return Err("安全护栏已中止操作：系统尝试绕过回收站永久删除".to_string());
        }
        if let Err(e) = perform_res {
            return Err(format_recycle_hresult_error(
                clean_path,
                e.code(),
                &format!("移入回收站失败: {e}"),
            ));
        }
        let result = receipt.lock().map_err(|_| UNCONFIRMED.to_string())?.take();
        let (source, dest) = confirmed_recycle(any_aborted, result)?;
        if !source.eq_ignore_ascii_case(clean_path)
            || file_identity(&dest).as_deref() != Some(file_id.as_str())
            || !matches!(std::fs::symlink_metadata(to_extended_path_str(clean_path)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Err(UNCONFIRMED.into());
        }
        let (_, recycle_id) = lookup_recycled(&dest, clean_path, &file_id, None)
            .map_err(|_| UNCONFIRMED.to_string())?
            .ok_or_else(|| UNCONFIRMED.to_string())?;
        Ok((recycle_id, file_id))
    }
}

/// Query total item count and size across all Recycle Bins via `SHQueryRecycleBinW`.
pub fn query_trash_stats() -> Result<TrashStats, PlatformError> {
    unsafe {
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };
        SHQueryRecycleBinW(PCWSTR::null(), &mut info)
            .map_err(|e| PlatformError::new("QUERY_TRASH", format!("{e}")))?;

        Ok(TrashStats {
            item_count: info.i64NumItems.max(0) as u64,
            total_bytes: info.i64Size.max(0) as u64,
        })
    }
}

/// Open the native Windows Recycle Bin in Explorer.
pub fn open_trash_folder() -> Result<(), PlatformError> {
    unsafe {
        let hinst = ShellExecuteW(
            None,
            w!("open"),
            w!("shell:RecycleBinFolder"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (hinst.0 as isize) <= 32 {
            return Err(PlatformError::new(
                "OPEN_TRASH",
                format!("ShellExecuteW failed with code {}", hinst.0 as isize),
            ));
        }
    }
    Ok(())
}

/// Empty the Windows Recycle Bin with the standard system confirmation dialog (flags = 0).
pub fn empty_trash() -> Result<(), PlatformError> {
    unsafe {
        SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), 0)
            .map_err(|e| PlatformError::new("EMPTY_TRASH", format!("{e}")))
    }
}

unsafe fn shell_string(pw: windows::core::PWSTR) -> Option<String> {
    if pw.is_null() {
        return None;
    }
    let _guard = CoTaskMemGuard(pw.0 as *mut c_void);
    pw.to_string().ok().filter(|s| !s.is_empty())
}

// Bind the exact source path to the Shell object and its unrounded deletion FILETIME.
// Display names can omit extensions, and several versions may share one source path.
fn recycle_identity(source: &str, deleted: u64, parsing: &str) -> Option<String> {
    if source.is_empty() || deleted == 0 || parsing.is_empty() {
        return None;
    }
    Some(format!("{deleted:016x}|{source}|{parsing}"))
}

fn receipt_matches_source(receipt: &str, source: &str) -> bool {
    receipt.splitn(3, '|').nth(1) == Some(source)
}

unsafe fn recycle_item_id(item: &IShellItem, source: &str, physical: &str) -> Option<String> {
    let props: IShellItem2 = item.cast().ok()?;
    let dir = shell_string(props.GetString(&PKEY_DISPLACED_FROM).ok()?)?;
    if !Path::new(source).parent()?.as_os_str().eq_ignore_ascii_case(Path::new(&dir).as_os_str()) {
        return None;
    }
    let ft = props.GetFileTime(&PKEY_DISPLACED_DATE).ok()?;
    let deleted = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    recycle_identity(source, deleted, physical)
}

pub fn restore_record(record: &TrashedItemRecord) -> Result<RestoreTrashResult, PlatformError> {
    let (Some(recycle_id), Some(file_id)) = (&record.recycle_id, &record.file_id) else {
        return Err(PlatformError::new("RESTORE_LEGACY", "旧记录没有唯一标识，请在系统回收站手动还原"));
    };
    if !receipt_matches_source(recycle_id, &record.original_path)
        || file_id.is_empty()
        || !Path::new(&record.original_path).is_absolute()
        || record.file_name != extract_file_name(&record.original_path) {
        return Err(PlatformError::new("RESTORE_INVALID", "回收记录不完整，请在系统回收站手动还原"));
    }
    let record = record.clone();
    std::thread::spawn(move || {
        let com = ComStaGuard::init();
        if !com.0 {
            return Err(PlatformError::new("RESTORE_COM", "无法初始化还原服务"));
        }
        restore_record_sta(&record)
    })
    .join()
    .map_err(|_| PlatformError::new("RESTORE_THREAD", "Restore worker thread panicked"))?
}

fn consider_item<T>(
    found: &mut Option<(T, String)>,
    expected: Option<&str>,
    candidate: Result<String, PlatformError>,
    item: T,
) -> Result<(), PlatformError> {
    let id = candidate?;
    if expected.is_none_or(|value| value == id) {
        if found.is_some() {
            return Err(PlatformError::new(
                "RESTORE_AMBIGUOUS",
                "多个对象匹配，请在系统回收站手动还原",
            ));
        }
        *found = Some((item, id));
    }
    Ok(())
}

fn find_recycle_item(record: &TrashedItemRecord) -> Result<Option<IShellItem>, PlatformError> {
    let expected = record.recycle_id.as_deref().ok_or_else(||
        PlatformError::new("RESTORE_INVALID", "回收记录缺少标识"))?;
    let parsing = expected.splitn(3, '|').nth(2).ok_or_else(||
        PlatformError::new("RESTORE_INVALID", "回收记录格式错误"))?;
    let file_id = record.file_id.as_deref().ok_or_else(||
        PlatformError::new("RESTORE_INVALID", "回收记录缺少文件标识"))?;
    Ok(lookup_recycled(parsing, &record.original_path, file_id, Some(expected))?.map(|(item, _)| item))
}

// Only the virtual item exposes the original directory and deletion time.
// Resolve it after PerformOperations by exact destination and original volume/file ID.
fn lookup_recycled(physical: &str, source: &str, file_id: &str, expected: Option<&str>)
    -> Result<Option<(IShellItem, String)>, PlatformError>
{
    unsafe {
        let rb_folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| PlatformError::new("RECYCLE_BIN_OPEN", format!("{e}")))?;
        let enumerator: IEnumShellItems = rb_folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| PlatformError::new("RECYCLE_BIN_ENUM", format!("{e}")))?;
        let mut found = None;
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0;
            enumerator.Next(&mut batch, Some(&mut fetched))
                .map_err(|e| PlatformError::new("RECYCLE_BIN_ENUM", format!("{e}")))?;
            if fetched == 0 {
                return Ok(found);
            }
            let item = batch[0].take().ok_or_else(|| PlatformError::new("RECYCLE_BIN_ENUM", "回收站枚举不完整"))?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)
                .or_else(|_| item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING))
                .ok().and_then(|pw| shell_string(pw))
                .ok_or_else(|| PlatformError::new("RECYCLE_BIN_ENUM", "无法确认回收项标识"))?;
            if !name.eq_ignore_ascii_case(physical) {
                continue;
            }
            if file_identity(&name).as_deref() != Some(file_id) {
                return Err(PlatformError::new("RECYCLE_BIN_ID", "回收对象的文件标识不匹配"));
            }
            let id = recycle_item_id(&item, source, physical)
                .ok_or_else(|| PlatformError::new("RECYCLE_BIN_ENUM", "无法确认原目录或回收时间"));
            consider_item(&mut found, expected, id, item)?;
        }
    }
}

fn restore_verified(expected: &str, actual: Option<&str>, still_in_bin: bool) -> bool {
    actual == Some(expected) && !still_in_bin
}

fn restore_record_sta(record: &TrashedItemRecord) -> Result<RestoreTrashResult, PlatformError> {
    let item = find_recycle_item(record)?.ok_or_else(|| PlatformError::new(
        "RESTORE_MISSING", "未找到与记录一致的对象，请检查系统回收站"))?;
    if !matches!(std::fs::symlink_metadata(to_extended_path_str(&record.original_path)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Err(PlatformError::new("RESTORE_CONFLICT", "原位置已有文件或无法访问，已停止还原"));
    }
    unsafe { invoke_undelete_verb(&item)?; }
    let actual = file_identity(&record.original_path);
    if !restore_verified(record.file_id.as_deref().unwrap_or_default(), actual.as_deref(),
        find_recycle_item(record)?.is_some()) {
        return Err(PlatformError::new("RESTORE_UNCONFIRMED", "还原已取消或结果未确认，请核对原位置和系统回收站"));
    }
    append_audit_log(&BlackHoleAuditEntry {
        timestamp: chrono::Utc::now().to_rfc3339(),
        action: "trash_restored",
        path: record.original_path.clone(),
        file_name: record.file_name.clone(),
        is_directory: record.is_directory,
        size_bytes: record.size_bytes,
        success: true,
        blocked_reason: None,
    });
    Ok(RestoreTrashResult {
        restored: true,
        file_name: Some(record.file_name.clone()),
        message: format!("已还原 {}", record.file_name),
    })
}

unsafe fn invoke_undelete_verb(item: &IShellItem) -> Result<(), PlatformError> {
    let context_menu: IContextMenu = item
        .BindToHandler(None, &BHID_SFUIObject)
        .map_err(|e| PlatformError::new("CONTEXT_MENU", format!("IContextMenu: {e}")))?;

    let hmenu_raw = CreatePopupMenu()
        .map_err(|e| PlatformError::new("CREATE_POPUP_MENU", format!("{e}")))?;
    let hmenu_guard = OwnedMenu(hmenu_raw);

    context_menu
        .QueryContextMenu(hmenu_guard.0, 0, 1, 0x7FFF, CMF_NORMAL)
        .map_err(|e| {
            PlatformError::new("QUERY_CONTEXT_MENU", format!("QueryContextMenu failed: {e}"))
        })?;

    let verb = b"undelete\0";
    let cmi = CMINVOKECOMMANDINFO {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        hwnd: HWND::default(),
        lpVerb: PCSTR(verb.as_ptr()),
        lpParameters: PCSTR::null(),
        lpDirectory: PCSTR::null(),
        nShow: SW_SHOWNORMAL.0,
        dwHotKey: 0,
        hIcon: Default::default(),
    };

    context_menu
        .InvokeCommand(&cmi)
        .map_err(|e| PlatformError::new("INVOKE_UNDELETE", format!("白洞还原失败: {e}")))
}
#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};

    #[test]
    fn deep_or_unreadable_directories_never_count_as_zero() {
        assert!(compute_dir_size_no_follow(Path::new(""), 33, 4096).is_err());
        assert!(compute_dir_size_no_follow(Path::new(""), 0, 4096).is_err());
    }

    #[test]
    fn small_file_allowed_and_threshold_blocks() {
        assert_eq!(checked_size(10, 4096), Ok(10));
        assert!(checked_size(4096, 4096).is_err());
        assert!(checked_size(0, 0).is_err());
    }

    #[test]
    fn missing_registry_setting_is_distinct_from_read_failure() {
        assert_eq!(registry_value_present(ERROR_FILE_NOT_FOUND), Ok(false));
        assert_eq!(registry_value_present(ERROR_SUCCESS), Ok(true));
        assert!(registry_value_present(ERROR_ACCESS_DENIED).is_err());
    }

    #[test]
    fn unconfirmed_or_aborted_delete_never_succeeds() {
        let receipt = Some(Ok(("source".to_owned(), "object".to_owned())));
        assert!(confirmed_recycle(Ok(false), None).is_err());
        assert!(confirmed_recycle(Ok(false), Some(Err("error".into()))).is_err());
        assert!(confirmed_recycle(Ok(true), receipt.clone()).is_err());
        assert!(confirmed_recycle(Err(E_ABORT.into()), receipt.clone()).is_err());
        assert_eq!(confirmed_recycle(Ok(false), receipt), Ok(("source".into(), "object".into())));
    }

    #[test]
    fn null_or_failed_post_delete_is_not_a_receipt() {
        for hr in [E_ABORT, S_OK] {
            let result = Arc::new(Mutex::new(None));
            unsafe {
                let sink = SafeRecycleProgressSink::into_interface(
                    Arc::new(AtomicBool::new(false)), result.clone());
                let _ = SafeRecycleProgressSink::post_delete_item(sink.as_raw(), 0,
                    std::ptr::null_mut(), hr, std::ptr::null_mut());
            }
            assert!(matches!(*result.lock().unwrap(), Some(Err(_))));
        }
    }

    #[test]
    fn old_history_has_no_automatic_restore() {
        let record: TrashedItemRecord = serde_json::from_value(serde_json::json!({
            "id":"legacy", "originalPath":"E:\\A\\report.pdf", "fileName":"report.pdf",
            "isDirectory":false, "sizeBytes":0, "trashedAt":"2026-01-01"
        })).unwrap();
        assert!(restore_record(&record).is_err());
    }

    #[test]
    fn recycle_identity_is_specific_to_path_version_and_object() {
        let target = recycle_identity(r"E:\A\report.pdf", 100, "object1").unwrap();
        assert_ne!(target, recycle_identity(r"E:\B\report.pdf", 100, "object1").unwrap());
        assert_ne!(target, recycle_identity(r"E:\A\report.pdf", 101, "object1").unwrap());
        assert_ne!(target, recycle_identity(r"E:\A\report.pdf", 100, "object2").unwrap());
        assert!(recycle_identity(r"E:\A\report.pdf", 0, "object1").is_none());
        assert!(recycle_identity(r"E:\A\report.pdf", 100, "").is_none());
    }

    #[test]
    fn restore_requires_expected_file_and_absent_recycle_object() {
        assert!(!restore_verified("a", None, false));
        assert!(!restore_verified("a", Some("b"), false));
        assert!(!restore_verified("a", Some("a"), true));
        assert!(restore_verified("a", Some("a"), false));
    }

    #[test]
    fn selection_requires_one_exact_result_and_complete_enumeration() {
        let mut hit = None;
        consider_item(&mut hit, Some("key"), Ok("other".to_string()), 1).unwrap();
        assert!(hit.is_none());
        consider_item(&mut hit, Some("key"), Ok("key".to_string()), 2).unwrap();
        assert_eq!(hit, Some((2, "key".into())));
        assert!(consider_item(&mut hit, Some("key"), Ok("key".to_string()), 3).is_err());
        assert!(consider_item(&mut hit, Some("key"), Err(PlatformError::new("ERR", "unreadable")), 4).is_err());
    }

    #[test]
    fn receipt_requires_a_unique_virtual_item() {
        let mut hit = None;
        consider_item(&mut hit, None, Ok("receipt".into()), 1).unwrap();
        assert_eq!(hit, Some((1, "receipt".into())));
        assert!(consider_item(&mut hit, None, Ok("another".into()), 2).is_err());
    }

    #[test]
    fn callback_cannot_confirm_a_different_source() {
        let id = recycle_identity(r"E:\A\report.pdf", 100, "object1").unwrap();
        assert!(receipt_matches_source(&id, r"E:\A\report.pdf"));
        assert!(!receipt_matches_source(&id, r"E:\B\report.pdf"));
    }

    #[test]
    fn real_nested_tree_obeys_capacity_and_depth_limits() {
        let root = std::env::temp_dir().join(format!("orbit-size-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/data.bin"), [1u8; 4096]).unwrap();
        std::fs::write(root.join("other.bin"), [1u8; 5]).unwrap();
        assert_eq!(compute_dir_size_no_follow(&root, 0, 4102), Ok(4101));
        assert!(compute_dir_size_no_follow(&root, 0, 4101).is_err());
        assert!(file_identity(root.join("other.bin").to_str().unwrap()).is_some());
        let nested = root.join("d/".repeat(33));
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("deep.bin"), [0; 16]).unwrap();
        assert!(compute_dir_size_no_follow(&root, 0, 8192).is_err());
    }
}
