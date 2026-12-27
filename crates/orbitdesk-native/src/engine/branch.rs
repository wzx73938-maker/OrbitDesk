//! OrbitDesk 120Hz Organic Branch Physics Simulation (`BranchSim`).
//!
//! 1:1 faithful Rust port of `src/engine/physics/branchSolver.ts`:
//!  - 3-segment tapered curved trunk (`TRUNK_JOINTS = 3`) with descending stiffness
//!  - Alternating phyllotaxis sub-twigs with zero resting overlap
//!  - 120Hz fixed-timestep damped angular springs + bidirectional parent<->child
//!    wave torque coupling & attached twig elastic recoil
//!  - Mouse-cursor brush cross-product torque (attenuated on focused icon)
//!  - Schmitt-trigger hysteresis (`R_enter=42`, `R_exit=76`, `160ms` grace, `5px` deadband)
//!    + sibling twig spread (`±8°..14°`) on hover
//!  - `compact_mode` canopy bud bloom (`0 -> 1` on zero-click hover within `58px`)
//!  - Pinned-first sorting + `max_visible_items` (default 14) pagination
//!  - Strict 0-FPS kinetic auto-sleep

use std::f32::consts::PI;

use crate::schema::{AnchorItem, PhysicsAnchor, SnapEdge};

use super::fisheye::{
    step_critically_damped_spring, HOVER_INTENT_DELAY_SEC, HOVER_INTENT_MAX_SPEED_PX_S,
};
use super::rope::{resolve_monitor_anchor_coord, sort_pinned_first, Point2D};

const TRUNK_JOINTS: usize = 3;
const FIXED_DT: f32 = 1.0 / 120.0;
const MAX_FRAME_DT: f32 = 0.05;
const MAX_SUBSTEPS: usize = 4;

const ENTER_RADIUS_PX: f32 = 42.0;
const EXIT_RADIUS_PX: f32 = 76.0;
const COLLAPSE_GRACE_MS: f64 = 160.0;
const FOCAL_SWITCH_DEADBAND_PX: f32 = 5.0;
const COMPACT_BUD_TRIGGER_PX: f32 = 58.0;
const COMPACT_COLLAPSE_GRACE_MS: f64 = 260.0;

const MAX_TRUNK_DEFLECTION_RAD: f32 = 0.42;
const MAX_TWIG_DEFLECTION_RAD: f32 = 0.56;
const MAX_LEAF_TILT_RAD: f32 = 26.0 * PI / 180.0;

const SLEEP_KE_THRESHOLD: f32 = 0.004;
const SLEEP_SETTLE_SEC: f32 = 0.55;

const TRUNK_LEN_RATIOS: [f32; 3] = [0.36, 0.34, 0.30];
const TRUNK_STIFF_RATIOS: [f32; 3] = [1.0, 0.68, 0.44];
const TRUNK_THICKNESS: [f32; 4] = [7.4, 5.3, 3.5, 1.9];
const DEFAULT_ICON_SIZE_PX: f32 = 44.0;

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn infer_default_branch_angle_deg(snap_edge: Option<&SnapEdge>) -> f32 {
    match snap_edge {
        Some(SnapEdge::Right) => 180.0,
        Some(SnapEdge::TopRight) => 145.0,
        Some(SnapEdge::BottomRight) => -145.0,
        Some(SnapEdge::TopLeft) => 35.0,
        Some(SnapEdge::BottomLeft) => -35.0,
        Some(SnapEdge::Top) => 90.0,
        Some(SnapEdge::Bottom) => -90.0,
        _ => 0.0,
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
fn breeze_field_2d(x: f32, y: f32, t: f32) -> f32 {
    let n1 = smooth_noise_2d(x * 0.0046 + t * 0.44, y * 0.0046 - t * 0.17);
    let n2 = smooth_noise_2d(x * 0.0102 - t * 0.72 + 13.7, y * 0.0091 + t * 0.31);
    let trig = 0.55 * (t * 0.92 + x * 0.007).sin() + 0.45 * (t * 0.41 - y * 0.006 + 1.2).cos();
    let env = 0.62 + 0.38 * (t * 0.58 + 0.6).sin();
    (n1 * 0.46 + n2 * 0.24 + trig * 0.30) * env
}

#[inline]
fn dist_to_segment_sq(
    px: f32,
    py: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
) -> (f32, f32, f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-6 {
        let ox = px - x0;
        let oy = py - y0;
        return (ox * ox + oy * oy, x0, y0);
    }
    let t = (((px - x0) * dx + (py - y0) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = x0 + dx * t;
    let cy = y0 + dy * t;
    let ox = px - cx;
    let oy = py - cy;
    (ox * ox + oy * oy, cx, cy)
}

fn normalize_stiffness(stiffness: f64) -> f32 {
    if !stiffness.is_finite() {
        return 210.0;
    }
    let s = stiffness as f32;
    if s <= 2.0 {
        lerp(115.0, 290.0, s.clamp(0.1, 1.5) / 1.5)
    } else {
        s.clamp(80.0, 420.0)
    }
}

fn normalize_damping_ratio(damping: f64) -> f32 {
    if !damping.is_finite() {
        return 0.42;
    }
    let d = damping as f32;
    if d > 0.5 {
        let t = ((d - 0.9) / 0.098).clamp(0.0, 1.0);
        lerp(0.58, 0.28, t)
    } else {
        (0.24 + d * 0.9).clamp(0.22, 0.72)
    }
}

fn normalize_sway(sway: f64) -> f32 {
    if !sway.is_finite() {
        return 0.28;
    }
    let s = sway as f32;
    if s <= 0.0 {
        0.0
    } else if s <= 2.5 {
        s
    } else {
        (s / 95.0).clamp(0.0, 2.5)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BranchSegment {
    pub x0: f32,
    pub y0: f32,
    pub cx: f32,
    pub cy: f32,
    pub x1: f32,
    pub y1: f32,
    pub thickness_start: f32,
    pub thickness_end: f32,
    pub depth: u8,
    pub highlight: f32,
}

#[derive(Debug, Clone)]
pub struct BranchIconPose {
    pub item: AnchorItem,
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub attach_x: f32,
    pub attach_y: f32,
    pub scale: f32,
    pub opacity: f32,
    pub rotation_rad: f32,
    pub hover_weight: f32,
    pub is_focused: bool,
    pub speed_px_s: f32,
}

pub struct BranchSim {
    pub anchor_id: String,
    pub anchor_name: String,
    pub root: Point2D,

    pub branch_angle_rad: f32,
    pub branch_spread_rad: f32,
    pub branch_length_px: f32,
    base_stiffness: f32,
    damping_ratio: f32,
    sway_amplitude: f32,
    hover_scale: f32,
    pub compact_mode: bool,
    icon_size_px: f32,
    pendant_hang_px: f32,
    reduce_motion: bool,

    // Items & pagination
    all_sorted_items: Vec<AnchorItem>,
    pub max_visible_items: usize,
    pub page_index: usize,
    pub total_pages: usize,
    pub pager_pos: Point2D,

    // Trunk joints (3)
    trunk_rest_local: [f32; TRUNK_JOINTS],
    trunk_angle: [f32; TRUNK_JOINTS],
    trunk_vel: [f32; TRUNK_JOINTS],
    trunk_accel: [f32; TRUNK_JOINTS],
    trunk_world_angle: [f32; TRUNK_JOINTS],
    trunk_start_x: [f32; TRUNK_JOINTS],
    trunk_start_y: [f32; TRUNK_JOINTS],
    trunk_end_x: [f32; TRUNK_JOINTS],
    trunk_end_y: [f32; TRUNK_JOINTS],
    trunk_highlight: [f32; TRUNK_JOINTS],

    // Per-twig layout & spring buffers
    twig_parent_joint: Vec<usize>,
    twig_parent_frac: Vec<f32>,
    twig_side: Vec<f32>,
    twig_rest_local: Vec<f32>,
    twig_base_length: Vec<f32>,

    twig_angle: Vec<f32>,
    twig_vel: Vec<f32>,
    twig_spread_offset: Vec<f32>,
    twig_spread_vel: Vec<f32>,
    twig_spread_target: Vec<f32>,

    twig_attach_x: Vec<f32>,
    twig_attach_y: Vec<f32>,
    twig_tip_x: Vec<f32>,
    twig_tip_y: Vec<f32>,

    rest_icon_x: Vec<f32>,
    rest_icon_y: Vec<f32>,

    leaf_angle: Vec<f32>,
    leaf_vel: Vec<f32>,
    vis_scale: Vec<f32>,
    vel_scale: Vec<f32>,
    vis_hover_weight: Vec<f32>,
    vel_hover_weight: Vec<f32>,
    target_scale: Vec<f32>,
    target_hover_weight: Vec<f32>,

    // Compact mode bloom
    pub bloom_progress: f32,
    bloom_vel: f32,
    bloom_active: bool,
    bloom_outside_since_ms: Option<f64>,

    // Pointer & Schmitt-trigger hover
    pointer_present: bool,
    pointer_x: f32,
    pointer_y: f32,
    prev_pointer_x: f32,
    prev_pointer_y: f32,
    prev_pointer_ms: f64,
    pointer_speed_px_s: f32,
    has_prev_pointer: bool,
    clock_ms: f64,

    hover_active: bool,
    hover_intent_dwell_sec: f32,
    hover_intent_candidate: bool,
    hover_outside_since_ms: Option<f64>,
    focal_index: Option<usize>,

    // Fixed-timestep & strict 0-FPS auto-sleep
    sim_time: f32,
    accumulator: f32,
    breeze_window_sec: f32,
    kinetic_energy: f32,
    calm_elapsed: f32,
    sleeping: bool,

    // Public rendered outputs
    pub segments: Vec<BranchSegment>,
    pub icons: Vec<BranchIconPose>,
}

impl BranchSim {
    pub fn from_anchor(
        anchor: &PhysicsAnchor,
        viewport_w: f32,
        viewport_h: f32,
        reduce_motion: bool,
    ) -> Self {
        let first = anchor.anchor_points.first();
        let root = first
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .unwrap_or(Point2D {
                x: 0.0,
                y: viewport_h * 0.35,
            });
        let angle_deg = anchor
            .morphology_config
            .branch_angle_deg
            .map(|v| v as f32)
            .unwrap_or_else(|| infer_default_branch_angle_deg(first.map(|f| &f.snap_edge)));
        let spread_deg = (anchor.morphology_config.branch_spread_deg.unwrap_or(56.0) as f32)
            .clamp(18.0, 120.0);
        let length_px = (anchor.morphology_config.branch_length_px.unwrap_or(220.0) as f32)
            .clamp(90.0, 640.0);

        let icon_size_px = DEFAULT_ICON_SIZE_PX;
        let compact = anchor.compact_mode;

        let mut sim = Self {
            anchor_id: anchor.id.clone(),
            anchor_name: anchor.name.clone(),
            root,
            branch_angle_rad: angle_deg * PI / 180.0,
            branch_spread_rad: spread_deg * PI / 180.0,
            branch_length_px: length_px,
            base_stiffness: normalize_stiffness(anchor.physics_params.stiffness),
            damping_ratio: normalize_damping_ratio(anchor.physics_params.damping),
            sway_amplitude: normalize_sway(anchor.physics_params.sway_amplitude),
            hover_scale: (anchor.hover_scale as f32).max(1.0),
            compact_mode: compact,
            icon_size_px,
            pendant_hang_px: (icon_size_px * 0.18).max(6.0),
            reduce_motion,
            all_sorted_items: Vec::new(),
            max_visible_items: anchor.max_visible_items.max(4),
            page_index: 0,
            total_pages: 1,
            pager_pos: Point2D {
                x: (root.x + 48.0).clamp(56.0, (viewport_w - 56.0).max(56.0)),
                y: (root.y - 26.0).clamp(24.0, (viewport_h - 24.0).max(24.0)),
            },
            trunk_rest_local: [0.0; TRUNK_JOINTS],
            trunk_angle: [0.0; TRUNK_JOINTS],
            trunk_vel: [0.0; TRUNK_JOINTS],
            trunk_accel: [0.0; TRUNK_JOINTS],
            trunk_world_angle: [0.0; TRUNK_JOINTS],
            trunk_start_x: [root.x; TRUNK_JOINTS],
            trunk_start_y: [root.y; TRUNK_JOINTS],
            trunk_end_x: [root.x; TRUNK_JOINTS],
            trunk_end_y: [root.y; TRUNK_JOINTS],
            trunk_highlight: [0.0; TRUNK_JOINTS],
            twig_parent_joint: Vec::new(),
            twig_parent_frac: Vec::new(),
            twig_side: Vec::new(),
            twig_rest_local: Vec::new(),
            twig_base_length: Vec::new(),
            twig_angle: Vec::new(),
            twig_vel: Vec::new(),
            twig_spread_offset: Vec::new(),
            twig_spread_vel: Vec::new(),
            twig_spread_target: Vec::new(),
            twig_attach_x: Vec::new(),
            twig_attach_y: Vec::new(),
            twig_tip_x: Vec::new(),
            twig_tip_y: Vec::new(),
            rest_icon_x: Vec::new(),
            rest_icon_y: Vec::new(),
            leaf_angle: Vec::new(),
            leaf_vel: Vec::new(),
            vis_scale: Vec::new(),
            vel_scale: Vec::new(),
            vis_hover_weight: Vec::new(),
            vel_hover_weight: Vec::new(),
            target_scale: Vec::new(),
            target_hover_weight: Vec::new(),
            bloom_progress: if compact { 0.0 } else { 1.0 },
            bloom_vel: 0.0,
            bloom_active: !compact,
            bloom_outside_since_ms: None,
            pointer_present: false,
            pointer_x: 0.0,
            pointer_y: 0.0,
            prev_pointer_x: 0.0,
            prev_pointer_y: 0.0,
            prev_pointer_ms: 0.0,
            pointer_speed_px_s: 0.0,
            has_prev_pointer: false,
            clock_ms: 1.0,
            hover_active: false,
            hover_intent_dwell_sec: 0.0,
            hover_intent_candidate: false,
            hover_outside_since_ms: None,
            focal_index: None,
            sim_time: 0.0,
            accumulator: 0.0,
            breeze_window_sec: 0.0,
            kinetic_energy: 0.0,
            calm_elapsed: 0.0,
            sleeping: false,
            segments: vec![BranchSegment::default(); TRUNK_JOINTS],
            icons: Vec::new(),
        };

        sim.recompute_trunk_rest_pose();
        sim.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        sim.rebuild_kinematics(0.0);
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

        let first = anchor.anchor_points.first();
        let next_root = first
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .unwrap_or(Point2D {
                x: 0.0,
                y: viewport_h * 0.35,
            });
        if (next_root.x - self.root.x).hypot(next_root.y - self.root.y) > 0.5 {
            self.root = next_root;
            self.wake();
        }

        let angle_deg = anchor
            .morphology_config
            .branch_angle_deg
            .map(|v| v as f32)
            .unwrap_or_else(|| infer_default_branch_angle_deg(first.map(|f| &f.snap_edge)));
        let next_angle = angle_deg * PI / 180.0;
        let next_spread = (anchor.morphology_config.branch_spread_deg.unwrap_or(56.0) as f32)
            .clamp(18.0, 120.0)
            * PI
            / 180.0;
        let next_len = (anchor.morphology_config.branch_length_px.unwrap_or(220.0) as f32)
            .clamp(90.0, 640.0);

        let geom_changed = (next_angle - self.branch_angle_rad).abs() > 1e-4
            || (next_spread - self.branch_spread_rad).abs() > 1e-4
            || (next_len - self.branch_length_px).abs() > 0.25;

        self.branch_angle_rad = next_angle;
        self.branch_spread_rad = next_spread;
        self.branch_length_px = next_len;

        self.base_stiffness = normalize_stiffness(anchor.physics_params.stiffness);
        self.damping_ratio = normalize_damping_ratio(anchor.physics_params.damping);
        self.sway_amplitude = normalize_sway(anchor.physics_params.sway_amplitude);
        self.hover_scale = (anchor.hover_scale as f32).max(1.0);

        if self.compact_mode != anchor.compact_mode {
            self.compact_mode = anchor.compact_mode;
            if !anchor.compact_mode {
                self.bloom_active = true;
                self.bloom_outside_since_ms = None;
            } else if !self.hover_active {
                self.bloom_active = false;
            }
            self.wake();
        }

        let dir_x = self.branch_angle_rad.cos();
        self.pager_pos = Point2D {
            x: (self.root.x + dir_x * 46.0).clamp(56.0, (viewport_w - 56.0).max(56.0)),
            y: (self.root.y - 26.0).clamp(24.0, (viewport_h - 24.0).max(24.0)),
        };

        if geom_changed {
            self.recompute_trunk_rest_pose();
            self.recompute_twig_layout();
            self.wake();
        }

        self.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        self.recompute_resting_icon_positions();
        self.rebuild_kinematics(0.0);
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
        self.calm_elapsed = 0.0;
        if !self.reduce_motion && self.sway_amplitude > 0.005 {
            self.breeze_window_sec = self.breeze_window_sec.max(1.2);
        }
    }

    #[inline]
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
            && !self.hover_active
            && !self.hover_intent_candidate
            && !self.are_ui_springs_moving()
    }

    #[inline]
    pub fn focal_index(&self) -> Option<usize> {
        if self.hover_active {
            self.focal_index
        } else {
            None
        }
    }

    #[inline]
    pub fn bud_center(&self) -> Point2D {
        Point2D {
            x: self.root.x + self.branch_angle_rad.cos() * 24.0,
            y: self.root.y + self.branch_angle_rad.sin() * 24.0,
        }
    }

    #[inline]
    pub fn total_items(&self) -> usize {
        self.all_sorted_items.len()
    }

    pub fn set_pointer(&mut self, x: f32, y: f32) -> bool {
        self.pointer_present = true;
        self.pointer_x = x;
        self.pointer_y = y;

        let mut woke = false;
        if self.has_prev_pointer {
            let dt_ms = self.clock_ms - self.prev_pointer_ms;
            if dt_ms > 0.5 && dt_ms < 120.0 {
                let inv_dt = (1000.0 / dt_ms) as f32;
                let vx = (x - self.prev_pointer_x) * inv_dt;
                let vy = (y - self.prev_pointer_y) * inv_dt;
                self.pointer_speed_px_s = vx.hypot(vy);
                if self.brush(x, y, vx, vy) {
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

        if self.is_pointer_near_branch(x, y, EXIT_RADIUS_PX + 12.0) {
            self.wake();
            woke = true;
        }
        woke
    }

    pub fn clear_pointer(&mut self) {
        self.pointer_present = false;
        self.has_prev_pointer = false;
        self.pointer_speed_px_s = 0.0;
        self.hover_intent_dwell_sec = 0.0;
        self.hover_intent_candidate = false;
        if self.hover_active || (self.compact_mode && self.bloom_active) {
            self.wake();
        }
    }

    pub fn on_wheel(&mut self, x: f32, y: f32, delta_y: f32) -> bool {
        if self.total_pages <= 1 || delta_y.abs() < 4.0 {
            return false;
        }
        if self.compact_mode && self.bloom_progress < 0.25 {
            return false;
        }
        let near_pager = (x - self.pager_pos.x).abs() <= 56.0 && (y - self.pager_pos.y).abs() <= 24.0;
        if !near_pager && !self.is_pointer_near_branch(x, y, 96.0) {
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
        if self.total_pages <= 1 || (self.compact_mode && self.bloom_progress < 0.25) {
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

    pub fn apply_item_impulse(&mut self, index: usize, vx: f32, vy: f32) {
        if index >= self.icons.len() || self.reduce_motion {
            return;
        }
        let rx = self.twig_tip_x[index] - self.twig_attach_x[index];
        let ry = self.twig_tip_y[index] - self.twig_attach_y[index];
        let lever_sq = rx * rx + ry * ry + 625.0;
        let cross = rx * vy - ry * vx;
        self.twig_vel[index] = (self.twig_vel[index] + (cross / lever_sq) * 0.45).clamp(-7.0, 7.0);
        let pj = self.twig_parent_joint[index];
        self.trunk_vel[pj] = (self.trunk_vel[pj] + (cross / lever_sq) * 0.14).clamp(-4.5, 4.5);
        self.leaf_vel[index] = (self.leaf_vel[index] + vx * 0.0022).clamp(-4.5, 4.5);
        self.wake();
    }

    pub fn hit_test_icon(&self, x: f32, y: f32, extra_pad: f32) -> Option<usize> {
        if self.compact_mode && self.bloom_progress < 0.25 {
            return None;
        }
        let base_r = self.icon_size_px * 0.5;
        if let Some(fi) = self.focal_index() {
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
        let dt_clamped = dt_sec.clamp(0.0, MAX_FRAME_DT);
        self.clock_ms += dt_clamped as f64 * 1000.0;

        if self.pointer_present
            && self.has_prev_pointer
            && (self.clock_ms - self.prev_pointer_ms) > 28.0
        {
            self.pointer_speed_px_s = 0.0;
        }

        self.update_compact_bloom_state(dt_clamped);
        self.update_hover_and_spread_state(dt_clamped);

        let springs_moving = self.are_ui_springs_moving();
        let external_active = self.hover_active || self.hover_intent_candidate || springs_moving;

        if external_active && !self.reduce_motion && self.sway_amplitude > 0.005 {
            self.breeze_window_sec = self.breeze_window_sec.max(0.8);
        } else {
            self.breeze_window_sec = (self.breeze_window_sec - dt_clamped).max(0.0);
        }

        let breeze_env = if self.reduce_motion || self.sway_amplitude <= 0.005 {
            0.0
        } else {
            self.breeze_window_sec.clamp(0.0, 1.0)
        };
        let breeze_active = breeze_env > 0.005;

        if self.sleeping {
            if breeze_active || external_active {
                self.sleeping = false;
                self.calm_elapsed = 0.0;
            } else {
                return;
            }
        }

        self.accumulator += dt_clamped;
        let mut substeps = 0usize;
        while self.accumulator >= FIXED_DT && substeps < MAX_SUBSTEPS {
            self.step_physics_fixed(breeze_env);
            self.accumulator -= FIXED_DT;
            substeps += 1;
        }
        if self.accumulator > FIXED_DT * MAX_SUBSTEPS as f32 {
            self.accumulator = 0.0;
        }

        self.rebuild_kinematics(dt_clamped);

        if !breeze_active && !external_active && self.kinetic_energy < SLEEP_KE_THRESHOLD {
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
    // Internal Physics & Layout
    // -----------------------------------------------------------------------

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
        if same_ids && self.segments.len() == TRUNK_JOINTS + visible.len() {
            for (dst, src) in self.icons.iter_mut().zip(visible.iter()) {
                dst.item = src.clone();
            }
            return;
        }

        let n = visible.len();
        self.twig_parent_joint.resize(n, 0);
        self.twig_parent_frac.resize(n, 0.0);
        self.twig_side.resize(n, 1.0);
        self.twig_rest_local.resize(n, 0.0);
        self.twig_base_length.resize(n, 52.0);
        self.twig_angle.resize(n, 0.0);
        self.twig_vel.resize(n, 0.0);
        self.twig_spread_offset.resize(n, 0.0);
        self.twig_spread_vel.resize(n, 0.0);
        self.twig_spread_target.resize(n, 0.0);
        self.twig_attach_x.resize(n, self.root.x);
        self.twig_attach_y.resize(n, self.root.y);
        self.twig_tip_x.resize(n, self.root.x);
        self.twig_tip_y.resize(n, self.root.y);
        self.rest_icon_x.resize(n, self.root.x);
        self.rest_icon_y.resize(n, self.root.y);
        self.leaf_angle.resize(n, 0.0);
        self.leaf_vel.resize(n, 0.0);
        self.vis_scale.resize(n, 1.0);
        self.vel_scale.resize(n, 0.0);
        self.vis_hover_weight.resize(n, 0.0);
        self.vel_hover_weight.resize(n, 0.0);
        self.target_scale.resize(n, 1.0);
        self.target_hover_weight.resize(n, 0.0);

        self.icons = visible
            .iter()
            .enumerate()
            .map(|(i, it)| BranchIconPose {
                item: it.clone(),
                index: i,
                x: self.root.x,
                y: self.root.y,
                attach_x: self.root.x,
                attach_y: self.root.y,
                scale: 1.0,
                opacity: if self.compact_mode { 0.0 } else { 1.0 },
                rotation_rad: 0.0,
                hover_weight: 0.0,
                is_focused: false,
                speed_px_s: 0.0,
            })
            .collect();

        self.segments.resize(TRUNK_JOINTS + n, BranchSegment::default());
        if let Some(fi) = self.focal_index {
            if fi >= n {
                self.focal_index = None;
            }
        }

        self.recompute_twig_layout();
        self.recompute_resting_icon_positions();
        self.rebuild_kinematics(0.0);
        self.wake();
    }

    fn brush(&mut self, x: f32, y: f32, vx: f32, vy: f32) -> bool {
        if self.reduce_motion {
            return false;
        }
        let speed_sq = vx * vx + vy * vy;
        if speed_sq < 16.0 {
            return false;
        }
        let speed = speed_sq.sqrt();
        let max_speed = 1600.0_f32;
        let scale_v = if speed > max_speed {
            max_speed / speed
        } else {
            1.0
        };
        let cvx = vx * scale_v;
        let cvy = vy * scale_v;

        let mut touched = false;

        let trunk_r = 68.0_f32;
        let trunk_r2 = trunk_r * trunk_r;
        for j in 0..TRUNK_JOINTS {
            let (d2, cx, cy) = dist_to_segment_sq(
                x,
                y,
                self.trunk_start_x[j],
                self.trunk_start_y[j],
                self.trunk_end_x[j],
                self.trunk_end_y[j],
            );
            if d2 < trunk_r2 {
                let falloff = 1.0 - d2.sqrt() / trunk_r;
                let rx = cx - self.trunk_start_x[j];
                let ry = cy - self.trunk_start_y[j];
                let lever_sq = rx * rx + ry * ry + 900.0;
                let cross = rx * cvy - ry * cvx;
                let focus_damp = if self.hover_active { 0.28 } else { 1.0 };
                let d_omega = ((cross / lever_sq) * falloff * 0.22 * focus_damp).clamp(-2.4, 2.4);
                self.trunk_vel[j] = (self.trunk_vel[j] + d_omega).clamp(-5.5, 5.5);
                touched = true;
            }
        }

        let n = self.icons.len();
        let twig_r = 56.0_f32;
        let twig_r2 = twig_r * twig_r;
        let bloom_gain = 0.25 + 0.75 * self.bloom_progress;
        for i in 0..n {
            let (d2, cx, cy) = dist_to_segment_sq(
                x,
                y,
                self.twig_attach_x[i],
                self.twig_attach_y[i],
                self.twig_tip_x[i],
                self.twig_tip_y[i],
            );
            if d2 < twig_r2 {
                let falloff = 1.0 - d2.sqrt() / twig_r;
                let rx = cx - self.twig_attach_x[i];
                let ry = cy - self.twig_attach_y[i];
                let lever_sq = rx * rx + ry * ry + 625.0;
                let cross = rx * cvy - ry * cvx;
                let focus_atten = if self.focal_index == Some(i) && self.hover_active {
                    0.08
                } else {
                    1.0 - 0.65 * self.vis_hover_weight[i]
                };
                let d_omega = ((cross / lever_sq) * falloff * 0.34 * focus_atten * bloom_gain)
                    .clamp(-3.2, 3.2);
                self.twig_vel[i] = (self.twig_vel[i] + d_omega).clamp(-7.5, 7.5);
                self.leaf_vel[i] = (self.leaf_vel[i]
                    + (cvx * 0.0014 * falloff * focus_atten).clamp(-2.0, 2.0))
                    .clamp(-5.0, 5.0);
                touched = true;
            }
        }

        if touched {
            self.wake();
        }
        touched
    }

    fn recompute_trunk_rest_pose(&mut self) {
        let arch_sign = if self.branch_angle_rad.cos() >= 0.0 {
            -1.0
        } else {
            1.0
        };
        self.trunk_rest_local[0] = 0.0;
        self.trunk_rest_local[1] = arch_sign * 0.085;
        self.trunk_rest_local[2] = -arch_sign * 0.05;
    }

    fn recompute_twig_layout(&mut self) {
        let n = self.icons.len();
        if n == 0 {
            return;
        }
        let min_twig_len = (self.icon_size_px * 1.08).max(48.0);
        let nominal_twig_len = (self.branch_length_px * 0.27).clamp(min_twig_len, 84.0);
        let dense_mode = n > 8;

        for i in 0..n {
            let u = if n == 1 {
                0.88
            } else {
                0.10 + (i as f32 / (n - 1) as f32) * 0.88
            };
            let mut acc = 0.0_f32;
            let mut parent_j = TRUNK_JOINTS - 1;
            let mut parent_f = 1.0_f32;
            for (j, &ratio) in TRUNK_LEN_RATIOS.iter().enumerate() {
                let next_acc = acc + ratio;
                if u <= next_acc || j == TRUNK_JOINTS - 1 {
                    parent_j = j;
                    parent_f = ((u - acc) / ratio).clamp(0.0, 1.0);
                    break;
                }
                acc = next_acc;
            }

            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let is_terminal = n >= 3 && n % 2 == 1 && i == n - 1;
            let is_outer_tier = dense_mode && ((i >> 1) % 2 == 1);
            let angle_factor = if is_outer_tier {
                1.12 - 0.14 * u
            } else {
                0.94 - 0.12 * u
            };
            let rest_local = if is_terminal {
                0.0
            } else {
                side * self.branch_spread_rad * angle_factor
            };

            let tier_mult = if is_terminal {
                0.96
            } else if dense_mode {
                if is_outer_tier {
                    1.32
                } else {
                    0.86
                }
            } else {
                1.04 - 0.08 * u
            };
            let length = (nominal_twig_len * tier_mult).max(min_twig_len * 0.92);

            self.twig_parent_joint[i] = parent_j;
            self.twig_parent_frac[i] = parent_f;
            self.twig_side[i] = side;
            self.twig_rest_local[i] = rest_local;
            self.twig_base_length[i] = length;
        }
    }

    fn recompute_resting_icon_positions(&mut self) {
        let n = self.icons.len();
        let mut cur_x = self.root.x;
        let mut cur_y = self.root.y;
        let mut cur_angle = self.branch_angle_rad;

        let mut rest_sx = [0.0_f32; TRUNK_JOINTS];
        let mut rest_sy = [0.0_f32; TRUNK_JOINTS];
        let mut rest_ex = [0.0_f32; TRUNK_JOINTS];
        let mut rest_ey = [0.0_f32; TRUNK_JOINTS];
        let mut rest_wa = [0.0_f32; TRUNK_JOINTS];

        for j in 0..TRUNK_JOINTS {
            cur_angle += self.trunk_rest_local[j];
            let seg_len = self.branch_length_px * TRUNK_LEN_RATIOS[j];
            rest_sx[j] = cur_x;
            rest_sy[j] = cur_y;
            cur_x += cur_angle.cos() * seg_len;
            cur_y += cur_angle.sin() * seg_len;
            rest_ex[j] = cur_x;
            rest_ey[j] = cur_y;
            rest_wa[j] = cur_angle;
        }

        for i in 0..n {
            let pj = self.twig_parent_joint[i];
            let pf = self.twig_parent_frac[i];
            let ax = lerp(rest_sx[pj], rest_ex[pj], pf);
            let ay = lerp(rest_sy[pj], rest_ey[pj], pf);
            let wa = rest_wa[pj] + self.twig_rest_local[i];
            let len = self.twig_base_length[i];
            self.rest_icon_x[i] = ax + wa.cos() * len;
            self.rest_icon_y[i] = ay + wa.sin() * len + self.pendant_hang_px;
        }
    }

    fn is_pointer_near_branch(&self, x: f32, y: f32, radius_px: f32) -> bool {
        let r2 = radius_px * radius_px;
        let bud = self.bud_center();
        let bdx = x - bud.x;
        let bdy = y - bud.y;
        if bdx * bdx + bdy * bdy <= r2.max(COMPACT_BUD_TRIGGER_PX * COMPACT_BUD_TRIGGER_PX) {
            return true;
        }
        if self.compact_mode && self.bloom_progress < 0.2 {
            return false;
        }
        for i in 0..self.icons.len() {
            let dx = x - self.rest_icon_x[i];
            let dy = y - self.rest_icon_y[i];
            if dx * dx + dy * dy <= r2 {
                return true;
            }
        }
        for j in 0..TRUNK_JOINTS {
            let (d2, _, _) = dist_to_segment_sq(
                x,
                y,
                self.trunk_start_x[j],
                self.trunk_start_y[j],
                self.trunk_end_x[j],
                self.trunk_end_y[j],
            );
            if d2 <= r2 {
                return true;
            }
        }
        false
    }

    fn update_compact_bloom_state(&mut self, dt_sec: f32) {
        if !self.compact_mode {
            self.bloom_active = true;
            self.bloom_outside_since_ms = None;
            self.bloom_progress = 1.0;
            self.bloom_vel = 0.0;
            return;
        }

        let bud = self.bud_center();
        let bdx = self.pointer_x - bud.x;
        let bdy = self.pointer_y - bud.y;
        let near_bud =
            self.pointer_present && bdx * bdx + bdy * bdy <= COMPACT_BUD_TRIGGER_PX * COMPACT_BUD_TRIGGER_PX;

        if !self.bloom_active {
            if near_bud {
                self.bloom_active = true;
                self.bloom_outside_since_ms = None;
                self.wake();
            }
        } else {
            let inside = self.pointer_present
                && (near_bud
                    || self.is_pointer_near_branch(self.pointer_x, self.pointer_y, EXIT_RADIUS_PX));
            if inside {
                self.bloom_outside_since_ms = None;
            } else {
                match self.bloom_outside_since_ms {
                    None => self.bloom_outside_since_ms = Some(self.clock_ms),
                    Some(since) => {
                        if self.clock_ms - since >= COMPACT_COLLAPSE_GRACE_MS {
                            self.bloom_active = false;
                            self.bloom_outside_since_ms = None;
                        }
                    }
                }
            }
        }

        let target = if self.bloom_active { 1.0 } else { 0.0 };
        if self.reduce_motion {
            self.bloom_progress = target;
            self.bloom_vel = 0.0;
        } else {
            let (nb, nv) = step_critically_damped_spring(
                self.bloom_progress,
                self.bloom_vel,
                target,
                15.0,
                dt_sec.max(0.0001),
            );
            self.bloom_progress = nb.clamp(0.0, 1.0);
            self.bloom_vel = nv;
            if (self.bloom_progress - target).abs() < 1e-4 && self.bloom_vel.abs() < 1e-3 {
                self.bloom_progress = target;
                self.bloom_vel = 0.0;
            }
        }
    }

    fn update_hover_and_spread_state(&mut self, dt_sec: f32) {
        let n = self.icons.len();
        if n == 0 || (self.compact_mode && self.bloom_progress < 0.65) {
            self.hover_active = false;
            self.hover_intent_dwell_sec = 0.0;
            self.hover_intent_candidate = false;
            self.hover_outside_since_ms = None;
            self.focal_index = None;
        } else {
            let mut best_idx: Option<usize> = None;
            let mut best_d2 = f32::INFINITY;
            if self.pointer_present {
                for i in 0..n {
                    let dx = self.pointer_x - self.rest_icon_x[i];
                    let dy = self.pointer_y - self.rest_icon_y[i];
                    let d2 = dx * dx + dy * dy;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_idx = Some(i);
                    }
                }
            }
            let best_dist = best_d2.sqrt();

            if !self.hover_active {
                if self.pointer_present && best_dist <= ENTER_RADIUS_PX {
                    self.hover_intent_candidate = true;
                    if self.pointer_speed_px_s <= HOVER_INTENT_MAX_SPEED_PX_S {
                        self.hover_intent_dwell_sec += dt_sec.max(0.0);
                        if self.hover_intent_dwell_sec >= HOVER_INTENT_DELAY_SEC {
                            self.hover_active = true;
                            self.hover_intent_dwell_sec = 0.0;
                            self.hover_intent_candidate = false;
                            self.hover_outside_since_ms = None;
                            self.focal_index = best_idx;
                        }
                    } else {
                        // Fast graze: twig brush sway stays alive, fisheye stays calm
                        self.hover_intent_dwell_sec = 0.0;
                    }
                } else {
                    self.hover_intent_dwell_sec = 0.0;
                    self.hover_intent_candidate = false;
                }
            } else if self.pointer_present && best_dist <= EXIT_RADIUS_PX {
                self.hover_intent_dwell_sec = 0.0;
                self.hover_intent_candidate = false;
                self.hover_outside_since_ms = None;
                match (self.focal_index, best_idx) {
                    (None, Some(bi)) => self.focal_index = Some(bi),
                    (Some(cur), Some(bi)) if cur >= n => self.focal_index = Some(bi),
                    (Some(cur), Some(bi)) if cur != bi => {
                        let fdx = self.pointer_x - self.rest_icon_x[cur];
                        let fdy = self.pointer_y - self.rest_icon_y[cur];
                        let focal_dist = fdx.hypot(fdy);
                        if best_dist + FOCAL_SWITCH_DEADBAND_PX < focal_dist {
                            self.focal_index = Some(bi);
                        }
                    }
                    _ => {}
                }
            } else {
                self.hover_intent_dwell_sec = 0.0;
                self.hover_intent_candidate = false;
                match self.hover_outside_since_ms {
                    None => self.hover_outside_since_ms = Some(self.clock_ms),
                    Some(since) => {
                        if self.clock_ms - since >= COLLAPSE_GRACE_MS {
                            self.hover_active = false;
                            self.hover_outside_since_ms = None;
                            self.focal_index = None;
                        }
                    }
                }
            }
        }

        let mag = (self.hover_scale - 1.0).max(0.0);
        let focus = if self.hover_active {
            self.focal_index.filter(|&i| i < n)
        } else {
            None
        };

        for i in 0..n {
            if let Some(fi) = focus {
                if i == fi {
                    self.target_scale[i] = 1.0 + mag;
                    self.target_hover_weight[i] = 1.0;
                    self.twig_spread_target[i] = 0.0;
                } else {
                    let fx_pos = self.rest_icon_x[fi];
                    let fy_pos = self.rest_icon_y[fi];
                    let dx = self.rest_icon_x[i] - fx_pos;
                    let dy = self.rest_icon_y[i] - fy_pos;
                    let dist = dx.hypot(dy);
                    let prox = (-(dist * dist) / (2.0 * 96.0 * 96.0)).exp();

                    self.target_scale[i] = 1.0 + mag * 0.16 * prox;
                    self.target_hover_weight[i] = 0.22 * prox;

                    if dist < 220.0 {
                        let spread_int = 1.0 - smoothstep(48.0, 220.0, dist);
                        let spread_rad = lerp(8.0 * PI / 180.0, 14.0 * PI / 180.0, spread_int);
                        let ax = self.twig_attach_x[i];
                        let ay = self.twig_attach_y[i];
                        let tx = self.rest_icon_x[i] - ax;
                        let ty = self.rest_icon_y[i] - ay;
                        let fx = fx_pos - ax;
                        let fy = fy_pos - ay;
                        let cross = tx * fy - ty * fx;
                        let push_sign = if cross > 0.0 {
                            -1.0
                        } else if cross < 0.0 {
                            1.0
                        } else {
                            self.twig_side[i]
                        };
                        self.twig_spread_target[i] =
                            push_sign * spread_rad * (0.45 + 0.55 * spread_int);
                    } else {
                        self.twig_spread_target[i] = 0.0;
                    }
                }
            } else {
                self.target_scale[i] = 1.0;
                self.target_hover_weight[i] = 0.0;
                self.twig_spread_target[i] = 0.0;
            }
        }

        let dt = dt_sec.max(0.0001);
        let omega_h = 22.0_f32;
        let omega_s = 20.0_f32;
        let eh = (-omega_h * dt).exp();
        let es = (-omega_s * dt).exp();

        for i in 0..n {
            // Scale
            {
                let x0 = self.vis_scale[i] - self.target_scale[i];
                let v0 = self.vel_scale[i];
                let k = v0 + omega_h * x0;
                self.vis_scale[i] = self.target_scale[i] + (x0 + k * dt) * eh;
                self.vel_scale[i] = (v0 - omega_h * k * dt) * eh;
                if (self.vis_scale[i] - self.target_scale[i]).abs() < 1e-4
                    && self.vel_scale[i].abs() < 1e-3
                {
                    self.vis_scale[i] = self.target_scale[i];
                    self.vel_scale[i] = 0.0;
                }
            }
            // Hover weight
            {
                let x0 = self.vis_hover_weight[i] - self.target_hover_weight[i];
                let v0 = self.vel_hover_weight[i];
                let k = v0 + omega_h * x0;
                self.vis_hover_weight[i] =
                    (self.target_hover_weight[i] + (x0 + k * dt) * eh).clamp(0.0, 1.0);
                self.vel_hover_weight[i] = (v0 - omega_h * k * dt) * eh;
                if (self.vis_hover_weight[i] - self.target_hover_weight[i]).abs() < 1e-4
                    && self.vel_hover_weight[i].abs() < 1e-3
                {
                    self.vis_hover_weight[i] = self.target_hover_weight[i];
                    self.vel_hover_weight[i] = 0.0;
                }
            }
            // Spread
            {
                let x0 = self.twig_spread_offset[i] - self.twig_spread_target[i];
                let v0 = self.twig_spread_vel[i];
                let k = v0 + omega_s * x0;
                self.twig_spread_offset[i] = self.twig_spread_target[i] + (x0 + k * dt) * es;
                self.twig_spread_vel[i] = (v0 - omega_s * k * dt) * es;
                if (self.twig_spread_offset[i] - self.twig_spread_target[i]).abs() < 1e-4
                    && self.twig_spread_vel[i].abs() < 1e-3
                {
                    self.twig_spread_offset[i] = self.twig_spread_target[i];
                    self.twig_spread_vel[i] = 0.0;
                }
            }
        }
    }

    fn are_ui_springs_moving(&self) -> bool {
        let target_bloom = if self.compact_mode {
            if self.bloom_active {
                1.0
            } else {
                0.0
            }
        } else {
            1.0
        };
        if (self.bloom_progress - target_bloom).abs() > 1e-3 || self.bloom_vel.abs() > 1e-3 {
            return true;
        }
        for i in 0..self.icons.len() {
            if (self.vis_scale[i] - self.target_scale[i]).abs() > 1e-3
                || self.vel_scale[i].abs() > 1e-2
                || (self.vis_hover_weight[i] - self.target_hover_weight[i]).abs() > 1e-3
                || (self.twig_spread_offset[i] - self.twig_spread_target[i]).abs() > 1e-3
            {
                return true;
            }
        }
        false
    }

    fn step_physics_fixed(&mut self, breeze_env: f32) {
        self.sim_time += FIXED_DT;
        let n = self.icons.len();

        let breeze_gain = if breeze_env > 0.005 {
            self.sway_amplitude
                * breeze_env
                * (if self.hover_active { 0.35 } else { 1.0 })
                * (0.2 + 0.8 * self.bloom_progress)
        } else {
            0.0
        };

        let mut twig_recoil = [0.0_f32; TRUNK_JOINTS];
        let recoil_scale = if n > 0 {
            0.16 / (n as f32).sqrt()
        } else {
            0.0
        };
        let base_twig_k = self.base_stiffness * 0.36;

        for i in 0..n {
            let pj = self.twig_parent_joint[i];
            let twig_k = base_twig_k * (1.0 - 0.12 * (pj as f32 / TRUNK_JOINTS as f32));
            let twig_c = 2.0 * self.damping_ratio * twig_k.sqrt();
            twig_recoil[pj] +=
                recoil_scale * (twig_k * self.twig_angle[i] + twig_c * self.twig_vel[i] * 0.32);
        }

        let mut next_trunk_accel = [0.0_f32; TRUNK_JOINTS];
        let mut total_ke = 0.0_f32;

        for j in 0..TRUNK_JOINTS {
            let k = self.base_stiffness * TRUNK_STIFF_RATIOS[j];
            let c = 2.0 * self.damping_ratio * k.sqrt();

            let mut torque = -k * self.trunk_angle[j] - c * self.trunk_vel[j];
            if j > 0 {
                torque -= 0.34 * self.trunk_accel[j - 1];
            }
            if j + 1 < TRUNK_JOINTS {
                let child_k = self.base_stiffness * TRUNK_STIFF_RATIOS[j + 1];
                let child_c = 2.0 * self.damping_ratio * child_k.sqrt();
                torque += 0.26
                    * (child_k * self.trunk_angle[j + 1]
                        + child_c * self.trunk_vel[j + 1] * 0.35);
            }
            torque += twig_recoil[j];

            if breeze_gain > 0.0 {
                let bx = (self.trunk_start_x[j] + self.trunk_end_x[j]) * 0.5;
                let by = (self.trunk_start_y[j] + self.trunk_end_y[j]) * 0.5;
                let gust = breeze_field_2d(bx, by, self.sim_time + j as f32 * 0.18);
                torque += gust * breeze_gain * (3.8 + j as f32 * 2.2);
            }

            next_trunk_accel[j] = torque.clamp(-120.0, 120.0);
            self.trunk_vel[j] = (self.trunk_vel[j] + next_trunk_accel[j] * FIXED_DT).clamp(-6.0, 6.0);
            self.trunk_angle[j] = (self.trunk_angle[j] + self.trunk_vel[j] * FIXED_DT)
                .clamp(-MAX_TRUNK_DEFLECTION_RAD, MAX_TRUNK_DEFLECTION_RAD);
            total_ke +=
                self.trunk_vel[j] * self.trunk_vel[j] + 0.2 * self.trunk_angle[j] * self.trunk_angle[j];
        }

        let cum_trunk_accel = [
            next_trunk_accel[0],
            next_trunk_accel[0] + next_trunk_accel[1],
            next_trunk_accel[0] + next_trunk_accel[1] + next_trunk_accel[2],
        ];
        self.trunk_accel = next_trunk_accel;

        for i in 0..n {
            let pj = self.twig_parent_joint[i];
            let twig_k = base_twig_k * (1.0 - 0.12 * (pj as f32 / TRUNK_JOINTS as f32));
            let twig_c = 2.0 * (self.damping_ratio + 0.06) * twig_k.sqrt();

            let mut torque = -twig_k * self.twig_angle[i] - twig_c * self.twig_vel[i];
            torque -= 0.22 * cum_trunk_accel[pj];

            if breeze_gain > 0.0 {
                let hover_mute = 1.0 - 0.85 * self.vis_hover_weight[i];
                let gust = breeze_field_2d(
                    self.twig_tip_x[i],
                    self.twig_tip_y[i],
                    self.sim_time + i as f32 * 0.27,
                );
                torque += gust * breeze_gain * 6.4 * hover_mute;
            }

            let accel = torque.clamp(-180.0, 180.0);
            self.twig_vel[i] = (self.twig_vel[i] + accel * FIXED_DT).clamp(-8.0, 8.0);
            self.twig_angle[i] = (self.twig_angle[i] + self.twig_vel[i] * FIXED_DT)
                .clamp(-MAX_TWIG_DEFLECTION_RAD, MAX_TWIG_DEFLECTION_RAD);

            let hover_w = self.vis_hover_weight[i];
            let leaf_k = 36.0 + hover_w * 54.0;
            let leaf_c = 5.4 + hover_w * 7.2;
            let leaf_drive = -(accel * 0.026 + cum_trunk_accel[pj] * 0.014) * (1.0 - hover_w);
            let leaf_torque = -leaf_k * self.leaf_angle[i] - leaf_c * self.leaf_vel[i] + leaf_drive;
            self.leaf_vel[i] = (self.leaf_vel[i] + leaf_torque * FIXED_DT).clamp(-6.0, 6.0);
            self.leaf_angle[i] = (self.leaf_angle[i] + self.leaf_vel[i] * FIXED_DT)
                .clamp(-MAX_LEAF_TILT_RAD, MAX_LEAF_TILT_RAD);

            total_ke += 0.5
                * (self.twig_vel[i] * self.twig_vel[i] + self.leaf_vel[i] * self.leaf_vel[i])
                + 0.12
                    * (self.twig_angle[i] * self.twig_angle[i]
                        + self.leaf_angle[i] * self.leaf_angle[i]);
        }

        self.kinetic_energy = total_ke;
    }

    fn rebuild_kinematics(&mut self, dt_sec: f32) {
        let n = self.icons.len();
        let bloom = self.bloom_progress;
        let trunk_len_scale = lerp(0.16, 1.0, bloom);
        let twig_len_scale = lerp(0.14, 1.0, bloom);
        let spread_scale = lerp(0.22, 1.0, bloom);
        let thick_scale = lerp(0.45, 1.0, bloom);

        let focused_parent = if self.hover_active {
            self.focal_index
                .filter(|&i| i < n)
                .map(|i| self.twig_parent_joint[i])
        } else {
            None
        };
        let focus_glow = if self.hover_active {
            self.focal_index
                .filter(|&i| i < n)
                .map(|i| self.vis_hover_weight[i])
                .unwrap_or(0.0)
        } else {
            0.0
        };

        for j in 0..TRUNK_JOINTS {
            let hl = match focused_parent {
                Some(fp) if fp >= j => {
                    focus_glow * (0.45 + 0.55 * ((j + 1) as f32 / (fp + 1) as f32))
                }
                _ if self.compact_mode && self.bloom_active => 0.25 * (1.0 - bloom),
                _ => 0.0,
            };
            self.trunk_highlight[j] = hl.clamp(0.0, 1.0);
        }

        let mut cur_x = self.root.x;
        let mut cur_y = self.root.y;
        let mut cur_angle = self.branch_angle_rad;

        for j in 0..TRUNK_JOINTS {
            let prev_angle = cur_angle;
            cur_angle += self.trunk_rest_local[j] * spread_scale
                + self.trunk_angle[j] * (0.25 + 0.75 * bloom);

            let seg_len = self.branch_length_px * TRUNK_LEN_RATIOS[j] * trunk_len_scale;
            let x0 = cur_x;
            let y0 = cur_y;
            let x1 = x0 + cur_angle.cos() * seg_len;
            let y1 = y0 + cur_angle.sin() * seg_len;
            let mid_angle = prev_angle + (cur_angle - prev_angle) * 0.38;
            let cx = x0 + mid_angle.cos() * (seg_len * 0.52);
            let cy = y0 + mid_angle.sin() * (seg_len * 0.52);

            self.trunk_start_x[j] = x0;
            self.trunk_start_y[j] = y0;
            self.trunk_end_x[j] = x1;
            self.trunk_end_y[j] = y1;
            self.trunk_world_angle[j] = cur_angle;

            self.segments[j] = BranchSegment {
                x0,
                y0,
                cx,
                cy,
                x1,
                y1,
                thickness_start: TRUNK_THICKNESS[j] * thick_scale,
                thickness_end: TRUNK_THICKNESS[j + 1] * thick_scale,
                depth: 0,
                highlight: self.trunk_highlight[j],
            };

            cur_x = x1;
            cur_y = y1;
        }

        let icon_bloom_scale = lerp(0.32, 1.0, bloom);
        let icon_bloom_opacity = if self.compact_mode {
            smoothstep(0.14, 0.78, bloom)
        } else {
            1.0
        };

        for i in 0..n {
            let pj = self.twig_parent_joint[i];
            let pf = self.twig_parent_frac[i];
            let tseg = self.segments[pj];

            let omt = 1.0 - pf;
            let ax = omt * omt * tseg.x0 + 2.0 * omt * pf * tseg.cx + pf * pf * tseg.x1;
            let ay = omt * omt * tseg.y0 + 2.0 * omt * pf * tseg.cy + pf * pf * tseg.y1;

            let local_angle = self.twig_rest_local[i] * spread_scale
                + (self.twig_angle[i] + self.twig_spread_offset[i]) * (0.25 + 0.75 * bloom);
            let world_angle = self.trunk_world_angle[pj] + local_angle;
            let len = self.twig_base_length[i] * twig_len_scale;

            let tip_x = ax + world_angle.cos() * len;
            let tip_y = ay + world_angle.sin() * len;
            let ctrl_angle = self.trunk_world_angle[pj] + local_angle * 0.42;
            let cx = ax + ctrl_angle.cos() * (len * 0.56);
            let cy = ay + ctrl_angle.sin() * (len * 0.56);

            self.twig_attach_x[i] = ax;
            self.twig_attach_y[i] = ay;
            self.twig_tip_x[i] = tip_x;
            self.twig_tip_y[i] = tip_y;

            self.segments[TRUNK_JOINTS + i] = BranchSegment {
                x0: ax,
                y0: ay,
                cx,
                cy,
                x1: tip_x,
                y1: tip_y,
                thickness_start: 2.6 * thick_scale,
                thickness_end: 1.15 * thick_scale,
                depth: 1,
                highlight: self.vis_hover_weight[i],
            };

            let theta = self.leaf_angle[i];
            let hang = self.pendant_hang_px * bloom;
            let ic = &mut self.icons[i];
            let old_x = ic.x;
            let old_y = ic.y;
            let next_x = tip_x + theta.sin() * hang;
            let next_y = tip_y + theta.cos() * hang;
            ic.attach_x = tip_x;
            ic.attach_y = tip_y;
            ic.x = next_x;
            ic.y = next_y;
            ic.scale = icon_bloom_scale * self.vis_scale[i];
            ic.opacity = icon_bloom_opacity;
            ic.rotation_rad = theta;
            ic.hover_weight = self.vis_hover_weight[i];
            ic.is_focused = self.hover_active && self.focal_index == Some(i);
            ic.speed_px_s = if dt_sec > 1e-4 {
                (next_x - old_x).hypot(next_y - old_y) / dt_sec
            } else {
                0.0
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{AnchorMorphology, AnchorSourceType, HoverStyle, MonitorAnchorCoord, MorphologyConfig, PhysicsParams};

    #[test]
    fn branch_compact_bloom_and_auto_sleep() {
        let items: Vec<AnchorItem> = (0..6)
            .map(|i| AnchorItem {
                id: format!("b-{i}"),
                label: format!("Item {i}"),
                target_path: format!("C:\\b-{i}.lnk"),
                args: None,
                icon_cache_key: String::new(),
                badge_color: None,
                source_type: AnchorSourceType::Shortcut,
                synced_from_desktop: true,
                pinned: i == 5,
                category: None,
                added_at: "2026-01-01T00:00:00Z".to_string(),
            })
            .collect();
        let anchor = PhysicsAnchor {
            id: "branch-1".to_string(),
            name: "Left Branch".to_string(),
            enabled: true,
            monitor_id: "primary".to_string(),
            morphology: AnchorMorphology::Branch,
            anchor_points: vec![MonitorAnchorCoord {
                monitor_id: "primary".to_string(),
                x_ratio: 0.0,
                y_ratio: 0.4,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::Left,
            }],
            morphology_config: MorphologyConfig {
                branch_angle_deg: Some(-10.0),
                branch_spread_deg: Some(56.0),
                branch_length_px: Some(240.0),
                ..MorphologyConfig::default()
            },
            physics_params: PhysicsParams {
                stiffness: 0.85,
                damping: 0.95,
                gravity: 980.0,
                sway_amplitude: 0.28,
            },
            hover_style: HoverStyle::Fan,
            hover_scale: 1.48,
            compact_mode: true,
            max_visible_items: 14,
            items,
        };

        let mut sim = BranchSim::from_anchor(&anchor, 1920.0, 1080.0, false);
        assert!(sim.icons[0].item.pinned);
        assert!(sim.bloom_progress < 0.05);

        let bud = sim.bud_center();
        sim.set_pointer(bud.x, bud.y);
        for _ in 0..45 {
            sim.step(1.0 / 60.0);
        }
        assert!(sim.bloom_progress > 0.9, "branch bud must bloom on hover");

        sim.clear_pointer();
        for _ in 0..400 {
            sim.step(1.0 / 60.0);
        }
        assert!(sim.is_sleeping(), "branch must settle to 0 FPS auto-sleep");
    }
}

