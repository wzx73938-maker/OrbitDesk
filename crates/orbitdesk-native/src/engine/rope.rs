//! OrbitDesk 120Hz Fixed-Timestep Verlet Catenary Rope Simulation (`RopeSim`).
//!
//! 1:1 faithful Rust port of `ropeSolver.ts` + `world.ts` + `RopeWidget.tsx`:
//!  - 120Hz fixed-timestep Verlet catenary (`dt = 1/120`, max 4 substeps)
//!  - 8 Gauss-Seidel distance + soft bending relaxation iterations with alternating sweeps
//!  - Deterministic 2D smooth gradient noise ambient breeze (decays smoothly after interaction
//!    for **strict 0-FPS kinetic auto-sleep**)
//!  - Hover-attenuated cursor plucking velocity impulse
//!  - Weighted secondary pendant pendulum (`±30°`, leveling cleanly to `0°` on hover)
//!  - Pinned-first sorting, `max_visible_items` (default 14) pagination (`page_index`)
//!  - `compact_mode` collapsible top micro-pill expanding on zero-click hover

use std::f32::consts::FRAC_PI_6;

use crate::schema::{AnchorItem, MonitorAnchorCoord, PhysicsAnchor, SnapEdge};

use super::fisheye::{step_critically_damped_spring, FisheyeConfig, FisheyeEngine, FisheyePointerInput};

pub const ROPE_FIXED_DT: f32 = 1.0 / 120.0;
pub const ROPE_MAX_FRAME_DT: f32 = 0.05;
pub const ROPE_MAX_SUBSTEPS: usize = 4;
pub const ROPE_RELAX_ITERATIONS: usize = 8;
pub const MAX_PENDANT_ANGLE_RAD: f32 = FRAC_PI_6; // ±30°
pub const DEFAULT_ICON_SIZE_PX: f32 = 44.0;
const PENDANT_OFFSET_PX: f32 = 16.0;
const SLEEP_KE_THRESHOLD: f32 = 0.015;
const SLEEP_SETTLE_SEC: f32 = 0.55;
const COMPACT_COLLAPSE_GRACE_MS: f64 = 280.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct SampledCurvePoint {
    x: f32,
    y: f32,
    tx: f32,
    ty: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct CurveProjection {
    arc_s: f32,
    dist: f32,
}

#[derive(Debug, Clone)]
pub struct RopeIconPose {
    pub item: AnchorItem,
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub attach_x: f32,
    pub attach_y: f32,
    pub rest_arc_s: f32,
    pub live_arc_s: f32,
    pub scale: f32,
    pub rotation_rad: f32,
    pub hover_weight: f32,
    pub is_focused: bool,
    pub speed_px_s: f32,
}

/// Resolves a normalized `MonitorAnchorCoord` into monitor work-area CSS pixels.
pub fn resolve_monitor_anchor_coord(
    coord: &MonitorAnchorCoord,
    viewport_w: f32,
    viewport_h: f32,
) -> Point2D {
    let mut base_x = coord.x_ratio as f32 * viewport_w;
    let mut base_y = coord.y_ratio as f32 * viewport_h;

    match coord.snap_edge {
        SnapEdge::Top => base_y = 0.0,
        SnapEdge::Bottom => base_y = viewport_h,
        SnapEdge::Left => base_x = 0.0,
        SnapEdge::Right => base_x = viewport_w,
        SnapEdge::TopLeft => {
            base_x = 0.0;
            base_y = 0.0;
        }
        SnapEdge::TopRight => {
            base_x = viewport_w;
            base_y = 0.0;
        }
        SnapEdge::BottomLeft => {
            base_x = 0.0;
            base_y = viewport_h;
        }
        SnapEdge::BottomRight => {
            base_x = viewport_w;
            base_y = viewport_h;
        }
        SnapEdge::None => {}
    }

    Point2D {
        x: base_x + coord.offset_x as f32,
        y: base_y + coord.offset_y as f32,
    }
}

/// Stable pinned-first sorting of anchor items (preserves relative order within each group).
pub fn sort_pinned_first(items: &[AnchorItem]) -> Vec<AnchorItem> {
    if !items.iter().any(|it| it.pinned) {
        return items.to_vec();
    }
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        if it.pinned {
            out.push(it.clone());
        }
    }
    for it in items {
        if !it.pinned {
            out.push(it.clone());
        }
    }
    out
}

fn normalize_gravity_px(g: f64) -> f32 {
    if !g.is_finite() {
        return 980.0;
    }
    let g = g as f32;
    if g <= 0.0 {
        0.0
    } else if g <= 3.0 {
        g * 980.0
    } else if g <= 50.0 {
        g * 100.0
    } else {
        g.clamp(0.0, 4000.0)
    }
}

fn normalize_damping_retention(d: f64) -> f32 {
    if !d.is_finite() {
        return 0.988;
    }
    let d = d as f32;
    if d > 0.5 {
        d.clamp(0.90, 0.998)
    } else {
        (1.0 - d * 0.08).clamp(0.92, 0.998)
    }
}

fn normalize_wind_force_px(sway: f64) -> f32 {
    if !sway.is_finite() {
        return 28.0;
    }
    let s = sway as f32;
    if s <= 0.0 {
        0.0
    } else if s <= 2.5 {
        s * 95.0
    } else {
        s.clamp(0.0, 320.0)
    }
}

#[inline]
fn hash2(ix: i32, iy: i32) -> f32 {
    let mut n = ix.wrapping_mul(374_761_393).wrapping_add(iy.wrapping_mul(668_265_263));
    n ^= (n as u32 >> 13) as i32;
    n = n.wrapping_mul(1_274_126_177);
    let u = (n ^ ((n as u32 >> 16) as i32)) as u32;
    (u as f32) / 4_294_967_295.0
}

#[inline]
fn smooth_noise_2d(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let a = hash2(ix, iy);
    let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1);
    let d = hash2(ix + 1, iy + 1);

    let v = a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy;
    v * 2.0 - 1.0
}

#[inline]
fn gust_field_2d(x: f32, y: f32, t: f32) -> f32 {
    let n1 = smooth_noise_2d(x * 0.0042 + t * 0.42, y * 0.0042 - t * 0.19);
    let n2 = smooth_noise_2d(x * 0.0095 - t * 0.78 + 11.3, y * 0.0085 + t * 0.34);
    let env = 0.58 + 0.42 * (t * 0.67 + 0.4).sin() * (t * 0.29 + 1.8).sin();
    (n1 * 0.68 + n2 * 0.32) * env
}

pub struct RopeSim {
    pub anchor_id: String,
    pub anchor_name: String,
    pub node_count: usize,

    // Verlet node state
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    prev_x: Vec<f32>,
    prev_y: Vec<f32>,
    inv_mass: Vec<f32>,

    // Un-expanded resting catenary curve
    rest_x: Vec<f32>,
    rest_y: Vec<f32>,
    cum_len: Vec<f32>,
    rest_cum_len: Vec<f32>,

    // Secondary pendant pendulum state
    pendant_theta: Vec<f32>,
    pendant_omega: Vec<f32>,
    pendant_prev_ax: Vec<f32>,
    pendant_prev_ay: Vec<f32>,
    pendant_init: Vec<bool>,

    // Anchors & geometry
    pub anchors: Vec<Point2D>,
    is_dual_pin: bool,
    rope_sag: f32,
    single_pin_length_px: f32,
    segment_len: f32,
    total_rest_arc_len: f32,
    total_live_arc_len: f32,

    // Physics parameters
    gravity_px: f32,
    damping_retention: f32,
    stiffness: f32,
    wind_force_px: f32,
    reduce_motion: bool,
    icon_size_px: f32,
    pendant_offset_px: f32,

    // Items, pinned-first sorting, & pagination
    all_sorted_items: Vec<AnchorItem>,
    pub max_visible_items: usize,
    pub page_index: usize,
    pub total_pages: usize,
    rest_item_arc_s: Vec<f32>,
    scratch_ax: Vec<f32>,
    scratch_ay: Vec<f32>,
    scratch_tx: Vec<f32>,
    scratch_ty: Vec<f32>,
    pub icons: Vec<RopeIconPose>,

    // Fisheye
    fisheye: FisheyeEngine,

    // Compact mode (collapsible top micro-pill expanding on zero-click hover)
    pub compact_mode: bool,
    compact_expanded: bool,
    pub compact_progress: f32,
    compact_vel: f32,
    compact_outside_since_ms: Option<f64>,
    pub compact_pill_pos: Point2D,
    pub pager_pos: Point2D,

    // Pointer tracking
    pointer_present: bool,
    pointer_x: f32,
    pointer_y: f32,
    prev_pointer_x: f32,
    prev_pointer_y: f32,
    prev_pointer_ms: f64,
    pointer_speed_px_s: f32,
    has_prev_pointer: bool,
    clock_ms: f64,

    // Fixed-timestep & strict 0-FPS kinetic auto-sleep
    accumulator: f32,
    sim_time: f32,
    breeze_window_sec: f32,
    kinetic_energy: f32,
    calm_elapsed: f32,
    sleeping: bool,
}

impl RopeSim {
    pub fn from_anchor(
        anchor: &PhysicsAnchor,
        viewport_w: f32,
        viewport_h: f32,
        reduce_motion: bool,
    ) -> Self {
        let node_count = 24usize;
        let resolved: Vec<Point2D> = anchor
            .anchor_points
            .iter()
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .collect();

        let mut sim = Self {
            anchor_id: anchor.id.clone(),
            anchor_name: anchor.name.clone(),
            node_count,
            x: vec![0.0; node_count],
            y: vec![0.0; node_count],
            prev_x: vec![0.0; node_count],
            prev_y: vec![0.0; node_count],
            inv_mass: vec![1.0; node_count],
            rest_x: vec![0.0; node_count],
            rest_y: vec![0.0; node_count],
            cum_len: vec![0.0; node_count],
            rest_cum_len: vec![0.0; node_count],
            pendant_theta: Vec::new(),
            pendant_omega: Vec::new(),
            pendant_prev_ax: Vec::new(),
            pendant_prev_ay: Vec::new(),
            pendant_init: Vec::new(),
            anchors: Vec::new(),
            is_dual_pin: true,
            rope_sag: anchor.morphology_config.rope_sag.unwrap_or(0.18) as f32,
            single_pin_length_px: (anchor.morphology_config.branch_length_px.unwrap_or(340.0) as f32)
                .max(80.0),
            segment_len: 20.0,
            total_rest_arc_len: 0.0,
            total_live_arc_len: 0.0,
            gravity_px: normalize_gravity_px(anchor.physics_params.gravity),
            damping_retention: normalize_damping_retention(anchor.physics_params.damping),
            stiffness: (anchor.physics_params.stiffness as f32).clamp(0.1, 1.0),
            wind_force_px: normalize_wind_force_px(anchor.physics_params.sway_amplitude),
            reduce_motion,
            icon_size_px: DEFAULT_ICON_SIZE_PX,
            pendant_offset_px: PENDANT_OFFSET_PX,
            all_sorted_items: Vec::new(),
            max_visible_items: anchor.max_visible_items.max(4),
            page_index: 0,
            total_pages: 1,
            rest_item_arc_s: Vec::new(),
            scratch_ax: Vec::new(),
            scratch_ay: Vec::new(),
            scratch_tx: Vec::new(),
            scratch_ty: Vec::new(),
            icons: Vec::new(),
            fisheye: FisheyeEngine::new(FisheyeConfig {
                hover_scale: (anchor.hover_scale as f32).max(1.0),
                nominal_slot_spacing: (DEFAULT_ICON_SIZE_PX * 1.25).max(64.0),
                edge_margin_px: (DEFAULT_ICON_SIZE_PX * 0.48).max(22.0),
                ..FisheyeConfig::default()
            }),
            compact_mode: anchor.compact_mode,
            compact_expanded: !anchor.compact_mode,
            compact_progress: if anchor.compact_mode { 0.0 } else { 1.0 },
            compact_vel: 0.0,
            compact_outside_since_ms: None,
            compact_pill_pos: Point2D {
                x: viewport_w * 0.5,
                y: 22.0,
            },
            pager_pos: Point2D {
                x: viewport_w * 0.88,
                y: 22.0,
            },
            pointer_present: false,
            pointer_x: 0.0,
            pointer_y: 0.0,
            prev_pointer_x: 0.0,
            prev_pointer_y: 0.0,
            prev_pointer_ms: 0.0,
            pointer_speed_px_s: 0.0,
            has_prev_pointer: false,
            clock_ms: 1.0,
            accumulator: 0.0,
            sim_time: 0.0,
            breeze_window_sec: 0.0,
            kinetic_energy: 0.0,
            calm_elapsed: 0.0,
            sleeping: false,
        };

        sim.set_anchors(&resolved, true, viewport_w, viewport_h);
        sim.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        sim.sync_icon_outputs(0.0);
        // Settle cleanly at startup after initial placement
        sim.breeze_window_sec = 0.0;
        sim
    }

    pub fn sync_from_anchor(
        &mut self,
        anchor: &PhysicsAnchor,
        viewport_w: f32,
        viewport_h: f32,
        reduce_motion: bool,
    ) {
        self.anchor_name = anchor.name.clone();
        self.reduce_motion = reduce_motion;

        let resolved: Vec<Point2D> = anchor
            .anchor_points
            .iter()
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .collect();

        let next_sag = anchor.morphology_config.rope_sag.unwrap_or(0.18) as f32;
        let next_single_len = (anchor.morphology_config.branch_length_px.unwrap_or(340.0) as f32).max(80.0);
        let geom_changed = (next_sag - self.rope_sag).abs() > 1e-4
            || (next_single_len - self.single_pin_length_px).abs() > 0.5;

        self.rope_sag = next_sag;
        self.single_pin_length_px = next_single_len;
        self.gravity_px = normalize_gravity_px(anchor.physics_params.gravity);
        self.damping_retention = normalize_damping_retention(anchor.physics_params.damping);
        self.stiffness = (anchor.physics_params.stiffness as f32).clamp(0.1, 1.0);
        self.wind_force_px = normalize_wind_force_px(anchor.physics_params.sway_amplitude);
        self.fisheye.set_hover_scale((anchor.hover_scale as f32).max(1.0));

        if self.compact_mode != anchor.compact_mode {
            self.compact_mode = anchor.compact_mode;
            if !anchor.compact_mode {
                self.compact_expanded = true;
                self.compact_outside_since_ms = None;
            } else if !self.pointer_present {
                self.compact_expanded = false;
            }
            self.wake();
        }

        let anchors_changed = resolved.len() != self.anchors.len()
            || resolved
                .iter()
                .zip(self.anchors.iter())
                .any(|(a, b)| (a.x - b.x).hypot(a.y - b.y) > 0.5);

        if anchors_changed {
            self.set_anchors(&resolved, false, viewport_w, viewport_h);
        } else if geom_changed {
            self.recompute_geometry_and_rest_curve(false);
            self.recompute_resting_item_arc_slots();
            self.wake();
        } else {
            self.update_pill_and_pager_pos(viewport_w, viewport_h);
        }

        self.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        self.sync_icon_outputs(0.0);
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
        self.calm_elapsed = 0.0;
        if !self.reduce_motion && self.wind_force_px > 0.1 {
            self.breeze_window_sec = self.breeze_window_sec.max(1.2);
        }
    }

    #[inline]
    pub fn is_sleeping(&self) -> bool {
        let target_compact = if !self.compact_mode || self.compact_expanded {
            1.0
        } else {
            0.0
        };
        let compact_settled = (self.compact_progress - target_compact).abs() < 1e-3
            && self.compact_vel.abs() < 1e-3
            && self.compact_outside_since_ms.is_none();
        self.sleeping && self.fisheye.is_settled() && compact_settled
    }

    #[inline]
    pub fn is_collapsed(&self) -> bool {
        self.compact_mode && self.compact_progress < 0.12 && !self.compact_expanded
    }

    #[inline]
    pub fn hover_active(&self) -> bool {
        self.fisheye.is_active()
    }

    #[inline]
    pub fn focal_index(&self) -> Option<usize> {
        self.fisheye.focal_index()
    }

    #[inline]
    pub fn total_items(&self) -> usize {
        self.all_sorted_items.len()
    }

    pub fn set_pointer(&mut self, x: f32, y: f32) -> bool {
        self.pointer_present = true;
        self.pointer_x = x;
        self.pointer_y = y;

        // Compact pill hover trigger
        if self.compact_mode && !self.compact_expanded {
            let dx = (x - self.compact_pill_pos.x).abs();
            let dy = (y - self.compact_pill_pos.y).abs();
            if dx <= 90.0 && dy <= 28.0 {
                self.compact_expanded = true;
                self.compact_outside_since_ms = None;
                self.wake();
                return true;
            }
            return false;
        }

        let mut woke = false;
        if self.has_prev_pointer {
            let dt_ms = self.clock_ms - self.prev_pointer_ms;
            if dt_ms > 0.5 && dt_ms < 120.0 {
                let inv_dt = (1000.0 / dt_ms) as f32;
                let vx = (x - self.prev_pointer_x) * inv_dt;
                let vy = (y - self.prev_pointer_y) * inv_dt;
                self.pointer_speed_px_s = vx.hypot(vy);
                if self.apply_pointer_pluck(
                    x,
                    y,
                    vx,
                    vy,
                    self.fisheye.focus_arc_s(),
                    self.fisheye.is_active(),
                ) {
                    woke = true;
                }
                self.prev_pointer_x = x;
                self.prev_pointer_y = y;
                self.prev_pointer_ms = self.clock_ms;
            } else if dt_ms >= 120.0 {
                self.pointer_speed_px_s = 0.0;
                self.prev_pointer_x = x;
                self.prev_pointer_y = y;
                self.prev_pointer_ms = self.clock_ms;
            }
        } else {
            self.pointer_speed_px_s = 0.0;
            self.prev_pointer_x = x;
            self.prev_pointer_y = y;
            self.prev_pointer_ms = self.clock_ms;
            self.has_prev_pointer = true;
        }

        let proj = self.project_point_onto_rest_curve(x, y);
        let proj_p = self.project_point_onto_rest_curve(x, y - self.pendant_offset_px);
        let dist = proj.dist.min(proj_p.dist);
        if dist <= 84.0 {
            self.wake();
            woke = true;
        }
        woke
    }

    pub fn clear_pointer(&mut self) {
        self.pointer_present = false;
        self.has_prev_pointer = false;
        self.pointer_speed_px_s = 0.0;
        if self.fisheye.is_active()
            || self.fisheye.has_pending_intent()
            || (self.compact_mode && self.compact_expanded)
        {
            self.wake();
        }
    }

    pub fn on_wheel(&mut self, x: f32, y: f32, delta_y: f32) -> bool {
        if self.total_pages <= 1 || self.is_collapsed() || delta_y.abs() < 4.0 {
            return false;
        }
        let proj = self.project_point_onto_rest_curve(x, y);
        let near_pager = (x - self.pager_pos.x).abs() <= 56.0 && (y - self.pager_pos.y).abs() <= 24.0;
        if proj.dist > 110.0 && !near_pager {
            return false;
        }
        if delta_y > 0.0 {
            self.page_index = (self.page_index + 1) % self.total_pages;
        } else {
            self.page_index = (self.page_index + self.total_pages - 1) % self.total_pages;
        }
        self.rebuild_visible_page();
        self.wake();
        true
    }

    pub fn click_pager_if_hit(&mut self, x: f32, y: f32) -> bool {
        if self.total_pages <= 1 || self.is_collapsed() {
            return false;
        }
        let dx = x - self.pager_pos.x;
        let dy = y - self.pager_pos.y;
        if dx.abs() <= 52.0 && dy.abs() <= 18.0 {
            if dx < 0.0 {
                self.page_index = (self.page_index + self.total_pages - 1) % self.total_pages;
            } else {
                self.page_index = (self.page_index + 1) % self.total_pages;
            }
            self.rebuild_visible_page();
            self.wake();
            return true;
        }
        false
    }

    pub fn apply_item_impulse(&mut self, index: usize, dvx: f32, dvy: f32) {
        if index >= self.icons.len() {
            return;
        }
        let arc_s = self.icons[index].live_arc_s;
        let motion_mul = if self.reduce_motion { 0.25 } else { 1.0 };
        let max_mag = 420.0 * motion_mul;
        let mut ix = dvx * motion_mul;
        let mut iy = dvy * motion_mul;
        let mag = ix.hypot(iy);
        if mag < 1e-3 {
            return;
        }
        if mag > max_mag {
            let s = max_mag / mag;
            ix *= s;
            iy *= s;
        }

        let radius = 78.0_f32;
        let inv_two_r2 = 1.0 / (2.0 * radius * radius);
        for i in 0..self.node_count {
            if self.inv_mass[i] == 0.0 {
                continue;
            }
            let ds = self.cum_len[i] - arc_s;
            let w = (-(ds * ds) * inv_two_r2).exp();
            if w > 0.01 {
                self.prev_x[i] -= ix * w * ROPE_FIXED_DT;
                self.prev_y[i] -= iy * w * ROPE_FIXED_DT;
            }
        }
        if index < self.pendant_omega.len() {
            self.pendant_omega[index] += (ix * 0.004 + iy * 0.0012).clamp(-2.4, 2.4);
        }
        self.wake();
    }

    pub fn hit_test_icon(&self, x: f32, y: f32, extra_pad: f32) -> Option<usize> {
        if self.compact_mode && self.compact_progress < 0.25 {
            return None;
        }
        let base_r = self.icon_size_px * 0.5;
        if let Some(fi) = self.fisheye.focal_index() {
            if let Some(ic) = self.icons.get(fi) {
                let r = base_r * ic.scale + extra_pad;
                let dx = x - ic.x;
                let dy = y - ic.y;
                if dx * dx + dy * dy <= r * r {
                    return Some(fi);
                }
            }
        }

        let mut best: Option<usize> = None;
        let mut best_d2 = f32::INFINITY;
        for (i, ic) in self.icons.iter().enumerate() {
            let r = base_r * ic.scale + extra_pad;
            let dx = x - ic.x;
            let dy = y - ic.y;
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r && d2 < best_d2 {
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    pub fn step(&mut self, dt_sec: f32) {
        let dt_clamped = dt_sec.clamp(0.0, ROPE_MAX_FRAME_DT);
        self.clock_ms += dt_clamped as f64 * 1000.0;

        // If the pointer stopped moving (>28ms since last mouse move), decay velocity to 0
        if self.pointer_present
            && self.has_prev_pointer
            && (self.clock_ms - self.prev_pointer_ms) > 28.0
        {
            self.pointer_speed_px_s = 0.0;
        }

        // 1) Compact mode expand/collapse state machine
        self.step_compact_state(dt_clamped);

        // 2) Project pointer onto un-expanded resting curve
        let mut rest_arc_s = 0.0_f32;
        let mut dist_to_rest = f32::INFINITY;
        if self.pointer_present && (!self.compact_mode || self.compact_progress >= 0.55) {
            let proj = self.project_point_onto_rest_curve(self.pointer_x, self.pointer_y);
            let proj_p = self.project_point_onto_rest_curve(
                self.pointer_x,
                self.pointer_y - self.pendant_offset_px,
            );
            if proj_p.dist < proj.dist {
                rest_arc_s = proj_p.arc_s;
                dist_to_rest = proj_p.dist;
            } else {
                rest_arc_s = proj.arc_s;
                dist_to_rest = proj.dist;
            }
        }

        // 3) Step Gaussian + erf Fisheye (with 70ms hover intent debounce)
        self.fisheye.step(
            dt_clamped,
            FisheyePointerInput {
                present: self.pointer_present && (!self.compact_mode || self.compact_progress >= 0.55),
                rest_arc_s,
                dist_to_rest_curve: dist_to_rest,
                now_ms: self.clock_ms,
                pointer_speed_px_s: self.pointer_speed_px_s,
            },
            &self.rest_item_arc_s,
            self.total_rest_arc_len,
        );

        let fisheye_active = !self.fisheye.is_settled() || self.fisheye.is_active();
        if fisheye_active && !self.reduce_motion && self.wind_force_px > 0.1 {
            self.breeze_window_sec = self.breeze_window_sec.max(0.8);
        } else {
            self.breeze_window_sec = (self.breeze_window_sec - dt_clamped).max(0.0);
        }

        let breeze_env = if self.reduce_motion || self.wind_force_px <= 0.1 {
            0.0
        } else {
            self.breeze_window_sec.clamp(0.0, 1.0)
        };
        let breeze_active = breeze_env > 0.005;

        if self.sleeping {
            if breeze_active || fisheye_active {
                self.sleeping = false;
                self.calm_elapsed = 0.0;
            } else {
                return;
            }
        }

        // 4) Fixed-timestep 120Hz Verlet integration
        self.accumulator += dt_clamped;
        let mut substeps = 0usize;
        while self.accumulator >= ROPE_FIXED_DT && substeps < ROPE_MAX_SUBSTEPS {
            self.step_fixed(breeze_env);
            self.accumulator -= ROPE_FIXED_DT;
            substeps += 1;
        }
        if self.accumulator > ROPE_FIXED_DT * ROPE_MAX_SUBSTEPS as f32 {
            self.accumulator = 0.0;
        }

        if substeps > 0 {
            self.update_live_arc_lengths();
        }

        // 5) Map displaced arc lengths onto live rope curve & step weighted pendants
        self.sync_icon_outputs(dt_clamped);

        // 6) Strict kinetic energy auto-sleep (0 FPS when settled!)
        if !breeze_active && !fisheye_active && self.kinetic_energy < SLEEP_KE_THRESHOLD {
            self.calm_elapsed += dt_clamped;
            if self.calm_elapsed >= SLEEP_SETTLE_SEC {
                self.sleeping = true;
                self.accumulator = 0.0;
                for ic in &mut self.icons {
                    ic.speed_px_s = 0.0;
                }
            }
        } else {
            self.calm_elapsed = 0.0;
        }
    }

    // -----------------------------------------------------------------------
    // Internal Helpers
    // -----------------------------------------------------------------------

    fn step_compact_state(&mut self, dt_sec: f32) {
        if !self.compact_mode {
            self.compact_expanded = true;
            self.compact_progress = 1.0;
            self.compact_vel = 0.0;
            self.compact_outside_since_ms = None;
            return;
        }

        if self.compact_expanded {
            let mut min_d2 = f32::INFINITY;
            if self.pointer_present {
                for ic in &self.icons {
                    let dx = self.pointer_x - ic.x;
                    let dy = self.pointer_y - ic.y;
                    min_d2 = min_d2.min(dx * dx + dy * dy);
                }
                let pdx = self.pointer_x - self.compact_pill_pos.x;
                let pdy = self.pointer_y - self.compact_pill_pos.y;
                min_d2 = min_d2.min(pdx * pdx + pdy * pdy);
            }

            if self.pointer_present && min_d2 <= 140.0 * 140.0 {
                self.compact_outside_since_ms = None;
            } else {
                match self.compact_outside_since_ms {
                    None => self.compact_outside_since_ms = Some(self.clock_ms),
                    Some(since) => {
                        if self.clock_ms - since >= COMPACT_COLLAPSE_GRACE_MS {
                            self.compact_expanded = false;
                            self.compact_outside_since_ms = None;
                        }
                    }
                }
            }
        }

        let target = if self.compact_expanded { 1.0 } else { 0.0 };
        if self.reduce_motion {
            self.compact_progress = target;
            self.compact_vel = 0.0;
        } else {
            let (np, nv) = step_critically_damped_spring(
                self.compact_progress,
                self.compact_vel,
                target,
                16.0,
                dt_sec.max(0.0001),
            );
            self.compact_progress = np.clamp(0.0, 1.0);
            self.compact_vel = nv;
            if (self.compact_progress - target).abs() < 1e-3 && self.compact_vel.abs() < 1e-3 {
                self.compact_progress = target;
                self.compact_vel = 0.0;
            }
        }
    }

    fn set_anchors(
        &mut self,
        anchors: &[Point2D],
        snap_to_rest: bool,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let sanitized: Vec<Point2D> = if anchors.is_empty() {
            vec![
                Point2D { x: 160.0, y: 36.0 },
                Point2D { x: 680.0, y: 36.0 },
            ]
        } else {
            anchors.iter().take(2).copied().collect()
        };

        let topo_changed = sanitized.len() != self.anchors.len() || self.anchors.is_empty();
        self.anchors = sanitized;
        self.is_dual_pin = self.anchors.len() >= 2;
        self.update_pill_and_pager_pos(viewport_w, viewport_h);
        self.recompute_geometry_and_rest_curve(snap_to_rest || topo_changed);
        self.recompute_resting_item_arc_slots();
        self.wake();
    }

    fn update_pill_and_pager_pos(&mut self, viewport_w: f32, viewport_h: f32) {
        let p0 = self.anchors.first().copied().unwrap_or(Point2D {
            x: viewport_w * 0.25,
            y: 20.0,
        });
        let p1 = self.anchors.get(1).copied().unwrap_or(p0);
        let mid_x = (p0.x + p1.x) * 0.5;
        let mid_y = p0.y.min(p1.y) + 22.0;
        self.compact_pill_pos = Point2D {
            x: mid_x.clamp(84.0, (viewport_w - 84.0).max(84.0)),
            y: mid_y.clamp(22.0, (viewport_h - 28.0).max(22.0)),
        };

        let right_pin = p1;
        self.pager_pos = Point2D {
            x: (right_pin.x + 18.0).clamp(76.0, (viewport_w - 62.0).max(76.0)),
            y: (right_pin.y + 20.0).clamp(20.0, (viewport_h - 24.0).max(20.0)),
        };
    }

    fn sync_items(&mut self, raw_items: &[AnchorItem], max_visible: usize) {
        self.max_visible_items = max_visible.max(4);
        self.all_sorted_items = sort_pinned_first(raw_items);
        self.total_pages = ((self.all_sorted_items.len() + self.max_visible_items - 1)
            / self.max_visible_items)
            .max(1);
        if self.page_index >= self.total_pages {
            self.page_index = self.total_pages - 1;
        }
        self.rebuild_visible_page();
    }

    fn rebuild_visible_page(&mut self) {
        let start = self.page_index * self.max_visible_items;
        let end = (start + self.max_visible_items).min(self.all_sorted_items.len());
        let visible = if start < end {
            &self.all_sorted_items[start..end]
        } else {
            &[]
        };

        let same_ids = visible.len() == self.icons.len()
            && visible
                .iter()
                .zip(self.icons.iter())
                .all(|(a, b)| a.id == b.item.id);

        if same_ids {
            // Update item metadata (e.g. label, pinned flag, icon_cache_key) in place
            for (dst, src) in self.icons.iter_mut().zip(visible.iter()) {
                dst.item = src.clone();
            }
            return;
        }

        let n = visible.len();
        self.fisheye.set_item_count(n);
        self.pendant_theta.resize(n, 0.0);
        self.pendant_omega.resize(n, 0.0);
        self.pendant_prev_ax.resize(n, 0.0);
        self.pendant_prev_ay.resize(n, 0.0);
        self.pendant_init.resize(n, false);
        self.rest_item_arc_s.resize(n, 0.0);
        self.scratch_ax.resize(n, 0.0);
        self.scratch_ay.resize(n, 0.0);
        self.scratch_tx.resize(n, 1.0);
        self.scratch_ty.resize(n, 0.0);

        self.icons = visible
            .iter()
            .enumerate()
            .map(|(i, it)| RopeIconPose {
                item: it.clone(),
                index: i,
                x: 0.0,
                y: 0.0,
                attach_x: 0.0,
                attach_y: 0.0,
                rest_arc_s: 0.0,
                live_arc_s: 0.0,
                scale: 1.0,
                rotation_rad: 0.0,
                hover_weight: 0.0,
                is_focused: false,
                speed_px_s: 0.0,
            })
            .collect();

        self.recompute_resting_item_arc_slots();
        self.wake();
    }

    fn apply_pointer_pluck(
        &mut self,
        px: f32,
        py: f32,
        vx: f32,
        vy: f32,
        focal_arc_s: Option<f32>,
        hover_active: bool,
    ) -> bool {
        let speed = vx.hypot(vy);
        if speed < 18.0 {
            return false;
        }
        let motion_mul = if self.reduce_motion { 0.25 } else { 1.0 };
        let pluck_radius = 62.0_f32;
        let pluck_r2 = pluck_radius * pluck_radius;
        let max_imp = 340.0 * motion_mul;

        let clamped_speed = speed.min(1800.0);
        let scale = (clamped_speed / speed) * 0.22 * motion_mul;
        let mut imp_x = vx * scale;
        let mut imp_y = vy * scale;
        let imp_mag = imp_x.hypot(imp_y);
        if imp_mag > max_imp {
            let k = max_imp / imp_mag;
            imp_x *= k;
            imp_y *= k;
        }

        let mut touched = false;
        for i in 0..self.node_count {
            if self.inv_mass[i] == 0.0 {
                continue;
            }
            let dx = self.x[i] - px;
            let dy = self.y[i] - py;
            let d2 = dx * dx + dy * dy;
            if d2 >= pluck_r2 {
                continue;
            }
            let dist_ratio = d2.sqrt() / pluck_radius;
            let mut weight = (1.0 - dist_ratio) * (1.0 - dist_ratio);

            if hover_active {
                if let Some(fs) = focal_arc_s {
                    let arc_delta = self.cum_len[i] - fs;
                    let focus_mask = (-(arc_delta * arc_delta) / (2.0 * 68.0 * 68.0)).exp();
                    weight *= 1.0 - 0.92 * focus_mask;
                }
            }

            if weight > 0.005 {
                self.prev_x[i] -= imp_x * weight * ROPE_FIXED_DT;
                self.prev_y[i] -= imp_y * weight * ROPE_FIXED_DT;
                touched = true;
            }
        }
        if touched {
            self.wake();
        }
        touched
    }

    fn step_fixed(&mut self, breeze_env: f32) {
        let n = self.node_count;
        let dt = ROPE_FIXED_DT;
        let dt_sq = dt * dt;
        let damp = self.damping_retention;
        let grav = self.gravity_px;
        let wind_amp = self.wind_force_px * breeze_env;

        self.sim_time += dt;
        let t = self.sim_time;

        let mut ke = 0.0_f32;
        for i in 0..n {
            if self.inv_mass[i] == 0.0 {
                continue;
            }
            let vx = (self.x[i] - self.prev_x[i]) * damp;
            let vy = (self.y[i] - self.prev_y[i]) * damp;
            ke += vx * vx + vy * vy;

            self.prev_x[i] = self.x[i];
            self.prev_y[i] = self.y[i];

            let mut ax = 0.0_f32;
            let mut ay = grav;
            if wind_amp > 0.01 {
                let gust = gust_field_2d(self.x[i], self.y[i], t);
                ax += gust * wind_amp;
                ay += gust_field_2d(self.x[i] + 47.2, self.y[i] - 31.8, t * 0.85) * wind_amp * 0.22;
            }

            self.x[i] += vx + ax * dt_sq;
            self.y[i] += vy + ay * dt_sq;
        }

        let seg_len = self.segment_len;
        let bend_target = seg_len * 1.992;
        let bend_weight = 0.08 * self.stiffness;
        let stretch_weight = 0.72 + 0.28 * self.stiffness;

        let a0 = self.anchors[0];
        let a1 = if self.is_dual_pin {
            Some(self.anchors[1])
        } else {
            None
        };

        for iter in 0..ROPE_RELAX_ITERATIONS {
            self.x[0] = a0.x;
            self.y[0] = a0.y;
            if let Some(p1) = a1 {
                self.x[n - 1] = p1.x;
                self.y[n - 1] = p1.y;
            }

            if (iter & 1) == 0 {
                for i in 0..(n - 1) {
                    self.solve_distance_constraint(i, i + 1, seg_len, stretch_weight);
                }
            } else {
                for i in (0..(n - 1)).rev() {
                    self.solve_distance_constraint(i, i + 1, seg_len, stretch_weight);
                }
            }

            for i in 1..(n - 1) {
                self.solve_distance_constraint(i - 1, i + 1, bend_target, bend_weight);
            }
        }

        self.x[0] = a0.x;
        self.y[0] = a0.y;
        self.prev_x[0] = a0.x;
        self.prev_y[0] = a0.y;
        if let Some(p1) = a1 {
            self.x[n - 1] = p1.x;
            self.y[n - 1] = p1.y;
            self.prev_x[n - 1] = p1.x;
            self.prev_y[n - 1] = p1.y;
        }

        self.kinetic_energy = ke;
    }

    #[inline]
    fn solve_distance_constraint(&mut self, i: usize, j: usize, target_dist: f32, weight: f32) {
        let w1 = self.inv_mass[i];
        let w2 = self.inv_mass[j];
        let w_sum = w1 + w2;
        if w_sum == 0.0 {
            return;
        }
        let dx = self.x[j] - self.x[i];
        let dy = self.y[j] - self.y[i];
        let dist = dx.hypot(dy);
        if dist < 1e-6 {
            return;
        }
        let diff = ((dist - target_dist) / dist) * weight;
        let corr_x = dx * diff;
        let corr_y = dy * diff;
        let r1 = w1 / w_sum;
        let r2 = w2 / w_sum;
        self.x[i] += corr_x * r1;
        self.y[i] += corr_y * r1;
        self.x[j] -= corr_x * r2;
        self.y[j] -= corr_y * r2;
    }

    fn recompute_geometry_and_rest_curve(&mut self, snap_live: bool) {
        let n = self.node_count;
        let a0 = self.anchors[0];
        self.inv_mass.fill(1.0);
        self.inv_mass[0] = 0.0;

        if self.is_dual_pin && self.anchors.len() >= 2 {
            let a1 = self.anchors[1];
            self.inv_mass[n - 1] = 0.0;

            let dx = a1.x - a0.x;
            let dy = a1.y - a0.y;
            let span = dx.hypot(dy).max(40.0);
            let sag_px = if self.rope_sag <= 1.2 {
                span * self.rope_sag.clamp(0.02, 0.85)
            } else {
                self.rope_sag.clamp(8.0, span * 0.85)
            };

            for i in 0..n {
                let u = i as f32 / (n - 1) as f32;
                let sag_offset = 4.0 * sag_px * u * (1.0 - u);
                self.rest_x[i] = a0.x + dx * u;
                self.rest_y[i] = a0.y + dy * u + sag_offset;
            }
            self.update_rest_arc_lengths();
            self.segment_len = (self.total_rest_arc_len / (n - 1) as f32).max(4.0);
        } else {
            let total_len = self.single_pin_length_px;
            self.segment_len = (total_len / (n - 1) as f32).max(4.0);
            for i in 0..n {
                let u = i as f32 / (n - 1) as f32;
                self.rest_x[i] = a0.x;
                self.rest_y[i] = a0.y + total_len * u;
            }
            self.update_rest_arc_lengths();
        }

        if snap_live {
            self.x.copy_from_slice(&self.rest_x);
            self.y.copy_from_slice(&self.rest_y);
            self.prev_x.copy_from_slice(&self.rest_x);
            self.prev_y.copy_from_slice(&self.rest_y);
            self.pendant_init.fill(false);
        } else {
            self.x[0] = a0.x;
            self.y[0] = a0.y;
            self.prev_x[0] = a0.x;
            self.prev_y[0] = a0.y;
            if self.is_dual_pin && self.anchors.len() >= 2 {
                let a1 = self.anchors[1];
                self.x[n - 1] = a1.x;
                self.y[n - 1] = a1.y;
                self.prev_x[n - 1] = a1.x;
                self.prev_y[n - 1] = a1.y;
            }
        }
        self.update_live_arc_lengths();
    }

    fn update_rest_arc_lengths(&mut self) {
        let mut total = 0.0_f32;
        self.rest_cum_len[0] = 0.0;
        for i in 1..self.node_count {
            total += (self.rest_x[i] - self.rest_x[i - 1]).hypot(self.rest_y[i] - self.rest_y[i - 1]);
            self.rest_cum_len[i] = total;
        }
        self.total_rest_arc_len = total;
    }

    fn update_live_arc_lengths(&mut self) {
        let mut total = 0.0_f32;
        self.cum_len[0] = 0.0;
        for i in 1..self.node_count {
            total += (self.x[i] - self.x[i - 1]).hypot(self.y[i] - self.y[i - 1]);
            self.cum_len[i] = total;
        }
        self.total_live_arc_len = total;
    }

    fn recompute_resting_item_arc_slots(&mut self) {
        let n = self.icons.len();
        if n == 0 {
            return;
        }
        let total_len = self.total_rest_arc_len;
        let edge_pad = (total_len * 0.14).min((self.icon_size_px * 0.85).max(36.0));
        let usable = (total_len - edge_pad * 2.0).max(1.0);
        if n == 1 {
            self.rest_item_arc_s[0] = total_len * 0.5;
            self.fisheye
                .set_nominal_slot_spacing((self.icon_size_px * 1.35).max(68.0));
        } else {
            let spacing = usable / (n - 1) as f32;
            for i in 0..n {
                self.rest_item_arc_s[i] = edge_pad + i as f32 * spacing;
            }
            self.fisheye
                .set_nominal_slot_spacing(spacing.min(120.0).max(self.icon_size_px * 1.05));
        }
    }

    fn sample_live_at_arc(&self, s: f32) -> SampledCurvePoint {
        let n = self.node_count;
        if n < 2 || self.total_live_arc_len <= 1e-5 {
            return SampledCurvePoint {
                x: self.x[0],
                y: self.y[0],
                tx: 1.0,
                ty: 0.0,
            };
        }
        let clamped_s = s.clamp(0.0, self.total_live_arc_len);
        let mut lo = 0usize;
        let mut hi = n - 2;
        while lo < hi {
            let mid = (lo + hi) >> 1;
            if self.cum_len[mid + 1] < clamped_s {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let s0 = self.cum_len[lo];
        let s1 = self.cum_len[lo + 1];
        let seg = s1 - s0;
        let u = if seg > 1e-5 {
            (clamped_s - s0) / seg
        } else {
            0.0
        };
        let ax = self.x[lo];
        let ay = self.y[lo];
        let bx = self.x[lo + 1];
        let by = self.y[lo + 1];
        let dx = bx - ax;
        let dy = by - ay;
        let d_len = dx.hypot(dy);
        let (tx, ty) = if d_len > 1e-5 {
            (dx / d_len, dy / d_len)
        } else {
            (1.0, 0.0)
        };
        SampledCurvePoint {
            x: ax + dx * u,
            y: ay + dy * u,
            tx,
            ty,
        }
    }

    fn project_point_onto_rest_curve(&self, px: f32, py: f32) -> CurveProjection {
        let mut best_d2 = f32::INFINITY;
        let mut best_s = 0.0_f32;
        for i in 0..(self.node_count - 1) {
            let ax = self.rest_x[i];
            let ay = self.rest_y[i];
            let bx = self.rest_x[i + 1];
            let by = self.rest_y[i + 1];
            let abx = bx - ax;
            let aby = by - ay;
            let ab2 = abx * abx + aby * aby;
            let u = if ab2 > 1e-6 {
                (((px - ax) * abx + (py - ay) * aby) / ab2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = ax + abx * u;
            let cy = ay + aby * u;
            let dx = px - cx;
            let dy = py - cy;
            let d2 = dx * dx + dy * dy;
            if d2 < best_d2 {
                best_d2 = d2;
                best_s = self.rest_cum_len[i] + (self.rest_cum_len[i + 1] - self.rest_cum_len[i]) * u;
            }
        }
        CurveProjection {
            arc_s: best_s,
            dist: best_d2.sqrt(),
        }
    }

    fn sync_icon_outputs(&mut self, dt_sec: f32) {
        let n = self.icons.len();
        if n == 0 {
            return;
        }
        let rest_total = self.total_rest_arc_len.max(1e-4);
        let live_total = self.total_live_arc_len;
        let ratio = live_total / rest_total;
        let focal_idx = self.fisheye.focal_index();

        for i in 0..n {
            let rest_s = self.rest_item_arc_s[i];
            let displaced_rest_s = rest_s + self.fisheye.vis_delta_s[i];
            let live_s = (displaced_rest_s * ratio).clamp(0.0, live_total);
            let pt = self.sample_live_at_arc(live_s);
            self.scratch_ax[i] = pt.x;
            self.scratch_ay[i] = pt.y;
            self.scratch_tx[i] = pt.tx;
            self.scratch_ty[i] = pt.ty;

            let ic = &mut self.icons[i];
            ic.rest_arc_s = rest_s;
            ic.live_arc_s = live_s;
            ic.attach_x = pt.x;
            ic.attach_y = pt.y;
            ic.scale = self.fisheye.vis_scale[i];
            ic.hover_weight = self.fisheye.vis_hover_weight[i];
            ic.is_focused = focal_idx == Some(i);
        }

        if dt_sec > 0.0 {
            self.step_pendants(dt_sec, n);
        }

        let drop = self.pendant_offset_px;
        for i in 0..n {
            let theta = self.pendant_theta[i];
            let ic = &mut self.icons[i];
            let old_x = ic.x;
            let old_y = ic.y;
            let next_x = ic.attach_x + theta.sin() * drop;
            let next_y = ic.attach_y + theta.cos() * drop;
            ic.rotation_rad = theta;
            ic.x = next_x;
            ic.y = next_y;
            ic.speed_px_s = if dt_sec > 1e-4 && self.pendant_init[i] {
                (next_x - old_x).hypot(next_y - old_y) / dt_sec
            } else {
                0.0
            };
        }
    }

    fn step_pendants(&mut self, dt_sec: f32, count: usize) {
        let dt = dt_sec.clamp(0.001, ROPE_MAX_FRAME_DT);
        let inv_dt_sq = 1.0 / (dt * dt);
        let pend_len = 38.0_f32;
        let g_over_l = (self.gravity_px / pend_len).max(4.0);
        let ang_damp = 5.8_f32;
        let breeze_env = if self.reduce_motion || self.wind_force_px <= 0.1 {
            0.0
        } else {
            self.breeze_window_sec.clamp(0.0, 1.0)
        };

        let mut pendant_ke = 0.0_f32;
        for i in 0..count {
            let ax = self.scratch_ax[i];
            let ay = self.scratch_ay[i];
            if !self.pendant_init[i] {
                self.pendant_prev_ax[i] = ax;
                self.pendant_prev_ay[i] = ay;
                self.pendant_init[i] = true;
                self.pendant_theta[i] = 0.0;
                self.pendant_omega[i] = 0.0;
                continue;
            }
            let dx = ax - self.pendant_prev_ax[i];
            let dy = ay - self.pendant_prev_ay[i];
            self.pendant_prev_ax[i] = ax;
            self.pendant_prev_ay[i] = ay;

            let accel_x = (dx * inv_dt_sq * 0.08).clamp(-1400.0, 1400.0);
            let hover_w = self.fisheye.vis_hover_weight[i].clamp(0.0, 1.0);
            let slope_angle = self.scratch_ty[i].atan2(self.scratch_tx[i].abs().max(0.25));
            let rest_tilt = (slope_angle * 0.22).clamp(-0.22, 0.22) * (1.0 - hover_w);

            let wind_torque = if breeze_env > 0.005 {
                gust_field_2d(ax, ay + 24.0, self.sim_time + i as f32 * 0.17)
                    * ((self.wind_force_px * breeze_env) / pend_len)
                    * 0.32
                    * (1.0 - hover_w * 0.95)
            } else {
                0.0
            };

            let mut theta = self.pendant_theta[i];
            let mut omega = self.pendant_omega[i];

            let upright_spring = hover_w * 42.0;
            let pivot_torque = -(accel_x / pend_len) * theta.cos() * (1.0 - hover_w * 0.9);
            let alpha = -g_over_l * (theta - rest_tilt).sin()
                - upright_spring * theta
                - (ang_damp + hover_w * 8.0) * omega
                + pivot_torque
                + wind_torque
                + (dy * 0.002).clamp(-0.5, 0.5);

            omega += alpha * dt;
            theta += omega * dt;

            if theta > MAX_PENDANT_ANGLE_RAD {
                theta = MAX_PENDANT_ANGLE_RAD;
                if omega > 0.0 {
                    omega *= -0.25;
                }
            } else if theta < -MAX_PENDANT_ANGLE_RAD {
                theta = -MAX_PENDANT_ANGLE_RAD;
                if omega < 0.0 {
                    omega *= -0.25;
                }
            }

            self.pendant_theta[i] = theta;
            self.pendant_omega[i] = omega;
            pendant_ke += omega * omega * 0.2;
        }
        self.kinetic_energy += pendant_ke;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{AnchorMorphology, AnchorSourceType, HoverStyle, MorphologyConfig, PhysicsParams};

    fn sample_item(id: &str, pinned: bool) -> AnchorItem {
        AnchorItem {
            id: id.to_string(),
            label: id.to_string(),
            target_path: format!("C:\\{id}.exe"),
            args: None,
            icon_cache_key: String::new(),
            badge_color: None,
            source_type: AnchorSourceType::App,
            synced_from_desktop: true,
            pinned,
            category: None,
            added_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn sample_rope_anchor(count: usize, compact: bool) -> PhysicsAnchor {
        let items = (0..count)
            .map(|i| sample_item(&format!("it-{i}"), i == count.saturating_sub(1)))
            .collect();
        PhysicsAnchor {
            id: "rope-1".to_string(),
            name: "Top Rope".to_string(),
            enabled: true,
            monitor_id: "primary".to_string(),
            morphology: AnchorMorphology::Rope,
            anchor_points: vec![
                MonitorAnchorCoord {
                    monitor_id: "primary".to_string(),
                    x_ratio: 0.15,
                    y_ratio: 0.05,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    snap_edge: SnapEdge::None,
                },
                MonitorAnchorCoord {
                    monitor_id: "primary".to_string(),
                    x_ratio: 0.85,
                    y_ratio: 0.05,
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
            compact_mode: compact,
            max_visible_items: 14,
            items,
        }
    }

    #[test]
    fn rope_pinned_first_pagination_and_auto_sleep() {
        let anchor = sample_rope_anchor(18, false);
        let mut rope = RopeSim::from_anchor(&anchor, 1920.0, 1080.0, false);

        assert_eq!(rope.total_pages, 2);
        assert_eq!(rope.icons.len(), 14);
        assert!(rope.icons[0].item.pinned, "pinned item must sort first");

        // Pluck and then step until strict 0-FPS auto-sleep engages
        rope.apply_item_impulse(3, 120.0, 180.0);
        assert!(!rope.is_sleeping());
        for _ in 0..400 {
            rope.step(1.0 / 60.0);
        }
        assert!(rope.is_sleeping(), "rope must auto-sleep to 0 FPS once settled");
    }
}

