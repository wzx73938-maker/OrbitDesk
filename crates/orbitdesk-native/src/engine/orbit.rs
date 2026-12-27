//! OrbitDesk 120Hz 2.5D Inclined Keplerian Orbit Simulation (`OrbitSim`).
//!
//! 1:1 faithful Rust port of `src/engine/physics/orbitSolver.ts`:
//!  - 2 concentric rings (`1.0 * R` & `1.48 * R`) automatically when `items > 8`
//!  - 2-step Newton-Raphson Kepler solver (`e = 0.14`, `inclination = 54°`, `roll = -14°`)
//!  - 2.5D z-depth sorting & scale/opacity cues (`0.84..1.14`, `0.72..1.0` leveling on hover)
//!  - Static star-chart rest (**0 FPS when unhovered!**)
//!  - Hover relativistic time-dilation (`1.0 -> 0.18 -> 0.0`)
//!  - Angular `fast_erf` neighbor repulsion keeping focused planet pinned under cursor
//!  - `compact_mode` miniature orbital nucleus bloom (`0.42 * R -> 1.0 * R`)
//!  - Pinned-first sorting + `max_visible_items` (default 14) pagination

use std::f32::consts::{PI, SQRT_2, TAU};

use crate::schema::{AnchorItem, PhysicsAnchor};

use super::fisheye::{
    fast_erf, step_critically_damped_spring, HOVER_INTENT_DELAY_SEC, HOVER_INTENT_MAX_SPEED_PX_S,
};
use super::rope::{resolve_monitor_anchor_coord, sort_pinned_first, Point2D};

const MAX_FRAME_DT: f32 = 0.05;
const INCLINATION_RAD: f32 = 54.0 * PI / 180.0;
const ROLL_RAD: f32 = -14.0 * PI / 180.0;
const ECCENTRICITY: f32 = 0.14;
const OUTER_RING_MULT: f32 = 1.48;
const COMPACT_RADIUS_MULT: f32 = 0.42;

const ENTER_RADIUS_PX: f32 = 42.0;
const EXIT_RADIUS_PX: f32 = 76.0;
const COLLAPSE_GRACE_MS: f64 = 160.0;
const COMPACT_COLLAPSE_GRACE_MS: f64 = 260.0;
const FOCAL_SWITCH_DEADBAND_PX: f32 = 5.0;

const OUTER_HALO_DILATION: f32 = 0.18;
const OUTER_HALO_MARGIN_PX: f32 = 108.0;
const FREEZE_RING_MARGIN_PX: f32 = 24.0;
const DEFAULT_ICON_SIZE_PX: f32 = 44.0;

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn wrap_angle_pi(rad: f32) -> f32 {
    let mut a = (rad + PI) % TAU;
    if a < 0.0 {
        a += TAU;
    }
    a - PI
}

/// 2-iteration Newton-Raphson solver for Kepler's equation `E - e * sin(E) = M`.
#[inline]
fn solve_kepler_eccentric_anomaly(mean_anomaly_rad: f32, e: f32) -> f32 {
    let m = wrap_angle_pi(mean_anomaly_rad);
    let mut ea = m + e * m.sin();
    ea -= (ea - e * ea.sin() - m) / (1.0 - e * ea.cos());
    ea -= (ea - e * ea.sin() - m) / (1.0 - e * ea.cos());
    ea
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OrbitRingTrack {
    pub rx: f32,
    pub ry: f32,
    pub roll_rad: f32,
    pub highlight: f32,
}

#[derive(Debug, Clone)]
pub struct OrbitIconPose {
    pub item: AnchorItem,
    pub index: usize,
    pub ring_index: usize,
    pub x: f32,
    pub y: f32,
    pub z_norm: f32,
    pub z_index: i32,
    pub scale: f32,
    pub opacity: f32,
    pub hover_weight: f32,
    pub is_focused: bool,
    pub speed_px_s: f32,
}

pub struct OrbitSim {
    pub anchor_id: String,
    pub anchor_name: String,
    pub center: Point2D,

    pub orbit_radius_px: f32,
    auto_rotate_speed: f32,
    hover_scale: f32,
    pub compact_mode: bool,
    icon_size_px: f32,
    reduce_motion: bool,

    // Items & pagination
    all_sorted_items: Vec<AnchorItem>,
    pub max_visible_items: usize,
    pub page_index: usize,
    pub total_pages: usize,
    pub pager_pos: Point2D,

    // Ring state
    ring_count: usize,
    ring_item_counts: [usize; 2],
    ring_phase: [f32; 2],
    ring_highlight: [f32; 2],

    icon_ring_index: Vec<usize>,
    icon_base_phase: Vec<f32>,
    rest_screen_x: Vec<f32>,
    rest_screen_y: Vec<f32>,

    vis_hover_scale: Vec<f32>,
    vel_hover_scale: Vec<f32>,
    target_hover_scale: Vec<f32>,

    vis_hover_weight: Vec<f32>,
    vel_hover_weight: Vec<f32>,
    target_hover_weight: Vec<f32>,

    vis_delta_angle: Vec<f32>,
    vel_delta_angle: Vec<f32>,
    target_delta_angle: Vec<f32>,

    // Relativistic time dilation & static star-chart rest
    pub time_dilation: f32,
    time_dilation_vel: f32,
    target_time_dilation: f32,

    rest_velocity_scale: f32,
    rest_velocity_vel: f32,
    target_rest_velocity: f32,

    // Compact bloom
    pub bloom_progress: f32,
    bloom_vel: f32,
    bloom_active: bool,
    bloom_outside_since_ms: Option<f64>,

    // Pulse ripple
    pulse_offset: f32,
    pulse_vel: f32,
    pulse_glow: f32,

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

    sleeping: bool,

    // Public rendered outputs
    pub rings: Vec<OrbitRingTrack>,
    pub icons: Vec<OrbitIconPose>,
}

impl OrbitSim {
    pub fn from_anchor(
        anchor: &PhysicsAnchor,
        viewport_w: f32,
        viewport_h: f32,
        reduce_motion: bool,
    ) -> Self {
        let center = anchor
            .anchor_points
            .first()
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .unwrap_or(Point2D {
                x: viewport_w * 0.5,
                y: viewport_h * 0.5,
            });
        let radius = (anchor.morphology_config.orbit_radius_px.unwrap_or(92.0) as f32)
            .clamp(48.0, 360.0);
        let speed = (anchor
            .morphology_config
            .orbit_auto_rotate_speed
            .unwrap_or(0.18) as f32)
            .clamp(-3.0, 3.0);
        let compact = anchor.compact_mode;

        let mut sim = Self {
            anchor_id: anchor.id.clone(),
            anchor_name: anchor.name.clone(),
            center,
            orbit_radius_px: radius,
            auto_rotate_speed: speed,
            hover_scale: (anchor.hover_scale as f32).max(1.0),
            compact_mode: compact,
            icon_size_px: DEFAULT_ICON_SIZE_PX,
            reduce_motion,
            all_sorted_items: Vec::new(),
            max_visible_items: anchor.max_visible_items.max(4),
            page_index: 0,
            total_pages: 1,
            pager_pos: Point2D {
                x: center.x.clamp(56.0, (viewport_w - 56.0).max(56.0)),
                y: (center.y + radius * 0.72 + 26.0).clamp(24.0, (viewport_h - 24.0).max(24.0)),
            },
            ring_count: 1,
            ring_item_counts: [0, 0],
            ring_phase: [0.0, PI * 0.25],
            ring_highlight: [0.0, 0.0],
            icon_ring_index: Vec::new(),
            icon_base_phase: Vec::new(),
            rest_screen_x: Vec::new(),
            rest_screen_y: Vec::new(),
            vis_hover_scale: Vec::new(),
            vel_hover_scale: Vec::new(),
            target_hover_scale: Vec::new(),
            vis_hover_weight: Vec::new(),
            vel_hover_weight: Vec::new(),
            target_hover_weight: Vec::new(),
            vis_delta_angle: Vec::new(),
            vel_delta_angle: Vec::new(),
            target_delta_angle: Vec::new(),
            time_dilation: 1.0,
            time_dilation_vel: 0.0,
            target_time_dilation: 1.0,
            rest_velocity_scale: 0.0,
            rest_velocity_vel: 0.0,
            target_rest_velocity: 0.0,
            bloom_progress: if compact { 0.0 } else { 1.0 },
            bloom_vel: 0.0,
            bloom_active: !compact,
            bloom_outside_since_ms: None,
            pulse_offset: 0.0,
            pulse_vel: 0.0,
            pulse_glow: 0.0,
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
            sleeping: true,
            rings: vec![OrbitRingTrack::default(); 1],
            icons: Vec::new(),
        };

        sim.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        sim.recompute_resting_screen_positions();
        sim.rebuild_snapshot(0.0);
        sim.sleeping = true; // Static star-chart rest on startup!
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

        let next_center = anchor
            .anchor_points
            .first()
            .map(|pt| resolve_monitor_anchor_coord(pt, viewport_w, viewport_h))
            .unwrap_or(Point2D {
                x: viewport_w * 0.5,
                y: viewport_h * 0.5,
            });
        if (next_center.x - self.center.x).hypot(next_center.y - self.center.y) > 0.5 {
            self.center = next_center;
            self.wake();
        }

        let next_radius = (anchor.morphology_config.orbit_radius_px.unwrap_or(92.0) as f32)
            .clamp(48.0, 360.0);
        let next_speed = (anchor
            .morphology_config
            .orbit_auto_rotate_speed
            .unwrap_or(0.18) as f32)
            .clamp(-3.0, 3.0);
        if (next_radius - self.orbit_radius_px).abs() > 0.25
            || (next_speed - self.auto_rotate_speed).abs() > 1e-4
        {
            self.orbit_radius_px = next_radius;
            self.auto_rotate_speed = next_speed;
            self.wake();
        }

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

        self.pager_pos = Point2D {
            x: self.center.x.clamp(56.0, (viewport_w - 56.0).max(56.0)),
            y: (self.center.y + self.orbit_radius_px * 0.72 + 28.0)
                .clamp(24.0, (viewport_h - 24.0).max(24.0)),
        };

        self.sync_items(&anchor.items, anchor.max_visible_items.max(4));
        self.recompute_resting_screen_positions();
        self.rebuild_snapshot(0.0);
    }

    pub fn wake(&mut self) {
        self.sleeping = false;
    }

    #[inline]
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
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
    pub fn total_items(&self) -> usize {
        self.all_sorted_items.len()
    }

    pub fn pulse(&mut self, intensity: f32) {
        if self.reduce_motion {
            return;
        }
        let amp = intensity.clamp(0.1, 2.5);
        self.pulse_vel += 64.0 * amp;
        self.pulse_glow = (self.pulse_glow + 0.85 * amp).clamp(0.0, 1.0);
        self.wake();
    }

    pub fn set_pointer(&mut self, x: f32, y: f32) -> bool {
        self.pointer_present = true;
        self.pointer_x = x;
        self.pointer_y = y;

        if self.has_prev_pointer {
            let dt_ms = self.clock_ms - self.prev_pointer_ms;
            if dt_ms > 0.5 && dt_ms < 120.0 {
                let inv_dt = (1000.0 / dt_ms) as f32;
                let vx = (x - self.prev_pointer_x) * inv_dt;
                let vy = (y - self.prev_pointer_y) * inv_dt;
                self.pointer_speed_px_s = vx.hypot(vy);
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

        let max_r = self.max_outer_semi_major(1.0) + OUTER_HALO_MARGIN_PX + 36.0;
        let dx = x - self.center.x;
        let dy = y - self.center.y;
        if dx * dx + dy * dy <= max_r * max_r {
            // Subtle orbital ripple when grazing quickly without exploding fisheye
            if !self.reduce_motion
                && !self.hover_active
                && self.pointer_speed_px_s > HOVER_INTENT_MAX_SPEED_PX_S
                && self.pulse_glow < 0.14
            {
                self.pulse_vel += 14.0;
                self.pulse_glow = self.pulse_glow.max(0.22);
            }
            self.wake();
            return true;
        }
        false
    }

    pub fn clear_pointer(&mut self) {
        self.pointer_present = false;
        self.has_prev_pointer = false;
        self.pointer_speed_px_s = 0.0;
        self.hover_intent_dwell_sec = 0.0;
        self.hover_intent_candidate = false;
        if self.rest_velocity_scale > 0.001
            || self.hover_active
            || self.time_dilation < 0.999
            || (self.compact_mode && self.bloom_active)
        {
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
        let max_r = self.max_outer_semi_major(1.0) + 56.0;
        let dist = (x - self.center.x).hypot(y - self.center.y);
        let near_pager = (x - self.pager_pos.x).abs() <= 56.0 && (y - self.pager_pos.y).abs() <= 24.0;
        if dist > max_r && !near_pager {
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
        let mut best_z = i32::MIN;
        let mut best_d2 = f32::INFINITY;
        for (i, ic) in self.icons.iter().enumerate() {
            let r = base_r * ic.scale + extra_pad;
            let dx = x - ic.x;
            let dy = y - ic.y;
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r && (ic.z_index > best_z || (ic.z_index == best_z && d2 < best_d2)) {
                best_z = ic.z_index;
                best_d2 = d2;
                best = Some(i);
            }
        }
        best
    }

    pub fn step(&mut self, dt_sec: f32) {
        let dt = dt_sec.clamp(0.0001, MAX_FRAME_DT);
        self.clock_ms += dt as f64 * 1000.0;

        if self.pointer_present
            && self.has_prev_pointer
            && (self.clock_ms - self.prev_pointer_ms) > 28.0
        {
            self.pointer_speed_px_s = 0.0;
        }

        self.update_compact_bloom(dt);
        self.recompute_resting_screen_positions();
        self.update_relativistic_and_hover_state(dt);

        let eff_auto_speed = if self.reduce_motion {
            0.0
        } else {
            self.auto_rotate_speed
        };
        let orbital_factor = self.time_dilation * self.rest_velocity_scale;
        let rotating = eff_auto_speed.abs() > 1e-4 && orbital_factor > 0.001;
        let springs_moving = self.are_springs_moving();

        if self.sleeping {
            if rotating || springs_moving || self.hover_active || self.hover_intent_candidate {
                self.sleeping = false;
            } else {
                return;
            }
        }

        if rotating {
            let d_phase0 = eff_auto_speed * orbital_factor * dt;
            self.ring_phase[0] = (self.ring_phase[0] + d_phase0) % TAU;
            if self.ring_count > 1 {
                let kepler_ratio = OUTER_RING_MULT.powf(-1.5);
                self.ring_phase[1] = (self.ring_phase[1] + d_phase0 * kepler_ratio) % TAU;
            }
        }

        if self.pulse_offset.abs() > 1e-3 || self.pulse_vel.abs() > 1e-3 {
            let (np, nv) =
                step_critically_damped_spring(self.pulse_offset, self.pulse_vel, 0.0, 16.0, dt);
            self.pulse_offset = np.clamp(-18.0, 22.0);
            self.pulse_vel = nv;
            if self.pulse_offset.abs() < 0.02 && self.pulse_vel.abs() < 0.05 {
                self.pulse_offset = 0.0;
                self.pulse_vel = 0.0;
            }
        }
        self.pulse_glow = (self.pulse_glow - dt * 2.2).max(0.0);

        let focused_ring = if self.hover_active {
            self.focal_index
                .filter(|&i| i < self.icons.len())
                .map(|i| self.icon_ring_index[i])
        } else {
            None
        };
        let halo_boost = if self.target_time_dilation < 0.99 {
            (1.0 - self.time_dilation) * 0.45
        } else {
            0.0
        };

        for r in 0..self.ring_count {
            let target_hl = ((if focused_ring == Some(r) {
                0.95
            } else {
                halo_boost
            }) + self.pulse_glow * 0.65)
                .clamp(0.0, 1.0);
            self.ring_highlight[r] += (target_hl - self.ring_highlight[r]) * (dt * 12.0).min(1.0);
            if target_hl == 0.0 && self.ring_highlight[r] < 0.004 {
                self.ring_highlight[r] = 0.0;
            }
        }

        self.rebuild_snapshot(dt);
        self.sleeping = !rotating
            && !springs_moving
            && !self.hover_active
            && !self.hover_intent_candidate;
        if self.sleeping {
            for ic in &mut self.icons {
                ic.speed_px_s = 0.0;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Internal Kepler Math & Springs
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
        if same_ids && self.rings.len() == self.ring_count {
            for (dst, src) in self.icons.iter_mut().zip(visible.iter()) {
                dst.item = src.clone();
            }
            return;
        }

        let n = visible.len();
        self.icon_ring_index.resize(n, 0);
        self.icon_base_phase.resize(n, 0.0);
        self.rest_screen_x.resize(n, self.center.x);
        self.rest_screen_y.resize(n, self.center.y);
        self.vis_hover_scale.resize(n, 1.0);
        self.vel_hover_scale.resize(n, 0.0);
        self.target_hover_scale.resize(n, 1.0);
        self.vis_hover_weight.resize(n, 0.0);
        self.vel_hover_weight.resize(n, 0.0);
        self.target_hover_weight.resize(n, 0.0);
        self.vis_delta_angle.resize(n, 0.0);
        self.vel_delta_angle.resize(n, 0.0);
        self.target_delta_angle.resize(n, 0.0);

        if n <= 8 {
            self.ring_count = 1;
            self.ring_item_counts = [n, 0];
        } else {
            self.ring_count = 2;
            let inner = ((n as f32 * 0.42).round() as usize).clamp(4, 8);
            self.ring_item_counts = [inner, n - inner];
        }

        let inner_count = self.ring_item_counts[0];
        let outer_count = self.ring_item_counts[1];
        for i in 0..n {
            if i < inner_count {
                self.icon_ring_index[i] = 0;
                self.icon_base_phase[i] = if inner_count > 0 {
                    (i as f32 / inner_count as f32) * TAU
                } else {
                    0.0
                };
            } else {
                let local = i - inner_count;
                self.icon_ring_index[i] = 1;
                self.icon_base_phase[i] = if outer_count > 0 {
                    ((local as f32 + 0.5) / outer_count as f32) * TAU
                } else {
                    0.0
                };
            }
        }

        self.icons = visible
            .iter()
            .enumerate()
            .map(|(i, it)| OrbitIconPose {
                item: it.clone(),
                index: i,
                ring_index: self.icon_ring_index[i],
                x: self.center.x,
                y: self.center.y,
                z_norm: 0.0,
                z_index: 20,
                scale: 1.0,
                opacity: 1.0,
                hover_weight: 0.0,
                is_focused: false,
                speed_px_s: 0.0,
            })
            .collect();

        self.rings.resize(self.ring_count, OrbitRingTrack::default());
        if let Some(fi) = self.focal_index {
            if fi >= n {
                self.focal_index = None;
            }
        }

        self.recompute_resting_screen_positions();
        self.rebuild_snapshot(0.0);
    }

    #[inline]
    fn semi_minor_ratio() -> f32 {
        (1.0 - ECCENTRICITY * ECCENTRICITY).sqrt()
    }

    #[inline]
    fn ring_semi_major(&self, ring_index: usize, bloom: f32) -> f32 {
        let bloom_mul = lerp(COMPACT_RADIUS_MULT, 1.0, bloom);
        let ring_mul = if ring_index == 0 { 1.0 } else { OUTER_RING_MULT };
        let pulse_mul = if ring_index == 0 { 0.65 } else { 1.0 };
        self.orbit_radius_px * ring_mul * bloom_mul + self.pulse_offset * pulse_mul
    }

    #[inline]
    fn max_outer_semi_major(&self, bloom: f32) -> f32 {
        self.ring_semi_major(self.ring_count.saturating_sub(1), bloom)
    }

    fn pointer_orbital_radius_px(&self, x: f32, y: f32) -> f32 {
        let cos_r = ROLL_RAD.cos();
        let sin_r = ROLL_RAD.sin();
        let cos_i = INCLINATION_RAD.cos();
        let dx = x - self.center.x;
        let dy = y - self.center.y;
        let rx = dx * cos_r + dy * sin_r;
        let ry = -dx * sin_r + dy * cos_r;
        let untilted_y = ry / (Self::semi_minor_ratio() * cos_i);
        rx.hypot(untilted_y)
    }

    fn project_kepler_point(&self, semi_major_a: f32, mean_anomaly_rad: f32) -> (f32, f32, f32) {
        let ea = solve_kepler_eccentric_anomaly(mean_anomaly_rad, ECCENTRICITY);
        let b = semi_major_a * Self::semi_minor_ratio();
        let ox = semi_major_a * ea.cos();
        let oy = b * ea.sin();

        let cos_i = INCLINATION_RAD.cos();
        let cos_r = ROLL_RAD.cos();
        let sin_r = ROLL_RAD.sin();

        let px = ox;
        let py = oy * cos_i;
        let x = self.center.x + px * cos_r - py * sin_r;
        let y = self.center.y + px * sin_r + py * cos_r;
        let z_norm = ea.sin().clamp(-1.0, 1.0);
        (x, y, z_norm)
    }

    fn recompute_resting_screen_positions(&mut self) {
        for i in 0..self.icons.len() {
            let r = self.icon_ring_index[i];
            let a = self.ring_semi_major(r, self.bloom_progress);
            let ma = self.ring_phase[r] + self.icon_base_phase[i];
            let (sx, sy, _) = self.project_kepler_point(a, ma);
            self.rest_screen_x[i] = sx;
            self.rest_screen_y[i] = sy;
        }
    }

    fn update_compact_bloom(&mut self, dt: f32) {
        if !self.compact_mode {
            self.bloom_active = true;
            self.bloom_outside_since_ms = None;
            self.bloom_progress = 1.0;
            self.bloom_vel = 0.0;
            return;
        }

        let dist = (self.pointer_x - self.center.x).hypot(self.pointer_y - self.center.y);
        let compact_trigger =
            (self.orbit_radius_px * COMPACT_RADIUS_MULT + self.icon_size_px * 0.55).max(58.0);

        if !self.bloom_active {
            if self.pointer_present && dist <= compact_trigger {
                self.bloom_active = true;
                self.bloom_outside_since_ms = None;
                self.wake();
            }
        } else {
            let orb_dist = self.pointer_orbital_radius_px(self.pointer_x, self.pointer_y);
            let eff_dist = orb_dist.min(dist);
            let keep_open =
                self.max_outer_semi_major(1.0) + EXIT_RADIUS_PX.max(OUTER_HALO_MARGIN_PX);
            if self.pointer_present && (eff_dist <= keep_open || dist <= compact_trigger) {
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
            let (nb, nv) =
                step_critically_damped_spring(self.bloom_progress, self.bloom_vel, target, 15.0, dt);
            self.bloom_progress = nb.clamp(0.0, 1.0);
            self.bloom_vel = nv;
            if (self.bloom_progress - target).abs() < 1e-4 && self.bloom_vel.abs() < 1e-3 {
                self.bloom_progress = target;
                self.bloom_vel = 0.0;
            }
        }
    }

    fn update_relativistic_and_hover_state(&mut self, dt: f32) {
        let n = self.icons.len();
        let collapsed = self.compact_mode && self.bloom_progress < 0.65;

        let mut best_idx: Option<usize> = None;
        let mut best_d2 = f32::INFINITY;
        if self.pointer_present && !collapsed {
            for i in 0..n {
                let dx = self.pointer_x - self.rest_screen_x[i];
                let dy = self.pointer_y - self.rest_screen_y[i];
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = Some(i);
                }
            }
        }
        let best_dist = best_d2.sqrt();

        // 70ms Hover Intent Debounce + Schmitt-trigger hysteresis
        if n == 0 || collapsed {
            self.hover_active = false;
            self.hover_intent_dwell_sec = 0.0;
            self.hover_intent_candidate = false;
            self.hover_outside_since_ms = None;
            self.focal_index = None;
        } else if !self.hover_active {
            if self.pointer_present && best_dist <= ENTER_RADIUS_PX {
                self.hover_intent_candidate = true;
                if self.pointer_speed_px_s <= HOVER_INTENT_MAX_SPEED_PX_S {
                    self.hover_intent_dwell_sec += dt;
                    if self.hover_intent_dwell_sec >= HOVER_INTENT_DELAY_SEC {
                        self.hover_active = true;
                        self.hover_intent_dwell_sec = 0.0;
                        self.hover_intent_candidate = false;
                        self.hover_outside_since_ms = None;
                        self.focal_index = best_idx;
                    }
                } else {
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
                    let fdx = self.pointer_x - self.rest_screen_x[cur];
                    let fdy = self.pointer_y - self.rest_screen_y[cur];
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

        // Static Star-Chart Rest & Relativistic Time Dilation
        let outer_a = self.max_outer_semi_major(self.bloom_progress);
        let orb_dist = if self.pointer_present {
            self.pointer_orbital_radius_px(self.pointer_x, self.pointer_y)
        } else {
            f32::INFINITY
        };
        let euclid_dist = if self.pointer_present {
            (self.pointer_x - self.center.x).hypot(self.pointer_y - self.center.y)
        } else {
            f32::INFINITY
        };
        let min_ptr_dist = orb_dist.min(euclid_dist);
        let hotzone_r = outer_a + OUTER_HALO_MARGIN_PX + 36.0;
        let pointer_in_hotzone = self.pointer_present && !collapsed && min_ptr_dist <= hotzone_r;

        if !self.hover_active && !pointer_in_hotzone {
            self.target_rest_velocity = 0.0;
            self.target_time_dilation = 1.0;
        } else {
            self.target_rest_velocity = 1.0;
            let inside_ring = self.hover_active
                || best_dist <= ENTER_RADIUS_PX + 6.0
                || orb_dist <= outer_a + FREEZE_RING_MARGIN_PX;
            if inside_ring {
                self.target_time_dilation = 0.0;
            } else {
                let halo_start = outer_a + FREEZE_RING_MARGIN_PX;
                let halo_span = (hotzone_r - halo_start).max(1.0);
                let halo_t = ((min_ptr_dist - halo_start) / halo_span).clamp(0.0, 1.0);
                self.target_time_dilation = lerp(OUTER_HALO_DILATION, 1.0, halo_t);
            }
        }

        if self.reduce_motion {
            self.rest_velocity_scale = self.target_rest_velocity;
            self.rest_velocity_vel = 0.0;
            self.time_dilation = self.target_time_dilation;
            self.time_dilation_vel = 0.0;
        } else {
            let rest_omega = if self.target_rest_velocity > self.rest_velocity_scale {
                12.0
            } else {
                7.5
            };
            let (nr, nrv) = step_critically_damped_spring(
                self.rest_velocity_scale,
                self.rest_velocity_vel,
                self.target_rest_velocity,
                rest_omega,
                dt,
            );
            self.rest_velocity_scale = nr.clamp(0.0, 1.0);
            self.rest_velocity_vel = nrv;
            if self.target_rest_velocity == 0.0
                && self.rest_velocity_scale < 0.002
                && self.rest_velocity_vel.abs() < 0.01
            {
                self.rest_velocity_scale = 0.0;
                self.rest_velocity_vel = 0.0;
            } else if (self.rest_velocity_scale - self.target_rest_velocity).abs() < 1e-4
                && self.rest_velocity_vel.abs() < 1e-3
            {
                self.rest_velocity_scale = self.target_rest_velocity;
                self.rest_velocity_vel = 0.0;
            }

            let (nd, nv) = step_critically_damped_spring(
                self.time_dilation,
                self.time_dilation_vel,
                self.target_time_dilation,
                16.0,
                dt,
            );
            self.time_dilation = nd.clamp(0.0, 1.0);
            self.time_dilation_vel = nv;
            if self.target_time_dilation == 0.0 && self.time_dilation < 0.002 {
                self.time_dilation = 0.0;
                self.time_dilation_vel = 0.0;
            } else if (self.time_dilation - self.target_time_dilation).abs() < 1e-4
                && self.time_dilation_vel.abs() < 1e-3
            {
                self.time_dilation = self.target_time_dilation;
                self.time_dilation_vel = 0.0;
            }
        }

        // Gaussian Hover Magnification + Angular `fast_erf` Repulsion
        let mag = (self.hover_scale - 1.0).max(0.0);
        let focus = if self.hover_active {
            self.focal_index.filter(|&i| i < n)
        } else {
            None
        };

        if let (Some(fi), true) = (focus, mag > 1e-4) {
            let focal_ring = self.icon_ring_index[fi];
            let focal_phase = self.icon_base_phase[fi];
            let ring_n = self.ring_item_counts[focal_ring].max(1);
            let nominal_spacing = TAU / ring_n as f32;
            let sigma_rad = (nominal_spacing * 1.15).max(0.42);
            let inv_two_sigma_sq = 1.0 / (2.0 * sigma_rad * sigma_rad);
            let inv_sqrt2_sigma = 1.0 / (SQRT_2 * sigma_rad);
            let repulsion_amp = (mag * nominal_spacing * 0.42).clamp(0.10, 0.34);

            for i in 0..n {
                if self.icon_ring_index[i] == focal_ring {
                    let d_theta = wrap_angle_pi(self.icon_base_phase[i] - focal_phase);
                    let gauss = (-(d_theta * d_theta) * inv_two_sigma_sq).exp();
                    let seam_taper = 1.0 - (d_theta.abs() / PI).powi(4);
                    self.target_hover_scale[i] = 1.0 + mag * gauss;
                    self.target_hover_weight[i] = gauss;
                    self.target_delta_angle[i] =
                        repulsion_amp * fast_erf(d_theta * inv_sqrt2_sigma) * seam_taper;
                } else {
                    self.target_hover_scale[i] = 1.0;
                    self.target_hover_weight[i] = 0.0;
                    self.target_delta_angle[i] = 0.0;
                }
            }
        } else {
            for i in 0..n {
                self.target_hover_scale[i] = 1.0;
                self.target_hover_weight[i] = 0.0;
                self.target_delta_angle[i] = 0.0;
            }
        }

        // Critically-damped springs (omega_n = 22 rad/s)
        let omega = 22.0_f32;
        let e = (-omega * dt).exp();
        for i in 0..n {
            // Scale
            {
                let x0 = self.vis_hover_scale[i] - self.target_hover_scale[i];
                let v0 = self.vel_hover_scale[i];
                let k = v0 + omega * x0;
                self.vis_hover_scale[i] = self.target_hover_scale[i] + (x0 + k * dt) * e;
                self.vel_hover_scale[i] = (v0 - omega * k * dt) * e;
                if (self.vis_hover_scale[i] - self.target_hover_scale[i]).abs() < 1e-4
                    && self.vel_hover_scale[i].abs() < 1e-3
                {
                    self.vis_hover_scale[i] = self.target_hover_scale[i];
                    self.vel_hover_scale[i] = 0.0;
                }
            }
            // HoverWeight
            {
                let x0 = self.vis_hover_weight[i] - self.target_hover_weight[i];
                let v0 = self.vel_hover_weight[i];
                let k = v0 + omega * x0;
                self.vis_hover_weight[i] =
                    (self.target_hover_weight[i] + (x0 + k * dt) * e).clamp(0.0, 1.0);
                self.vel_hover_weight[i] = (v0 - omega * k * dt) * e;
                if (self.vis_hover_weight[i] - self.target_hover_weight[i]).abs() < 1e-4
                    && self.vel_hover_weight[i].abs() < 1e-3
                {
                    self.vis_hover_weight[i] = self.target_hover_weight[i];
                    self.vel_hover_weight[i] = 0.0;
                }
            }
            // Delta angle
            {
                let x0 = self.vis_delta_angle[i] - self.target_delta_angle[i];
                let v0 = self.vel_delta_angle[i];
                let k = v0 + omega * x0;
                self.vis_delta_angle[i] = self.target_delta_angle[i] + (x0 + k * dt) * e;
                self.vel_delta_angle[i] = (v0 - omega * k * dt) * e;
                if (self.vis_delta_angle[i] - self.target_delta_angle[i]).abs() < 1e-4
                    && self.vel_delta_angle[i].abs() < 1e-3
                {
                    self.vis_delta_angle[i] = self.target_delta_angle[i];
                    self.vel_delta_angle[i] = 0.0;
                }
            }
        }
    }

    fn are_springs_moving(&self) -> bool {
        let target_bloom = if self.compact_mode {
            if self.bloom_active {
                1.0
            } else {
                0.0
            }
        } else {
            1.0
        };
        if (self.bloom_progress - target_bloom).abs() > 1e-3
            || self.bloom_vel.abs() > 1e-3
            || (self.rest_velocity_scale - self.target_rest_velocity).abs() > 1e-3
            || self.rest_velocity_vel.abs() > 1e-3
            || (self.time_dilation - self.target_time_dilation).abs() > 1e-3
            || self.time_dilation_vel.abs() > 1e-3
            || self.pulse_offset.abs() > 0.02
            || self.pulse_vel.abs() > 0.05
            || self.pulse_glow > 0.005
        {
            return true;
        }
        for i in 0..self.icons.len() {
            if (self.vis_hover_scale[i] - self.target_hover_scale[i]).abs() > 1e-3
                || self.vel_hover_scale[i].abs() > 1e-2
                || (self.vis_hover_weight[i] - self.target_hover_weight[i]).abs() > 1e-3
                || (self.vis_delta_angle[i] - self.target_delta_angle[i]).abs() > 1e-3
            {
                return true;
            }
        }
        false
    }

    fn rebuild_snapshot(&mut self, dt_sec: f32) {
        let bloom = self.bloom_progress;
        let cos_i = INCLINATION_RAD.cos();
        let b_ratio = Self::semi_minor_ratio();

        for r in 0..self.ring_count {
            let a = self.ring_semi_major(r, bloom);
            self.rings[r] = OrbitRingTrack {
                rx: a,
                ry: a * b_ratio * cos_i,
                roll_rad: ROLL_RAD,
                highlight: self.ring_highlight[r],
            };
        }

        let bloom_scale = lerp(0.46, 1.0, bloom);
        let bloom_opacity = if self.compact_mode {
            lerp(0.42, 1.0, bloom)
        } else {
            1.0
        };

        for i in 0..self.icons.len() {
            let r = self.icon_ring_index[i];
            let a = self.ring_semi_major(r, bloom);
            let live_ma = self.ring_phase[r] + self.icon_base_phase[i] + self.vis_delta_angle[i];
            let (px, py, z_norm) = self.project_kepler_point(a, live_ma);

            let hover_w = self.vis_hover_weight[i];
            let is_focused = self.hover_active && self.focal_index == Some(i);

            let depth_t = (z_norm + 1.0) * 0.5;
            let depth_scale = lerp(0.84 + 0.30 * depth_t, 1.0, hover_w);
            let depth_opacity = lerp(0.72 + 0.28 * depth_t, 1.0, hover_w);

            let ic = &mut self.icons[i];
            let old_x = ic.x;
            let old_y = ic.y;
            ic.ring_index = r;
            ic.x = px;
            ic.y = py;
            ic.z_norm = z_norm;
            ic.z_index = if is_focused {
                60
            } else {
                (20.0 + 15.0 * z_norm).round() as i32
            };
            ic.scale = bloom_scale * depth_scale * self.vis_hover_scale[i];
            ic.opacity = (bloom_opacity * depth_opacity).clamp(0.0, 1.0);
            ic.hover_weight = hover_w;
            ic.is_focused = is_focused;
            ic.speed_px_s = if dt_sec > 1e-4 {
                (px - old_x).hypot(py - old_y) / dt_sec
            } else {
                0.0
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{AnchorMorphology, AnchorSourceType, HoverStyle, MonitorAnchorCoord, MorphologyConfig, PhysicsParams, SnapEdge};

    #[test]
    fn orbit_dual_rings_static_rest_and_time_dilation() {
        let items: Vec<AnchorItem> = (0..12)
            .map(|i| AnchorItem {
                id: format!("o-{i}"),
                label: format!("Planet {i}"),
                target_path: format!("C:\\p-{i}.exe"),
                args: None,
                icon_cache_key: String::new(),
                badge_color: None,
                source_type: AnchorSourceType::App,
                synced_from_desktop: true,
                pinned: false,
                category: None,
                added_at: "2026-01-01T00:00:00Z".to_string(),
            })
            .collect();
        let anchor = PhysicsAnchor {
            id: "orbit-1".to_string(),
            name: "Main Orbit".to_string(),
            enabled: true,
            monitor_id: "primary".to_string(),
            morphology: AnchorMorphology::Orbit,
            anchor_points: vec![MonitorAnchorCoord {
                monitor_id: "primary".to_string(),
                x_ratio: 0.7,
                y_ratio: 0.5,
                offset_x: 0.0,
                offset_y: 0.0,
                snap_edge: SnapEdge::None,
            }],
            morphology_config: MorphologyConfig {
                orbit_radius_px: Some(110.0),
                orbit_auto_rotate_speed: Some(0.25),
                ..MorphologyConfig::default()
            },
            physics_params: PhysicsParams {
                stiffness: 0.85,
                damping: 0.985,
                gravity: 980.0,
                sway_amplitude: 0.2,
            },
            hover_style: HoverStyle::Fisheye,
            hover_scale: 1.48,
            compact_mode: false,
            max_visible_items: 14,
            items,
        };

        let mut sim = OrbitSim::from_anchor(&anchor, 1920.0, 1080.0, false);
        assert_eq!(sim.rings.len(), 2, ">8 items must produce 2 concentric rings");
        assert!(sim.is_sleeping(), "orbit must start in 0-FPS static star-chart rest");

        // Hover directly on first icon -> freezes time_dilation -> 0.0
        let ix = sim.icons[0].x;
        let iy = sim.icons[0].y;
        sim.set_pointer(ix, iy);
        for _ in 0..45 {
            sim.step(1.0 / 60.0);
        }
        assert!(sim.time_dilation < 0.05, "orbit must freeze on icon hover");
        assert_eq!(sim.focal_index(), Some(0));

        // Leave -> returns to static star-chart rest (0 FPS)
        sim.clear_pointer();
        for _ in 0..240 {
            sim.step(1.0 / 60.0);
        }
        assert!(sim.is_sleeping(), "orbit must return to 0-FPS static star-chart rest");
    }
}

