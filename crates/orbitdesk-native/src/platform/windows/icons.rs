//! Read-Only Desktop Folder Scanning, Straight-RGBA Icon Extraction & Shell Launch.
//!
//! - Uses `SHGetKnownFolderPath(FOLDERID_Desktop)` + `FOLDERID_PublicDesktop` (OneDrive-safe).
//! - NEVER moves, renames, or deletes any desktop file.
//! - Resolves `.lnk` icons via `IShellLinkW` (without calling `Resolve`, preventing UI popups)
//!   and extracts high-resolution icons via `IShellItemImageFactory::GetImage(SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)`.
//! - Converts premultiplied BGRA -> straight RGBA and caches PNGs to
//!   `%LOCALAPPDATA%\OrbitDesk\icon-cache\{sha256}.png`.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{ColorType, ImageEncoder, RgbaImage};
use sha2::{Digest, Sha256};
use windows::core::{w, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, IShellItemImageFactory, IShellLinkW,
    SHCreateItemFromParsingName, SHGetFileInfoW, SHGetKnownFolderPath, ShellExecuteW, ShellLink,
    KF_FLAG_DEFAULT, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    SIIGBF_ICONONLY, SIIGBF_INCACHEONLY, SIIGBF_RESIZETOFIT, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL,
};

use crate::platform::{icon_cache_dir, write_file_atomic, DesktopEntry, PlatformError, RgbaIcon};
use crate::schema::AnchorSourceType;

/// OneDrive / Cloud Files placeholder attributes that must NEVER be hydrated during icon scans.
const FILE_ATTRIBUTE_OFFLINE_FLAG: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG: u32 = 0x0040_0000;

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

struct OwnedGdiObj(HGDIOBJ);

impl OwnedGdiObj {
    fn from_bitmap(hbm: HBITMAP) -> Self {
        Self(HGDIOBJ(hbm.0))
    }

    fn as_bitmap(&self) -> HBITMAP {
        HBITMAP(self.0 .0)
    }
}

impl Drop for OwnedGdiObj {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

struct OwnedDc(HDC);

impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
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

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Convert local paths `>= 248` UTF-16 code units to extended-length `\\?\` syntax so Win32
/// filesystem APIs (`GetFileAttributesW`, `metadata`) handle long paths (`>260` chars) cleanly.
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

fn get_file_attributes_safe(path_str: &str) -> u32 {
    let wide = to_extended_wide_null(path_str);
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) }
}

/// Detect OneDrive / Cloud Files online-only placeholders (`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`
/// or `FILE_ATTRIBUTE_OFFLINE` or `FILE_ATTRIBUTE_RECALL_ON_OPEN`).
pub fn is_cloud_placeholder(path_str: &str) -> bool {
    let attrs = get_file_attributes_safe(path_str);
    if attrs == INVALID_FILE_ATTRIBUTES {
        return false;
    }
    (attrs
        & (FILE_ATTRIBUTE_OFFLINE_FLAG
            | FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG))
        != 0
}

fn get_known_folder_path(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let pwstr: PWSTR = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let _guard = CoTaskMemGuard(pwstr.0 as *mut c_void);
        pwstr.to_string().ok().map(PathBuf::from)
    }
}

/// Return both user Desktop (OneDrive-safe) and Public Desktop directories if they exist.
pub fn desktop_watch_dirs() -> Result<Vec<PathBuf>, PlatformError> {
    let mut dirs = Vec::new();
    if let Some(user_desktop) = get_known_folder_path(&FOLDERID_Desktop) {
        if user_desktop.is_dir() {
            dirs.push(user_desktop);
        }
    }
    if let Some(public_desktop) = get_known_folder_path(&FOLDERID_PublicDesktop) {
        if public_desktop.is_dir() && !dirs.iter().any(|d| same_path_ci(d, &public_desktop)) {
            dirs.push(public_desktop);
        }
    }
    Ok(dirs)
}

fn same_path_ci(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Read-only scan of native user Desktop + Public Desktop.
pub fn scan_desktop_entries() -> Result<Vec<DesktopEntry>, PlatformError> {
    let mut entries = Vec::new();
    let missing = || PlatformError::new("DESKTOP_UNAVAILABLE", "无法获取桌面目录，保留上次布局");
    let user = get_known_folder_path(&FOLDERID_Desktop).ok_or_else(missing)?;
    let public = get_known_folder_path(&FOLDERID_PublicDesktop).ok_or_else(missing)?;
    scan_single_dir(&user, false, &mut entries)?;
    if !same_path_ci(&user, &public) {
        scan_single_dir(&public, true, &mut entries)?;
    }

    // Deterministic sort by label (case-insensitive)
    entries.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    Ok(entries)
}

fn scan_single_dir(dir: &Path, is_public: bool, out: &mut Vec<DesktopEntry>) -> Result<(), PlatformError> {
    let fail = |e: std::io::Error| PlatformError::new("DESKTOP_INCOMPLETE", e.to_string());
    for entry in std::fs::read_dir(dir).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        let lower = file_name.to_lowercase();
        if lower == "desktop.ini" || lower == "thumbs.db" || lower.ends_with(".tmp") {
            continue;
        }

        // Ignore hidden or system files (handles >260 char long paths safely)
        let simplified = dunce::simplified(&path).to_path_buf();
        let path_str = simplified.to_string_lossy().to_string();
        let attrs = get_file_attributes_safe(&path_str);
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(fail(std::io::Error::last_os_error()));
        }
        if (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0 {
            continue;
        }

        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
        let (label, source_type) = classify_entry(&simplified, file_name, is_dir);

        out.push(DesktopEntry {
            label,
            path: path_str,
            source_type,
            is_public,
        });
    }
    Ok(())
}

#[test]
fn inaccessible_directory_is_not_a_successful_empty_snapshot() {
    let missing = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    assert!(scan_single_dir(&missing, false, &mut Vec::new()).is_err());
}

fn classify_entry(path: &Path, file_name: &str, is_dir: bool) -> (String, AnchorSourceType) {
    if is_dir {
        return (file_name.to_string(), AnchorSourceType::Folder);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "lnk" => (
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name)
                .to_string(),
            AnchorSourceType::Shortcut,
        ),
        "url" => (
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name)
                .to_string(),
            AnchorSourceType::Url,
        ),
        "exe" | "appref-ms" | "bat" | "cmd" | "msi" => (
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name)
                .to_string(),
            AnchorSourceType::App,
        ),
        _ => (file_name.to_string(), AnchorSourceType::File),
    }
}

// Shell icon handlers can keep DLLs, GDI objects and several MiB of private memory
// alive until process exit. Use one short-lived copy of the host per cold batch.
// Callers still use ensure_icon_cached afterwards, including on any worker failure.
pub fn warm_icons<'a>(paths: impl Iterator<Item = &'a str>, size_px: u32) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let dir = icon_cache_dir();
    let missing: Vec<_> = paths
        .filter(|path| {
            let key = compute_icon_cache_key(path, size_px);
            !dir.join(format!("{key}.png")).is_file()
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Ok(mut child) = Command::new(exe)
        .arg("--cache-icons")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(Stdio::piped())
        .spawn()
    else {
        return;
    };
    // Send paths through an anonymous pipe, never the command line or a temp file.
    if let Some(stdin) = child.stdin.take() {
        let _ = serde_json::to_writer(std::io::BufWriter::new(stdin), &(size_px, missing));
    }
    let _ = child.wait();
}

pub fn run_cache_worker() {
    let request: Result<(u32, Vec<String>), _> = serde_json::from_reader(std::io::stdin().lock());
    if let Ok((size_px, paths)) = request {
        // Initialize Shell known folders in the same order as a normal desktop scan.
        // Without this step even 64x64 icons can differ on a scaled desktop.
        let _ = desktop_watch_dirs();
        for path in paths {
            let _ = ensure_icon_cached(&path, size_px);
        }
    }
}

/// Extract & cache a compact straight-RGBA PNG icon for `path` (default 64x64).
/// Returns the cache key (SHA-256 hex digest incorporating `size_px`) used with
/// `orbiticon://` / `http://orbiticon.localhost/<key>.png`.
pub fn ensure_icon_cached(path: &str, size_px: u32) -> Result<String, PlatformError> {
    let clean_path = dunce::simplified(Path::new(path))
        .to_string_lossy()
        .to_string();
    let clamped_size = size_px.clamp(32, 256);

    let key = compute_icon_cache_key(&clean_path, clamped_size);
    let cache_path = icon_cache_dir().join(format!("{key}.png"));
    if cache_path.is_file() {
        return Ok(key);
    }

    let mut rgba = extract_shell_icon_rgba(&clean_path, clamped_size)?;
    if rgba.width > clamped_size || rgba.height > clamped_size {
        if let Some(img) = RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels.clone()) {
            let resized =
                image::imageops::resize(&img, clamped_size, clamped_size, FilterType::Lanczos3);
            rgba = RgbaIcon {
                width: clamped_size,
                height: clamped_size,
                pixels: resized.into_raw(),
            };
        }
    }

    let mut png_bytes: Vec<u8> = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            &rgba.pixels,
            rgba.width,
            rgba.height,
            ColorType::Rgba8.into(),
        )
        .map_err(|e| PlatformError::new("PNG_ENCODE", format!("PNG encode failed: {e}")))?;

    write_file_atomic(&cache_path, &png_bytes)
        .map_err(|e| PlatformError::new("ICON_CACHE_WRITE", e.to_string()))?;

    Ok(key)
}

fn compute_icon_cache_key(path: &str, size_px: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_lowercase().as_bytes());
    hasher.update(b":");
    hasher.update(size_px.to_le_bytes());
    let ext_path = to_extended_path_str(path);
    // Use symlink_metadata (never opens file content or hydrates OneDrive cloud placeholders)
    if let Ok(meta) = std::fs::symlink_metadata(&ext_path) {
        hasher.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified() {
            if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                hasher.update(dur.as_secs().to_le_bytes());
            }
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Resolve `.lnk` target path without invoking `IShellLinkW::Resolve` (zero UI dialogs)
/// and without ever hydrating OneDrive cloud-only placeholders.
fn try_resolve_lnk_target_no_ui(lnk_path: &str) -> Option<String> {
    if !lnk_path.to_lowercase().ends_with(".lnk") {
        return None;
    }
    // Never open a cloud-only placeholder `.lnk` via IPersistFile::Load (would trigger OneDrive download!)
    if is_cloud_placeholder(lnk_path) {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let wide = to_wide_null(lnk_path);
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

        // Check if the shortcut specifies a custom icon location; if so, keep the .lnk itself
        // so ShellItemImageFactory renders the custom icon!
        let mut icon_buf = vec![0u16; 1024];
        let mut icon_idx: i32 = 0;
        if link.GetIconLocation(&mut icon_buf, &mut icon_idx).is_ok() {
            let icon_len = icon_buf.iter().position(|&c| c == 0).unwrap_or(0);
            if icon_len > 0 {
                return None;
            }
        }

        let mut target_buf = vec![0u16; 4096];
        let mut find_data = WIN32_FIND_DATAW::default();
        if link
            .GetPath(&mut target_buf, &mut find_data, SLGP_RAWPATH.0 as u32)
            .is_ok()
        {
            let len = target_buf.iter().position(|&c| c == 0).unwrap_or(0);
            if len > 0 {
                let target = String::from_utf16_lossy(&target_buf[..len]);
                let ext_target = to_extended_path_str(&target);
                if get_file_attributes_safe(&ext_target) != INVALID_FILE_ATTRIBUTES
                    && !is_cloud_placeholder(&target)
                {
                    return Some(target);
                }
            }
        }
    }
    None
}

fn extract_shell_icon_rgba(path: &str, size_px: u32) -> Result<RgbaIcon, PlatformError> {
    let _com = ComStaGuard::init();

    let cloud_only = is_cloud_placeholder(path);

    // Try resolved target first for clean high-DPI icons without shortcut overlay arrows,
    // falling back to the original path if target extraction fails.
    let candidate_paths: Vec<String> = if cloud_only {
        vec![path.to_string()]
    } else {
        match try_resolve_lnk_target_no_ui(path) {
            Some(target) => vec![target, path.to_string()],
            None => vec![path.to_string()],
        }
    };

    let mut last_err = PlatformError::new("ICON_EXTRACT", "No icon could be extracted");
    for candidate in &candidate_paths {
        let is_cloud = cloud_only || is_cloud_placeholder(candidate);
        match extract_hbitmap_from_shell_item(candidate, size_px, is_cloud) {
            Ok(owned_bmp) => {
                if let Ok(icon) = hbitmap_to_straight_rgba(owned_bmp.as_bitmap()) {
                    return Ok(icon);
                }
            }
            Err(e) => last_err = e,
        }
    }

    // Safe non-hydrating fallback for OneDrive cloud placeholders & long (>260 char) paths:
    // queries the associated shell icon strictly from file extension/attributes without touching content!
    if let Ok(icon) = extract_icon_by_attributes_no_hydrate(path) {
        return Ok(icon);
    }

    Err(last_err)
}

fn extract_hbitmap_from_shell_item(
    path: &str,
    size_px: u32,
    in_cache_only: bool,
) -> Result<OwnedGdiObj, PlatformError> {
    let wide = to_wide_null(path);
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(|e| {
                PlatformError::new("SHELL_ITEM_CREATE", format!("{path}: {e}"))
            })?;

        let size = SIZE {
            cx: size_px as i32,
            cy: size_px as i32,
        };
        let mut flags = SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT;
        if in_cache_only {
            // Prevents OneDrive Files On-Demand from downloading cloud-only files!
            flags |= SIIGBF_INCACHEONLY;
        }
        let hbitmap = factory
            .GetImage(size, flags)
            .map_err(|e| PlatformError::new("SHELL_GET_IMAGE", format!("{path}: {e}")))?;
        Ok(OwnedGdiObj::from_bitmap(hbitmap))
    }
}

/// Non-hydrating shell icon fallback using `SHGetFileInfoW(SHGFI_USEFILEATTRIBUTES)`.
/// Works for OneDrive online-only placeholders and paths exceeding `MAX_PATH` (260 chars).
fn extract_icon_by_attributes_no_hydrate(path: &str) -> Result<RgbaIcon, PlatformError> {
    let attrs = get_file_attributes_safe(path);
    let is_dir =
        attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    let file_attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };

    // Pass just the filename (or extension) with SHGFI_USEFILEATTRIBUTES so >260-char paths also work!
    let probe_name = if is_dir {
        "folder".to_string()
    } else {
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("file")
            .to_string()
    };
    let wide = to_wide_null(&probe_name);

    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let ret = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(file_attrs.0),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        );
        if ret == 0 || shfi.hIcon.is_invalid() {
            return Err(PlatformError::new(
                "SHGETFILEINFO_FALLBACK",
                "Attribute-only icon fallback failed",
            ));
        }
        let icon_guard = OwnedIcon(shfi.hIcon);
        let mut info = ICONINFO::default();
        if GetIconInfo(icon_guard.0, &mut info).is_err() {
            return Err(PlatformError::new("GET_ICON_INFO", "GetIconInfo failed"));
        }
        let color_guard = OwnedGdiObj::from_bitmap(info.hbmColor);
        let _mask_guard = OwnedGdiObj::from_bitmap(info.hbmMask);

        if color_guard.as_bitmap().is_invalid() {
            return Err(PlatformError::new("ICON_NO_COLOR_BMP", "No color bitmap"));
        }
        hbitmap_to_straight_rgba(color_guard.as_bitmap())
    }
}

/// Convert a 32-bit BGRA `HBITMAP` (premultiplied alpha) to straight RGBA8 pixels.
fn hbitmap_to_straight_rgba(hbitmap: HBITMAP) -> Result<RgbaIcon, PlatformError> {
    unsafe {
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return Err(PlatformError::new("HBITMAP_INFO", "Invalid icon HBITMAP"));
        }

        let width = bm.bmWidth as u32;
        let height = bm.bmHeight as u32;

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let hdc_guard = OwnedDc(CreateCompatibleDC(None));
        if hdc_guard.0.is_invalid() {
            return Err(PlatformError::new("GDI_DC", "CreateCompatibleDC failed"));
        }

        let scanlines = GetDIBits(
            hdc_guard.0,
            hbitmap,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        if scanlines == 0 {
            return Err(PlatformError::new("GDI_DIBITS", "GetDIBits failed"));
        }

        // Detect legacy 24-bit icons where Windows leaves alpha == 0 across all pixels
        let any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
        let mut rgba = Vec::with_capacity(bgra.len());

        for px in bgra.chunks_exact(4) {
            let b = px[0];
            let g = px[1];
            let r = px[2];
            let a = px[3];

            if !any_alpha {
                // Legacy opaque bitmap with zeroed alpha byte
                let alpha = if r == 0 && g == 0 && b == 0 { 0 } else { 255 };
                rgba.extend_from_slice(&[r, g, b, alpha]);
            } else if a == 0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            } else {
                // Un-premultiply premultiplied BGRA -> straight RGBA:
                // rgb = (rgb * 255 + a / 2) / a
                let a32 = a as u32;
                let half = a32 / 2;
                let ur = (((r as u32) * 255 + half) / a32).min(255) as u8;
                let ug = (((g as u32) * 255 + half) / a32).min(255) as u8;
                let ub = (((b as u32) * 255 + half) / a32).min(255) as u8;
                rgba.extend_from_slice(&[ur, ug, ub, a]);
            }
        }

        Ok(RgbaIcon {
            width,
            height,
            pixels: rgba,
        })
    }
}

/// Launch a file, shortcut, folder, or URL via `ShellExecuteW("open", ...)`.
pub fn launch_item(path: &str, args: Option<&str>) -> Result<(), PlatformError> {
    let is_web_url = path.starts_with("http://") || path.starts_with("https://");
    let clean_path = if is_web_url {
        path.to_string()
    } else {
        dunce::simplified(Path::new(path))
            .to_string_lossy()
            .to_string()
    };

    let cloud_placeholder = !is_web_url && is_cloud_placeholder(&clean_path);
    let file_label = Path::new(&clean_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&clean_path);

    let wide_file = to_wide_null(&clean_path);
    let wide_args = args.map(to_wide_null);
    let args_ptr = wide_args
        .as_ref()
        .map(|v| PCWSTR(v.as_ptr()))
        .unwrap_or(PCWSTR::null());

    // Set working directory to parent folder for local files/shortcuts
    let parent_dir = Path::new(&clean_path)
        .parent()
        .filter(|p| p.is_dir())
        .map(|p| to_wide_null(&p.to_string_lossy()));
    let dir_ptr = parent_dir
        .as_ref()
        .map(|v| PCWSTR(v.as_ptr()))
        .unwrap_or(PCWSTR::null());

    unsafe {
        let hinst = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide_file.as_ptr()),
            args_ptr,
            dir_ptr,
            SW_SHOWNORMAL,
        );
        // ShellExecuteW returns an HINSTANCE > 32 on success
        let code = hinst.0 as isize;
        if code <= 32 {
            let friendly = if cloud_placeholder {
                format!("OneDrive 云端占位文件「{file_label}」当前离线不可用，请先联网或开启 OneDrive 同步（错误码 {code}）")
            } else {
                match code {
                    2 | 3 => format!("找不到目标文件或路径「{file_label}」（可能已移动或删除）"),
                    5 => format!("权限不足，无法打开「{file_label}」"),
                    31 => format!("系统未关联可打开「{file_label}」的默认应用"),
                    _ => format!("无法启动「{file_label}」（系统返回码 {code}）"),
                }
            };
            return Err(PlatformError::new("SHELL_EXECUTE", friendly));
        }
    }
    Ok(())
}
