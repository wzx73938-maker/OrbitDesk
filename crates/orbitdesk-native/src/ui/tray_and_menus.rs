//! Native Win32 System Tray (`Shell_NotifyIconW`) + Native Popup Menus (`CreatePopupMenu` /
//! `TrackPopupMenuEx`) + On-Demand `orbitdesk-settings.exe` Launcher.
//!
//! ZERO WebView2 / ZERO Tauri dependency! Programmatically generates a crisp 32x32 golden-ring
//! `HICON` via `CreateIconIndirect` so external `.ico` path failures are impossible.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    MessageBoxW, PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, HMENU, ICONINFO,
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MF_CHECKED, MF_DISABLED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_APP_TRAY_CALLBACK: u32 = WM_APP + 101;
/// Shell notification sent via `lparam` when the user clicks a tray balloon toast (`WM_USER + 5`).
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const TRAY_ICON_UID: u32 = 0x4F52_4201;

// Tray menu command IDs
const CMD_TRAY_PAUSE: u32 = 1001;
const CMD_TRAY_EDIT_MODE: u32 = 1002;
const CMD_TRAY_AUTO_CLASSIFY: u32 = 1003;
const CMD_TRAY_TOGGLE_ICONS: u32 = 1004;
const CMD_TRAY_SYNC_DESKTOP: u32 = 1005;
const CMD_TRAY_OPEN_SETTINGS: u32 = 1006;
const CMD_TRAY_EXIT: u32 = 1007;

// Black Hole context menu command IDs
const CMD_BH_RESTORE_RECENT: u32 = 2001;
const CMD_BH_OPEN_TRASH: u32 = 2002;
const CMD_BH_EMPTY_TRASH: u32 = 2003;
const CMD_BH_EDIT_MODE: u32 = 2004;
const CMD_BH_PAUSE: u32 = 2005;
const CMD_BH_OPEN_SETTINGS: u32 = 2006;

// Shortcut item context menu command IDs
const CMD_ITEM_OPEN: u32 = 3001;
const CMD_ITEM_TOGGLE_PIN: u32 = 3002;
const CMD_ITEM_AUTO_CLASSIFY: u32 = 3003;
const CMD_ITEM_EDIT_MODE: u32 = 3004;
const CMD_ITEM_OPEN_SETTINGS: u32 = 3005;
const CMD_ITEM_MOVE_BASE: u32 = 3100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayMenuAction {
    TogglePause,
    ToggleEditMode,
    AutoClassify,
    ToggleNativeIcons,
    SyncDesktop,
    OpenSettings,
    ExitAndRestore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlackHoleMenuAction {
    RestoreRecent,
    OpenTrashFolder,
    EmptyTrash,
    ToggleEditMode,
    TogglePause,
    OpenSettings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemMenuAction {
    Open,
    TogglePin,
    MoveToAnchor(String),
    AutoClassify,
    ToggleEditMode,
    OpenSettings,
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

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Copy UTF-8 string into a fixed-size Win32 UTF-16 buffer with NUL terminator,
/// safely avoiding splitting UTF-16 surrogate pairs (e.g. Emoji filenames).
fn write_wide_truncated(dst: &mut [u16], text: &str) {
    dst.fill(0);
    if dst.len() <= 1 {
        return;
    }
    let max_units = dst.len() - 1;
    let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    let mut copy_len = wide.len().min(max_units);
    // Avoid trailing unpaired high surrogate (0xD800..=0xDBFF)
    if copy_len > 0 && (0xD800..=0xDBFF).contains(&wide[copy_len - 1]) {
        copy_len -= 1;
    }
    dst[..copy_len].copy_from_slice(&wide[..copy_len]);
    dst[copy_len] = 0;
}

/// Manages the native Windows system tray icon (`Shell_NotifyIconW`) with a programmatically
/// generated crisp 32x32 golden-ring `HICON`.
pub struct SystemTrayIcon {
    hwnd: HWND,
    hicon: HICON,
    added: bool,
}

impl SystemTrayIcon {
    pub fn create(hwnd: HWND) -> Self {
        let hicon = create_golden_ring_hicon();
        let mut tray = Self {
            hwnd,
            hicon,
            added: false,
        };
        tray.add_to_shell();
        tray
    }

    /// Add (or re-add after Explorer `TaskbarCreated`) the tray icon.
    pub fn add_to_shell(&mut self) {
        if self.hwnd.is_invalid() || self.hicon.is_invalid() {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY_CALLBACK,
            hIcon: self.hicon,
            ..Default::default()
        };

        write_wide_truncated(&mut nid.szTip, "OrbitDesk — 物理交互桌面引力空间");

        unsafe {
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
    }

    /// Recreate the system tray icon cleanly after Explorer restarts (`TaskbarCreated`).
    pub fn recreate(&mut self, hwnd: HWND) {
        self.hwnd = hwnd;
        self.added = false;
        if self.hicon.is_invalid() {
            self.hicon = create_golden_ring_hicon();
        }
        self.add_to_shell();
    }

    /// Display a friendly Windows tray balloon / toast notification (`NIF_INFO`).
    pub fn show_balloon(&mut self, title: &str, message: &str) {
        self.show_balloon_with_level(title, message, false);
    }

    /// Display a friendly Windows tray warning notification (`NIF_INFO | NIIF_WARNING`).
    pub fn show_balloon_warning(&mut self, title: &str, message: &str) {
        self.show_balloon_with_level(title, message, true);
    }

    fn show_balloon_with_level(&mut self, title: &str, message: &str, is_warning: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        if !self.added {
            self.add_to_shell();
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_UID,
            uFlags: NIF_INFO,
            dwInfoFlags: if is_warning { NIIF_WARNING } else { NIIF_INFO },
            ..Default::default()
        };
        write_wide_truncated(&mut nid.szInfoTitle, title);
        write_wide_truncated(&mut nid.szInfo, message);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove_from_shell(&mut self) {
        if !self.added || self.hwnd.is_invalid() {
            return;
        }
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_UID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }
}

impl Drop for SystemTrayIcon {
    fn drop(&mut self) {
        self.remove_from_shell();
        unsafe {
            if !self.hicon.is_invalid() {
                let _ = DestroyIcon(self.hicon);
            }
        }
    }
}

/// Programmatically synthesize a crisp 32x32 golden-ring cosmic OrbitDesk `HICON` via
/// `CreateIconIndirect` (zero external `.ico` path dependencies).
fn create_golden_ring_hicon() -> HICON {
    const SIZE: i32 = 32;
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE, // Top-down BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm_color_raw) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HICON::default();
        };
        let hbm_color = OwnedGdiObj::from_bitmap(hbm_color_raw);
        if hbm_color.as_bitmap().is_invalid() || bits.is_null() {
            return HICON::default();
        }

        let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (SIZE * SIZE * 4) as usize);
        let cx = 15.5_f32;
        let cy = 15.5_f32;

        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let r = (dx * dx + dy * dy).sqrt();

                // Dark obsidian core (r < 7.2) + golden accretion ring (r in 7.2..13.8) + soft aura
                let (mut rr, mut gg, mut bb, mut aa) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);

                if r <= 15.2 {
                    // Outer dark disc backing for crisp contrast on light/dark taskbars
                    let disc_alpha = ((15.0 - r) * 1.4).clamp(0.0, 1.0);
                    rr = 14.0;
                    gg = 17.0;
                    bb = 30.0;
                    aa = disc_alpha * 0.96;

                    // Accretion golden ring peaking around r = 10.6
                    let ring_dist = (r - 10.6).abs();
                    let ring_glow = (-ring_dist * ring_dist / 4.2).exp();
                    // Slight diagonal highlight for 3D depth
                    let angle_boost = 0.85 + 0.25 * ((-dx - dy) / (r.max(1.0) * 1.414));
                    let ring_i = (ring_glow * angle_boost).clamp(0.0, 1.0);

                    rr = rr * (1.0 - ring_i) + 255.0 * ring_i;
                    gg = gg * (1.0 - ring_i) + (190.0 + 48.0 * ring_glow) * ring_i;
                    bb = bb * (1.0 - ring_i) + (68.0 + 95.0 * ring_glow * ring_glow) * ring_i;
                    aa = aa.max(ring_i);

                    // Event horizon pure black core (r < 6.4)
                    if r < 6.8 {
                        let core_t = ((6.8 - r) * 1.6).clamp(0.0, 1.0);
                        rr *= 1.0 - core_t * 0.92;
                        gg *= 1.0 - core_t * 0.92;
                        bb *= 1.0 - core_t * 0.86;
                    }

                    // Tiny orbital star dot at upper-right
                    let sdx = dx - 8.2;
                    let sdy = dy + 7.4;
                    let sr = (sdx * sdx + sdy * sdy).sqrt();
                    if sr < 2.6 {
                        let star = (1.0 - sr / 2.6).powi(2);
                        rr = (rr + 255.0 * star).min(255.0);
                        gg = (gg + 246.0 * star).min(255.0);
                        bb = (bb + 210.0 * star).min(255.0);
                        aa = aa.max(star);
                    }
                }

                let idx = ((y * SIZE + x) * 4) as usize;
                let a8 = (aa.clamp(0.0, 1.0) * 255.0).round() as u8;
                // BGRA format for Windows icon DIB
                buf[idx] = bb.clamp(0.0, 255.0).round() as u8;
                buf[idx + 1] = gg.clamp(0.0, 255.0).round() as u8;
                buf[idx + 2] = rr.clamp(0.0, 255.0).round() as u8;
                buf[idx + 3] = a8;
            }
        }

        // All-zero 1-bit mask bitmap (alpha channel of hbm_color controls transparency)
        let mask_bytes = [0u8; (SIZE as usize * SIZE as usize) / 8];
        let hbm_mask = OwnedGdiObj::from_bitmap(CreateBitmap(
            SIZE,
            SIZE,
            1,
            1,
            Some(mask_bytes.as_ptr() as *const _),
        ));

        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask.as_bitmap(),
            hbmColor: hbm_color.as_bitmap(),
        };
        CreateIconIndirect(&info).unwrap_or_default()
    }
}

/// Spawn sibling `orbitdesk-settings.exe` on demand (zero background WebView2 cost when closed!).
pub fn spawn_settings_center() {
    let Some(path) = locate_settings_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(path);
    // Avoid CREATE_NO_WINDOW because orbitdesk-settings.exe is a GUI application!
    let _ = cmd.spawn();
}

fn locate_settings_exe() -> Option<PathBuf> {
    let exe_name = "orbitdesk-settings.exe";
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            // 1. Sibling binary in production / release layout
            candidates.push(dir.join(exe_name));

            // 2. Walk up ancestors looking for `src-tauri/target/release/orbitdesk-settings.exe`
            for ancestor in dir.ancestors().take(6) {
                candidates.push(
                    ancestor
                        .join("src-tauri")
                        .join("target")
                        .join("release")
                        .join(exe_name),
                );
                candidates.push(
                    ancestor
                        .join("src-tauri")
                        .join("target")
                        .join("debug")
                        .join(exe_name),
                );
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("src-tauri").join("target").join("release").join(exe_name));
        candidates.push(cwd.join(exe_name));
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn append_str_item(menu: HMENU, id: u32, label: &str, checked: bool, disabled: bool) {
    let wide = to_wide_null(label);
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    } else {
        flags |= MF_UNCHECKED;
    }
    if disabled {
        flags |= MF_DISABLED | MF_GRAYED;
    }
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr()));
    }
}

fn append_separator(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

fn track_popup_at_cursor(hwnd: HWND, menu: HMENU) -> u32 {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        cmd.0 as u32
    }
}

/// Show native Win32 System Tray right-click menu.
pub fn show_tray_popup_menu(
    hwnd: HWND,
    paused: bool,
    edit_mode: bool,
    native_icons_hidden: bool,
) -> Option<TrayMenuAction> {
    unsafe {
        let Ok(menu_raw) = CreatePopupMenu() else {
            return None;
        };
        let menu = OwnedMenu(menu_raw);

        append_str_item(
            menu.0,
            CMD_TRAY_PAUSE,
            "暂停接管 / 显露原生桌面 (Ctrl+Alt+Shift+D)",
            paused,
            false,
        );
        append_str_item(
            menu.0,
            CMD_TRAY_EDIT_MODE,
            "空间编辑模式 (Alt+Shift+E)",
            edit_mode,
            false,
        );
        append_str_item(menu.0, CMD_TRAY_AUTO_CLASSIFY, "一键智能分类桌面", false, false);
        append_str_item(
            menu.0,
            CMD_TRAY_TOGGLE_ICONS,
            "隐藏/恢复原生桌面图标",
            native_icons_hidden,
            false,
        );
        append_str_item(menu.0, CMD_TRAY_SYNC_DESKTOP, "立即同步桌面快捷方式", false, false);
        append_separator(menu.0);
        append_str_item(menu.0, CMD_TRAY_OPEN_SETTINGS, "打开控制中心", false, false);
        append_separator(menu.0);
        append_str_item(menu.0, CMD_TRAY_EXIT, "退出并恢复原生桌面", false, false);

        let cmd = track_popup_at_cursor(hwnd, menu.0);

        match cmd {
            CMD_TRAY_PAUSE => Some(TrayMenuAction::TogglePause),
            CMD_TRAY_EDIT_MODE => Some(TrayMenuAction::ToggleEditMode),
            CMD_TRAY_AUTO_CLASSIFY => Some(TrayMenuAction::AutoClassify),
            CMD_TRAY_TOGGLE_ICONS => Some(TrayMenuAction::ToggleNativeIcons),
            CMD_TRAY_SYNC_DESKTOP => Some(TrayMenuAction::SyncDesktop),
            CMD_TRAY_OPEN_SETTINGS => Some(TrayMenuAction::OpenSettings),
            CMD_TRAY_EXIT => Some(TrayMenuAction::ExitAndRestore),
            _ => None,
        }
    }
}

/// Show native Win32 Black Hole right-click popup menu.
pub fn show_blackhole_popup_menu(
    hwnd: HWND,
    trash_item_count: u64,
    edit_mode: bool,
    paused: bool,
) -> Option<BlackHoleMenuAction> {
    unsafe {
        let Ok(menu_raw) = CreatePopupMenu() else {
            return None;
        };
        let menu = OwnedMenu(menu_raw);

        let header = format!("回收站 · {trash_item_count} 项");
        append_str_item(menu.0, 0, &header, false, true);
        append_str_item(menu.0, CMD_BH_RESTORE_RECENT, "白洞还原最近文件", false, false);
        append_str_item(menu.0, CMD_BH_OPEN_TRASH, "打开系统回收站", false, false);
        append_str_item(menu.0, CMD_BH_EMPTY_TRASH, "清空回收站", false, false);
        append_separator(menu.0);
        append_str_item(
            menu.0,
            CMD_BH_EDIT_MODE,
            "空间编辑模式 (Alt+Shift+E)",
            edit_mode,
            false,
        );
        append_str_item(menu.0, CMD_BH_PAUSE, "暂停接管 / 显露原生桌面", paused, false);
        append_str_item(menu.0, CMD_BH_OPEN_SETTINGS, "打开控制中心", false, false);

        let cmd = track_popup_at_cursor(hwnd, menu.0);

        match cmd {
            CMD_BH_RESTORE_RECENT => Some(BlackHoleMenuAction::RestoreRecent),
            CMD_BH_OPEN_TRASH => Some(BlackHoleMenuAction::OpenTrashFolder),
            CMD_BH_EMPTY_TRASH => Some(BlackHoleMenuAction::EmptyTrash),
            CMD_BH_EDIT_MODE => Some(BlackHoleMenuAction::ToggleEditMode),
            CMD_BH_PAUSE => Some(BlackHoleMenuAction::TogglePause),
            CMD_BH_OPEN_SETTINGS => Some(BlackHoleMenuAction::OpenSettings),
            _ => None,
        }
    }
}

/// Show native Win32 Shortcut Item right-click popup menu (with dynamic `"移至其他挂件"` submenu).
pub fn show_item_popup_menu(
    hwnd: HWND,
    is_pinned: bool,
    other_anchors: &[(String, String)], // Vec<(anchor_id, anchor_name)>
    edit_mode: bool,
) -> Option<ItemMenuAction> {
    unsafe {
        let Ok(menu_raw) = CreatePopupMenu() else {
            return None;
        };
        let menu = OwnedMenu(menu_raw);

        append_str_item(menu.0, CMD_ITEM_OPEN, "打开", false, false);
        let pin_label = if is_pinned {
            "取消置顶 (Pin)"
        } else {
            "置顶 (Pin)"
        };
        append_str_item(menu.0, CMD_ITEM_TOGGLE_PIN, pin_label, is_pinned, false);

        // Submenu: 移至其他挂件 (ownership transfers to parent `menu` ONLY if AppendMenuW succeeds)
        if let Ok(sub_raw) = CreatePopupMenu() {
            let sub = OwnedMenu(sub_raw);
            if other_anchors.is_empty() {
                append_str_item(sub.0, 0, "(暂无其他挂件)", false, true);
            } else {
                for (idx, (_id, name)) in other_anchors.iter().enumerate() {
                    let sub_id = CMD_ITEM_MOVE_BASE + idx as u32;
                    append_str_item(sub.0, sub_id, name, false, false);
                }
            }
            let sub_title = to_wide_null("移至其他挂件");
            if AppendMenuW(
                menu.0,
                MF_POPUP,
                sub.0 .0 as usize,
                PCWSTR(sub_title.as_ptr()),
            )
            .is_ok()
            {
                // Parent `menu` now owns `sub` and destroys it automatically when `menu` drops
                std::mem::forget(sub);
            }
        }

        append_separator(menu.0);
        append_str_item(menu.0, CMD_ITEM_AUTO_CLASSIFY, "一键智能分类桌面", false, false);
        append_str_item(
            menu.0,
            CMD_ITEM_EDIT_MODE,
            "空间编辑模式 (Alt+Shift+E)",
            edit_mode,
            false,
        );
        append_str_item(menu.0, CMD_ITEM_OPEN_SETTINGS, "打开控制中心", false, false);

        let cmd = track_popup_at_cursor(hwnd, menu.0);

        match cmd {
            CMD_ITEM_OPEN => Some(ItemMenuAction::Open),
            CMD_ITEM_TOGGLE_PIN => Some(ItemMenuAction::TogglePin),
            CMD_ITEM_AUTO_CLASSIFY => Some(ItemMenuAction::AutoClassify),
            CMD_ITEM_EDIT_MODE => Some(ItemMenuAction::ToggleEditMode),
            CMD_ITEM_OPEN_SETTINGS => Some(ItemMenuAction::OpenSettings),
            id if id >= CMD_ITEM_MOVE_BASE => {
                let idx = (id - CMD_ITEM_MOVE_BASE) as usize;
                other_anchors
                    .get(idx)
                    .map(|(aid, _)| ItemMenuAction::MoveToAnchor(aid.clone()))
            }
            _ => None,
        }
    }
}

/// Native confirmation dialog before emptying the OS Recycle Bin.
pub fn confirm_empty_trash(hwnd: HWND, item_count: u64) -> bool {
    let body = if item_count > 0 {
        format!("确定要清空所有驱动器的系统回收站（包括其他应用删除的项目）中的 {item_count} 个项目吗？此操作无法撤销。")
    } else {
        "确定要清空所有驱动器的系统回收站（包括其他应用删除的项目）吗？此操作无法撤销。".to_string()
    };
    let title = "清空回收站确认 — OrbitDesk";
    let wide_body = to_wide_null(&body);
    let wide_title = to_wide_null(title);

    unsafe {
        let res = MessageBoxW(
            hwnd,
            PCWSTR(wide_body.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        );
        res == IDYES
    }
}
