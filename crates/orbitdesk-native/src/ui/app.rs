//! Pure-Rust Native Win32 Desktop Host (`OrbitDesk Canvas` + `OrbitDesk Black Hole`).
//!
//! ZERO WebView2. ZERO DX12 driver DLLs. Strict 0-FPS idle sleep + <2 MB trimmed Working Set.
//! - PerMonitorV2 DPI + `OleInitialize` + `WS_POPUP | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`
//! - Native DWM click-through on all `alpha == 0` pixels (ZERO cursor polling!)
//! - Real COM `IDropTarget` on Black Hole for Explorer `CF_HDROP` -> 5-check safe `move_to_trash`
//! - Native `Shell_NotifyIconW` tray + native popup menus + on-demand `orbitdesk-settings.exe`
//! - Global hotkeys (`Ctrl+Alt+Shift+D` Boss Key, `Alt+Shift+E` Spatial Edit Mode)
//! - `Win+D` Z-order pinning + `TaskbarCreated` recovery + live Desktop & Config watchers

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Config as NotifyConfig, RecommendedWatcher, RecursiveMode, Watcher};
use tiny_skia::PixmapMut;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, TME_LEAVE, TRACKMOUSEEVENT,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, HWND_BOTTOM, IDC_ARROW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    PBT_APMSUSPEND, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER, WM_WINDOWPOSCHANGING,
    SPI_SETWORKAREA, WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::engine::{BlackHoleScene, DesktopScene, EditHudButton, HoverLabel, SceneAction};
use crate::logging;
use crate::platform::config_root_dir;
use crate::platform::windows::{monitors, power_monitor, single_instance, system_bar};
use crate::schema::{MonitorDescriptor, OrbitDeskConfig, SystemBarStyleMode};
use crate::state::AppState;
use crate::ui::layered_window::{
    clamp_windowpos_to_bottom, enable_per_monitor_v2_dpi, reassert_pinned_windows_above_desktop,
    register_pinned_hwnd, strip_dwm_frame, LayeredSurface, OleDropEvent, OleDropMode,
    OleDropRegistration, WinDForegroundHook,
};
use crate::ui::text_overlay::{PillStyle, TextOverlayRenderer};
use crate::ui::tray_and_menus::{
    confirm_empty_trash, show_blackhole_popup_menu, show_item_popup_menu, show_tray_popup_menu,
    spawn_settings_center, BlackHoleMenuAction, ItemMenuAction, SystemTrayIcon, TrayMenuAction,
    NIN_BALLOONUSERCLICK, WM_APP_TRAY_CALLBACK,
};

// Custom window messages
const WM_APP_RELOAD_CONFIG: u32 = WM_APP + 201;
const WM_APP_TRASH_DONE: u32 = WM_APP + 202;
const WM_APP_OLE_EVENT: u32 = WM_APP + 203;
const WM_APP_NOTIFY_BALLOON: u32 = WM_APP + 204;
const WM_APP_SHOW_WELCOME_OR_WAKE: u32 = single_instance::WM_APP_SHOW_WELCOME_OR_WAKE;
const WM_APP_CANVAS_OLE_EVENT: u32 = WM_APP + 206;
const WM_APP_WORK_AREA_CHANGED: u32 = WM_APP + 207;

// Timer IDs
const TIMER_CANVAS_ANIM: usize = 1;
const TIMER_BH_ANIM: usize = 2;
const TIMER_POWER_TICK: usize = 3;

// Global hotkey IDs
const HOTKEY_BOSS_KEY: i32 = 101;
const HOTKEY_EDIT_MODE: i32 = 102;

// Black hole physical sizing constants (clamped <= 340px for <4ms CPU analytic shader!)
const BH_CSS_SIZE: f64 = 280.0;
const BH_MIN_PHYS_PX: i32 = 180;
const BH_MAX_PHYS_PX: i32 = 340;

const OTHER_APP_SLEEP_DELAY: Duration = Duration::from_secs(3);
const DESKTOP_IDLE_SLEEP_DELAY: Duration = Duration::from_secs(8);

thread_local! {
    static HOST: RefCell<Option<Box<NativeDesktopHost>>> = const { RefCell::new(None) };
}

struct OleGuard(bool);

impl OleGuard {
    fn init() -> Self {
        let ok = unsafe { OleInitialize(None).is_ok() };
        Self(ok)
    }
}

impl Drop for OleGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                OleUninitialize();
            }
        }
    }
}

#[inline]
fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    let raw = lparam.0 as u32;
    let x = (raw & 0xFFFF) as i16 as i32;
    let y = ((raw >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

#[inline]
fn is_alt_pressed() -> bool {
    unsafe { (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 }
}

fn draw_hover_label_onto(
    text_overlay: &mut TextOverlayRenderer,
    pix: &mut PixmapMut<'_>,
    hl: &HoverLabel,
    dpr: f32,
) {
    let display = if hl.badge.is_empty() {
        hl.text.clone()
    } else {
        format!("{}  ·  {}", hl.text, hl.badge)
    };
    let style = PillStyle::hover_pill(hl.is_light, dpr);
    text_overlay.draw_glass_pill_label(
        pix,
        &display,
        hl.x * dpr,
        hl.y * dpr,
        13.0 * dpr,
        style,
    );
}

fn draw_edit_hud_labels_onto(
    text_overlay: &mut TextOverlayRenderer,
    pix: &mut PixmapMut<'_>,
    buttons: &[EditHudButton],
    dpr: f32,
    is_light: bool,
) {
    for btn in buttons {
        let color = if btn.id == "done" {
            [255, 255, 255, 255]
        } else if btn.active {
            if is_light {
                [20, 24, 34, 255]
            } else {
                [255, 244, 214, 255]
            }
        } else if is_light {
            [28, 32, 42, 245]
        } else {
            [238, 244, 255, 245]
        };

        text_overlay.draw_centered_text_in_rect(
            pix,
            &btn.label,
            btn.x * dpr,
            btn.y * dpr,
            btn.w * dpr,
            btn.h * dpr,
            12.5 * dpr,
            btn.active || btn.id == "done",
            color,
        );
    }
}

fn compute_blackhole_rect(config: &OrbitDeskConfig, primary: &MonitorDescriptor) -> (i32, i32, i32) {
    let scale = primary.scale_factor.max(1.0);
    let size = ((BH_CSS_SIZE * scale).round() as i32).clamp(BH_MIN_PHYS_PX, BH_MAX_PHYS_PX);
    let pos = &config.black_hole.position;

    let center_x = primary.work_x + (pos.x_ratio * primary.work_width as f64).round() as i32
        + (pos.offset_x * scale).round() as i32;
    let center_y = primary.work_y + (pos.y_ratio * primary.work_height as f64).round() as i32
        + (pos.offset_y * scale).round() as i32;

    let max_x = primary.work_x + (primary.work_width - size).max(0);
    let max_y = primary.work_y + (primary.work_height - size).max(0);
    let x = (center_x - size / 2).clamp(primary.work_x, max_x);
    let y = (center_y - size / 2).clamp(primary.work_y, max_y);
    (x, y, size)
}

struct BalloonNotice {
    title: String,
    message: String,
    is_warning: bool,
}

fn post_balloon_from_worker(
    queue: &Arc<Mutex<Vec<BalloonNotice>>>,
    canvas_hwnd_raw: isize,
    title: impl Into<String>,
    message: impl Into<String>,
    is_warning: bool,
) {
    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
    q.push(BalloonNotice {
        title: title.into(),
        message: message.into(),
        is_warning,
    });
    drop(q);
    unsafe {
        let _ = PostMessageW(
            HWND(canvas_hwnd_raw as *mut c_void),
            WM_APP_NOTIFY_BALLOON,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

struct NativeDesktopHost {
    state: Arc<AppState>,
    primary: MonitorDescriptor,
    taskbar_created_msg: u32,

    canvas_hwnd: HWND,
    bh_hwnd: HWND,

    // Direct-Into-DIB surfaces (ZERO separate tiny_skia::Pixmap allocations!)
    canvas_surface: LayeredSurface,
    bh_surface: LayeredSurface,
    text_overlay: TextOverlayRenderer,

    desktop_scene: DesktopScene,
    bh_scene: BlackHoleScene,
    canvas_x: i32,
    canvas_y: i32,
    canvas_w: i32,
    canvas_h: i32,
    bh_x: i32,
    bh_y: i32,
    bh_size: i32,

    canvas_timer_running: bool,
    bh_timer_running: bool,
    canvas_last_tick: Instant,
    bh_last_tick: Instant,

    canvas_tracking_leave: bool,
    bh_tracking_leave: bool,
    bh_dragging: bool,
    bh_drag_start_cursor: POINT,
    bh_drag_start_pos: (i32, i32),

    // Auto-sleep & dynamic taskbar state
    last_interaction_at: Instant,
    non_desktop_since: Option<Instant>,
    external_wake_until: Option<Instant>,
    was_desktop_fg: bool,
    is_deep_sleeping: bool,
    last_maximized: Option<bool>,
    last_dynamic_bar_mode: Option<SystemBarStyleMode>,

    // First-run non-invasive onboarding welcome state
    onboarding_pending: bool,
    welcome_shown_this_session: bool,

    // OLE drop & tray balloon notification queues (cross-thread safe)
    ole_queue: Arc<Mutex<Vec<OleDropEvent>>>,
    canvas_ole_queue: Arc<Mutex<Vec<OleDropEvent>>>,
    balloon_queue: Arc<Mutex<Vec<BalloonNotice>>>,
    _ole_registration: Option<OleDropRegistration>,
    _canvas_ole_registration: Option<OleDropRegistration>,
    tray: Option<SystemTrayIcon>,
    _win_d_hook: Option<WinDForegroundHook>,
    restored_on_exit: bool,
}

impl NativeDesktopHost {
    fn new(state: Arc<AppState>, canvas_hwnd: HWND, bh_hwnd: HWND, taskbar_created_msg: u32) -> Self {
        let primary = state.primary_monitor();
        let cfg = state.config_snapshot();
        let onboarding_pending = !cfg.desktop.onboarding_completed;
        let dpr = primary.scale_factor.max(1.0) as f32;
        let css_w = (primary.work_width as f32) / dpr;
        let css_h = (primary.work_height as f32) / dpr;

        let (bh_x, bh_y, bh_size) = compute_blackhole_rect(&cfg, &primary);

        let desktop_scene = DesktopScene::new(&cfg, css_w, css_h, dpr);
        let bh_scene = BlackHoleScene::new(cfg.theme.active_theme_id.clone(), bh_size as u32);

        let ole_queue: Arc<Mutex<Vec<OleDropEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let canvas_ole_queue: Arc<Mutex<Vec<OleDropEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let balloon_queue: Arc<Mutex<Vec<BalloonNotice>>> = Arc::new(Mutex::new(Vec::new()));

        let ole_q_clone = Arc::clone(&ole_queue);
        let bh_hwnd_raw = bh_hwnd.0 as isize;
        let ole_registration = OleDropRegistration::register(bh_hwnd, move |ev| {
            let mut q = ole_q_clone.lock().unwrap_or_else(|e| e.into_inner());
            q.push(ev);
            drop(q);
            unsafe {
                let _ = PostMessageW(
                    HWND(bh_hwnd_raw as *mut c_void),
                    WM_APP_OLE_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });

        let canvas_ole_q_clone = Arc::clone(&canvas_ole_queue);
        let canvas_hwnd_raw = canvas_hwnd.0 as isize;
        let canvas_ole_registration = OleDropRegistration::register_with_mode(
            canvas_hwnd,
            OleDropMode::ProjectLink,
            move |ev| {
                let mut q = canvas_ole_q_clone.lock().unwrap_or_else(|e| e.into_inner());
                q.push(ev);
                drop(q);
                unsafe {
                    let _ = PostMessageW(
                        HWND(canvas_hwnd_raw as *mut c_void),
                        WM_APP_CANVAS_OLE_EVENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            },
        );

        let tray = SystemTrayIcon::create(canvas_hwnd);
        let win_d_hook = WinDForegroundHook::install();

        let now = Instant::now();
        let mut host = Self {
            state,
            primary: primary.clone(),
            taskbar_created_msg,
            canvas_hwnd,
            bh_hwnd,
            canvas_surface: LayeredSurface::new(),
            bh_surface: LayeredSurface::new(),
            text_overlay: TextOverlayRenderer::new(),
            desktop_scene,
            bh_scene,
            canvas_x: primary.work_x,
            canvas_y: primary.work_y,
            canvas_w: primary.work_width.max(1),
            canvas_h: primary.work_height.max(1),
            bh_x,
            bh_y,
            bh_size,
            canvas_timer_running: false,
            bh_timer_running: false,
            canvas_last_tick: now,
            bh_last_tick: now,
            canvas_tracking_leave: false,
            bh_tracking_leave: false,
            bh_dragging: false,
            bh_drag_start_cursor: POINT::default(),
            bh_drag_start_pos: (bh_x, bh_y),
            last_interaction_at: now,
            non_desktop_since: None,
            external_wake_until: None,
            was_desktop_fg: true,
            is_deep_sleeping: false,
            last_maximized: None,
            last_dynamic_bar_mode: None,
            onboarding_pending,
            welcome_shown_this_session: false,
            ole_queue,
            canvas_ole_queue,
            balloon_queue,
            _ole_registration: Some(ole_registration),
            _canvas_ole_registration: Some(canvas_ole_registration),
            tray: Some(tray),
            _win_d_hook: Some(win_d_hook),
            restored_on_exit: false,
        };
        host.recompute_canvas_bounds();
        host
    }

    /// Compute the tight physical `(canvas_x, canvas_y, canvas_w, canvas_h)` rect for Live mode
    /// using `DesktopScene::compute_compact_bounds_css()`, or full `rcWork` in Spatial Edit Mode.
    fn recompute_canvas_bounds(&mut self) {
        let dpr = self.primary.scale_factor.max(1.0) as f32;
        let work_x = self.primary.work_x;
        let work_y = self.primary.work_y;
        let work_w = self.primary.work_width.max(1);
        let work_h = self.primary.work_height.max(1);

        let edit_mode = self.state.is_edit_mode();
        let compact_enabled = self.state.performance_config().compact_canvas_bounds;

        let (nx, ny, nw, nh, origin_css_x, origin_css_y) = if !edit_mode && compact_enabled {
            if let Some((bx, by, bw, bh)) = self.desktop_scene.compute_compact_bounds_css() {
                let rel_x = ((bx.max(0.0)) * dpr).floor() as i32;
                let rel_y = ((by.max(0.0)) * dpr).floor() as i32;
                let rel_x2 = (((bx + bw).max(0.0)) * dpr).ceil() as i32;
                let rel_y2 = (((by + bh).max(0.0)) * dpr).ceil() as i32;

                let rel_x = rel_x.clamp(0, (work_w - 1).max(0));
                let rel_y = rel_y.clamp(0, (work_h - 1).max(0));
                let rel_x2 = rel_x2.clamp(rel_x + 1, work_w);
                let rel_y2 = rel_y2.clamp(rel_y + 1, work_h);

                let cw = (rel_x2 - rel_x).max(64).min(work_w - rel_x).max(1);
                let ch = (rel_y2 - rel_y).max(64).min(work_h - rel_y).max(1);
                // Derive CSS origin directly from the exact snapped physical offset (zero drift!)
                let ox = (rel_x as f32) / dpr;
                let oy = (rel_y as f32) / dpr;
                (work_x + rel_x, work_y + rel_y, cw, ch, ox, oy)
            } else {
                // No enabled anchors: keep a minimal 64x64 transparent surface instead of full screen
                (work_x, work_y, 64.min(work_w), 64.min(work_h), 0.0, 0.0)
            }
        } else {
            (work_x, work_y, work_w, work_h, 0.0, 0.0)
        };

        self.canvas_x = nx;
        self.canvas_y = ny;
        self.canvas_w = nw;
        self.canvas_h = nh;
        self.desktop_scene
            .set_viewport_origin(origin_css_x, origin_css_y);
    }

    fn show_balloon(&mut self, title: &str, message: &str, is_warning: bool) {
        if let Some(tray) = self.tray.as_mut() {
            if is_warning {
                tray.show_balloon_warning(title, message);
            } else {
                tray.show_balloon(title, message);
            }
        }
    }

    fn drain_balloon_notices(&mut self) {
        let notices: Vec<BalloonNotice> = {
            let mut q = self
                .balloon_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *q)
        };
        for notice in notices {
            self.show_balloon(&notice.title, &notice.message, notice.is_warning);
        }
    }

    fn note_interaction(&mut self) {
        self.last_interaction_at = Instant::now();
        if self.is_deep_sleeping {
            self.is_deep_sleeping = false;
            self.state.update_hibernated(false);
        }
    }

    /// Show a single friendly, non-intrusive tray welcome balloon on first launch
    /// (NEVER auto-hiding native desktop icons).
    fn maybe_show_first_run_welcome(&mut self) {
        if self.onboarding_pending && !self.welcome_shown_this_session {
            self.welcome_shown_this_session = true;
            self.show_balloon(
                "欢迎使用 OrbitDesk · 桌面引力场",
                "原桌面文件只读投影零搬移；按 Ctrl+Alt+Shift+D 随时显露原生桌面，左键托盘可打开控制中心。",
                false,
            );
        }
    }

    /// Persist `onboarding_completed = true` once the user interacts (or cleanly leaves native
    /// icons visible), without ever modifying `native_icons_hidden`.
    fn mark_onboarding_completed_if_pending(&mut self) {
        if self.onboarding_pending {
            self.onboarding_pending = false;
            if matches!(self.state.mark_onboarding_completed(), Ok(true)) {
                self.sync_scenes_from_state();
            }
        }
    }

    /// Handle wakeup notification posted by a second launched `orbitdesk.exe` instance.
    fn handle_wake_from_second_instance(&mut self) {
        self.note_interaction();
        self.show_balloon(
            "OrbitDesk 正在运行",
            "OrbitDesk 已在后台运行，点击托盘图标可打开控制中心",
            false,
        );
        if !self.state.is_paused_by_user() {
            reassert_pinned_windows_above_desktop(HWND::default());
        }
    }

    /// Immediately exit deep sleep on external config reload (e.g. from `orbitdesk-settings.exe`),
    /// recompute compact bounds, re-sync both scenes, render 1 crisp updated frame on BOTH
    /// `canvas` and `blackhole`, and reset the idle clock so deep sleep re-engages cleanly after 8s.
    fn wake_and_sync_from_config_reload(&mut self) {
        let now = Instant::now();
        self.is_deep_sleeping = false;
        self.state.update_hibernated(false);
        self.last_interaction_at = now;
        self.non_desktop_since = None;
        self.external_wake_until = Some(now + DESKTOP_IDLE_SLEEP_DELAY);
        self.canvas_last_tick = now;
        self.bh_last_tick = now;

        // Reflect any onboarding completion performed inside orbitdesk-settings.exe
        if self.state.config_snapshot().desktop.onboarding_completed {
            self.onboarding_pending = false;
        }

        self.sync_scenes_from_state();
        if !self.state.is_paused_by_user() {
            reassert_pinned_windows_above_desktop(HWND::default());
        }
    }

    fn ensure_canvas_timer(&mut self) {
        if !self.canvas_timer_running && !self.canvas_hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(self.canvas_hwnd, TIMER_CANVAS_ANIM, 16, None);
            }
            self.canvas_timer_running = true;
            self.canvas_last_tick = Instant::now();
        }
    }

    fn stop_canvas_timer(&mut self) {
        if self.canvas_timer_running && !self.canvas_hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(self.canvas_hwnd, TIMER_CANVAS_ANIM);
            }
            self.canvas_timer_running = false;
        }
    }

    fn ensure_bh_timer(&mut self) {
        if !self.bh_timer_running && !self.bh_hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(self.bh_hwnd, TIMER_BH_ANIM, 16, None);
            }
            self.bh_timer_running = true;
            self.bh_last_tick = Instant::now();
        }
    }

    fn stop_bh_timer(&mut self) {
        if self.bh_timer_running && !self.bh_hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(self.bh_hwnd, TIMER_BH_ANIM);
            }
            self.bh_timer_running = false;
        }
    }

    fn release_sleep_buffers(&mut self) {
        self.canvas_surface.release_backing_store();
        self.bh_surface.release_backing_store();
        self.text_overlay.release_scratch_buffers();
        self.desktop_scene.clear_icon_cache();
        monitors::trim_self_working_set();
    }

    fn render_canvas_frame(&mut self, dt_sec: f32) {
        if self.state.is_paused_by_user() {
            self.stop_canvas_timer();
            return;
        }
        let dpr = self.primary.scale_factor.max(1.0) as f32;
        let (is_light, _, _) = self.state.render_flags();

        let canvas_hwnd = self.canvas_hwnd;
        let cx = self.canvas_x;
        let cy = self.canvas_y;
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        let desktop_scene = &mut self.desktop_scene;
        let text_overlay = &mut self.text_overlay;

        let mut sleeping = true;
        self.canvas_surface
            .render_and_present(canvas_hwnd, cx, cy, cw, ch, |pix: &mut PixmapMut<'_>| {
                let (is_sleep, hover_label, edit_buttons) =
                    desktop_scene.step_and_render(dt_sec, pix);
                sleeping = is_sleep;

                if let Some(hl) = hover_label {
                    draw_hover_label_onto(text_overlay, pix, &hl, dpr);
                }
                if !edit_buttons.is_empty() {
                    draw_edit_hud_labels_onto(text_overlay, pix, &edit_buttons, dpr, is_light);
                }
            });

        if sleeping {
            self.stop_canvas_timer();
        } else {
            self.ensure_canvas_timer();
        }
    }

    fn render_blackhole_frame(&mut self, dt_sec: f32) {
        let (is_light, enabled, show_hud) = self.state.render_flags();
        if self.state.is_paused_by_user() || !enabled {
            self.stop_bh_timer();
            return;
        }

        let bh_hwnd = self.bh_hwnd;
        let bx = self.bh_x;
        let by = self.bh_y;
        let bsize = self.bh_size;
        let dpr = self.primary.scale_factor.max(1.0) as f32;

        let bh_scene = &mut self.bh_scene;
        let text_overlay = &mut self.text_overlay;

        self.bh_surface
            .render_and_present(bh_hwnd, bx, by, bsize, bsize, |pix: &mut PixmapMut<'_>| {
                let hud_opt = bh_scene.render_into(dt_sec, pix.data_mut());
                if show_hud {
                    if let Some(hud_text) = hud_opt {
                        let style = PillStyle::blackhole_hud(is_light, dpr);
                        let cx = bsize as f32 * 0.5;
                        let cy = (bsize as f32 - 20.0 * dpr).max(20.0);
                        text_overlay.draw_glass_pill_label(
                            pix,
                            &hud_text,
                            cx,
                            cy,
                            12.5 * dpr,
                            style,
                        );
                    }
                }
            });

        if !self.bh_scene.is_animating() {
            self.stop_bh_timer();
        } else {
            self.ensure_bh_timer();
        }
    }

    fn sync_windows_visibility(&mut self) {
        let paused = self.state.is_paused_by_user();
        let (_, bh_enabled, _) = self.state.render_flags();

        unsafe {
            if paused {
                let _ = ShowWindow(self.canvas_hwnd, SW_HIDE);
                let _ = ShowWindow(self.bh_hwnd, SW_HIDE);
                self.stop_canvas_timer();
                self.stop_bh_timer();
                self.release_sleep_buffers();
            } else {
                let _ = ShowWindow(self.canvas_hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.canvas_hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSENDCHANGING,
                );
                if bh_enabled {
                    let _ = ShowWindow(self.bh_hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        self.bh_hwnd,
                        HWND_BOTTOM,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOACTIVATE
                            | SWP_SHOWWINDOW
                            | SWP_NOSENDCHANGING,
                    );
                } else {
                    let _ = ShowWindow(self.bh_hwnd, SW_HIDE);
                }
            }
        }
    }

    fn sync_scenes_from_state(&mut self) {
        let cfg = self.state.config_snapshot();
        let edit_mode = self.state.is_edit_mode();
        let dpr = self.primary.scale_factor.max(1.0) as f32;
        let css_w = (self.primary.work_width as f32) / dpr;
        let css_h = (self.primary.work_height as f32) / dpr;

        self.desktop_scene
            .sync_config(&cfg, css_w, css_h, dpr, edit_mode);
        self.recompute_canvas_bounds();
        self.bh_scene.set_theme(cfg.theme.active_theme_id.clone());

        let (nx, ny, nsize) = compute_blackhole_rect(&cfg, &self.primary);
        if nsize != self.bh_size {
            self.bh_size = nsize;
            self.bh_surface.release_backing_store();
            self.bh_scene = BlackHoleScene::new(cfg.theme.active_theme_id.clone(), nsize as u32);
        }
        self.bh_x = nx;
        self.bh_y = ny;

        self.sync_windows_visibility();
        if !self.state.is_paused_by_user() {
            self.render_canvas_frame(0.0);
            self.render_blackhole_frame(0.0);
        }
    }

    fn handle_display_or_dpi_change(&mut self) {
        logging::log_info("Display or DPI change detected; recalculating compact canvas & Black Hole bounds");
        self.primary = self.state.refresh_monitors();
        self.canvas_surface.release_backing_store();
        self.bh_surface.release_backing_store();
        self.text_overlay.release_scratch_buffers();
        self.canvas_last_tick = Instant::now();
        self.bh_last_tick = Instant::now();
        self.sync_scenes_from_state();
        reassert_pinned_windows_above_desktop(HWND::default());
    }

    fn handle_power_suspend(&mut self) {
        logging::log_info("System entering suspend (PBT_APMSUSPEND); stopping timers & releasing buffers");
        self.stop_canvas_timer();
        self.stop_bh_timer();
        self.is_deep_sleeping = true;
        self.state.update_hibernated(true);
        self.release_sleep_buffers();
    }

    fn handle_power_resume(&mut self) {
        logging::log_info("System resumed from suspend; refreshing monitors, re-pinning Z-order & rendering 1 static frame");
        self.primary = self.state.refresh_monitors();
        let now = Instant::now();
        self.canvas_last_tick = now;
        self.bh_last_tick = now;
        self.last_interaction_at = now;
        self.is_deep_sleeping = false;
        self.state.update_hibernated(false);
        self.sync_scenes_from_state();
        reassert_pinned_windows_above_desktop(HWND::default());
    }

    fn toggle_pause(&mut self) {
        let next = !self.state.is_paused_by_user();
        if self.state.set_paused_takeover(next).is_ok() {
            if !next {
                self.note_interaction();
                self.desktop_scene.wake();
            }
            self.sync_scenes_from_state();
        }
    }

    fn toggle_edit_mode(&mut self) {
        if self.state.is_paused_by_user() {
            let _ = self.state.set_paused_takeover(false);
        }
        let next = !self.state.is_edit_mode();
        self.state.set_edit_mode(next);
        self.note_interaction();
        self.sync_scenes_from_state();
    }

    fn trigger_auto_classify(&mut self) {
        if self.state.auto_classify_desktop().is_ok() {
            self.note_interaction();
            self.sync_scenes_from_state();
        }
    }

    fn handle_tray_action(&mut self, action: TrayMenuAction) {
        match action {
            TrayMenuAction::TogglePause => self.toggle_pause(),
            TrayMenuAction::ToggleEditMode => self.toggle_edit_mode(),
            TrayMenuAction::AutoClassify => self.trigger_auto_classify(),
            TrayMenuAction::ToggleNativeIcons => {
                let next = !self.state.is_native_icons_hidden_actual();
                if let Err(err) = self.state.set_native_icons_hidden(next) {
                    self.show_balloon("无法切换桌面图标", &err, true);
                }
            }
            TrayMenuAction::SyncDesktop => {
                if self.state.sync_desktop_now().is_ok() {
                    self.note_interaction();
                    self.sync_scenes_from_state();
                }
            }
            TrayMenuAction::OpenSettings => {
                spawn_settings_center();
            }
            TrayMenuAction::ExitAndRestore => {
                self.graceful_exit();
            }
        }
    }

    fn handle_blackhole_menu_action(&mut self, action: BlackHoleMenuAction) {
        match action {
            BlackHoleMenuAction::RestoreRecent => {
                self.note_interaction();
                self.bh_scene.trigger_spit_out();
                self.render_blackhole_frame(0.0);

                let state = Arc::clone(&self.state);
                let notify_hwnd = self.canvas_hwnd.0 as isize;
                let balloon_q = Arc::clone(&self.balloon_queue);
                std::thread::spawn(move || {
                    let Some(record) = state.trash_record(None) else {
                        post_balloon_from_worker(&balloon_q, notify_hwnd, "无法还原", "没有可还原的回收记录，请打开系统回收站。", true);
                        return;
                    };
                    match state.platform.restore_record(&record) {
                        Ok(res) => {
                            if res.restored {
                                if let Err(err) = state.remove_restored_history_entry(&record.id) {
                                    post_balloon_from_worker(&balloon_q, notify_hwnd, "已还原，历史更新失败", err, true);
                                }
                                if let Some(name) = res.file_name {
                                    post_balloon_from_worker(
                                        &balloon_q,
                                        notify_hwnd,
                                        "白洞已还原文件",
                                        format!("已从系统回收站还原「{name}」"),
                                        false,
                                    );
                                }
                            } else {
                                let _ = state.refresh_trash_stats(false);
                                post_balloon_from_worker(
                                    &balloon_q,
                                    notify_hwnd,
                                    "无法还原最近文件",
                                    res.message,
                                    true,
                                );
                            }
                        }
                        Err(e) => {
                            logging::log_warn(&format!("White Hole restore failed: {e}"));
                            let _ = state.refresh_trash_stats(false);
                            post_balloon_from_worker(
                                &balloon_q,
                                notify_hwnd,
                                "白洞还原失败",
                                e.message,
                                true,
                            );
                        }
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(notify_hwnd as *mut c_void),
                            WM_APP_TRASH_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
            }
            BlackHoleMenuAction::OpenTrashFolder => {
                if let Err(e) = self.state.platform.open_trash_folder() {
                    logging::log_warn(&format!("Open trash folder failed: {e}"));
                    self.show_balloon("无法打开回收站", &e.message, true);
                }
            }
            BlackHoleMenuAction::EmptyTrash => {
                let count = self.state.trash_stats().item_count;
                if confirm_empty_trash(self.bh_hwnd, count) {
                    let state = Arc::clone(&self.state);
                    let notify_hwnd = self.canvas_hwnd.0 as isize;
                    let balloon_q = Arc::clone(&self.balloon_queue);
                    std::thread::spawn(move || {
                        match state.platform.empty_trash() {
                            Ok(()) => {
                                let _ = state.refresh_trash_stats(true);
                            }
                            Err(e) => {
                                logging::log_warn(&format!("Empty trash failed: {e}"));
                                post_balloon_from_worker(
                                    &balloon_q,
                                    notify_hwnd,
                                    "清空回收站未完成",
                                    e.message,
                                    true,
                                );
                            }
                        }
                        unsafe {
                            let _ = PostMessageW(
                                HWND(notify_hwnd as *mut c_void),
                                WM_APP_TRASH_DONE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    });
                }
            }
            BlackHoleMenuAction::ToggleEditMode => self.toggle_edit_mode(),
            BlackHoleMenuAction::TogglePause => self.toggle_pause(),
            BlackHoleMenuAction::OpenSettings => spawn_settings_center(),
        }
    }

    fn handle_scene_action(&mut self, action: SceneAction) {
        match action {
            SceneAction::None => {}
            SceneAction::Launch { target_path, args } => {
                let platform = Arc::clone(&self.state.platform);
                let balloon_q = Arc::clone(&self.balloon_queue);
                let notify_hwnd = self.canvas_hwnd.0 as isize;
                std::thread::spawn(move || {
                    if let Err(e) = platform.launch_item(&target_path, args.as_deref()) {
                        logging::log_warn(&format!("Launch failed for '{target_path}': {e}"));
                        post_balloon_from_worker(
                            &balloon_q,
                            notify_hwnd,
                            "快捷方式启动失败",
                            e.message,
                            true,
                        );
                    }
                });
            }
            SceneAction::OpenItemMenu {
                anchor_id,
                item_id,
                ..
            } => {
                let cfg = self.state.config_snapshot();
                let (is_pinned, target_path, args) = cfg
                    .anchors
                    .iter()
                    .find(|a| a.id == anchor_id)
                    .and_then(|a| a.items.iter().find(|i| i.id == item_id))
                    .map(|i| (i.pinned, i.target_path.clone(), i.args.clone()))
                    .unwrap_or((false, String::new(), None));

                let other_anchors: Vec<(String, String)> = cfg
                    .anchors
                    .iter()
                    .filter(|a| a.id != anchor_id)
                    .map(|a| (a.id.clone(), a.name.clone()))
                    .collect();

                if let Some(choice) = show_item_popup_menu(
                    self.canvas_hwnd,
                    is_pinned,
                    &other_anchors,
                    self.state.is_edit_mode(),
                ) {
                    match choice {
                        ItemMenuAction::Open => {
                            if !target_path.is_empty() {
                                let platform = Arc::clone(&self.state.platform);
                                let balloon_q = Arc::clone(&self.balloon_queue);
                                let notify_hwnd = self.canvas_hwnd.0 as isize;
                                std::thread::spawn(move || {
                                    if let Err(e) =
                                        platform.launch_item(&target_path, args.as_deref())
                                    {
                                        logging::log_warn(&format!(
                                            "Launch failed for '{target_path}': {e}"
                                        ));
                                        post_balloon_from_worker(
                                            &balloon_q,
                                            notify_hwnd,
                                            "快捷方式启动失败",
                                            e.message,
                                            true,
                                        );
                                    }
                                });
                            }
                        }
                        ItemMenuAction::TogglePin => {
                            if self.state.toggle_pin_item(&anchor_id, &item_id).is_ok() {
                                self.sync_scenes_from_state();
                            }
                        }
                        ItemMenuAction::MoveToAnchor(dest_id) => {
                            if self
                                .state
                                .move_item_to_anchor(&anchor_id, &item_id, &dest_id)
                                .is_ok()
                            {
                                self.sync_scenes_from_state();
                            }
                        }
                        ItemMenuAction::AutoClassify => self.trigger_auto_classify(),
                        ItemMenuAction::ToggleEditMode => self.toggle_edit_mode(),
                        ItemMenuAction::OpenSettings => spawn_settings_center(),
                    }
                }
            }
            SceneAction::ConfigModified(cfg) => {
                if let Err(err) = self.state.apply_scene_config(cfg) {
                    self.show_balloon("无法保存挂件", &err, true);
                }
                self.sync_scenes_from_state();
            }
            SceneAction::TriggerAutoClassify => {
                self.trigger_auto_classify();
            }
            SceneAction::ExitEditMode => {
                self.state.set_edit_mode(false);
                self.sync_scenes_from_state();
            }
        }
    }

    fn drain_ole_events(&mut self) {
        let events: Vec<OleDropEvent> = {
            let mut q = self.ole_queue.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *q)
        };

        for ev in events {
            match ev {
                OleDropEvent::DragEnter { file_count, .. }
                | OleDropEvent::DragOver { file_count, .. } => {
                    self.note_interaction();
                    self.bh_scene.set_drag_state(true, file_count);
                    self.render_blackhole_frame(0.0);
                }
                OleDropEvent::DragLeave => {
                    self.bh_scene.set_drag_state(false, 0);
                    self.render_blackhole_frame(0.0);
                }
                OleDropEvent::Drop { paths, .. } => {
                    self.note_interaction();
                    self.mark_onboarding_completed_if_pending();
                    self.bh_scene.set_drag_state(false, 0);
                    self.bh_scene.trigger_swallow();
                    self.render_blackhole_frame(0.0);

                    let state = Arc::clone(&self.state);
                    let notify_hwnd = self.canvas_hwnd.0 as isize;
                    let balloon_q = Arc::clone(&self.balloon_queue);
                    std::thread::spawn(move || {
                        let outcomes = state.platform.move_to_trash(&paths);
                        let mut blocked_messages: Vec<String> = Vec::new();
                        let mut records = Vec::new();
                        for outcome in outcomes {
                            if let Some(rec) = outcome.record {
                                records.push(rec);
                            } else if !outcome.success {
                                let reason = outcome
                                    .blocked_reason
                                    .unwrap_or_else(|| "已被安全护栏拦截".to_string());
                                logging::log_warn(&format!(
                                    "BlackHole blocked '{}': {}",
                                    outcome.path, reason
                                ));
                                blocked_messages.push(format!("「{}」: {}", outcome.file_name, reason));
                            }
                        }

                        if !records.is_empty() {
                            if let Err(e) = state.record_trashed_items(records) {
                                blocked_messages.push(format!("已回收，但历史保存失败，请到系统回收站查看。{e}"));
                            }
                        } else {
                            let _ = state.refresh_trash_stats(false);
                        }

                        if !blocked_messages.is_empty() {
                            let summary = if blocked_messages.len() == 1 {
                                blocked_messages[0].clone()
                            } else {
                                format!(
                                    "{}（另有 {} 项需核对）",
                                    blocked_messages[0],
                                    blocked_messages.len() - 1
                                )
                            };
                            post_balloon_from_worker(
                                &balloon_q,
                                notify_hwnd,
                                "请核对系统回收站",
                                summary,
                                true,
                            );
                        }

                        unsafe {
                            let _ = PostMessageW(
                                HWND(notify_hwnd as *mut c_void),
                                WM_APP_TRASH_DONE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    });
                }
            }
        }
    }

    fn drain_canvas_ole_events(&mut self) {
        let events: Vec<OleDropEvent> = {
            let mut q = self
                .canvas_ole_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *q)
        };

        let dpr = self.primary.scale_factor.max(1.0) as f32;

        for ev in events {
            match ev {
                OleDropEvent::DragEnter {
                    screen_x, screen_y, ..
                }
                | OleDropEvent::DragOver {
                    screen_x, screen_y, ..
                } => {
                    self.note_interaction();
                    let local_css_x = (screen_x - self.canvas_x) as f32 / dpr;
                    let local_css_y = (screen_y - self.canvas_y) as f32 / dpr;
                    let woke = self
                        .desktop_scene
                        .on_pointer_move(local_css_x, local_css_y, false);
                    if woke || !self.desktop_scene.is_sleeping() {
                        if !self.canvas_timer_running {
                            self.render_canvas_frame(0.016);
                        }
                    }
                }
                OleDropEvent::DragLeave => {
                    self.desktop_scene.on_pointer_leave();
                    self.render_canvas_frame(0.016);
                }
                OleDropEvent::Drop {
                    paths,
                    screen_x,
                    screen_y,
                } => {
                    self.note_interaction();
                    self.mark_onboarding_completed_if_pending();
                    self.desktop_scene.on_pointer_leave();
                    self.render_canvas_frame(0.016);

                    if paths.is_empty() {
                        continue;
                    }

                    let drop_css_x = (screen_x - self.primary.work_x) as f32 / dpr;
                    let drop_css_y = (screen_y - self.primary.work_y) as f32 / dpr;
                    let monitor_css_w = self.primary.work_width.max(1) as f32 / dpr;
                    let monitor_css_h = self.primary.work_height.max(1) as f32 / dpr;

                    let state = Arc::clone(&self.state);
                    let notify_hwnd = self.canvas_hwnd.0 as isize;
                    let balloon_q = Arc::clone(&self.balloon_queue);

                    std::thread::spawn(move || {
                        match state.add_dropped_files_to_nearest_anchor(
                            &paths,
                            drop_css_x,
                            drop_css_y,
                            monitor_css_w,
                            monitor_css_h,
                        ) {
                            Ok(res) if res.added_count > 0 => {
                                unsafe {
                                    let _ = PostMessageW(
                                        HWND(notify_hwnd as *mut c_void),
                                        WM_APP_RELOAD_CONFIG,
                                        WPARAM(1), // 1 = already persisted into AppState
                                        LPARAM(0),
                                    );
                                }
                                post_balloon_from_worker(
                                    &balloon_q,
                                    notify_hwnd,
                                    "已添加到桌面挂件",
                                    format!(
                                        "已添加 {} 项到「{}」（原文件位置不变）",
                                        res.added_count, res.anchor_name
                                    ),
                                    false,
                                );
                            }
                            Ok(res) if res.duplicate_count > 0 => {
                                post_balloon_from_worker(
                                    &balloon_q,
                                    notify_hwnd,
                                    "项目已在挂件中",
                                    format!(
                                        "所拖入的 {} 项已在桌面挂件中（原文件位置不变）",
                                        res.duplicate_count
                                    ),
                                    false,
                                );
                            }
                            Ok(_) => {}
                            Err(err) => {
                                logging::log_warn(&format!(
                                    "Canvas OLE drop failed to project files: {err}"
                                ));
                            }
                        }
                    });
                }
            }
        }
    }

    fn handle_power_tick(&mut self) {
        let perf = self.state.performance_config();
        let paused = self.state.is_paused_by_user();
        let edit_mode = self.state.is_edit_mode();
        let snap = self.state.platform.query_power_and_occlusion();

        let fullscreen_occluded = perf.pause_on_fullscreen && snap.is_fullscreen_occluded;
        let battery_paused = perf.pause_on_battery && snap.on_battery;
        let desktop_fg = power_monitor::is_desktop_or_orbitdesk_foreground();

        if desktop_fg && !self.was_desktop_fg {
            // Returning to desktop from another app: reset non-desktop clock
            self.non_desktop_since = None;
            self.last_interaction_at = Instant::now();
        }
        self.was_desktop_fg = desktop_fg;

        let now = Instant::now();
        let external_wake_active = match self.external_wake_until {
            Some(until) if now < until => true,
            Some(_) => {
                self.external_wake_until = None;
                false
            }
            None => false,
        };

        if !desktop_fg && !edit_mode && !external_wake_active {
            if self.non_desktop_since.is_none() {
                self.non_desktop_since = Some(now);
            }
        } else {
            self.non_desktop_since = None;
        }

        let should_sleep = paused
            || fullscreen_occluded
            || battery_paused
            || (!external_wake_active
                && !desktop_fg
                && !edit_mode
                && !self.bh_scene.is_animating()
                && self
                    .non_desktop_since
                    .map(|t| t.elapsed() >= OTHER_APP_SLEEP_DELAY)
                    .unwrap_or(false))
            || (!external_wake_active
                && desktop_fg
                && !edit_mode
                && self.desktop_scene.is_sleeping()
                && !self.bh_scene.is_animating()
                && self.last_interaction_at.elapsed() >= DESKTOP_IDLE_SLEEP_DELAY);

        if should_sleep {
            if fullscreen_occluded || paused || battery_paused {
                self.stop_canvas_timer();
                self.stop_bh_timer();
            }
            if !self.is_deep_sleeping {
                self.is_deep_sleeping = true;
                self.state.update_hibernated(true);
                if self.desktop_scene.is_sleeping() {
                    self.stop_canvas_timer();
                }
                if !self.bh_scene.is_animating() {
                    self.stop_bh_timer();
                }
                self.release_sleep_buffers();
            }
        } else if self.is_deep_sleeping {
            self.is_deep_sleeping = false;
            self.state.update_hibernated(false);
        }

        // Dynamic taskbar switching when a normal window is maximized
        let bar_cfg = self.state.system_bar_config();
        if bar_cfg.enabled && bar_cfg.dynamic_on_maximized {
            let is_max = self.state.platform.is_any_window_maximized();
            let desired_mode = if is_max {
                bar_cfg.maximized_mode.clone()
            } else {
                bar_cfg.mode.clone()
            };
            if self.last_maximized != Some(is_max)
                || self.last_dynamic_bar_mode.as_ref() != Some(&desired_mode)
            {
                self.last_maximized = Some(is_max);
                self.last_dynamic_bar_mode = Some(desired_mode.clone());
                let _ = system_bar::apply_system_bar_style_with_mode(&bar_cfg, &desired_mode);
            }
        } else {
            self.last_maximized = None;
            self.last_dynamic_bar_mode = None;
        }
    }

    fn ensure_restored_on_exit(&mut self) {
        if !self.restored_on_exit {
            self.restored_on_exit = true;
            // If first-run welcome was shown and user left native icons safely visible,
            // mark onboarding completed cleanly without ever auto-hiding icons.
            if self.welcome_shown_this_session && !self.state.is_native_icons_hidden_actual() {
                self.mark_onboarding_completed_if_pending();
            }
            self.stop_canvas_timer();
            self.stop_bh_timer();
            if !self.canvas_hwnd.is_invalid() {
                unsafe {
                    let _ = KillTimer(self.canvas_hwnd, TIMER_POWER_TICK);
                    let _ = UnregisterHotKey(self.canvas_hwnd, HOTKEY_BOSS_KEY);
                    let _ = UnregisterHotKey(self.canvas_hwnd, HOTKEY_EDIT_MODE);
                }
            }
            if let Some(mut tray) = self.tray.take() {
                tray.remove_from_shell();
            }
            // Revoke BOTH COM IDropTargets BEFORE DestroyWindow!
            self._canvas_ole_registration.take();
            self._ole_registration.take();
            self._win_d_hook.take();
            self.state.restore_system_state_on_exit();
        }
    }

    fn graceful_exit(&mut self) {
        self.ensure_restored_on_exit();
        unsafe {
            if !self.bh_hwnd.is_invalid() {
                let _ = DestroyWindow(self.bh_hwnd);
                self.bh_hwnd = HWND::default();
            }
            if !self.canvas_hwnd.is_invalid() {
                let _ = DestroyWindow(self.canvas_hwnd);
                self.canvas_hwnd = HWND::default();
            }
            PostQuitMessage(0);
        }
    }
}

/// Start background watchers for external `orbitdesk.config.json` edits (from `orbitdesk-settings.exe`)
/// and read-only native Desktop directory changes.
fn start_background_watchers(state: Arc<AppState>, canvas_hwnd_raw: isize) {
    // 1. Config directory watcher (%APPDATA%\OrbitDesk\)
    let cfg_dir = config_root_dir();
    let _ = std::fs::create_dir_all(&cfg_dir);
    std::thread::Builder::new()
        .name("orbitdesk-config-watcher".to_string())
        .spawn(move || {
            let (tx, rx) = mpsc::channel();
            let Ok(mut watcher) = RecommendedWatcher::new(
                move |res| {
                    let _ = tx.send(res);
                },
                NotifyConfig::default(),
            ) else {
                return;
            };
            if watcher.watch(&cfg_dir, RecursiveMode::NonRecursive).is_err() {
                return;
            }
            let mut pending_since: Option<Instant> = None;
            loop {
                let recv_res = if pending_since.is_some() {
                    rx.recv_timeout(Duration::from_millis(20))
                } else {
                    rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                };
                match recv_res {
                    Ok(Ok(ev)) => {
                        let touches_config = ev.paths.iter().any(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .map(|n| n.eq_ignore_ascii_case("orbitdesk.config.json"))
                                .unwrap_or(false)
                        });
                        if touches_config {
                            pending_since = Some(Instant::now());
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(since) = pending_since {
                            if since.elapsed() >= Duration::from_millis(35) {
                                pending_since = None;
                                unsafe {
                                    let _ = PostMessageW(
                                        HWND(canvas_hwnd_raw as *mut c_void),
                                        WM_APP_RELOAD_CONFIG,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();

    // 2. Live Read-Only Desktop directory watcher (0-wakeup idle block; debounced 450ms on change)
    let watch_dirs = state.platform.desktop_watch_dirs().unwrap_or_default();
    if !watch_dirs.is_empty() {
        std::thread::Builder::new()
            .name("orbitdesk-desktop-watcher".to_string())
            .spawn(move || {
                let (tx, rx) = mpsc::channel();
                let Ok(mut watcher) = RecommendedWatcher::new(
                    move |res| {
                        let _ = tx.send(res);
                    },
                    NotifyConfig::default(),
                ) else {
                    return;
                };
                for dir in &watch_dirs {
                    let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
                }
                let mut pending_since: Option<Instant> = None;
                loop {
                    let recv_res = if pending_since.is_some() {
                        rx.recv_timeout(Duration::from_millis(200))
                    } else {
                        rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    };
                    match recv_res {
                        Ok(Ok(_ev)) => {
                            pending_since = Some(Instant::now());
                        }
                        Ok(Err(_)) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(since) = pending_since {
                                if since.elapsed() >= Duration::from_millis(450) {
                                    pending_since = None;
                                    if let Ok((_summary, changed)) = state.sync_desktop_now() {
                                        if changed {
                                            unsafe {
                                                let _ = PostMessageW(
                                                    HWND(canvas_hwnd_raw as *mut c_void),
                                                    WM_APP_RELOAD_CONFIG,
                                                    WPARAM(1), // 1 = already synced into AppState
                                                    LPARAM(0),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();
    }
}

/// Match the host's Shell image scaling even on high-DPI desktops.
pub(crate) fn run_icon_worker() {
    enable_per_monitor_v2_dpi();
    let _ole = OleGuard::init();
    crate::platform::windows::icons::run_cache_worker();
}

/// Entry point for the Pure-Rust Native Win32 Desktop Host.
pub fn run_native_host() {
    enable_per_monitor_v2_dpi();
    let _ole = OleGuard::init();

    let state = Arc::new(AppState::initialize());
    let primary = state.primary_monitor();
    let cfg = state.config_snapshot();
    let (bh_x, bh_y, bh_size) = compute_blackhole_rect(&cfg, &primary);

    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        let canvas_cls = w!("OrbitDeskNativeCanvas");
        let wc_canvas = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(canvas_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: arrow,
            lpszClassName: canvas_cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_canvas);

        let bh_cls = w!("OrbitDeskNativeBlackHole");
        let wc_bh = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(blackhole_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: arrow,
            lpszClassName: bh_cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_bh);

        let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let canvas_hwnd = match CreateWindowExW(
            ex_style,
            canvas_cls,
            w!("OrbitDesk Canvas"),
            WS_POPUP,
            primary.work_x,
            primary.work_y,
            64.min(primary.work_width.max(1)),
            64.min(primary.work_height.max(1)),
            HWND::default(),
            None,
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            Ok(_) => {
                logging::log_error("CreateWindowExW returned invalid HWND for OrbitDesk Canvas");
                state.restore_system_state_on_exit();
                return;
            }
            Err(e) => {
                logging::log_error(&format!("Failed to create OrbitDesk Canvas window: {e}"));
                state.restore_system_state_on_exit();
                return;
            }
        };

        let bh_hwnd = match CreateWindowExW(
            ex_style,
            bh_cls,
            w!("OrbitDesk Black Hole"),
            WS_POPUP,
            bh_x,
            bh_y,
            bh_size,
            bh_size,
            HWND::default(),
            None,
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            Ok(_) => {
                logging::log_error("CreateWindowExW returned invalid HWND for OrbitDesk Black Hole");
                let _ = DestroyWindow(canvas_hwnd);
                state.restore_system_state_on_exit();
                return;
            }
            Err(e) => {
                logging::log_error(&format!("Failed to create OrbitDesk Black Hole window: {e}"));
                let _ = DestroyWindow(canvas_hwnd);
                state.restore_system_state_on_exit();
                return;
            }
        };

        strip_dwm_frame(canvas_hwnd);
        strip_dwm_frame(bh_hwnd);
        register_pinned_hwnd(canvas_hwnd);
        register_pinned_hwnd(bh_hwnd);

        // Register Global Hotkeys: Ctrl+Alt+Shift+D (Boss Key) + Alt+Shift+E (Spatial Edit Mode)
        let _ = RegisterHotKey(
            canvas_hwnd,
            HOTKEY_BOSS_KEY,
            HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
            b'D' as u32,
        );
        let _ = RegisterHotKey(
            canvas_hwnd,
            HOTKEY_EDIT_MODE,
            HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
            b'E' as u32,
        );

        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));

        let mut host = Box::new(NativeDesktopHost::new(
            Arc::clone(&state),
            canvas_hwnd,
            bh_hwnd,
            taskbar_created_msg,
        ));

        // Initial static frame render & show without stealing focus
        host.sync_windows_visibility();
        host.render_canvas_frame(0.0);
        host.render_blackhole_frame(0.0);
        host.maybe_show_first_run_welcome();

        // 1000ms lightweight auto-sleep & dynamic taskbar monitor timer
        let _ = SetTimer(canvas_hwnd, TIMER_POWER_TICK, 1000, None);

        HOST.with(|cell| {
            *cell.borrow_mut() = Some(host);
        });

        start_background_watchers(Arc::clone(&state), canvas_hwnd.0 as isize);

        // Standard 0%-CPU blocking Win32 message loop
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Unconditional safety cleanup on exit
        HOST.with(|cell| {
            if let Some(mut h) = cell.borrow_mut().take() {
                h.ensure_restored_on_exit();
            }
        });
    }
}

unsafe extern "system" fn canvas_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Explorer can broadcast this synchronously while a taskbar action borrows HOST.
    if msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETWORKAREA.0 as usize {
        let _ = PostMessageW(hwnd, WM_APP_WORK_AREA_CHANGED, WPARAM(0), LPARAM(0));
        return LRESULT(0);
    }
    if msg == WM_WINDOWPOSCHANGING {
        clamp_windowpos_to_bottom(lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let handled = HOST.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(host) = borrow.as_mut() else {
            return None;
        };

        if host.taskbar_created_msg != 0 && msg == host.taskbar_created_msg {
            logging::log_info("TaskbarCreated received; recreating tray icon & re-pinning windows");
            if let Some(tray) = host.tray.as_mut() {
                tray.recreate(hwnd);
            }
            reassert_pinned_windows_above_desktop(HWND::default());
            let bar_cfg = host.state.system_bar_config();
            if bar_cfg.enabled {
                let _ = host.state.platform.apply_system_bar_style(&bar_cfg);
            }
            return Some(LRESULT(0));
        }

        match msg {
            WM_TIMER => {
                match wparam.0 {
                    TIMER_CANVAS_ANIM => {
                        let now = Instant::now();
                        let dt = now
                            .duration_since(host.canvas_last_tick)
                            .as_secs_f32()
                            .clamp(0.001, 0.05);
                        host.canvas_last_tick = now;
                        host.render_canvas_frame(dt);
                    }
                    TIMER_POWER_TICK => {
                        host.handle_power_tick();
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if !host.canvas_tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    host.canvas_tracking_leave = true;
                }
                let (px, py) = lparam_point(lparam);
                let dpr = host.primary.scale_factor.max(1.0) as f32;
                let woke = host
                    .desktop_scene
                    .on_pointer_move(px as f32 / dpr, py as f32 / dpr, is_alt_pressed());
                host.note_interaction();
                if woke || !host.desktop_scene.is_sleeping() {
                    if !host.canvas_timer_running {
                        host.render_canvas_frame(0.016);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                host.canvas_tracking_leave = false;
                host.desktop_scene.on_pointer_leave();
                host.render_canvas_frame(0.016);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                host.note_interaction();
                host.mark_onboarding_completed_if_pending();
                let (px, py) = lparam_point(lparam);
                let dpr = host.primary.scale_factor.max(1.0) as f32;
                if host.state.is_edit_mode() {
                    let _ = SetCapture(hwnd);
                }
                let action = host
                    .desktop_scene
                    .on_mouse_down(px as f32 / dpr, py as f32 / dpr, false);
                host.handle_scene_action(action);
                host.render_canvas_frame(0.016);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let (px, py) = lparam_point(lparam);
                let dpr = host.primary.scale_factor.max(1.0) as f32;
                if let Some(updated_cfg) = host
                    .desktop_scene
                    .on_mouse_up(px as f32 / dpr, py as f32 / dpr)
                {
                    if let Err(err) = host.state.apply_scene_config(updated_cfg) {
                        host.show_balloon("布局保存失败", &err, true);
                    }
                    host.sync_scenes_from_state();
                }
                host.render_canvas_frame(0.016);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                host.note_interaction();
                host.mark_onboarding_completed_if_pending();
                let (px, py) = lparam_point(lparam);
                let dpr = host.primary.scale_factor.max(1.0) as f32;
                let action = host
                    .desktop_scene
                    .on_mouse_down(px as f32 / dpr, py as f32 / dpr, true);
                host.handle_scene_action(action);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                host.note_interaction();
                let (sx, sy) = lparam_point(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let wheel_delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                let delta_y = -(wheel_delta as f32) / 120.0 * 100.0;
                let dpr = host.primary.scale_factor.max(1.0) as f32;
                if host
                    .desktop_scene
                    .on_mouse_wheel(pt.x as f32 / dpr, pt.y as f32 / dpr, delta_y)
                {
                    host.render_canvas_frame(0.016);
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                host.mark_onboarding_completed_if_pending();
                match wparam.0 as i32 {
                    HOTKEY_BOSS_KEY => host.toggle_pause(),
                    HOTKEY_EDIT_MODE => host.toggle_edit_mode(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_TRAY_CALLBACK => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                if mouse_msg == WM_LBUTTONUP || mouse_msg == NIN_BALLOONUSERCLICK {
                    host.mark_onboarding_completed_if_pending();
                    spawn_settings_center();
                } else if mouse_msg == WM_RBUTTONUP {
                    host.mark_onboarding_completed_if_pending();
                    let paused = host.state.is_paused_by_user();
                    let edit = host.state.is_edit_mode();
                    let hidden = host.state.is_native_icons_hidden_actual();
                    if let Some(action) = show_tray_popup_menu(hwnd, paused, edit, hidden) {
                        host.handle_tray_action(action);
                    }
                }
                Some(LRESULT(0))
            }
            WM_APP_RELOAD_CONFIG => {
                if wparam.0 == 0 {
                    // External modification (e.g. from orbitdesk-settings.exe)
                    if let Ok(changed) = host.state.reload_config_from_disk() {
                        if changed {
                            host.wake_and_sync_from_config_reload();
                        }
                    }
                } else {
                    // Already synced into AppState (desktop watcher or canvas OLE drop)
                    host.wake_and_sync_from_config_reload();
                }
                Some(LRESULT(0))
            }
            WM_APP_CANVAS_OLE_EVENT => {
                host.drain_canvas_ole_events();
                Some(LRESULT(0))
            }
            WM_APP_SHOW_WELCOME_OR_WAKE => {
                host.handle_wake_from_second_instance();
                Some(LRESULT(0))
            }
            WM_APP_TRASH_DONE => {
                host.wake_and_sync_from_config_reload();
                Some(LRESULT(0))
            }
            WM_APP_NOTIFY_BALLOON => {
                host.drain_balloon_notices();
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_APP_WORK_AREA_CHANGED => {
                host.handle_display_or_dpi_change();
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                let ev = wparam.0 as u32;
                if ev == PBT_APMSUSPEND {
                    host.handle_power_suspend();
                } else if ev == PBT_APMRESUMESUSPEND || ev == PBT_APMRESUMEAUTOMATIC {
                    host.handle_power_resume();
                }
                Some(LRESULT(1))
            }
            WM_QUERYENDSESSION => {
                host.ensure_restored_on_exit();
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    host.ensure_restored_on_exit();
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                host.graceful_exit();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                host.ensure_restored_on_exit();
                PostQuitMessage(0);
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

unsafe extern "system" fn blackhole_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING {
        clamp_windowpos_to_bottom(lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let handled = HOST.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let Some(host) = borrow.as_mut() else {
            return None;
        };

        match msg {
            WM_TIMER => {
                if wparam.0 == TIMER_BH_ANIM {
                    let now = Instant::now();
                    let dt = now
                        .duration_since(host.bh_last_tick)
                        .as_secs_f32()
                        .clamp(0.001, 0.05);
                    host.bh_last_tick = now;
                    host.render_blackhole_frame(dt);
                }
                Some(LRESULT(0))
            }
            WM_APP_OLE_EVENT => {
                host.drain_ole_events();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if host.bh_dragging {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    let dx = cur.x - host.bh_drag_start_cursor.x;
                    let dy = cur.y - host.bh_drag_start_cursor.y;
                    let max_x =
                        host.primary.work_x + (host.primary.work_width - host.bh_size).max(0);
                    let max_y =
                        host.primary.work_y + (host.primary.work_height - host.bh_size).max(0);
                    host.bh_x = (host.bh_drag_start_pos.0 + dx).clamp(host.primary.work_x, max_x);
                    host.bh_y = (host.bh_drag_start_pos.1 + dy).clamp(host.primary.work_y, max_y);
                    host.note_interaction();
                    host.render_blackhole_frame(0.0);
                    return Some(LRESULT(0));
                }

                if !host.bh_tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    host.bh_tracking_leave = true;
                }
                host.note_interaction();
                host.bh_scene.set_hover(true);
                if !host.bh_timer_running {
                    host.render_blackhole_frame(0.016);
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                host.bh_tracking_leave = false;
                host.bh_scene.set_hover(false);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                host.note_interaction();
                if is_alt_pressed() {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    host.bh_dragging = true;
                    host.bh_drag_start_cursor = cur;
                    host.bh_drag_start_pos = (host.bh_x, host.bh_y);
                    let _ = SetCapture(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if host.bh_dragging {
                    host.bh_dragging = false;
                    let _ = ReleaseCapture();
                    let center_x = host.bh_x + host.bh_size / 2;
                    let center_y = host.bh_y + host.bh_size / 2;
                    let x_ratio = ((center_x - host.primary.work_x) as f64)
                        / (host.primary.work_width.max(1) as f64);
                    let y_ratio = ((center_y - host.primary.work_y) as f64)
                        / (host.primary.work_height.max(1) as f64);
                    let _ = host.state.update_black_hole_position(x_ratio, y_ratio);
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                host.note_interaction();
                host.mark_onboarding_completed_if_pending();
                let count = host.state.trash_stats().item_count;
                let edit = host.state.is_edit_mode();
                let paused = host.state.is_paused_by_user();
                if let Some(action) = show_blackhole_popup_menu(hwnd, count, edit, paused) {
                    host.handle_blackhole_menu_action(action);
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                host.graceful_exit();
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}
