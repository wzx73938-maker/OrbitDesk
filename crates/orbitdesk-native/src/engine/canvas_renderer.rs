//! Pure-Rust `tiny-skia` Desktop Canvas Renderer & Interaction Scene (`DesktopScene`).
//!
//! Renders all enabled anchors (Rope, Branch, Orbit), lazily-cached `64x64` PNG icons
//! inside frosted theme-matched rounded glass tiles with vector fallbacks, golden pin
//! badges, pagination pills, compact micro-pills/buds, and the full Spatial Edit Mode
//! overlay (2px themed border, top-center glass Edit HUD bar, draggable anchor/branch/orbit
//! handles, and dynamic 1px dashed magnetic snap guides).

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, Paint, Path, PathBuilder,
    Pixmap, PixmapMut, PixmapPaint, Point, RadialGradient, Rect, SpreadMode, Stroke, StrokeDash,
    Transform,
};

use crate::schema::{
    AnchorItem, AnchorMorphology, AnchorSourceType, HoverStyle, MonitorAnchorCoord,
    MorphologyConfig, OrbitDeskConfig, PhysicsAnchor, PhysicsParams, SnapEdge,
};

use super::branch::BranchSim;
use super::orbit::OrbitSim;
use super::rope::{resolve_monitor_anchor_coord, Point2D, RopeSim};
use super::themes::{theme_palette, ThemePalette};

const BASE_ICON_SIZE: f32 = 44.0;
const ICON_GLYPH_SIZE: f32 = 28.0;
const SNAP_THRESHOLD_PX: f32 = 16.0;
const SNAP_RATIOS: [f32; 5] = [0.0, 1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0];
const STATIONARY_SPEED_THRESHOLD_PX_S: f32 = 2.0;
pub const LAUNCH_PULSE_DURATION_SEC: f32 = 0.28;

/// Floating glass tooltip metadata returned to the Win32 host for crisp native text rendering
/// in window-local CSS coordinates.
#[derive(Debug, Clone)]
pub struct HoverLabel {
    pub text: String,
    pub badge: String,
    pub x: f32, // Window-local CSS px (monitor_x - viewport_origin_css_x)
    pub y: f32, // Window-local CSS px (monitor_y - viewport_origin_css_y)
    pub is_light: bool,
}

/// Top-center Spatial Edit Mode HUD button geometry returned to the Win32 host.
#[derive(Debug, Clone)]
pub struct EditHudButton {
    pub id: String, // "add-rope" | "add-branch" | "add-orbit" | "auto-classify" | "toggle-snap" | "done"
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub active: bool,
}

/// High-level action emitted by pointer clicks inside `DesktopScene`.
#[derive(Debug, Clone)]
pub enum SceneAction {
    None,
    Launch {
        target_path: String,
        args: Option<String>,
    },
    OpenItemMenu {
        anchor_id: String,
        item_id: String,
        css_x: f32,
        css_y: f32,
    },
    ConfigModified(OrbitDeskConfig),
    TriggerAutoClassify,
    ExitEditMode,
}

enum AnchorSim {
    Rope(RopeSim),
    Branch(BranchSim),
    Orbit(OrbitSim),
}

impl AnchorSim {
    fn anchor_id(&self) -> &str {
        match self {
            AnchorSim::Rope(r) => &r.anchor_id,
            AnchorSim::Branch(b) => &b.anchor_id,
            AnchorSim::Orbit(o) => &o.anchor_id,
        }
    }

    fn wake(&mut self) {
        match self {
            AnchorSim::Rope(r) => r.wake(),
            AnchorSim::Branch(b) => b.wake(),
            AnchorSim::Orbit(o) => o.wake(),
        }
    }

    fn is_sleeping(&self) -> bool {
        match self {
            AnchorSim::Rope(r) => r.is_sleeping(),
            AnchorSim::Branch(b) => b.is_sleeping(),
            AnchorSim::Orbit(o) => o.is_sleeping(),
        }
    }

    fn set_pointer(&mut self, x: f32, y: f32) -> bool {
        match self {
            AnchorSim::Rope(r) => r.set_pointer(x, y),
            AnchorSim::Branch(b) => b.set_pointer(x, y),
            AnchorSim::Orbit(o) => o.set_pointer(x, y),
        }
    }

    fn clear_pointer(&mut self) {
        match self {
            AnchorSim::Rope(r) => r.clear_pointer(),
            AnchorSim::Branch(b) => b.clear_pointer(),
            AnchorSim::Orbit(o) => o.clear_pointer(),
        }
    }

    fn on_wheel(&mut self, x: f32, y: f32, delta_y: f32) -> bool {
        match self {
            AnchorSim::Rope(r) => r.on_wheel(x, y, delta_y),
            AnchorSim::Branch(b) => b.on_wheel(x, y, delta_y),
            AnchorSim::Orbit(o) => o.on_wheel(x, y, delta_y),
        }
    }

    fn step(&mut self, dt_sec: f32) {
        match self {
            AnchorSim::Rope(r) => r.step(dt_sec),
            AnchorSim::Branch(b) => b.step(dt_sec),
            AnchorSim::Orbit(o) => o.step(dt_sec),
        }
    }
}

#[derive(Debug, Clone)]
enum DragTarget {
    Pin { anchor_id: String, point_index: usize },
    BranchTip { anchor_id: String },
    OrbitRadius { anchor_id: String },
}

#[derive(Debug, Default, Clone)]
struct SnapGuides {
    vertical: Vec<f32>,
    horizontal: Vec<f32>,
}

#[derive(Debug, Clone)]
struct LaunchPulse {
    anchor_id: String,
    item_id: String,
    elapsed_sec: f32,
}

/// Evaluates the 280ms tactile click-launch curve:
/// - `0..60ms`: quick tactile press dip `1.0 -> 0.88`
/// - `60..170ms`: crisp spring pop `0.88 -> 1.14`
/// - `170..280ms`: smooth settle `1.14 -> 1.0`
/// Returns `(scale_multiplier, ring_progress_0_to_1)`.
#[inline]
fn eval_launch_pulse(elapsed_sec: f32) -> (f32, f32) {
    let t = elapsed_sec.clamp(0.0, LAUNCH_PULSE_DURATION_SEC);
    let smooth = |u: f32| {
        let c = u.clamp(0.0, 1.0);
        c * c * (3.0 - 2.0 * c)
    };
    let scale_mul = if t < 0.060 {
        let u = smooth(t / 0.060);
        1.0 + (0.88 - 1.0) * u
    } else if t < 0.170 {
        let u = smooth((t - 0.060) / 0.110);
        0.88 + (1.14 - 0.88) * u
    } else {
        let u = smooth((t - 0.170) / 0.110);
        1.14 + (1.0 - 1.14) * u
    };
    let ring_progress = (t / LAUNCH_PULSE_DURATION_SEC).clamp(0.0, 1.0);
    (scale_mul, ring_progress)
}

#[inline]
fn find_launch_pulse<'a>(
    pulses: &'a [LaunchPulse],
    anchor_id: &str,
    item_id: &str,
) -> Option<&'a LaunchPulse> {
    pulses
        .iter()
        .find(|p| p.anchor_id == anchor_id && p.item_id == item_id)
}

#[inline]
fn adaptive_stroke_shadow_rgba(palette: &ThemePalette, is_heavy: bool) -> [u8; 4] {
    if palette.is_light {
        if is_heavy {
            [24, 24, 30, 56]
        } else {
            [24, 24, 30, 44]
        }
    } else if is_heavy {
        [4, 6, 14, 118]
    } else {
        [4, 6, 14, 96]
    }
}

pub struct DesktopScene {
    config: OrbitDeskConfig,
    monitor_css_w: f32,
    monitor_css_h: f32,
    viewport_origin_css_x: f32,
    viewport_origin_css_y: f32,
    dpr: f32,
    edit_mode: bool,

    sims: Vec<AnchorSim>,
    icon_cache: HashMap<String, Option<Pixmap>>,
    launch_pulses: Vec<LaunchPulse>,

    // Edit Mode state
    snap_enabled: bool,
    drag_target: Option<DragTarget>,
    drag_modified: bool,
    snap_guides: SnapGuides,
    hovered_hud_id: Option<String>,
    pressed_hud_id: Option<String>,
    pressed_hud_flash_sec: f32,
    pointer_x: f32,
    pointer_y: f32,
    pointer_present: bool,

    // Forces at least one render after config/edit/UI state changes
    dirty: bool,
}

impl DesktopScene {
    pub fn new(
        config: &OrbitDeskConfig,
        monitor_css_w: f32,
        monitor_css_h: f32,
        dpr: f32,
    ) -> Self {
        let mut scene = Self {
            config: config.clone(),
            monitor_css_w: monitor_css_w.max(320.0),
            monitor_css_h: monitor_css_h.max(240.0),
            viewport_origin_css_x: 0.0,
            viewport_origin_css_y: 0.0,
            dpr: dpr.clamp(0.5, 4.0),
            edit_mode: false,
            sims: Vec::new(),
            icon_cache: HashMap::new(),
            launch_pulses: Vec::new(),
            snap_enabled: true,
            drag_target: None,
            drag_modified: false,
            snap_guides: SnapGuides::default(),
            hovered_hud_id: None,
            pressed_hud_id: None,
            pressed_hud_flash_sec: 0.0,
            pointer_x: 0.0,
            pointer_y: 0.0,
            pointer_present: false,
            dirty: true,
        };
        scene.rebuild_or_sync_sims();
        scene
    }

    /// Sets the top-left origin (in monitor work-area CSS pixels) of the compacted
    /// host layered window / DIB surface.
    pub fn set_viewport_origin(&mut self, origin_css_x: f32, origin_css_y: f32) {
        let ox = if origin_css_x.is_finite() {
            origin_css_x
        } else {
            0.0
        };
        let oy = if origin_css_y.is_finite() {
            origin_css_y
        } else {
            0.0
        };
        if (self.viewport_origin_css_x - ox).abs() > 1e-3
            || (self.viewport_origin_css_y - oy).abs() > 1e-3
        {
            self.viewport_origin_css_x = ox;
            self.viewport_origin_css_y = oy;
            self.dirty = true;
        }
    }

    /// Computes a tight union bounding box `(x, y, width, height)` in monitor CSS
    /// pixels covering all enabled anchors, or `None` when in edit mode or when no
    /// enabled anchors exist (signaling the host to use the full monitor work area).
    pub fn compute_compact_bounds_css(&self) -> Option<(f32, f32, f32, f32)> {
        if self.edit_mode {
            return None;
        }

        let vw = self.monitor_css_w;
        let vh = self.monitor_css_h;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut has_any = false;

        for anchor in &self.config.anchors {
            if !anchor.enabled {
                continue;
            }
            has_any = true;
            match anchor.morphology {
                AnchorMorphology::Rope => {
                    let pts: Vec<Point2D> = if anchor.anchor_points.is_empty() {
                        vec![
                            Point2D { x: 160.0, y: 36.0 },
                            Point2D { x: 680.0, y: 36.0 },
                        ]
                    } else {
                        anchor
                            .anchor_points
                            .iter()
                            .take(2)
                            .map(|pt| resolve_monitor_anchor_coord(pt, vw, vh))
                            .collect()
                    };
                    let mut p_min_x = f32::INFINITY;
                    let mut p_max_x = f32::NEG_INFINITY;
                    let mut p_min_y = f32::INFINITY;
                    let mut p_max_y = f32::NEG_INFINITY;
                    for p in &pts {
                        p_min_x = p_min_x.min(p.x);
                        p_max_x = p_max_x.max(p.x);
                        p_min_y = p_min_y.min(p.y);
                        p_max_y = p_max_y.max(p.y);
                    }
                    let sag_px = if pts.len() >= 2 {
                        let span = (pts[1].x - pts[0].x).hypot(pts[1].y - pts[0].y).max(40.0);
                        let rope_sag = anchor.morphology_config.rope_sag.unwrap_or(0.18) as f32;
                        if rope_sag <= 1.2 {
                            span * rope_sag.clamp(0.02, 0.85)
                        } else {
                            rope_sag.clamp(8.0, span * 0.85)
                        }
                    } else {
                        (anchor.morphology_config.branch_length_px.unwrap_or(340.0) as f32)
                            .max(80.0)
                    };
                    min_x = min_x.min(p_min_x - 110.0);
                    max_x = max_x.max(p_max_x + 110.0);
                    min_y = min_y.min(p_min_y - 24.0);
                    max_y = max_y.max(p_max_y + sag_px + 150.0);
                }
                AnchorMorphology::Branch => {
                    let root = anchor
                        .anchor_points
                        .first()
                        .map(|pt| resolve_monitor_anchor_coord(pt, vw, vh))
                        .unwrap_or(Point2D {
                            x: 0.0,
                            y: vh * 0.35,
                        });
                    let len = (anchor.morphology_config.branch_length_px.unwrap_or(220.0) as f32)
                        .clamp(90.0, 640.0);
                    let pad = len + 130.0;
                    min_x = min_x.min(root.x - pad);
                    max_x = max_x.max(root.x + pad);
                    min_y = min_y.min(root.y - pad);
                    max_y = max_y.max(root.y + pad);
                }
                AnchorMorphology::Orbit => {
                    let center = anchor
                        .anchor_points
                        .first()
                        .map(|pt| resolve_monitor_anchor_coord(pt, vw, vh))
                        .unwrap_or(Point2D {
                            x: vw * 0.5,
                            y: vh * 0.5,
                        });
                    let r = (anchor.morphology_config.orbit_radius_px.unwrap_or(92.0) as f32)
                        .clamp(48.0, 360.0);
                    let pad = r * 1.55 + 110.0;
                    min_x = min_x.min(center.x - pad);
                    max_x = max_x.max(center.x + pad);
                    min_y = min_y.min(center.y - pad);
                    max_y = max_y.max(center.y + pad);
                }
            }
        }

        if !has_any || !min_x.is_finite() || !min_y.is_finite() {
            return None;
        }

        let x0 = min_x.clamp(0.0, vw);
        let y0 = min_y.clamp(0.0, vh);
        let x1 = max_x.clamp(0.0, vw);
        let y1 = max_y.clamp(0.0, vh);

        let min_w = 300.0_f32.min(vw);
        let min_h = 180.0_f32.min(vh);
        let mut w = (x1 - x0).max(min_w);
        let mut h = (y1 - y0).max(min_h);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let clamped_x = (cx - w * 0.5).clamp(0.0, (vw - w).max(0.0));
        let clamped_y = (cy - h * 0.5).clamp(0.0, (vh - h).max(0.0));
        w = w.min(vw - clamped_x);
        h = h.min(vh - clamped_y);

        Some((clamped_x, clamped_y, w, h))
    }

    #[inline]
    pub fn active_launch_pulse_count(&self) -> usize {
        self.launch_pulses.len()
    }

    fn record_launch_pulse(&mut self, anchor_id: String, item_id: String) {
        self.launch_pulses
            .retain(|p| !(p.anchor_id == anchor_id && p.item_id == item_id));
        self.launch_pulses.push(LaunchPulse {
            anchor_id,
            item_id,
            elapsed_sec: 0.0,
        });
        self.dirty = true;
    }

    pub fn sync_config(
        &mut self,
        config: &OrbitDeskConfig,
        monitor_css_w: f32,
        monitor_css_h: f32,
        dpr: f32,
        edit_mode: bool,
    ) {
        self.config = config.clone();
        self.monitor_css_w = monitor_css_w.max(320.0);
        self.monitor_css_h = monitor_css_h.max(240.0);
        self.dpr = dpr.clamp(0.5, 4.0);
        if self.edit_mode != edit_mode {
            self.edit_mode = edit_mode;
            if !edit_mode {
                self.drag_target = None;
                self.drag_modified = false;
                self.snap_guides.vertical.clear();
                self.snap_guides.horizontal.clear();
                self.hovered_hud_id = None;
                self.pressed_hud_id = None;
                self.pressed_hud_flash_sec = 0.0;
            }
        }
        self.rebuild_or_sync_sims();
        self.dirty = true;
    }

    pub fn wake(&mut self) {
        self.dirty = true;
        for sim in &mut self.sims {
            sim.wake();
        }
    }

    pub fn is_sleeping(&self) -> bool {
        if self.dirty
            || self.drag_target.is_some()
            || !self.launch_pulses.is_empty()
            || self.pressed_hud_flash_sec > 0.0
        {
            return false;
        }
        self.sims.iter().all(|s| s.is_sleeping())
    }

    pub fn on_pointer_move(&mut self, css_x: f32, css_y: f32, alt_down: bool) -> bool {
        let mx = css_x + self.viewport_origin_css_x;
        let my = css_y + self.viewport_origin_css_y;
        self.pointer_present = true;
        self.pointer_x = mx;
        self.pointer_y = my;

        if self.edit_mode {
            if let Some(target) = self.drag_target.clone() {
                self.update_edit_drag(&target, mx, my, alt_down);
                self.dirty = true;
                return true;
            }
            let buttons = self.compute_edit_hud_buttons_monitor();
            let next_hud = buttons
                .iter()
                .find(|b| mx >= b.x && mx <= b.x + b.w && my >= b.y && my <= b.y + b.h)
                .map(|b| b.id.clone());
            if next_hud != self.hovered_hud_id {
                self.hovered_hud_id = next_hud;
                self.dirty = true;
                return true;
            }
            return false;
        }

        let mut woke = false;
        for sim in &mut self.sims {
            if sim.set_pointer(mx, my) {
                woke = true;
            }
        }
        if woke {
            self.dirty = true;
        }
        woke
    }

    pub fn on_pointer_leave(&mut self) {
        self.pointer_present = false;
        self.hovered_hud_id = None;
        self.pressed_hud_id = None;
        self.pressed_hud_flash_sec = 0.0;
        for sim in &mut self.sims {
            sim.clear_pointer();
        }
        self.dirty = true;
    }

    pub fn on_mouse_down(&mut self, css_x: f32, css_y: f32, right_button: bool) -> SceneAction {
        let mx = css_x + self.viewport_origin_css_x;
        let my = css_y + self.viewport_origin_css_y;
        self.pointer_present = true;
        self.pointer_x = mx;
        self.pointer_y = my;

        if self.edit_mode {
            if right_button {
                return SceneAction::None;
            }

            // 1) Check Edit HUD bar buttons first
            for btn in self.compute_edit_hud_buttons_monitor() {
                if mx >= btn.x && mx <= btn.x + btn.w && my >= btn.y && my <= btn.y + btn.h {
                    self.pressed_hud_id = Some(btn.id.clone());
                    self.pressed_hud_flash_sec = 0.14;
                    self.dirty = true;
                    return self.handle_edit_hud_click(&btn.id);
                }
            }

            // 2) Check draggable anchor handles
            if let Some(target) = self.hit_test_edit_handle(mx, my) {
                self.drag_target = Some(target);
                self.drag_modified = false;
                self.dirty = true;
            }
            return SceneAction::None;
        }

        // Live Mode: check icons (reverse order so top-most anchor wins)
        let mut launched_pulse: Option<(String, String)> = None;
        let mut pending_action = SceneAction::None;

        for sim in self.sims.iter_mut().rev() {
            match sim {
                AnchorSim::Rope(r) => {
                    if !right_button && r.click_pager_if_hit(mx, my) {
                        self.dirty = true;
                        return SceneAction::None;
                    }
                    if let Some(idx) = r.hit_test_icon(mx, my, 6.0) {
                        if let Some(pose) = r.icons.get(idx) {
                            let item = pose.item.clone();
                            let anchor_id = r.anchor_id.clone();
                            if right_button {
                                return SceneAction::OpenItemMenu {
                                    anchor_id,
                                    item_id: item.id,
                                    css_x,
                                    css_y,
                                };
                            } else {
                                r.apply_item_impulse(idx, 18.0, 210.0);
                                launched_pulse = Some((anchor_id, item.id));
                                pending_action = SceneAction::Launch {
                                    target_path: item.target_path,
                                    args: item.args,
                                };
                                break;
                            }
                        }
                    }
                }
                AnchorSim::Branch(b) => {
                    if !right_button && b.click_pager_if_hit(mx, my) {
                        self.dirty = true;
                        return SceneAction::None;
                    }
                    if let Some(idx) = b.hit_test_icon(mx, my, 6.0) {
                        if let Some(pose) = b.icons.get(idx) {
                            let item = pose.item.clone();
                            let anchor_id = b.anchor_id.clone();
                            if right_button {
                                return SceneAction::OpenItemMenu {
                                    anchor_id,
                                    item_id: item.id,
                                    css_x,
                                    css_y,
                                };
                            } else {
                                b.apply_item_impulse(idx, 40.0, 180.0);
                                launched_pulse = Some((anchor_id, item.id));
                                pending_action = SceneAction::Launch {
                                    target_path: item.target_path,
                                    args: item.args,
                                };
                                break;
                            }
                        }
                    }
                }
                AnchorSim::Orbit(o) => {
                    if !right_button && o.click_pager_if_hit(mx, my) {
                        self.dirty = true;
                        return SceneAction::None;
                    }
                    if let Some(idx) = o.hit_test_icon(mx, my, 6.0) {
                        if let Some(pose) = o.icons.get(idx) {
                            let item = pose.item.clone();
                            let anchor_id = o.anchor_id.clone();
                            if right_button {
                                return SceneAction::OpenItemMenu {
                                    anchor_id,
                                    item_id: item.id,
                                    css_x,
                                    css_y,
                                };
                            } else {
                                o.pulse(1.0);
                                launched_pulse = Some((anchor_id, item.id));
                                pending_action = SceneAction::Launch {
                                    target_path: item.target_path,
                                    args: item.args,
                                };
                                break;
                            }
                        }
                    }
                }
            }
        }

        if let Some((anchor_id, item_id)) = launched_pulse {
            self.record_launch_pulse(anchor_id, item_id);
        }
        pending_action
    }

    pub fn on_mouse_up(&mut self, css_x: f32, css_y: f32) -> Option<OrbitDeskConfig> {
        let _mx = css_x + self.viewport_origin_css_x;
        let _my = css_y + self.viewport_origin_css_y;
        self.snap_guides.vertical.clear();
        self.snap_guides.horizontal.clear();
        let was_dragging = self.drag_target.take().is_some();
        let modified = self.drag_modified;
        self.drag_modified = false;
        if self.pressed_hud_id.is_some() && self.pressed_hud_flash_sec <= 0.04 {
            self.pressed_hud_id = None;
            self.pressed_hud_flash_sec = 0.0;
            self.dirty = true;
        }
        if was_dragging {
            self.dirty = true;
        }
        if was_dragging && modified {
            Some(self.config.clone())
        } else {
            None
        }
    }

    pub fn on_mouse_wheel(&mut self, css_x: f32, css_y: f32, delta_y: f32) -> bool {
        if self.edit_mode {
            return false;
        }
        let mx = css_x + self.viewport_origin_css_x;
        let my = css_y + self.viewport_origin_css_y;
        for sim in self.sims.iter_mut().rev() {
            if sim.on_wheel(mx, my, delta_y) {
                self.dirty = true;
                return true;
            }
        }
        false
    }

    /// Steps all anchor physics simulations and renders directly into `pixmap`
    /// (zero-copy `PixmapMut<'_>` backed by the host DIBSection).
    /// Returns `(is_sleeping, optional_hover_label, edit_hud_buttons_if_edit_mode)`
    /// with overlay coordinates in window-local CSS pixels.
    pub fn step_and_render(
        &mut self,
        dt_sec: f32,
        pixmap: &mut PixmapMut<'_>,
    ) -> (bool, Option<HoverLabel>, Vec<EditHudButton>) {
        let dt = dt_sec.clamp(0.0, 0.05);
        for sim in &mut self.sims {
            sim.step(dt);
        }

        // Advance active 280ms tactile click-launch pulses and prune expired ones
        if !self.launch_pulses.is_empty() {
            for pulse in &mut self.launch_pulses {
                pulse.elapsed_sec += dt;
            }
            self.launch_pulses
                .retain(|p| p.elapsed_sec < LAUNCH_PULSE_DURATION_SEC);
        }

        // Advance tactile Edit HUD button press pulse
        if self.pressed_hud_flash_sec > 0.0 {
            self.pressed_hud_flash_sec = (self.pressed_hud_flash_sec - dt).max(0.0);
            if self.pressed_hud_flash_sec <= 0.0 {
                self.pressed_hud_id = None;
            }
        }

        pixmap.fill(Color::TRANSPARENT);

        let palette = theme_palette(&self.config.theme.active_theme_id);
        let glass_opacity = (self.config.theme.glass_opacity as f32).clamp(0.25, 1.0);
        let dpr = self.dpr;
        let origin_x = self.viewport_origin_css_x;
        let origin_y = self.viewport_origin_css_y;

        // Pre-warm icon cache for visible items before immutable draw passes
        let mut keys_to_load: Vec<String> = Vec::new();
        for sim in &self.sims {
            match sim {
                AnchorSim::Rope(r) => {
                    for ic in &r.icons {
                        if !ic.item.icon_cache_key.is_empty()
                            && !self.icon_cache.contains_key(&ic.item.icon_cache_key)
                        {
                            keys_to_load.push(ic.item.icon_cache_key.clone());
                        }
                    }
                }
                AnchorSim::Branch(b) => {
                    for ic in &b.icons {
                        if !ic.item.icon_cache_key.is_empty()
                            && !self.icon_cache.contains_key(&ic.item.icon_cache_key)
                        {
                            keys_to_load.push(ic.item.icon_cache_key.clone());
                        }
                    }
                }
                AnchorSim::Orbit(o) => {
                    for ic in &o.icons {
                        if !ic.item.icon_cache_key.is_empty()
                            && !self.icon_cache.contains_key(&ic.item.icon_cache_key)
                        {
                            keys_to_load.push(ic.item.icon_cache_key.clone());
                        }
                    }
                }
            }
        }
        for key in keys_to_load {
            let loaded = load_cached_icon_pixmap(&key);
            self.icon_cache.insert(key, loaded);
        }

        // Render every anchor morphology
        for sim in &self.sims {
            match sim {
                AnchorSim::Rope(r) => {
                    render_rope(
                        pixmap,
                        r,
                        &palette,
                        glass_opacity,
                        dpr,
                        origin_x,
                        origin_y,
                        &self.icon_cache,
                        &self.launch_pulses,
                    );
                }
                AnchorSim::Branch(b) => {
                    render_branch(
                        pixmap,
                        b,
                        &palette,
                        glass_opacity,
                        dpr,
                        origin_x,
                        origin_y,
                        &self.icon_cache,
                        &self.launch_pulses,
                    );
                }
                AnchorSim::Orbit(o) => {
                    render_orbit(
                        pixmap,
                        o,
                        &palette,
                        glass_opacity,
                        dpr,
                        origin_x,
                        origin_y,
                        &self.icon_cache,
                        &self.launch_pulses,
                    );
                }
            }
        }

        // Compute active hover label (only in Live mode, returned in window-local CSS coords)
        let hover_label = if self.edit_mode {
            None
        } else {
            self.compute_hover_label(&palette)
        };

        // Spatial Edit Mode overlay (2px border, snap guides, anchor handles, top-center glass HUD)
        let edit_buttons = if self.edit_mode {
            let monitor_buttons = self.compute_edit_hud_buttons_monitor();
            self.render_edit_overlay(pixmap, &palette, &monitor_buttons);
            monitor_buttons
                .into_iter()
                .map(|mut b| {
                    b.x -= origin_x;
                    b.y -= origin_y;
                    b
                })
                .collect()
        } else {
            Vec::new()
        };

        self.dirty = false;
        let sleeping = self.is_sleeping();
        (sleeping, hover_label, edit_buttons)
    }

    /// Drops decoded PNG icon pixmaps on deep sleep to keep resident memory ultra-lean.
    pub fn clear_icon_cache(&mut self) {
        self.icon_cache.clear();
        self.icon_cache.shrink_to_fit();
    }

    // -----------------------------------------------------------------------
    // Internal Sync, Hover Label, & Edit Mode Helpers
    // -----------------------------------------------------------------------

    fn rebuild_or_sync_sims(&mut self) {
        let vw = self.monitor_css_w;
        let vh = self.monitor_css_h;
        let reduce = self.config.performance.reduce_motion;

        let mut existing: HashMap<String, AnchorSim> = self
            .sims
            .drain(..)
            .map(|s| (s.anchor_id().to_string(), s))
            .collect();

        let mut next_sims = Vec::with_capacity(self.config.anchors.len());
        for anchor in &self.config.anchors {
            if !anchor.enabled {
                continue;
            }
            let reused = existing.remove(&anchor.id).and_then(|sim| match (&anchor.morphology, sim) {
                (AnchorMorphology::Rope, AnchorSim::Rope(mut r)) => {
                    r.sync_from_anchor(anchor, vw, vh, reduce);
                    Some(AnchorSim::Rope(r))
                }
                (AnchorMorphology::Branch, AnchorSim::Branch(mut b)) => {
                    b.sync_from_anchor(anchor, vw, vh, reduce);
                    Some(AnchorSim::Branch(b))
                }
                (AnchorMorphology::Orbit, AnchorSim::Orbit(mut o)) => {
                    o.sync_from_anchor(anchor, vw, vh, reduce);
                    Some(AnchorSim::Orbit(o))
                }
                _ => None,
            });

            let sim = reused.unwrap_or_else(|| match anchor.morphology {
                AnchorMorphology::Rope => {
                    AnchorSim::Rope(RopeSim::from_anchor(anchor, vw, vh, reduce))
                }
                AnchorMorphology::Branch => {
                    AnchorSim::Branch(BranchSim::from_anchor(anchor, vw, vh, reduce))
                }
                AnchorMorphology::Orbit => {
                    AnchorSim::Orbit(OrbitSim::from_anchor(anchor, vw, vh, reduce))
                }
            });
            next_sims.push(sim);
        }
        self.sims = next_sims;
    }

    fn compute_hover_label(&self, palette: &ThemePalette) -> Option<HoverLabel> {
        for sim in self.sims.iter().rev() {
            match sim {
                AnchorSim::Rope(r) => {
                    if r.is_collapsed() {
                        continue;
                    }
                    if let Some(fi) = r.focal_index() {
                        if let Some(ic) = r.icons.get(fi) {
                            return Some(self.make_hover_label(
                                &ic.item,
                                ic.x,
                                ic.y + BASE_ICON_SIZE * ic.scale * 0.5 + 18.0,
                                palette.is_light,
                            ));
                        }
                    }
                }
                AnchorSim::Branch(b) => {
                    if b.compact_mode && b.bloom_progress < 0.4 {
                        continue;
                    }
                    if let Some(fi) = b.focal_index() {
                        if let Some(ic) = b.icons.get(fi) {
                            return Some(self.make_hover_label(
                                &ic.item,
                                ic.x,
                                ic.y + BASE_ICON_SIZE * ic.scale * 0.5 + 18.0,
                                palette.is_light,
                            ));
                        }
                    }
                }
                AnchorSim::Orbit(o) => {
                    if o.compact_mode && o.bloom_progress < 0.4 {
                        continue;
                    }
                    if let Some(fi) = o.focal_index() {
                        if let Some(ic) = o.icons.get(fi) {
                            return Some(self.make_hover_label(
                                &ic.item,
                                ic.x,
                                ic.y + BASE_ICON_SIZE * ic.scale * 0.5 + 18.0,
                                palette.is_light,
                            ));
                        }
                    }
                }
            }
        }
        None
    }

    fn make_hover_label(
        &self,
        item: &AnchorItem,
        raw_x: f32,
        raw_y: f32,
        is_light: bool,
    ) -> HoverLabel {
        let monitor_x = raw_x.clamp(84.0, (self.monitor_css_w - 84.0).max(84.0));
        let monitor_y = raw_y.clamp(24.0, (self.monitor_css_h - 36.0).max(24.0));
        HoverLabel {
            text: item.label.clone(),
            badge: source_type_badge(&item.source_type).to_string(),
            x: monitor_x - self.viewport_origin_css_x,
            y: monitor_y - self.viewport_origin_css_y,
            is_light,
        }
    }

    fn compute_edit_hud_buttons_monitor(&self) -> Vec<EditHudButton> {
        let specs: [(&str, &str, f32, bool); 6] = [
            ("add-rope", "+ 吊绳", 76.0, false),
            ("add-branch", "+ 树枝", 76.0, false),
            ("add-orbit", "+ 星轨", 76.0, false),
            ("auto-classify", "一键分类", 86.0, false),
            ("toggle-snap", "磁吸", 64.0, self.snap_enabled),
            ("done", "完成", 68.0, true),
        ];
        let gap = 8.0_f32;
        let btn_h = 30.0_f32;
        let total_w: f32 =
            specs.iter().map(|s| s.2).sum::<f32>() + gap * (specs.len() as f32 - 1.0);
        let columns = if total_w + 32.0 <= self.monitor_css_w { specs.len() } else { 3 };
        let mut out = Vec::with_capacity(specs.len());
        for (row, buttons) in specs.chunks(columns).enumerate() {
            let width = buttons.iter().map(|s| s.2 + gap).sum::<f32>() - gap;
            let mut x = (self.monitor_css_w - width) * 0.5;
            for &(id, label, w, active) in buttons {
                out.push(EditHudButton {
                    id: id.to_string(),
                    label: label.to_string(),
                    x,
                    y: 18.0 + row as f32 * (btn_h + gap),
                    w,
                    h: btn_h,
                    active,
                });
                x += w + gap;
            }
        }
        out
    }

    fn handle_edit_hud_click(&mut self, id: &str) -> SceneAction {
        match id {
            "add-rope" => {
                let anchor = self.create_new_anchor(AnchorMorphology::Rope);
                self.config.anchors.push(anchor);
                self.rebuild_or_sync_sims();
                self.dirty = true;
                SceneAction::ConfigModified(self.config.clone())
            }
            "add-branch" => {
                let anchor = self.create_new_anchor(AnchorMorphology::Branch);
                self.config.anchors.push(anchor);
                self.rebuild_or_sync_sims();
                self.dirty = true;
                SceneAction::ConfigModified(self.config.clone())
            }
            "add-orbit" => {
                let anchor = self.create_new_anchor(AnchorMorphology::Orbit);
                self.config.anchors.push(anchor);
                self.rebuild_or_sync_sims();
                self.dirty = true;
                SceneAction::ConfigModified(self.config.clone())
            }
            "auto-classify" => SceneAction::TriggerAutoClassify,
            "toggle-snap" => {
                self.snap_enabled = !self.snap_enabled;
                self.dirty = true;
                SceneAction::None
            }
            "done" => {
                self.edit_mode = false;
                self.drag_target = None;
                self.drag_modified = false;
                self.snap_guides.vertical.clear();
                self.snap_guides.horizontal.clear();
                self.hovered_hud_id = None;
                self.pressed_hud_id = None;
                self.pressed_hud_flash_sec = 0.0;
                self.dirty = true;
                SceneAction::ExitEditMode
            }
            _ => SceneAction::None,
        }
    }

    fn create_new_anchor(&self, morphology: AnchorMorphology) -> PhysicsAnchor {
        let count = self.config.anchors.len();
        let id = format!("anchor-{}", uuid::Uuid::new_v4());
        let mon = "primary".to_string();
        match morphology {
            AnchorMorphology::Rope => {
                let y = (0.06 + (count as f64 * 0.08) % 0.32).clamp(0.04, 0.45);
                PhysicsAnchor {
                    id,
                    name: format!("吊绳 {}", count + 1),
                    enabled: true,
                    monitor_id: mon.clone(),
                    morphology: AnchorMorphology::Rope,
                    anchor_points: vec![
                        MonitorAnchorCoord {
                            monitor_id: mon.clone(),
                            x_ratio: 0.16,
                            y_ratio: y,
                            offset_x: 0.0,
                            offset_y: 0.0,
                            snap_edge: SnapEdge::None,
                        },
                        MonitorAnchorCoord {
                            monitor_id: mon,
                            x_ratio: 0.84,
                            y_ratio: y,
                            offset_x: 0.0,
                            offset_y: 0.0,
                            snap_edge: SnapEdge::None,
                        },
                    ],
                    morphology_config: MorphologyConfig {
                        rope_sag: Some(0.20),
                        ..MorphologyConfig::default()
                    },
                    physics_params: PhysicsParams {
                        stiffness: 0.85,
                        damping: 0.988,
                        gravity: 980.0,
                        sway_amplitude: 0.28,
                    },
                    hover_style: HoverStyle::Fisheye,
                    hover_scale: 1.48,
                    compact_mode: false,
                    max_visible_items: 14,
                    items: Vec::new(),
                }
            }
            AnchorMorphology::Branch => {
                let y = (0.34 + (count as f64 * 0.12) % 0.40).clamp(0.18, 0.78);
                PhysicsAnchor {
                    id,
                    name: format!("树枝 {}", count + 1),
                    enabled: true,
                    monitor_id: mon.clone(),
                    morphology: AnchorMorphology::Branch,
                    anchor_points: vec![MonitorAnchorCoord {
                        monitor_id: mon,
                        x_ratio: 0.0,
                        y_ratio: y,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::Left,
                    }],
                    morphology_config: MorphologyConfig {
                        branch_angle_deg: Some(-14.0),
                        branch_spread_deg: Some(58.0),
                        branch_length_px: Some(280.0),
                        ..MorphologyConfig::default()
                    },
                    physics_params: PhysicsParams {
                        stiffness: 0.82,
                        damping: 0.96,
                        gravity: 980.0,
                        sway_amplitude: 0.28,
                    },
                    hover_style: HoverStyle::Fan,
                    hover_scale: 1.48,
                    compact_mode: false,
                    max_visible_items: 14,
                    items: Vec::new(),
                }
            }
            AnchorMorphology::Orbit => {
                let x = (0.72 - (count as f64 * 0.10) % 0.35).clamp(0.25, 0.78);
                let y = (0.50 + (count as f64 * 0.08) % 0.24).clamp(0.25, 0.76);
                PhysicsAnchor {
                    id,
                    name: format!("星轨 {}", count + 1),
                    enabled: true,
                    monitor_id: mon.clone(),
                    morphology: AnchorMorphology::Orbit,
                    anchor_points: vec![MonitorAnchorCoord {
                        monitor_id: mon,
                        x_ratio: x,
                        y_ratio: y,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::None,
                    }],
                    morphology_config: MorphologyConfig {
                        orbit_radius_px: Some(128.0),
                        orbit_auto_rotate_speed: Some(0.22),
                        ..MorphologyConfig::default()
                    },
                    physics_params: PhysicsParams {
                        stiffness: 0.85,
                        damping: 0.985,
                        gravity: 980.0,
                        sway_amplitude: 0.20,
                    },
                    hover_style: HoverStyle::Fisheye,
                    hover_scale: 1.48,
                    compact_mode: false,
                    max_visible_items: 14,
                    items: Vec::new(),
                }
            }
        }
    }

    fn hit_test_edit_handle(&self, css_x: f32, css_y: f32) -> Option<DragTarget> {
        let hit_r2 = 18.0_f32 * 18.0;
        let vw = self.monitor_css_w;
        let vh = self.monitor_css_h;

        for anchor in self.config.anchors.iter().rev() {
            if !anchor.enabled {
                continue;
            }
            match anchor.morphology {
                AnchorMorphology::Rope => {
                    for (idx, pt) in anchor.anchor_points.iter().enumerate() {
                        let p = resolve_monitor_anchor_coord(pt, vw, vh);
                        if (css_x - p.x).powi(2) + (css_y - p.y).powi(2) <= hit_r2 {
                            return Some(DragTarget::Pin {
                                anchor_id: anchor.id.clone(),
                                point_index: idx,
                            });
                        }
                    }
                }
                AnchorMorphology::Branch => {
                    if let Some(pt0) = anchor.anchor_points.first() {
                        let root = resolve_monitor_anchor_coord(pt0, vw, vh);
                        let angle_rad =
                            (anchor.morphology_config.branch_angle_deg.unwrap_or(0.0) as f32)
                                * PI
                                / 180.0;
                        let len =
                            (anchor.morphology_config.branch_length_px.unwrap_or(220.0) as f32)
                                .clamp(90.0, 640.0);
                        let tip_x = root.x + angle_rad.cos() * len;
                        let tip_y = root.y + angle_rad.sin() * len;
                        if (css_x - tip_x).powi(2) + (css_y - tip_y).powi(2) <= hit_r2 {
                            return Some(DragTarget::BranchTip {
                                anchor_id: anchor.id.clone(),
                            });
                        }
                        if (css_x - root.x).powi(2) + (css_y - root.y).powi(2) <= hit_r2 {
                            return Some(DragTarget::Pin {
                                anchor_id: anchor.id.clone(),
                                point_index: 0,
                            });
                        }
                    }
                }
                AnchorMorphology::Orbit => {
                    if let Some(pt0) = anchor.anchor_points.first() {
                        let center = resolve_monitor_anchor_coord(pt0, vw, vh);
                        let r = (anchor.morphology_config.orbit_radius_px.unwrap_or(92.0) as f32)
                            .clamp(48.0, 360.0);
                        let knob_x = center.x + r;
                        let knob_y = center.y;
                        if (css_x - knob_x).powi(2) + (css_y - knob_y).powi(2) <= hit_r2 {
                            return Some(DragTarget::OrbitRadius {
                                anchor_id: anchor.id.clone(),
                            });
                        }
                        if (css_x - center.x).powi(2) + (css_y - center.y).powi(2) <= hit_r2 {
                            return Some(DragTarget::Pin {
                                anchor_id: anchor.id.clone(),
                                point_index: 0,
                            });
                        }
                    }
                }
            }
        }
        None
    }

    fn update_edit_drag(&mut self, target: &DragTarget, css_x: f32, css_y: f32, alt_down: bool) {
        let vw = self.monitor_css_w.max(1.0);
        let vh = self.monitor_css_h.max(1.0);
        let use_snap = self.snap_enabled && !alt_down;

        self.snap_guides.vertical.clear();
        self.snap_guides.horizontal.clear();

        match target {
            DragTarget::Pin {
                anchor_id,
                point_index,
            } => {
                let Some(anchor) = self.config.anchors.iter_mut().find(|a| &a.id == anchor_id)
                else {
                    return;
                };
                if *point_index >= anchor.anchor_points.len() {
                    return;
                }
                let allow_edge = matches!(
                    anchor.morphology,
                    AnchorMorphology::Branch | AnchorMorphology::Rope
                );
                let min_r = if allow_edge { 0.0_f32 } else { 0.02 };
                let max_r = if allow_edge { 1.0_f32 } else { 0.98 };

                let mut x_ratio = (css_x / vw).clamp(0.02, 0.98);
                let mut y_ratio = (css_y / vh).clamp(0.02, 0.98);
                let mut snap_edge = SnapEdge::None;

                if use_snap {
                    for &sr in &SNAP_RATIOS {
                        let gx = sr * vw;
                        if (css_x - gx).abs() <= SNAP_THRESHOLD_PX {
                            x_ratio = sr.clamp(min_r, max_r);
                            self.snap_guides.vertical.push(gx);
                            break;
                        }
                    }
                    for &sr in &SNAP_RATIOS {
                        let gy = sr * vh;
                        if (css_y - gy).abs() <= SNAP_THRESHOLD_PX {
                            y_ratio = sr.clamp(min_r, max_r);
                            self.snap_guides.horizontal.push(gy);
                            break;
                        }
                    }
                    if allow_edge {
                        let at_l = x_ratio <= 0.001;
                        let at_r = x_ratio >= 0.999;
                        let at_t = y_ratio <= 0.001;
                        let at_b = y_ratio >= 0.999;
                        snap_edge = match (at_t, at_b, at_l, at_r) {
                            (true, _, true, _) => SnapEdge::TopLeft,
                            (true, _, _, true) => SnapEdge::TopRight,
                            (_, true, true, _) => SnapEdge::BottomLeft,
                            (_, true, _, true) => SnapEdge::BottomRight,
                            (true, _, _, _) => SnapEdge::Top,
                            (_, true, _, _) => SnapEdge::Bottom,
                            (_, _, true, _) => SnapEdge::Left,
                            (_, _, _, true) => SnapEdge::Right,
                            _ => SnapEdge::None,
                        };
                    }
                }

                if let Some(pt) = anchor.anchor_points.get_mut(*point_index) {
                    pt.x_ratio = x_ratio as f64;
                    pt.y_ratio = y_ratio as f64;
                    pt.offset_x = 0.0;
                    pt.offset_y = 0.0;
                    pt.snap_edge = snap_edge;
                    self.drag_modified = true;
                }
            }
            DragTarget::BranchTip { anchor_id } => {
                let Some(anchor) = self.config.anchors.iter_mut().find(|a| &a.id == anchor_id)
                else {
                    return;
                };
                if let Some(pt0) = anchor.anchor_points.first() {
                    let root = resolve_monitor_anchor_coord(pt0, vw, vh);
                    let dx = css_x - root.x;
                    let dy = css_y - root.y;
                    let len = dx.hypot(dy).clamp(90.0, 640.0);
                    let mut deg = dy.atan2(dx) * 180.0 / PI;
                    if use_snap {
                        let snapped = (deg / 15.0).round() * 15.0;
                        if (deg - snapped).abs() <= 4.5 {
                            deg = snapped;
                        }
                    }
                    anchor.morphology_config.branch_angle_deg = Some(deg as f64);
                    anchor.morphology_config.branch_length_px = Some(len as f64);
                    self.drag_modified = true;
                }
            }
            DragTarget::OrbitRadius { anchor_id } => {
                let Some(anchor) = self.config.anchors.iter_mut().find(|a| &a.id == anchor_id)
                else {
                    return;
                };
                if let Some(pt0) = anchor.anchor_points.first() {
                    let center = resolve_monitor_anchor_coord(pt0, vw, vh);
                    let mut r = (css_x - center.x).hypot(css_y - center.y).clamp(48.0, 360.0);
                    if use_snap {
                        let snapped = (r / 16.0).round() * 16.0;
                        if (r - snapped).abs() <= 5.0 {
                            r = snapped;
                        }
                    }
                    anchor.morphology_config.orbit_radius_px = Some(r as f64);
                    self.drag_modified = true;
                }
            }
        }

        self.rebuild_or_sync_sims();
    }

    fn render_edit_overlay(
        &self,
        pixmap: &mut PixmapMut<'_>,
        palette: &ThemePalette,
        buttons: &[EditHudButton],
    ) {
        let tf = Transform::from_translate(
            -self.viewport_origin_css_x,
            -self.viewport_origin_css_y,
        )
        .post_scale(self.dpr, self.dpr);
        let vw = self.monitor_css_w;
        let vh = self.monitor_css_h;

        // 1) 2px themed work-area border
        if let Some(rect) = Rect::from_xywh(1.0, 1.0, (vw - 2.0).max(1.0), (vh - 2.0).max(1.0)) {
            let path = PathBuilder::from_rect(rect);
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.accent_primary,
                0.85,
            ));
            let stroke = Stroke {
                width: 2.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, tf, None);
        }

        // 2) Dynamic 1px dashed magnetic snap guides
        if !self.snap_guides.vertical.is_empty() || !self.snap_guides.horizontal.is_empty() {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.accent_primary,
                0.78,
            ));
            let stroke = Stroke {
                width: 1.0,
                dash: StrokeDash::new(vec![6.0, 5.0], 0.0),
                ..Stroke::default()
            };
            for &gx in &self.snap_guides.vertical {
                let mut pb = PathBuilder::new();
                pb.move_to(gx, 0.0);
                pb.line_to(gx, vh);
                if let Some(p) = pb.finish() {
                    pixmap.stroke_path(&p, &paint, &stroke, tf, None);
                }
                // Crisp edge lock ticks
                draw_filled_circle(pixmap, gx, 6.0, 2.5, palette.accent_primary, 0.85, tf);
                draw_filled_circle(pixmap, gx, vh - 6.0, 2.5, palette.accent_primary, 0.85, tf);
            }
            for &gy in &self.snap_guides.horizontal {
                let mut pb = PathBuilder::new();
                pb.move_to(0.0, gy);
                pb.line_to(vw, gy);
                if let Some(p) = pb.finish() {
                    pixmap.stroke_path(&p, &paint, &stroke, tf, None);
                }
                draw_filled_circle(pixmap, 6.0, gy, 2.5, palette.accent_primary, 0.85, tf);
                draw_filled_circle(pixmap, vw - 6.0, gy, 2.5, palette.accent_primary, 0.85, tf);
            }
        }

        // 3) Draggable glowing anchor handles (highlighting the actively dragged handle!)
        let mut active_handle_pos: Option<(f32, f32)> = None;
        for anchor in &self.config.anchors {
            if !anchor.enabled {
                continue;
            }
            match anchor.morphology {
                AnchorMorphology::Rope => {
                    for (idx, pt) in anchor.anchor_points.iter().enumerate() {
                        let p = resolve_monitor_anchor_coord(pt, vw, vh);
                        let is_dragged = matches!(
                            &self.drag_target,
                            Some(DragTarget::Pin { anchor_id, point_index })
                                if anchor_id == &anchor.id && *point_index == idx
                        );
                        if is_dragged {
                            active_handle_pos = Some((p.x, p.y));
                        }
                        draw_edit_handle(pixmap, p.x, p.y, palette, false, is_dragged, tf);
                    }
                }
                AnchorMorphology::Branch => {
                    if let Some(pt0) = anchor.anchor_points.first() {
                        let root = resolve_monitor_anchor_coord(pt0, vw, vh);
                        let angle_rad =
                            (anchor.morphology_config.branch_angle_deg.unwrap_or(0.0) as f32)
                                * PI
                                / 180.0;
                        let len =
                            (anchor.morphology_config.branch_length_px.unwrap_or(220.0) as f32)
                                .clamp(90.0, 640.0);
                        let tip_x = root.x + angle_rad.cos() * len;
                        let tip_y = root.y + angle_rad.sin() * len;
                        let root_dragged = matches!(
                            &self.drag_target,
                            Some(DragTarget::Pin { anchor_id, point_index: 0 })
                                if anchor_id == &anchor.id
                        );
                        let tip_dragged = matches!(
                            &self.drag_target,
                            Some(DragTarget::BranchTip { anchor_id })
                                if anchor_id == &anchor.id
                        );
                        if root_dragged {
                            active_handle_pos = Some((root.x, root.y));
                        } else if tip_dragged {
                            active_handle_pos = Some((tip_x, tip_y));
                        }
                        draw_dashed_line(
                            pixmap,
                            root.x,
                            root.y,
                            tip_x,
                            tip_y,
                            palette.accent_cool,
                            tf,
                        );
                        draw_edit_handle(pixmap, root.x, root.y, palette, false, root_dragged, tf);
                        draw_edit_handle(pixmap, tip_x, tip_y, palette, true, tip_dragged, tf);
                    }
                }
                AnchorMorphology::Orbit => {
                    if let Some(pt0) = anchor.anchor_points.first() {
                        let center = resolve_monitor_anchor_coord(pt0, vw, vh);
                        let r = (anchor.morphology_config.orbit_radius_px.unwrap_or(92.0) as f32)
                            .clamp(48.0, 360.0);
                        let knob_x = center.x + r;
                        let knob_y = center.y;
                        let center_dragged = matches!(
                            &self.drag_target,
                            Some(DragTarget::Pin { anchor_id, point_index: 0 })
                                if anchor_id == &anchor.id
                        );
                        let radius_dragged = matches!(
                            &self.drag_target,
                            Some(DragTarget::OrbitRadius { anchor_id })
                                if anchor_id == &anchor.id
                        );
                        if center_dragged {
                            active_handle_pos = Some((center.x, center.y));
                        } else if radius_dragged {
                            active_handle_pos = Some((knob_x, knob_y));
                        }
                        draw_dashed_line(
                            pixmap,
                            center.x,
                            center.y,
                            knob_x,
                            knob_y,
                            palette.accent_cool,
                            tf,
                        );
                        draw_edit_handle(
                            pixmap,
                            center.x,
                            center.y,
                            palette,
                            false,
                            center_dragged,
                            tf,
                        );
                        draw_edit_handle(
                            pixmap,
                            knob_x,
                            knob_y,
                            palette,
                            true,
                            radius_dragged,
                            tf,
                        );
                    }
                }
            }
        }

        // 3.5) Crisp magnetic snap intersection indicator dots where snap lines meet the handle
        if let Some((hx, hy)) = active_handle_pos {
            let dual_axis =
                !self.snap_guides.vertical.is_empty() && !self.snap_guides.horizontal.is_empty();
            for &gx in &self.snap_guides.vertical {
                draw_snap_indicator_dot(pixmap, gx, hy, palette, dual_axis, tf);
            }
            for &gy in &self.snap_guides.horizontal {
                // Avoid double-drawing when vertical + horizontal intersect the exact same handle point
                if !self
                    .snap_guides
                    .vertical
                    .iter()
                    .any(|&gx| (gx - hx).abs() < 1.5)
                {
                    draw_snap_indicator_dot(pixmap, hx, gy, palette, dual_axis, tf);
                }
            }
        }

        // 4) Top-center glass Edit HUD bar + button pills (with hover + pressed polish)
        if let (Some(first), Some(last)) = (buttons.first(), buttons.last()) {
            let bar_x = buttons.iter().map(|b| b.x).fold(first.x, f32::min) - 10.0;
            let bar_y = first.y - 7.0;
            let bar_w = self.monitor_css_w - 2.0 * bar_x;
            let bar_h = last.y + last.h - first.y + 14.0;
            draw_glass_pill(pixmap, bar_x, bar_y, bar_w, bar_h, 15.0, palette, 0.94, false, tf);

            for btn in buttons {
                let hovered = self.hovered_hud_id.as_deref() == Some(btn.id.as_str());
                let pressed = self.pressed_hud_id.as_deref() == Some(btn.id.as_str());
                let is_done = btn.id == "done";
                let dy = if pressed { 1.0 } else { 0.0 };
                let bx = btn.x;
                let by = btn.y + dy;

                if hovered && !pressed {
                    if let Some(glow_path) =
                        rounded_rect_path(bx - 1.5, by - 1.5, btn.w + 3.0, btn.h + 3.0, 10.5)
                    {
                        let mut gp = Paint::default();
                        gp.anti_alias = true;
                        gp.set_color(ThemePalette::skia_color_scaled_alpha(
                            palette.accent_primary,
                            if is_done { 0.34 } else { 0.24 },
                        ));
                        let gs = Stroke {
                            width: 2.2,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&glow_path, &gp, &gs, tf, None);
                    }
                }

                if is_done {
                    if let Some(path) = rounded_rect_path(bx, by, btn.w, btn.h, 9.0) {
                        let base_col = if pressed {
                            ThemePalette::lerp_rgba(palette.accent_primary, [0, 0, 0, 255], 0.16)
                        } else if hovered {
                            ThemePalette::lerp_rgba(
                                palette.accent_primary,
                                [255, 255, 255, 255],
                                0.12,
                            )
                        } else {
                            palette.accent_primary
                        };
                        let mut p = Paint::default();
                        p.anti_alias = true;
                        let a = if pressed || hovered { 0.98 } else { 0.88 };
                        p.set_color(ThemePalette::skia_color_scaled_alpha(base_col, a));
                        pixmap.fill_path(&path, &p, FillRule::Winding, tf, None);

                        // Top specular rim on primary button
                        let mut rim_pb = PathBuilder::new();
                        rim_pb.move_to(bx + 8.0, by + 1.0);
                        rim_pb.line_to(bx + btn.w - 8.0, by + 1.0);
                        if let Some(rim) = rim_pb.finish() {
                            let mut rp = Paint::default();
                            rp.anti_alias = true;
                            rp.set_color(ThemePalette::skia_color_scaled_alpha(
                                [255, 255, 255, 255],
                                if pressed { 0.20 } else if hovered { 0.58 } else { 0.36 },
                            ));
                            let st = Stroke {
                                width: 1.0,
                                line_cap: LineCap::Round,
                                ..Stroke::default()
                            };
                            pixmap.stroke_path(&rim, &rp, &st, tf, None);
                        }
                    }
                } else {
                    let fill_rgba = if pressed {
                        ThemePalette::lerp_rgba(palette.glass_fill_hover, palette.accent_primary, 0.36)
                    } else if btn.active && hovered {
                        ThemePalette::lerp_rgba(palette.glass_fill_hover, palette.accent_primary, 0.34)
                    } else if btn.active {
                        ThemePalette::lerp_rgba(palette.glass_fill_hover, palette.accent_primary, 0.24)
                    } else if hovered {
                        ThemePalette::lerp_rgba(palette.glass_fill_hover, palette.glass_rim, 0.10)
                    } else {
                        palette.glass_fill
                    };
                    if let Some(path) = rounded_rect_path(bx, by, btn.w, btn.h, 9.0) {
                        let mut p = Paint::default();
                        p.anti_alias = true;
                        p.set_color(ThemePalette::skia_color(fill_rgba));
                        pixmap.fill_path(&path, &p, FillRule::Winding, tf, None);

                        // Crisp 1px top specular rim highlight on hover / active
                        if hovered || btn.active {
                            let mut rim_pb = PathBuilder::new();
                            rim_pb.move_to(bx + 8.0, by + 0.9);
                            rim_pb.line_to(bx + btn.w - 8.0, by + 0.9);
                            if let Some(rim) = rim_pb.finish() {
                                let mut rp = Paint::default();
                                rp.anti_alias = true;
                                rp.set_color(ThemePalette::skia_color_scaled_alpha(
                                    palette.glass_rim,
                                    if pressed { 0.35 } else if hovered { 0.85 } else { 0.50 },
                                ));
                                let st = Stroke {
                                    width: 1.0,
                                    line_cap: LineCap::Round,
                                    ..Stroke::default()
                                };
                                pixmap.stroke_path(&rim, &rp, &st, tf, None);
                            }
                        }

                        let mut bp = Paint::default();
                        bp.anti_alias = true;
                        let border = if pressed {
                            palette.accent_primary
                        } else if btn.active || hovered {
                            palette.rope_highlight
                        } else {
                            palette.glass_border
                        };
                        bp.set_color(ThemePalette::skia_color(border));
                        let st = Stroke {
                            width: if pressed || hovered { 1.3 } else { 1.0 },
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &bp, &st, tf, None);
                    }

                    // Active status dot for magnetic snap toggle
                    if btn.id == "toggle-snap" && btn.active {
                        draw_filled_circle(
                            pixmap,
                            bx + 10.0,
                            by + btn.h * 0.5,
                            4.2,
                            palette.rope_glow,
                            0.75,
                            tf,
                        );
                        draw_filled_circle(
                            pixmap,
                            bx + 10.0,
                            by + btn.h * 0.5,
                            2.3,
                            palette.accent_primary,
                            1.0,
                            tf,
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Morphology Renderers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_rope(
    pixmap: &mut PixmapMut<'_>,
    rope: &RopeSim,
    palette: &ThemePalette,
    glass_opacity: f32,
    dpr: f32,
    origin_x: f32,
    origin_y: f32,
    icon_cache: &HashMap<String, Option<Pixmap>>,
    launch_pulses: &[LaunchPulse],
) {
    let tf = Transform::from_translate(-origin_x, -origin_y).post_scale(dpr, dpr);
    let shadow_tf = Transform::from_translate(-origin_x, -origin_y + 2.2).post_scale(dpr, dpr);
    let string_shadow_tf =
        Transform::from_translate(-origin_x, -origin_y + 1.5).post_scale(dpr, dpr);

    // Compact mode collapsed top micro-pill
    if rope.is_collapsed() {
        let cx = rope.compact_pill_pos.x;
        let cy = rope.compact_pill_pos.y;
        let w = 138.0_f32;
        let h = 28.0_f32;
        draw_glass_pill(
            pixmap,
            cx - w * 0.5,
            cy - h * 0.5,
            w,
            h,
            14.0,
            palette,
            glass_opacity,
            false,
            tf,
        );

        // Decorative catenary wave glyph + item count indicator dots inside pill
        let mut pb = PathBuilder::new();
        pb.move_to(cx - 42.0, cy - 2.0);
        pb.quad_to(cx - 22.0, cy + 8.0, cx - 2.0, cy - 2.0);
        if let Some(wave) = pb.finish() {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(ThemePalette::skia_color(palette.rope_highlight));
            let st = Stroke {
                width: 2.0,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&wave, &p, &st, tf, None);
        }
        let dot_count = rope.total_items().clamp(1, 5);
        for i in 0..dot_count {
            let dx = cx + 10.0 + i as f32 * 8.5;
            draw_filled_circle(pixmap, dx, cy, 2.3, palette.accent_primary, 0.9, tf);
        }
        return;
    }

    let alpha_mul = if rope.compact_mode {
        rope.compact_progress.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if alpha_mul <= 0.01 {
        return;
    }

    // 1) Smooth quadratic catenary adaptive drop shadow + glow + tapered cord stroke
    if rope.node_count >= 2 {
        let mut pb = PathBuilder::new();
        pb.move_to(rope.x[0], rope.y[0]);
        for i in 1..(rope.node_count - 1) {
            let x1 = rope.x[i];
            let y1 = rope.y[i];
            let x2 = rope.x[i + 1];
            let y2 = rope.y[i + 1];
            pb.quad_to(x1, y1, (x1 + x2) * 0.5, (y1 + y2) * 0.5);
        }
        pb.line_to(rope.x[rope.node_count - 1], rope.y[rope.node_count - 1]);
        if let Some(curve) = pb.finish() {
            // High-contrast adaptive soft drop shadow for both DeepSpace OLED & ZenPaper light wallpapers
            let mut sh_paint = Paint::default();
            sh_paint.anti_alias = true;
            sh_paint.set_color(ThemePalette::skia_color_scaled_alpha(
                adaptive_stroke_shadow_rgba(palette, true),
                alpha_mul,
            ));
            let sh_stroke = Stroke {
                width: if rope.hover_active() { 5.4 } else { 4.6 },
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&curve, &sh_paint, &sh_stroke, shadow_tf, None);

            let mut glow_paint = Paint::default();
            glow_paint.anti_alias = true;
            glow_paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.rope_glow,
                alpha_mul,
            ));
            let glow_stroke = Stroke {
                width: if rope.hover_active() { 6.5 } else { 5.0 },
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&curve, &glow_paint, &glow_stroke, tf, None);
        }

        let mut seg_paint = Paint::default();
        seg_paint.anti_alias = true;
        seg_paint.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.rope_stroke,
            alpha_mul,
        ));
        let denom = (rope.node_count.saturating_sub(2)).max(1) as f32;
        for i in 0..(rope.node_count - 1) {
            let t = i as f32 / denom;
            let taper = 1.55 + (t * PI).sin() * 1.15;
            let mut sp = PathBuilder::new();
            sp.move_to(rope.x[i], rope.y[i]);
            sp.line_to(rope.x[i + 1], rope.y[i + 1]);
            if let Some(path) = sp.finish() {
                let st = Stroke {
                    width: taper,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &seg_paint, &st, tf, None);
            }
        }

        // Delicate 1px braided specular highlight thread offset subtly along the catenary curve
        let last_idx = rope.node_count - 1;
        let mut rim_pb = PathBuilder::new();
        let mut braid_pb = PathBuilder::new();
        for i in 0..rope.node_count {
            let prev_i = i.saturating_sub(1);
            let next_i = (i + 1).min(last_idx);
            let tx = rope.x[next_i] - rope.x[prev_i];
            let ty = rope.y[next_i] - rope.y[prev_i];
            let t_len = tx.hypot(ty).max(1e-4);
            // Upward-oriented normal perpendicular to the catenary tangent
            let mut nx = -ty / t_len;
            let mut ny = tx / t_len;
            if ny > 0.0 {
                nx = -nx;
                ny = -ny;
            }
            let end_env = if i == 0 || i == last_idx {
                0.0
            } else {
                ((i as f32 / last_idx as f32) * PI).sin()
            };
            let rx = rope.x[i] + nx * 0.72 * end_env;
            let ry = rope.y[i] + ny * 0.72 * end_env;
            let weave = (i as f32 * 1.85).sin() * 0.62 * end_env;
            let bx = rope.x[i] + nx * (0.45 * end_env + weave);
            let by = rope.y[i] + ny * (0.45 * end_env + weave);
            if i == 0 {
                rim_pb.move_to(rx, ry);
                braid_pb.move_to(bx, by);
            } else {
                rim_pb.line_to(rx, ry);
                braid_pb.line_to(bx, by);
            }
        }
        if let Some(rim_path) = rim_pb.finish() {
            let mut rp = Paint::default();
            rp.anti_alias = true;
            rp.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.glass_rim,
                alpha_mul * if palette.is_light { 0.30 } else { 0.38 },
            ));
            let rst = Stroke {
                width: 0.75,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&rim_path, &rp, &rst, tf, None);
        }
        if let Some(braid_path) = braid_pb.finish() {
            let braid_col = ThemePalette::lerp_rgba(
                palette.glass_rim,
                palette.rope_highlight,
                if rope.hover_active() { 0.48 } else { 0.22 },
            );
            let mut bp = Paint::default();
            bp.anti_alias = true;
            bp.set_color(ThemePalette::skia_color_scaled_alpha(
                braid_col,
                alpha_mul * if palette.is_light { 0.56 } else { 0.76 },
            ));
            let bst = Stroke {
                width: 1.0,
                dash: StrokeDash::new(vec![4.5, 3.0], 0.0),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&braid_path, &bp, &bst, tf, None);
        }
    }

    // 2) Pendant strings + attachment clips (with subtle grounding shadow)
    for ic in &rope.icons {
        let mut pb = PathBuilder::new();
        pb.move_to(ic.attach_x, ic.attach_y);
        pb.line_to(ic.x, ic.y);
        if let Some(path) = pb.finish() {
            let mut sp = Paint::default();
            sp.anti_alias = true;
            sp.set_color(ThemePalette::skia_color_scaled_alpha(
                adaptive_stroke_shadow_rgba(palette, false),
                alpha_mul * 0.8,
            ));
            let sst = Stroke {
                width: 2.2 + ic.hover_weight * 0.4,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &sp, &sst, string_shadow_tf, None);

            let mut p = Paint::default();
            p.anti_alias = true;
            let col = if ic.hover_weight > 0.35 {
                palette.rope_highlight
            } else {
                palette.rope_stroke
            };
            p.set_color(ThemePalette::skia_color_scaled_alpha(col, alpha_mul));
            let st = Stroke {
                width: 1.2 + ic.hover_weight * 0.5,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &p, &st, tf, None);
        }
        let clip_col = if ic.hover_weight > 0.35 {
            palette.rope_highlight
        } else {
            palette.rope_stroke
        };
        draw_filled_circle(
            pixmap,
            ic.attach_x,
            ic.attach_y,
            2.2 + ic.hover_weight * 1.1,
            clip_col,
            alpha_mul,
            tf,
        );
    }

    // 3) Polished dual-ring metallic anchor pins with soft ambient glow
    for pin in &rope.anchors {
        draw_metallic_anchor_pin(pixmap, pin.x, pin.y, palette, alpha_mul, tf);
    }

    // 4) Non-focused icon tiles, then focused icon tile on top
    let mut focused_idx: Option<usize> = None;
    for (i, ic) in rope.icons.iter().enumerate() {
        if ic.is_focused {
            focused_idx = Some(i);
            continue;
        }
        let pulse = find_launch_pulse(launch_pulses, &rope.anchor_id, &ic.item.id);
        let (pulse_scale, ring_prog) = pulse
            .map(|p| {
                let (s, rp) = eval_launch_pulse(p.elapsed_sec);
                (s, Some(rp))
            })
            .unwrap_or((1.0, None));
        let eff_scale = ic.scale * pulse_scale;
        let eff_speed = if pulse.is_some() { 10.0 } else { ic.speed_px_s };
        if let Some(rp) = ring_prog {
            draw_launch_pulse_ring(pixmap, ic.x, ic.y, ic.scale, rp, alpha_mul, palette, tf);
        }
        draw_icon_tile(
            pixmap,
            &ic.item,
            ic.x,
            ic.y,
            eff_scale,
            ic.rotation_rad,
            alpha_mul,
            ic.hover_weight,
            eff_speed,
            palette,
            glass_opacity,
            dpr,
            origin_x,
            origin_y,
            icon_cache,
        );
    }
    if let Some(fi) = focused_idx {
        if let Some(ic) = rope.icons.get(fi) {
            let pulse = find_launch_pulse(launch_pulses, &rope.anchor_id, &ic.item.id);
            let (pulse_scale, ring_prog) = pulse
                .map(|p| {
                    let (s, rp) = eval_launch_pulse(p.elapsed_sec);
                    (s, Some(rp))
                })
                .unwrap_or((1.0, None));
            let eff_scale = ic.scale * pulse_scale;
            let eff_speed = if pulse.is_some() { 10.0 } else { ic.speed_px_s };
            draw_focal_halo(pixmap, ic.x, ic.y, ic.hover_weight, palette, tf);
            if let Some(rp) = ring_prog {
                draw_launch_pulse_ring(pixmap, ic.x, ic.y, ic.scale, rp, alpha_mul, palette, tf);
            }
            draw_icon_tile(
                pixmap,
                &ic.item,
                ic.x,
                ic.y,
                eff_scale,
                ic.rotation_rad,
                alpha_mul,
                ic.hover_weight,
                eff_speed,
                palette,
                glass_opacity,
                dpr,
                origin_x,
                origin_y,
                icon_cache,
            );
        }
    }

    // 5) Pager pill if multi-page
    if rope.total_pages > 1 {
        draw_pager_pill(
            pixmap,
            rope.pager_pos,
            rope.page_index,
            rope.total_pages,
            palette,
            glass_opacity * alpha_mul,
            tf,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_branch(
    pixmap: &mut PixmapMut<'_>,
    branch: &BranchSim,
    palette: &ThemePalette,
    glass_opacity: f32,
    dpr: f32,
    origin_x: f32,
    origin_y: f32,
    icon_cache: &HashMap<String, Option<Pixmap>>,
    launch_pulses: &[LaunchPulse],
) {
    let tf = Transform::from_translate(-origin_x, -origin_y).post_scale(dpr, dpr);
    let trunk_shadow_tf =
        Transform::from_translate(-origin_x, -origin_y + 2.5).post_scale(dpr, dpr);
    let twig_shadow_tf =
        Transform::from_translate(-origin_x, -origin_y + 1.8).post_scale(dpr, dpr);

    // 1) Draw trunk & twig quadratic Bezier segments with adaptive drop shadow + glow + taper
    for seg in &branch.segments {
        let mut pb = PathBuilder::new();
        pb.move_to(seg.x0, seg.y0);
        pb.quad_to(seg.cx, seg.cy, seg.x1, seg.y1);
        let Some(path) = pb.finish() else {
            continue;
        };

        let avg_w = (seg.thickness_start + seg.thickness_end) * 0.5;

        // Adaptive soft drop shadow behind trunk & twigs
        {
            let mut sh_paint = Paint::default();
            sh_paint.anti_alias = true;
            sh_paint.set_color(ThemePalette::skia_color(adaptive_stroke_shadow_rgba(
                palette,
                seg.depth == 0,
            )));
            let sh_stroke = Stroke {
                width: avg_w + 2.4,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            let stf = if seg.depth == 0 {
                trunk_shadow_tf
            } else {
                twig_shadow_tf
            };
            pixmap.stroke_path(&path, &sh_paint, &sh_stroke, stf, None);
        }

        if seg.highlight > 0.05 || seg.depth == 0 {
            let mut gp = Paint::default();
            gp.anti_alias = true;
            let glow_alpha = if seg.depth == 0 {
                0.55 + 0.45 * seg.highlight
            } else {
                0.25 + 0.75 * seg.highlight
            };
            gp.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.rope_glow,
                glow_alpha,
            ));
            let gs = Stroke {
                width: avg_w + 4.2 + seg.highlight * 2.5,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &gp, &gs, tf, None);
        }

        // Subdivide into 2 halves for smooth visual taper from thickness_start -> thickness_end
        let mx = 0.25 * seg.x0 + 0.5 * seg.cx + 0.25 * seg.x1;
        let my = 0.25 * seg.y0 + 0.5 * seg.cy + 0.25 * seg.y1;
        let col = ThemePalette::lerp_rgba(palette.rope_stroke, palette.rope_highlight, seg.highlight);
        let mut sp = Paint::default();
        sp.anti_alias = true;
        sp.set_color(ThemePalette::skia_color(col));

        let mut p1 = PathBuilder::new();
        p1.move_to(seg.x0, seg.y0);
        p1.quad_to((seg.x0 + seg.cx) * 0.5, (seg.y0 + seg.cy) * 0.5, mx, my);
        if let Some(first_half) = p1.finish() {
            let st1 = Stroke {
                width: seg.thickness_start * 0.75 + seg.thickness_end * 0.25,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&first_half, &sp, &st1, tf, None);
        }

        let mut p2 = PathBuilder::new();
        p2.move_to(mx, my);
        p2.quad_to((seg.cx + seg.x1) * 0.5, (seg.cy + seg.y1) * 0.5, seg.x1, seg.y1);
        if let Some(second_half) = p2.finish() {
            let st2 = Stroke {
                width: seg.thickness_start * 0.25 + seg.thickness_end * 0.75,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&second_half, &sp, &st2, tf, None);
        }

        // Rich layered bark/vein highlights: glowing inner meridian + cylindrical bark ridge
        let chord_dx = seg.x1 - seg.x0;
        let chord_dy = seg.y1 - seg.y0;
        let chord_len = chord_dx.hypot(chord_dy).max(1e-4);
        let mut nx = -chord_dy / chord_len;
        let mut ny = chord_dx / chord_len;
        if ny > 0.0 {
            nx = -nx;
            ny = -ny;
        }

        let vein_off = if seg.depth == 0 { 0.42 } else { 0.28 };
        let mut vein_pb = PathBuilder::new();
        vein_pb.move_to(seg.x0 + nx * vein_off, seg.y0 + ny * vein_off);
        vein_pb.quad_to(
            seg.cx + nx * vein_off,
            seg.cy + ny * vein_off,
            seg.x1 + nx * vein_off,
            seg.y1 + ny * vein_off,
        );
        if let Some(vein_path) = vein_pb.finish() {
            let vein_col = ThemePalette::lerp_rgba(
                palette.accent_primary,
                palette.glass_rim,
                if seg.depth == 0 { 0.42 } else { 0.52 },
            );
            let vein_alpha = if seg.depth == 0 {
                0.42 + 0.46 * seg.highlight
            } else {
                0.30 + 0.54 * seg.highlight
            };
            let mut vp = Paint::default();
            vp.anti_alias = true;
            vp.set_color(ThemePalette::skia_color_scaled_alpha(vein_col, vein_alpha));
            let vst = Stroke {
                width: if seg.depth == 0 {
                    (avg_w * 0.26).clamp(0.9, 1.85)
                } else {
                    (avg_w * 0.24).clamp(0.65, 1.25)
                },
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&vein_path, &vp, &vst, tf, None);
        }

        if seg.depth == 0 {
            let ridge_off = (avg_w * 0.28).clamp(0.8, 2.1);
            let mut ridge_pb = PathBuilder::new();
            ridge_pb.move_to(seg.x0 + nx * ridge_off, seg.y0 + ny * ridge_off);
            ridge_pb.quad_to(
                seg.cx + nx * ridge_off,
                seg.cy + ny * ridge_off,
                seg.x1 + nx * ridge_off,
                seg.y1 + ny * ridge_off,
            );
            if let Some(ridge_path) = ridge_pb.finish() {
                let mut rp = Paint::default();
                rp.anti_alias = true;
                rp.set_color(ThemePalette::skia_color_scaled_alpha(
                    palette.glass_rim,
                    0.24 + 0.26 * seg.highlight,
                ));
                let rst = Stroke {
                    width: 0.75,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&ridge_path, &rp, &rst, tf, None);
            }
        }
    }

    // Tiny luminous bud / dewdrop glints at trunk joints & sub-twig tips
    let tip_vis = if branch.compact_mode {
        branch.bloom_progress.clamp(0.0, 1.0)
    } else {
        1.0
    };
    for seg in &branch.segments {
        if seg.depth == 0 {
            draw_bud_dewdrop_glint(pixmap, seg.x1, seg.y1, 2.2, seg.highlight, palette, 1.0, tf);
        } else if tip_vis > 0.15 {
            draw_bud_dewdrop_glint(
                pixmap,
                seg.x1,
                seg.y1,
                1.75,
                seg.highlight,
                palette,
                tip_vis,
                tf,
            );
        }
    }

    // Polished dual-ring root anchor node
    draw_metallic_anchor_pin(pixmap, branch.root.x, branch.root.y, palette, 1.0, tf);

    // Compact canopy bud indicator when folded
    if branch.compact_mode && branch.bloom_progress < 0.6 {
        let bud = branch.bud_center();
        let bud_alpha = (1.0 - branch.bloom_progress / 0.6).clamp(0.0, 1.0);
        draw_filled_circle(
            pixmap,
            bud.x,
            bud.y,
            16.0,
            palette.rope_glow,
            bud_alpha * 0.8,
            tf,
        );
        draw_glass_pill(
            pixmap,
            bud.x - 15.0,
            bud.y - 15.0,
            30.0,
            30.0,
            15.0,
            palette,
            glass_opacity * bud_alpha,
            true,
            tf,
        );
        draw_filled_circle(
            pixmap,
            bud.x,
            bud.y,
            4.8,
            palette.rope_highlight,
            bud_alpha,
            tf,
        );
    }

    // 2) Leaf/lantern icon tiles (non-focused first, focused on top)
    let mut focused_idx: Option<usize> = None;
    for (i, ic) in branch.icons.iter().enumerate() {
        if ic.opacity <= 0.02 {
            continue;
        }
        if ic.is_focused {
            focused_idx = Some(i);
            continue;
        }
        let pulse = find_launch_pulse(launch_pulses, &branch.anchor_id, &ic.item.id);
        let (pulse_scale, ring_prog) = pulse
            .map(|p| {
                let (s, rp) = eval_launch_pulse(p.elapsed_sec);
                (s, Some(rp))
            })
            .unwrap_or((1.0, None));
        let eff_scale = ic.scale * pulse_scale;
        let eff_speed = if pulse.is_some() { 10.0 } else { ic.speed_px_s };
        if let Some(rp) = ring_prog {
            draw_launch_pulse_ring(pixmap, ic.x, ic.y, ic.scale, rp, ic.opacity, palette, tf);
        }
        draw_icon_tile(
            pixmap,
            &ic.item,
            ic.x,
            ic.y,
            eff_scale,
            ic.rotation_rad,
            ic.opacity,
            ic.hover_weight,
            eff_speed,
            palette,
            glass_opacity,
            dpr,
            origin_x,
            origin_y,
            icon_cache,
        );
    }
    if let Some(fi) = focused_idx {
        if let Some(ic) = branch.icons.get(fi) {
            let pulse = find_launch_pulse(launch_pulses, &branch.anchor_id, &ic.item.id);
            let (pulse_scale, ring_prog) = pulse
                .map(|p| {
                    let (s, rp) = eval_launch_pulse(p.elapsed_sec);
                    (s, Some(rp))
                })
                .unwrap_or((1.0, None));
            let eff_scale = ic.scale * pulse_scale;
            let eff_speed = if pulse.is_some() { 10.0 } else { ic.speed_px_s };
            draw_focal_halo(pixmap, ic.x, ic.y, ic.hover_weight, palette, tf);
            if let Some(rp) = ring_prog {
                draw_launch_pulse_ring(pixmap, ic.x, ic.y, ic.scale, rp, ic.opacity, palette, tf);
            }
            draw_icon_tile(
                pixmap,
                &ic.item,
                ic.x,
                ic.y,
                eff_scale,
                ic.rotation_rad,
                ic.opacity,
                ic.hover_weight,
                eff_speed,
                palette,
                glass_opacity,
                dpr,
                origin_x,
                origin_y,
                icon_cache,
            );
        }
    }

    if branch.total_pages > 1 && (!branch.compact_mode || branch.bloom_progress >= 0.45) {
        draw_pager_pill(
            pixmap,
            branch.pager_pos,
            branch.page_index,
            branch.total_pages,
            palette,
            glass_opacity,
            tf,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_orbit(
    pixmap: &mut PixmapMut<'_>,
    orbit: &OrbitSim,
    palette: &ThemePalette,
    glass_opacity: f32,
    dpr: f32,
    origin_x: f32,
    origin_y: f32,
    icon_cache: &HashMap<String, Option<Pixmap>>,
    launch_pulses: &[LaunchPulse],
) {
    let tf = Transform::from_translate(-origin_x, -origin_y).post_scale(dpr, dpr);
    let shadow_tf = Transform::from_translate(-origin_x, -origin_y + 2.0).post_scale(dpr, dpr);

    let dilation_freeze = (1.0 - orbit.time_dilation).clamp(0.0, 1.0);

    // 1) Tilted 2.5D elliptical ring tracks with adaptive drop shadow + specular rim + apsis glints
    for ring in &orbit.rings {
        if let Some(path) = build_tilted_ellipse_path(
            orbit.center.x,
            orbit.center.y,
            ring.rx,
            ring.ry,
            ring.roll_rad,
        ) {
            let mut sh_paint = Paint::default();
            sh_paint.anti_alias = true;
            sh_paint.set_color(ThemePalette::skia_color(adaptive_stroke_shadow_rgba(
                palette, false,
            )));
            let sh_stroke = Stroke {
                width: 3.4 + ring.highlight * 1.2,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &sh_paint, &sh_stroke, shadow_tf, None);

            let mut gp = Paint::default();
            gp.anti_alias = true;
            gp.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.rope_glow,
                0.45 + 0.55 * ring.highlight,
            ));
            let gs = Stroke {
                width: 4.5 + ring.highlight * 3.0,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &gp, &gs, tf, None);

            let col =
                ThemePalette::lerp_rgba(palette.rope_stroke, palette.rope_highlight, ring.highlight);
            let mut sp = Paint::default();
            sp.anti_alias = true;
            sp.set_color(ThemePalette::skia_color(col));
            let st = Stroke {
                width: 1.45 + ring.highlight * 0.9,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &sp, &st, tf, None);

            // Hairline inner specular sheen along the tilted ellipse
            let mut rim_p = Paint::default();
            rim_p.anti_alias = true;
            rim_p.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.glass_rim,
                0.20 + 0.42 * ring.highlight,
            ));
            let rim_st = Stroke {
                width: 0.75,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &rim_p, &rim_st, tf, None);

            // Subtle periapsis & apoapsis glints along major axis
            let (sin_r, cos_r) = ring.roll_rad.sin_cos();
            let ax = ring.rx * cos_r;
            let ay = ring.rx * sin_r;
            let node_a = 0.45 + 0.45 * ring.highlight;
            draw_filled_circle(
                pixmap,
                orbit.center.x + ax,
                orbit.center.y + ay,
                1.7 + ring.highlight * 0.6,
                palette.glass_rim,
                node_a,
                tf,
            );
            draw_filled_circle(
                pixmap,
                orbit.center.x - ax,
                orbit.center.y - ay,
                1.7 + ring.highlight * 0.6,
                palette.glass_rim,
                node_a,
                tf,
            );
        }
    }

    // 2) Crisp miniature event-horizon core with subtle photon ring & accretion flare
    let core_r = if orbit.compact_mode {
        7.0 + (1.0 - orbit.bloom_progress) * 4.0
    } else {
        6.2
    };
    let cx = orbit.center.x;
    let cy = orbit.center.y;
    let corona_r = core_r * 3.4;
    if let Some(corona_circle) = PathBuilder::from_circle(cx, cy, corona_r) {
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(cx, cy),
            Point::from_xy(cx, cy),
            corona_r,
            vec![
                GradientStop::new(
                    0.0,
                    ThemePalette::skia_color_scaled_alpha(
                        palette.rope_glow,
                        0.62 + 0.28 * dilation_freeze,
                    ),
                ),
                GradientStop::new(
                    0.55,
                    ThemePalette::skia_color_scaled_alpha(
                        palette.accent_cool,
                        0.18 + 0.16 * dilation_freeze,
                    ),
                ),
                GradientStop::new(1.0, Color::TRANSPARENT),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut cp = Paint::default();
            cp.anti_alias = true;
            cp.shader = shader;
            pixmap.fill_path(&corona_circle, &cp, FillRule::Winding, tf, None);
        }
    }
    draw_filled_circle(
        pixmap,
        cx,
        cy + 1.5,
        core_r * 1.35,
        adaptive_stroke_shadow_rgba(palette, true),
        0.68,
        tf,
    );
    // Subtle tilted miniature equatorial accretion flare behind/across core
    let flare_roll = orbit.rings.first().map(|r| r.roll_rad).unwrap_or(-0.24);
    let (fs, fc) = flare_roll.sin_cos();
    let flare_half = core_r * 2.25;
    let mut flare_pb = PathBuilder::new();
    flare_pb.move_to(cx - fc * flare_half, cy - fs * flare_half);
    flare_pb.line_to(cx + fc * flare_half, cy + fs * flare_half);
    if let Some(flare_path) = flare_pb.finish() {
        let mut fp = Paint::default();
        fp.anti_alias = true;
        fp.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.rope_highlight,
            0.72 + 0.22 * dilation_freeze,
        ));
        let fst = Stroke {
            width: 1.35,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&flare_path, &fp, &fst, tf, None);
    }
    // Pure-dark miniature Schwarzschild event-horizon core
    let horizon_rgba = if palette.is_light {
        [20, 20, 26, 242]
    } else {
        [5, 7, 13, 250]
    };
    draw_filled_circle(pixmap, cx, cy, core_r, horizon_rgba, 1.0, tf);
    // Incandescent inner photon ring + outer relativistic sub-ring
    if let Some(photon_ring) = PathBuilder::from_circle(cx, cy, core_r + 0.75) {
        let mut pp = Paint::default();
        pp.anti_alias = true;
        let pr_col = ThemePalette::lerp_rgba(palette.accent_primary, [255, 255, 255, 255], 0.56);
        pp.set_color(ThemePalette::skia_color_scaled_alpha(pr_col, 0.94));
        let pst = Stroke {
            width: 1.35,
            ..Stroke::default()
        };
        pixmap.stroke_path(&photon_ring, &pp, &pst, tf, None);
    }
    if let Some(sub_ring) = PathBuilder::from_circle(cx, cy, core_r + 2.6) {
        let mut sp = Paint::default();
        sp.anti_alias = true;
        sp.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.accent_cool,
            0.36 + 0.34 * dilation_freeze,
        ));
        let sst = Stroke {
            width: 0.75,
            ..Stroke::default()
        };
        pixmap.stroke_path(&sub_ring, &sp, &sst, tf, None);
    }

    // 3) Depth-sorted icons (ascending z_index: back-to-front, focused z=60 always on top!)
    let mut order: Vec<usize> = (0..orbit.icons.len()).collect();
    order.sort_by_key(|&i| orbit.icons[i].z_index);

    for idx in order {
        let Some(ic) = orbit.icons.get(idx) else {
            continue;
        };
        if ic.opacity <= 0.02 {
            continue;
        }
        let pulse = find_launch_pulse(launch_pulses, &orbit.anchor_id, &ic.item.id);
        let (pulse_scale, ring_prog) = pulse
            .map(|p| {
                let (s, rp) = eval_launch_pulse(p.elapsed_sec);
                (s, Some(rp))
            })
            .unwrap_or((1.0, None));
        let eff_scale = ic.scale * pulse_scale;
        let eff_speed = if pulse.is_some() { 10.0 } else { ic.speed_px_s };

        if ic.is_focused {
            draw_focal_halo(pixmap, ic.x, ic.y, ic.hover_weight, palette, tf);
            draw_time_dilation_phase_arc(
                pixmap,
                ic.x,
                ic.y,
                orbit.center.x,
                orbit.center.y,
                eff_scale,
                dilation_freeze,
                ic.hover_weight,
                ic.opacity,
                palette,
                tf,
            );
        }
        if let Some(rp) = ring_prog {
            draw_launch_pulse_ring(pixmap, ic.x, ic.y, ic.scale, rp, ic.opacity, palette, tf);
        }
        draw_icon_tile(
            pixmap,
            &ic.item,
            ic.x,
            ic.y,
            eff_scale,
            0.0,
            ic.opacity,
            ic.hover_weight,
            eff_speed,
            palette,
            glass_opacity,
            dpr,
            origin_x,
            origin_y,
            icon_cache,
        );
    }

    if orbit.total_pages > 1 && (!orbit.compact_mode || orbit.bloom_progress >= 0.45) {
        draw_pager_pill(
            pixmap,
            orbit.pager_pos,
            orbit.page_index,
            orbit.total_pages,
            palette,
            glass_opacity,
            tf,
        );
    }
}

// ---------------------------------------------------------------------------
// Glass Tile, Launch Pulse, Icon Loading, Vector Fallback Glyphs, & Primitives
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_launch_pulse_ring(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    progress: f32,
    opacity: f32,
    palette: &ThemePalette,
    tf: Transform,
) {
    let p = progress.clamp(0.0, 1.0);
    let alpha = (0.72 * (1.0 - p).powf(1.25) * opacity).clamp(0.0, 1.0);
    if alpha <= 0.005 {
        return;
    }
    let ease_out = 1.0 - (1.0 - p) * (1.0 - p);
    let base_r = BASE_ICON_SIZE * 0.5 * icon_scale.max(0.5);
    let ring_r = base_r + 18.0 * ease_out;

    if let Some(ring_path) = PathBuilder::from_circle(cx, cy, ring_r) {
        // Soft outer luminous bloom
        let mut bloom_paint = Paint::default();
        bloom_paint.anti_alias = true;
        bloom_paint.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.accent_primary,
            alpha * 0.36,
        ));
        let bloom_stroke = Stroke {
            width: 5.2 * (1.0 - 0.45 * p),
            ..Stroke::default()
        };
        pixmap.stroke_path(&ring_path, &bloom_paint, &bloom_stroke, tf, None);

        // Crisp luminous core ring
        let mut core_paint = Paint::default();
        core_paint.anti_alias = true;
        core_paint.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.accent_primary,
            alpha,
        ));
        let core_stroke = Stroke {
            width: 2.2 * (1.0 - 0.35 * p),
            ..Stroke::default()
        };
        pixmap.stroke_path(&ring_path, &core_paint, &core_stroke, tf, None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_icon_tile(
    pixmap: &mut PixmapMut<'_>,
    item: &AnchorItem,
    cx: f32,
    cy: f32,
    scale: f32,
    rotation_rad: f32,
    opacity: f32,
    hover_weight: f32,
    speed_px_s: f32,
    palette: &ThemePalette,
    glass_opacity: f32,
    dpr: f32,
    origin_x: f32,
    origin_y: f32,
    icon_cache: &HashMap<String, Option<Pixmap>>,
) {
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.01 || scale <= 0.05 {
        return;
    }

    let half = BASE_ICON_SIZE * 0.5;
    let rad = 12.0_f32;

    // 175% DPI crispness: snap resting icon tile centers to integer physical pixels
    // when nearly stationary (|v| < 2.0 px/s) so 1px borders and 64x64 icons stay razor-sharp.
    let stationary = speed_px_s < STATIONARY_SPEED_THRESHOLD_PX_S;
    let raw_phys_x = (cx - origin_x) * dpr;
    let raw_phys_y = (cy - origin_y) * dpr;
    let (phys_x, phys_y) = if stationary {
        (raw_phys_x.round(), raw_phys_y.round())
    } else {
        (raw_phys_x, raw_phys_y)
    };
    let snapped_rot = if stationary && rotation_rad.abs() < 0.005 {
        0.0
    } else {
        rotation_rad
    };

    let tile_tf = Transform::from_rotate(snapped_rot.to_degrees())
        .post_scale(scale * dpr, scale * dpr)
        .post_translate(phys_x, phys_y);

    // 1) Two-layer adaptive soft drop shadow (diffused ambient + crisp contact shadow)
    //    Calibrated for both DeepSpace dark OLED and ZenPaper light wallpaper, zero premul halos.
    if let Some(outer_shadow) = rounded_rect_path(
        -half - 1.5,
        -half + 2.5,
        BASE_ICON_SIZE + 3.0,
        BASE_ICON_SIZE + 3.0,
        rad + 1.5,
    ) {
        let mut sp = Paint::default();
        sp.anti_alias = true;
        let sa = (if palette.is_light { 0.09 } else { 0.20 } + hover_weight * 0.06) * op;
        let a_u8 = (sa.clamp(0.0, 1.0) * 255.0).round() as u8;
        sp.set_color(Color::from_rgba8(0, 0, 0, a_u8));
        pixmap.fill_path(&outer_shadow, &sp, FillRule::Winding, tile_tf, None);
    }
    if let Some(contact_shadow) =
        rounded_rect_path(-half, -half + 2.2, BASE_ICON_SIZE, BASE_ICON_SIZE, rad)
    {
        let mut sp = Paint::default();
        sp.anti_alias = true;
        let sa = (if palette.is_light { 0.15 } else { 0.32 } + hover_weight * 0.09) * op;
        let a_u8 = (sa.clamp(0.0, 1.0) * 255.0).round() as u8;
        sp.set_color(Color::from_rgba8(0, 0, 0, a_u8));
        pixmap.fill_path(&contact_shadow, &sp, FillRule::Winding, tile_tf, None);
    }

    // 2) Frosted rounded glass tile body + border
    if let Some(tile_path) = rounded_rect_path(-half, -half, BASE_ICON_SIZE, BASE_ICON_SIZE, rad) {
        let fill_rgba =
            ThemePalette::lerp_rgba(palette.glass_fill, palette.glass_fill_hover, hover_weight);
        let mut fp = Paint::default();
        fp.anti_alias = true;
        fp.set_color(ThemePalette::skia_color_scaled_alpha(
            fill_rgba,
            op * glass_opacity,
        ));
        pixmap.fill_path(&tile_path, &fp, FillRule::Winding, tile_tf, None);

        // Top 1px specular rim highlight
        let mut rim_pb = PathBuilder::new();
        rim_pb.move_to(-half + rad * 0.75, -half + 0.8);
        rim_pb.line_to(half - rad * 0.75, -half + 0.8);
        if let Some(rim) = rim_pb.finish() {
            let mut rp = Paint::default();
            rp.anti_alias = true;
            rp.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.glass_rim,
                op * (0.75 + 0.25 * hover_weight),
            ));
            let st = Stroke {
                width: 1.0,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&rim, &rp, &st, tile_tf, None);
        }

        // High-contrast crisp border stroke (slightly reinforced for light ZenPaper tiles)
        let border_rgba =
            ThemePalette::lerp_rgba(palette.glass_border, palette.rope_highlight, hover_weight * 0.9);
        let mut bp = Paint::default();
        bp.anti_alias = true;
        bp.set_color(ThemePalette::skia_color_scaled_alpha(border_rgba, op));
        let border_w = if palette.is_light {
            1.15 + hover_weight * 0.45
        } else {
            1.0 + hover_weight * 0.5
        };
        let bs = Stroke {
            width: border_w,
            ..Stroke::default()
        };
        pixmap.stroke_path(&tile_path, &bp, &bs, tile_tf, None);
    }

    // 3) Cached PNG icon or crisp vector fallback glyph
    let cached_pm = icon_cache
        .get(&item.icon_cache_key)
        .and_then(|opt| opt.as_ref());

    if let Some(icon_pm) = cached_pm {
        let iw = icon_pm.width() as f32;
        let ih = icon_pm.height() as f32;
        if iw > 0.0 && ih > 0.0 {
            let s_x = ICON_GLYPH_SIZE / iw;
            let s_y = ICON_GLYPH_SIZE / ih;
            let icon_tf = Transform::from_translate(-iw * 0.5, -ih * 0.5)
                .post_scale(s_x, s_y)
                .post_concat(tile_tf);
            let paint = PixmapPaint {
                opacity: op,
                blend_mode: tiny_skia::BlendMode::SourceOver,
                quality: FilterQuality::Bilinear,
            };
            pixmap.draw_pixmap(0, 0, icon_pm.as_ref(), &paint, icon_tf, None);
        }
    } else {
        draw_fallback_glyph(pixmap, &item.source_type, palette, op, tile_tf);
    }

    // 4) Golden pin dot in top-right corner when pinned
    if item.pinned {
        let px = half - 6.0;
        let py = -half + 6.0;
        draw_filled_circle(pixmap, px, py, 5.2, [245, 166, 35, 110], op, tile_tf);
        draw_filled_circle(pixmap, px, py, 3.0, [245, 166, 35, 255], op, tile_tf);
    }
}

fn draw_fallback_glyph(
    pixmap: &mut PixmapMut<'_>,
    source_type: &AnchorSourceType,
    palette: &ThemePalette,
    opacity: f32,
    tf: Transform,
) {
    let stroke = Stroke {
        width: 1.85,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut paint = Paint::default();
    paint.anti_alias = true;

    match source_type {
        AnchorSourceType::Folder => {
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.accent_primary,
                opacity,
            ));
            let mut pb = PathBuilder::new();
            pb.move_to(-10.0, -7.0);
            pb.line_to(-3.0, -7.0);
            pb.line_to(-0.5, -4.0);
            pb.line_to(10.0, -4.0);
            pb.line_to(10.0, 8.0);
            pb.line_to(-10.0, 8.0);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
        }
        AnchorSourceType::App => {
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.accent_cool,
                opacity,
            ));
            if let Some(p) = rounded_rect_path(-9.5, -8.0, 19.0, 16.0, 3.0) {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(-9.5, -3.0);
            pb.line_to(9.5, -3.0);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
        }
        AnchorSourceType::Url => {
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.accent_cool,
                opacity,
            ));
            if let Some(c) = PathBuilder::from_circle(0.0, 0.0, 9.0) {
                pixmap.stroke_path(&c, &paint, &stroke, tf, None);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(-9.0, 0.0);
            pb.line_to(9.0, 0.0);
            pb.move_to(0.0, -9.0);
            pb.quad_to(5.0, 0.0, 0.0, 9.0);
            pb.move_to(0.0, -9.0);
            pb.quad_to(-5.0, 0.0, 0.0, 9.0);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
        }
        AnchorSourceType::Shortcut => {
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.text_color,
                opacity,
            ));
            let mut pb = PathBuilder::new();
            pb.move_to(-7.0, 7.0);
            pb.line_to(7.0, -7.0);
            pb.move_to(0.0, -7.0);
            pb.line_to(7.0, -7.0);
            pb.line_to(7.0, 0.0);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
        }
        AnchorSourceType::File => {
            paint.set_color(ThemePalette::skia_color_scaled_alpha(
                palette.text_color,
                opacity,
            ));
            let mut pb = PathBuilder::new();
            pb.move_to(-7.5, -9.5);
            pb.line_to(2.0, -9.5);
            pb.line_to(7.5, -4.0);
            pb.line_to(7.5, 9.5);
            pb.line_to(-7.5, 9.5);
            pb.close();
            pb.move_to(-4.0, 0.0);
            pb.line_to(4.0, 0.0);
            pb.move_to(-4.0, 4.2);
            pb.line_to(2.5, 4.2);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, tf, None);
            }
        }
    }
}

fn draw_focal_halo(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    hover_weight: f32,
    palette: &ThemePalette,
    tf: Transform,
) {
    if hover_weight <= 0.02 {
        return;
    }
    let r = 44.0 + hover_weight * 14.0;
    let Some(circle) = PathBuilder::from_circle(cx, cy, r) else {
        return;
    };
    let center_col = ThemePalette::skia_color_scaled_alpha(
        palette.rope_highlight,
        0.24 * hover_weight,
    );
    let edge_col = Color::TRANSPARENT;
    if let Some(shader) = RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        r,
        vec![
            GradientStop::new(0.0, center_col),
            GradientStop::new(1.0, edge_col),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.shader = shader;
        pixmap.fill_path(&circle, &paint, FillRule::Winding, tf, None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_pill(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    palette: &ThemePalette,
    opacity: f32,
    highlight: bool,
    tf: Transform,
) {
    // Subtle adaptive drop shadow under glass pills
    if let Some(shadow_path) = rounded_rect_path(x, y + 2.0, w, h, r) {
        let mut sp = Paint::default();
        sp.anti_alias = true;
        let sa = (if palette.is_light { 0.14 } else { 0.28 } * opacity).clamp(0.0, 1.0);
        sp.set_color(Color::from_rgba8(0, 0, 0, (sa * 255.0).round() as u8));
        pixmap.fill_path(&shadow_path, &sp, FillRule::Winding, tf, None);
    }

    let Some(path) = rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut fp = Paint::default();
    fp.anti_alias = true;
    fp.set_color(ThemePalette::skia_color_scaled_alpha(
        if highlight {
            palette.glass_fill_hover
        } else {
            palette.glass_fill
        },
        opacity,
    ));
    pixmap.fill_path(&path, &fp, FillRule::Winding, tf, None);

    let mut bp = Paint::default();
    bp.anti_alias = true;
    bp.set_color(ThemePalette::skia_color_scaled_alpha(
        if highlight {
            palette.rope_highlight
        } else {
            palette.glass_border
        },
        opacity,
    ));
    let st = Stroke {
        width: 1.0,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &bp, &st, tf, None);
}

fn draw_pager_pill(
    pixmap: &mut PixmapMut<'_>,
    pos: Point2D,
    page_index: usize,
    total_pages: usize,
    palette: &ThemePalette,
    opacity: f32,
    tf: Transform,
) {
    let w = 78.0_f32;
    let h = 24.0_f32;
    draw_glass_pill(
        pixmap,
        pos.x - w * 0.5,
        pos.y - h * 0.5,
        w,
        h,
        12.0,
        palette,
        opacity,
        false,
        tf,
    );

    // Left / right chevrons
    let mut pb = PathBuilder::new();
    pb.move_to(pos.x - 24.0, pos.y - 4.0);
    pb.line_to(pos.x - 28.0, pos.y);
    pb.line_to(pos.x - 24.0, pos.y + 4.0);
    pb.move_to(pos.x + 24.0, pos.y - 4.0);
    pb.line_to(pos.x + 28.0, pos.y);
    pb.line_to(pos.x + 24.0, pos.y + 4.0);
    if let Some(chev) = pb.finish() {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(ThemePalette::skia_color_scaled_alpha(palette.text_color, opacity * 0.85));
        let st = Stroke {
            width: 1.5,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&chev, &p, &st, tf, None);
    }

    // Page indicator dots
    let dots = total_pages.min(5);
    let spacing = 7.0_f32;
    let start_x = pos.x - (dots as f32 - 1.0) * spacing * 0.5;
    let active_dot = page_index % dots;
    for i in 0..dots {
        let dx = start_x + i as f32 * spacing;
        let is_active = i == active_dot;
        draw_filled_circle(
            pixmap,
            dx,
            pos.y,
            if is_active { 2.6 } else { 1.7 },
            if is_active {
                palette.accent_primary
            } else {
                palette.rope_stroke
            },
            opacity,
            tf,
        );
    }
}

fn draw_metallic_anchor_pin(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    palette: &ThemePalette,
    alpha_mul: f32,
    tf: Transform,
) {
    if alpha_mul <= 0.01 {
        return;
    }
    // Soft ambient radial glow
    let glow_r = 12.0_f32;
    if let Some(glow_circle) = PathBuilder::from_circle(x, y, glow_r) {
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(x, y),
            Point::from_xy(x, y),
            glow_r,
            vec![
                GradientStop::new(
                    0.0,
                    ThemePalette::skia_color_scaled_alpha(
                        palette.accent_primary,
                        0.42 * alpha_mul,
                    ),
                ),
                GradientStop::new(1.0, Color::TRANSPARENT),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut gp = Paint::default();
            gp.anti_alias = true;
            gp.shader = shader;
            pixmap.fill_path(&glow_circle, &gp, FillRule::Winding, tf, None);
        }
    }

    // Grounded shadow
    draw_filled_circle(
        pixmap,
        x,
        y + 1.6,
        5.3,
        adaptive_stroke_shadow_rgba(palette, true),
        alpha_mul * 0.76,
        tf,
    );

    // Metallic body + outer ring bezel
    draw_filled_circle(pixmap, x, y, 5.4, palette.glass_fill_hover, alpha_mul * 0.96, tf);
    if let Some(outer_ring) = PathBuilder::from_circle(x, y, 5.4) {
        let mut op = Paint::default();
        op.anti_alias = true;
        op.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.rope_highlight,
            alpha_mul * 0.92,
        ));
        let ost = Stroke {
            width: 1.3,
            ..Stroke::default()
        };
        pixmap.stroke_path(&outer_ring, &op, &ost, tf, None);
    }

    // Inner brushed metallic ring
    if let Some(inner_ring) = PathBuilder::from_circle(x, y, 3.5) {
        let mut ip = Paint::default();
        ip.anti_alias = true;
        ip.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.glass_rim,
            alpha_mul * 0.82,
        ));
        let ist = Stroke {
            width: 0.85,
            ..Stroke::default()
        };
        pixmap.stroke_path(&inner_ring, &ip, &ist, tf, None);
    }

    // Polished center jewel stud + specular catchlight
    draw_filled_circle(pixmap, x, y, 2.0, palette.accent_primary, alpha_mul, tf);
    draw_filled_circle(
        pixmap,
        x - 1.05,
        y - 1.05,
        0.85,
        [255, 255, 255, 230],
        alpha_mul,
        tf,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_bud_dewdrop_glint(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    radius: f32,
    highlight: f32,
    palette: &ThemePalette,
    alpha_mul: f32,
    tf: Transform,
) {
    if radius <= 0.2 || alpha_mul <= 0.01 {
        return;
    }
    let hl = highlight.clamp(0.0, 1.0);
    draw_filled_circle(
        pixmap,
        x,
        y,
        radius * 2.4,
        palette.rope_glow,
        (0.45 + 0.40 * hl) * alpha_mul,
        tf,
    );
    let bead_col = ThemePalette::lerp_rgba(palette.accent_primary, palette.accent_cool, 0.36);
    draw_filled_circle(
        pixmap,
        x,
        y,
        radius,
        bead_col,
        (0.84 + 0.16 * hl) * alpha_mul,
        tf,
    );
    if let Some(rim) = PathBuilder::from_circle(x, y, radius) {
        let mut rp = Paint::default();
        rp.anti_alias = true;
        rp.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.glass_rim,
            0.65 * alpha_mul,
        ));
        let rst = Stroke {
            width: 0.65,
            ..Stroke::default()
        };
        pixmap.stroke_path(&rim, &rp, &rst, tf, None);
    }
    draw_filled_circle(
        pixmap,
        x - radius * 0.32,
        y - radius * 0.32,
        (radius * 0.40).max(0.55),
        [255, 255, 255, 235],
        alpha_mul,
        tf,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_time_dilation_phase_arc(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    orbit_center_x: f32,
    orbit_center_y: f32,
    icon_scale: f32,
    dilation_freeze: f32,
    hover_weight: f32,
    opacity: f32,
    palette: &ThemePalette,
    tf: Transform,
) {
    let intensity = ((dilation_freeze * 0.78 + hover_weight * 0.22) * opacity).clamp(0.0, 1.0);
    if intensity <= 0.02 {
        return;
    }

    let arc_r = BASE_ICON_SIZE * 0.5 * icon_scale.max(0.6) + 8.5;
    let base_angle = (cy - orbit_center_y).atan2(cx - orbit_center_x);
    let sweep = 1.05 + dilation_freeze * 3.10; // Expands smoothly from ~60° -> ~238° as time_dilation -> 0.0
    let start_rad = base_angle - sweep * 0.5;
    let end_rad = start_rad + sweep;

    let arc_col = ThemePalette::lerp_rgba(
        palette.accent_primary,
        palette.accent_cool,
        dilation_freeze * 0.55,
    );

    if let Some(main_arc) = build_circular_arc_path(cx, cy, arc_r, start_rad, sweep) {
        // Luminous outer phase bloom
        let mut glow_p = Paint::default();
        glow_p.anti_alias = true;
        glow_p.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.accent_cool,
            0.34 * intensity,
        ));
        let glow_st = Stroke {
            width: 4.8,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&main_arc, &glow_p, &glow_st, tf, None);

        // Crisp luminous Time-Dilation Phase Arc
        let mut core_p = Paint::default();
        core_p.anti_alias = true;
        core_p.set_color(ThemePalette::skia_color_scaled_alpha(
            arc_col,
            0.92 * intensity,
        ));
        let core_st = Stroke {
            width: 1.85,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&main_arc, &core_p, &core_st, tf, None);
    }

    // Leading & trailing relativistic phase-lock dots
    let sx = cx + arc_r * start_rad.cos();
    let sy = cy + arc_r * start_rad.sin();
    let ex = cx + arc_r * end_rad.cos();
    let ey = cy + arc_r * end_rad.sin();
    draw_filled_circle(pixmap, sx, sy, 2.0, [255, 255, 255, 235], intensity, tf);
    draw_filled_circle(pixmap, ex, ey, 2.0, [255, 255, 255, 235], intensity, tf);

    // Delicate inner counter-arc ticks completing the chronometer dial
    let counter_sweep = (TAU - sweep - 0.52).clamp(0.45, 2.6);
    let counter_start = base_angle + PI - counter_sweep * 0.5;
    if let Some(counter_arc) =
        build_circular_arc_path(cx, cy, arc_r - 2.8, counter_start, counter_sweep)
    {
        let mut cp = Paint::default();
        cp.anti_alias = true;
        cp.set_color(ThemePalette::skia_color_scaled_alpha(
            palette.glass_rim,
            0.55 * intensity,
        ));
        let cst = Stroke {
            width: 0.95,
            dash: StrokeDash::new(vec![3.0, 3.5], 0.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&counter_arc, &cp, &cst, tf, None);
    }
}

fn build_circular_arc_path(
    cx: f32,
    cy: f32,
    r: f32,
    start_rad: f32,
    sweep_rad: f32,
) -> Option<Path> {
    if r <= 0.5 || sweep_rad.abs() < 1e-4 {
        return None;
    }
    let steps = ((sweep_rad.abs() / TAU) * 48.0).ceil().clamp(12.0, 64.0) as usize;
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let theta = start_rad + sweep_rad * (i as f32 / steps as f32);
        let px = cx + r * theta.cos();
        let py = cy + r * theta.sin();
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.finish()
}

fn draw_snap_indicator_dot(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    palette: &ThemePalette,
    dual_axis: bool,
    tf: Transform,
) {
    // Soft glowing intersection halo
    draw_filled_circle(
        pixmap,
        x,
        y,
        if dual_axis { 10.5 } else { 8.0 },
        palette.accent_primary,
        0.34,
        tf,
    );
    if dual_axis {
        if let Some(cross_ring) = PathBuilder::from_circle(x, y, 10.0) {
            let mut cp = Paint::default();
            cp.anti_alias = true;
            cp.set_color(ThemePalette::skia_color_scaled_alpha(palette.glass_rim, 0.82));
            let cst = Stroke {
                width: 1.2,
                ..Stroke::default()
            };
            pixmap.stroke_path(&cross_ring, &cp, &cst, tf, None);
        }
    }
    if let Some(ring) = PathBuilder::from_circle(x, y, 4.8) {
        let mut rp = Paint::default();
        rp.anti_alias = true;
        rp.set_color(ThemePalette::skia_color(palette.accent_primary));
        let rst = Stroke {
            width: 1.45,
            ..Stroke::default()
        };
        pixmap.stroke_path(&ring, &rp, &rst, tf, None);
    }
    draw_filled_circle(pixmap, x, y, 2.7, [255, 255, 255, 248], 1.0, tf);
}

fn draw_edit_handle(
    pixmap: &mut PixmapMut<'_>,
    x: f32,
    y: f32,
    palette: &ThemePalette,
    secondary: bool,
    is_dragged: bool,
    tf: Transform,
) {
    let accent = if secondary {
        palette.accent_cool
    } else {
        palette.accent_primary
    };

    if is_dragged {
        // Subtle glowing radial halo + concentric ring halo around actively dragged handle
        let halo_r = 24.0_f32;
        if let Some(halo_circle) = PathBuilder::from_circle(x, y, halo_r) {
            if let Some(shader) = RadialGradient::new(
                Point::from_xy(x, y),
                Point::from_xy(x, y),
                halo_r,
                vec![
                    GradientStop::new(0.0, ThemePalette::skia_color_scaled_alpha(accent, 0.44)),
                    GradientStop::new(0.6, ThemePalette::skia_color_scaled_alpha(accent, 0.16)),
                    GradientStop::new(1.0, Color::TRANSPARENT),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut hp = Paint::default();
                hp.anti_alias = true;
                hp.shader = shader;
                pixmap.fill_path(&halo_circle, &hp, FillRule::Winding, tf, None);
            }
        }
        if let Some(outer_ring) = PathBuilder::from_circle(x, y, 14.0) {
            let mut op = Paint::default();
            op.anti_alias = true;
            op.set_color(ThemePalette::skia_color_scaled_alpha(accent, 0.85));
            let ost = Stroke {
                width: 1.6,
                ..Stroke::default()
            };
            pixmap.stroke_path(&outer_ring, &op, &ost, tf, None);
        }
        if let Some(dash_ring) = PathBuilder::from_circle(x, y, 18.0) {
            let mut dp = Paint::default();
            dp.anti_alias = true;
            dp.set_color(ThemePalette::skia_color_scaled_alpha(palette.glass_rim, 0.65));
            let dst = Stroke {
                width: 1.0,
                dash: StrokeDash::new(vec![4.0, 3.0], 0.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&dash_ring, &dp, &dst, tf, None);
        }
    } else {
        draw_filled_circle(pixmap, x, y, 13.0, accent, 0.28, tf);
    }

    let body_r = if is_dragged { 8.4 } else { 7.5 };
    let core_r = if is_dragged { 4.8 } else { 4.2 };
    draw_filled_circle(pixmap, x, y, body_r, palette.glass_fill_hover, 0.96, tf);
    draw_filled_circle(pixmap, x, y, core_r, accent, 1.0, tf);

    if let Some(ring) = PathBuilder::from_circle(x, y, body_r) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(ThemePalette::skia_color(accent));
        let st = Stroke {
            width: if is_dragged { 2.0 } else { 1.75 },
            ..Stroke::default()
        };
        pixmap.stroke_path(&ring, &p, &st, tf, None);
    }
    if is_dragged {
        draw_filled_circle(pixmap, x - 1.3, y - 1.3, 1.3, [255, 255, 255, 235], 1.0, tf);
    }
}

fn draw_dashed_line(
    pixmap: &mut PixmapMut<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    rgba: [u8; 4],
    tf: Transform,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(p) = pb.finish() {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(ThemePalette::skia_color_scaled_alpha(rgba, 0.72));
        let stroke = Stroke {
            width: 1.5,
            dash: StrokeDash::new(vec![5.0, 4.0], 0.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&p, &paint, &stroke, tf, None);
    }
}

fn draw_filled_circle(
    pixmap: &mut PixmapMut<'_>,
    cx: f32,
    cy: f32,
    r: f32,
    rgba: [u8; 4],
    alpha_mul: f32,
    tf: Transform,
) {
    if r <= 0.1 || alpha_mul <= 0.005 {
        return;
    }
    if let Some(circle) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(ThemePalette::skia_color_scaled_alpha(rgba, alpha_mul));
        pixmap.fill_path(&circle, &paint, FillRule::Winding, tf, None);
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = r * 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn build_tilted_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32, roll_rad: f32) -> Option<Path> {
    if rx <= 1.0 || ry <= 1.0 {
        return None;
    }
    let steps = 64usize;
    let (sin_r, cos_r) = roll_rad.sin_cos();
    let mut pb = PathBuilder::new();
    for i in 0..steps {
        let theta = (i as f32 / steps as f32) * TAU;
        let lx = rx * theta.cos();
        let ly = ry * theta.sin();
        let px = cx + lx * cos_r - ly * sin_r;
        let py = cy + lx * sin_r + ly * cos_r;
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    pb.finish()
}

fn source_type_badge(st: &AnchorSourceType) -> &'static str {
    match st {
        AnchorSourceType::App => "应用",
        AnchorSourceType::Shortcut => "快捷方式",
        AnchorSourceType::Folder => "文件夹",
        AnchorSourceType::Url => "链接",
        AnchorSourceType::File => "文件",
    }
}

/// Lazily loads a cached PNG icon from `crate::platform::icon_cache_dir()` (`{key}.png`)
/// and premultiplies straight RGBA8 into a `tiny_skia::Pixmap`.
fn load_cached_icon_pixmap(key: &str) -> Option<Pixmap> {
    if key.is_empty() || key.contains(['/', '\\']) || key.contains("..") {
        return None;
    }
    let path = crate::platform::icon_cache_dir().join(format!("{key}.png"));
    let img = image::open(&path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut pm = Pixmap::new(w, h)?;
    let dst = pm.data_mut();
    for (src_px, dst_px) in img.as_raw().chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = src_px[3] as u16;
        if a == 255 {
            dst_px.copy_from_slice(src_px);
        } else if a == 0 {
            dst_px.copy_from_slice(&[0, 0, 0, 0]);
        } else {
            dst_px[0] = ((src_px[0] as u16 * a + 127) / 255) as u8;
            dst_px[1] = ((src_px[1] as u16 * a + 127) / 255) as u8;
            dst_px[2] = ((src_px[2] as u16 * a + 127) / 255) as u8;
            dst_px[3] = a as u8;
        }
    }
    Some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{
        BlackHoleConfig, DesktopProjectionConfig, PerformanceConfig, SystemBarConfig,
        SystemBarStyleMode, TargetFps, ThemeConfig, ThemeId, CURRENT_SCHEMA_VERSION,
    };

    fn sample_config() -> OrbitDeskConfig {
        OrbitDeskConfig {
            schema_version: CURRENT_SCHEMA_VERSION,
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            theme: ThemeConfig {
                active_theme_id: ThemeId::DeepSpace,
                accent_override: None,
                glass_opacity: 0.85,
            },
            black_hole: BlackHoleConfig {
                enabled: true,
                position: MonitorAnchorCoord {
                    monitor_id: "primary".to_string(),
                    x_ratio: 0.9,
                    y_ratio: 0.85,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::None,
                },
                radius: 68.0,
                gravity_strength: 1.0,
                show_drop_hud: true,
                recent_trashed_history: Vec::new(),
            },
            anchors: vec![PhysicsAnchor {
                id: "rope-test".to_string(),
                name: "Test Rope".to_string(),
                enabled: true,
                monitor_id: "primary".to_string(),
                morphology: AnchorMorphology::Rope,
                anchor_points: vec![
                    MonitorAnchorCoord {
                        monitor_id: "primary".to_string(),
                        x_ratio: 0.15,
                        y_ratio: 0.1,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::None,
                    },
                    MonitorAnchorCoord {
                        monitor_id: "primary".to_string(),
                        x_ratio: 0.85,
                        y_ratio: 0.1,
                        offset_x: 0.0,
                        offset_y: 0.0,
                        snap_edge: SnapEdge::None,
                    },
                ],
                morphology_config: MorphologyConfig {
                    rope_sag: Some(0.18),
                    ..MorphologyConfig::default()
                },
                physics_params: PhysicsParams {
                    stiffness: 0.85,
                    damping: 0.985,
                    gravity: 980.0,
                    sway_amplitude: 0.25,
                },
                hover_style: HoverStyle::Fisheye,
                hover_scale: 1.48,
                compact_mode: false,
                max_visible_items: 14,
                items: vec![AnchorItem {
                    id: "item-1".to_string(),
                    label: "Demo App".to_string(),
                    target_path: "C:\\demo.exe".to_string(),
                    args: None,
                    icon_cache_key: String::new(),
                    badge_color: None,
                    source_type: AnchorSourceType::App,
                    synced_from_desktop: true,
                    pinned: true,
                    category: None,
                    added_at: "2026-01-01T00:00:00Z".to_string(),
                }],
            }],
            system_bar: SystemBarConfig {
                enabled: false,
                mode: SystemBarStyleMode::Native,
                tint_color: "#000000".to_string(),
                opacity: 0.5,
                dynamic_on_maximized: false,
                maximized_mode: SystemBarStyleMode::Native,
                experimental_visual_tree_mod: false,
                floating_capsule: false,
            },
            desktop: DesktopProjectionConfig {
                native_icons_hidden: false,
                restore_icons_on_exit: true,
                onboarding_completed: true,
                last_sync_at: None,
            },
            performance: PerformanceConfig {
                target_fps: TargetFps::Auto,
                pause_on_fullscreen: true,
                pause_on_battery: false,
                reduce_motion: false,
                launch_at_startup: false,
                compact_canvas_bounds: true,
                low_memory_web_view: true,
            },
        }
    }

    #[test]
    fn edit_controls_stay_clickable_after_switching_to_portrait_at_high_dpi() {
        let cfg = sample_config();
        let mut scene = DesktopScene::new(&cfg, 1920.0, 1080.0, 1.0);
        for (width, height, scale) in [(720, 1280, 1.75), (640, 1024, 2.0), (1920, 1080, 1.0)] {
            let css_w = width as f32 / scale;
            scene.sync_config(&cfg, css_w, height as f32 / scale, scale, true);
            let mut pm = Pixmap::new(width, height).unwrap();
            let (_, _, buttons) = scene.step_and_render(0.0, &mut pm.as_mut());
            assert_eq!(buttons.len(), 6);
            for b in &buttons {
                assert!(b.x >= 0.0 && b.x + b.w <= css_w, "{} outside {css_w}", b.id);
            }
            let done = &buttons[5];
            assert_eq!(done.y == buttons[0].y, width == 1920);
            assert!(matches!(
                scene.on_mouse_down(done.x + done.w / 2.0, done.y + done.h / 2.0, false),
                SceneAction::ExitEditMode
            ));
        }
    }

    #[test]
    fn desktop_scene_renders_live_and_edit_hud() {
        let cfg = sample_config();
        let mut scene = DesktopScene::new(&cfg, 800.0, 600.0, 1.0);
        let mut pm = Pixmap::new(800, 600).unwrap();

        let (_sleeping, _label, buttons) = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        assert!(buttons.is_empty());
        // Verify something was drawn (non-zero alpha pixels)
        assert!(pm.data().chunks_exact(4).any(|p| p[3] > 0));

        // Switch into Spatial Edit Mode -> returns 6 HUD buttons
        scene.sync_config(&cfg, 800.0, 600.0, 1.0, true);
        let (_sleeping, _label, buttons) = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        assert_eq!(buttons.len(), 6);
        assert_eq!(buttons[0].id, "add-rope");
        assert_eq!(buttons[5].id, "done");

        // Clicking "+ 吊绳", "+ 树枝", "+ 星轨" creates empty anchors and renders cleanly
        for btn_idx in 0..3 {
            let btn = &buttons[btn_idx];
            let act = scene.on_mouse_down(btn.x + 10.0, btn.y + 10.0, false);
            assert!(matches!(act, SceneAction::ConfigModified(_)));
        }
        let (_sleeping, _label, buttons_after) =
            scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        assert_eq!(buttons_after.len(), 6);

        // Clicking "完成" emits ExitEditMode
        let done_btn = &buttons_after[5];
        let act = scene.on_mouse_down(done_btn.x + 10.0, done_btn.y + 10.0, false);
        assert!(matches!(act, SceneAction::ExitEditMode));
    }

    #[test]
    fn edit_mode_hud_hover_press_and_magnetic_snap_drag_render_cleanly() {
        let cfg = sample_config();
        let mut scene = DesktopScene::new(&cfg, 900.0, 600.0, 1.0);
        let mut pm = Pixmap::new(900, 600).expect("valid pixmap");

        scene.sync_config(&cfg, 900.0, 600.0, 1.0, true);
        let (_, _, buttons) = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        assert_eq!(buttons.len(), 6);

        // Hover over "+ 吊绳" button -> tracked in hovered_hud_id
        let rope_btn = &buttons[0];
        assert!(scene.on_pointer_move(rope_btn.x + 12.0, rope_btn.y + 12.0, false));
        assert_eq!(scene.hovered_hud_id.as_deref(), Some("add-rope"));

        // Press "磁吸" button -> sets pressed_hud_id & toggles snap, then clears after flash expires
        let snap_btn = &buttons[4];
        let _ = scene.on_mouse_down(snap_btn.x + 10.0, snap_btn.y + 10.0, false);
        assert_eq!(scene.pressed_hud_id.as_deref(), Some("toggle-snap"));
        assert!(!scene.snap_enabled);
        let _ = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        // Re-enable snap for drag test
        let _ = scene.on_mouse_down(snap_btn.x + 10.0, snap_btn.y + 10.0, false);
        assert!(scene.snap_enabled);

        // Drag rope's first anchor pin near 50% X and 33.3% Y -> snaps to both magnetic guides
        let pin0_x = 0.15 * 900.0;
        let pin0_y = 0.10 * 600.0;
        let _ = scene.on_mouse_down(pin0_x, pin0_y, false);
        assert!(scene.drag_target.is_some());
        assert!(scene.on_pointer_move(452.0, 198.0, false));
        assert!(!scene.snap_guides.vertical.is_empty());
        assert!(!scene.snap_guides.horizontal.is_empty());

        let (_, _, _) = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        let modified = scene.on_mouse_up(452.0, 198.0);
        assert!(modified.is_some());
        assert!(scene.drag_target.is_none());

        // Advance past pressed HUD flash -> scene renders cleanly with zero panics
        for _ in 0..15 {
            let _ = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        }
        assert!(scene.pressed_hud_id.is_none());

        // Exercise Branch + Orbit (with hover Time-Dilation Phase Arc) rendering cleanly
        let _ = scene.on_mouse_down(buttons[1].x + 10.0, buttons[1].y + 10.0, false); // + 树枝
        let _ = scene.on_mouse_down(buttons[2].x + 10.0, buttons[2].y + 10.0, false); // + 星轨
        let _ = scene.on_mouse_down(buttons[5].x + 10.0, buttons[5].y + 10.0, false); // 完成
        for _ in 0..5 {
            let _ = scene.step_and_render(1.0 / 60.0, &mut pm.as_mut());
        }
        assert!(pm.data().chunks_exact(4).any(|p| p[3] > 0));
    }
}

