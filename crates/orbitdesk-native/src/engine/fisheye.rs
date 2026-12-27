//! OrbitDesk Zero-Fleeing, Zero-Overlap Gaussian Fisheye + `erf` Integral Engine.
//!
//! 1:1 faithful Rust port of `src/engine/physics/fisheye.ts`:
//!  - Evaluates cursor projection `s*` strictly on the UN-EXPANDED resting curve
//!    so hovered icons never flee the cursor.
//!  - Abramowitz & Stegun 7.1.26 polynomial `fast_erf(x)` (< 1.5e-7 max error)
//!    computes exact closed-form arc-length repulsion (`erf(0) == 0`).
//!  - Analytical critically-damped springs (`zeta = 1.0`, `omega_n = 22 rad/s`).
//!  - Schmitt-trigger hysteresis (`R_enter = 38px`, `R_exit = 72px`, `160ms` grace)
//!    and `5px` focal-icon switch deadband.

use std::f32::consts::{FRAC_PI_2, SQRT_2};

const SQRT_HALF_PI: f32 = 1.253_314_1; // sqrt(pi / 2)

/// Hover intent debounce dwell duration (70ms) to prevent accidental fisheye
/// explosion when the cursor sweeps quickly across a widget.
pub const HOVER_INTENT_DELAY_SEC: f32 = 0.070;

/// Maximum pointer speed (CSS px/s) that qualifies as intentional dwell rather
/// than a fast cursor graze.
pub const HOVER_INTENT_MAX_SPEED_PX_S: f32 = 450.0;

/// Fast high-precision error function approximation (Abramowitz & Stegun 7.1.26).
/// Maximum absolute error < 1.5e-7; zero allocations (~6 FLOPs + 1 exp).
#[inline]
pub fn fast_erf(x: f32) -> f32 {
    let _ = FRAC_PI_2;
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    let poly = t
        * (0.254829592
            + t * (-0.284496736
                + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    sign * (1.0 - poly * (-ax * ax).exp())
}

/// Exact analytical critically-damped spring step (`zeta = 1.0`).
/// Unconditionally stable for any positive `dt`, zero overshoot, zero ringing.
#[inline]
pub fn step_critically_damped_spring(
    value: f32,
    velocity: f32,
    target: f32,
    omega_n: f32,
    dt: f32,
) -> (f32, f32) {
    let x0 = value - target;
    let e = (-omega_n * dt).exp();
    let k = velocity + omega_n * x0;
    let next_value = target + (x0 + k * dt) * e;
    let next_velocity = (velocity - omega_n * k * dt) * e;
    (next_value, next_velocity)
}

#[derive(Debug, Clone, Copy)]
pub struct FisheyeConfig {
    pub hover_scale: f32,
    pub nominal_slot_spacing: f32,
    pub sigma_px: Option<f32>,
    pub enter_radius_px: f32,
    pub exit_radius_px: f32,
    pub collapse_grace_ms: f32,
    pub focal_switch_deadband_px: f32,
    pub spring_omega_n: f32,
    pub edge_margin_px: f32,
    pub hover_intent_delay_sec: f32,
    pub hover_intent_max_speed_px_s: f32,
}

impl Default for FisheyeConfig {
    fn default() -> Self {
        Self {
            hover_scale: 1.48,
            nominal_slot_spacing: 64.0,
            sigma_px: None,
            enter_radius_px: 38.0,
            exit_radius_px: 72.0,
            collapse_grace_ms: 160.0,
            focal_switch_deadband_px: 5.0,
            spring_omega_n: 22.0,
            edge_margin_px: 22.0,
            hover_intent_delay_sec: HOVER_INTENT_DELAY_SEC,
            hover_intent_max_speed_px_s: HOVER_INTENT_MAX_SPEED_PX_S,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FisheyePointerInput {
    pub present: bool,
    pub rest_arc_s: f32,
    pub dist_to_rest_curve: f32,
    pub now_ms: f64,
    pub pointer_speed_px_s: f32,
}

#[derive(Debug, Clone)]
pub struct FisheyeEngine {
    hover_scale: f32,
    nominal_slot_spacing: f32,
    sigma_override: Option<f32>,
    enter_radius_px: f32,
    exit_radius_px: f32,
    collapse_grace_ms: f64,
    focal_switch_deadband_px: f32,
    spring_omega_n: f32,
    edge_margin_px: f32,
    hover_intent_delay_sec: f32,
    hover_intent_max_speed_px_s: f32,

    item_count: usize,

    pub vis_scale: Vec<f32>,
    vel_scale: Vec<f32>,

    pub vis_delta_s: Vec<f32>,
    vel_delta_s: Vec<f32>,

    pub vis_hover_weight: Vec<f32>,
    vel_hover_weight: Vec<f32>,

    target_scale: Vec<f32>,
    target_delta_s: Vec<f32>,
    target_hover_weight: Vec<f32>,

    active: bool,
    intent_dwell_sec: f32,
    intent_candidate: bool,
    outside_since_ms: Option<f64>,
    focal_index: Option<usize>,
    last_active_s_star: f32,
    settled: bool,
}

impl FisheyeEngine {
    pub fn new(config: FisheyeConfig) -> Self {
        Self {
            hover_scale: config.hover_scale.max(1.0),
            nominal_slot_spacing: config.nominal_slot_spacing.max(24.0),
            sigma_override: config.sigma_px,
            enter_radius_px: config.enter_radius_px,
            exit_radius_px: config.exit_radius_px,
            collapse_grace_ms: config.collapse_grace_ms as f64,
            focal_switch_deadband_px: config.focal_switch_deadband_px,
            spring_omega_n: config.spring_omega_n,
            edge_margin_px: config.edge_margin_px,
            hover_intent_delay_sec: config.hover_intent_delay_sec.max(0.0),
            hover_intent_max_speed_px_s: config.hover_intent_max_speed_px_s.max(0.0),
            item_count: 0,
            vis_scale: Vec::new(),
            vel_scale: Vec::new(),
            vis_delta_s: Vec::new(),
            vel_delta_s: Vec::new(),
            vis_hover_weight: Vec::new(),
            vel_hover_weight: Vec::new(),
            target_scale: Vec::new(),
            target_delta_s: Vec::new(),
            target_hover_weight: Vec::new(),
            active: false,
            intent_dwell_sec: 0.0,
            intent_candidate: false,
            outside_since_ms: None,
            focal_index: None,
            last_active_s_star: 0.0,
            settled: true,
        }
    }

    pub fn set_item_count(&mut self, count: usize) {
        let prev = self.item_count;
        if count > self.vis_scale.len() {
            self.vis_scale.resize(count, 1.0);
            self.vel_scale.resize(count, 0.0);
            self.vis_delta_s.resize(count, 0.0);
            self.vel_delta_s.resize(count, 0.0);
            self.vis_hover_weight.resize(count, 0.0);
            self.vel_hover_weight.resize(count, 0.0);
            self.target_scale.resize(count, 1.0);
            self.target_delta_s.resize(count, 0.0);
            self.target_hover_weight.resize(count, 0.0);
        }
        for i in prev..count {
            self.vis_scale[i] = 1.0;
            self.vel_scale[i] = 0.0;
            self.vis_delta_s[i] = 0.0;
            self.vel_delta_s[i] = 0.0;
            self.vis_hover_weight[i] = 0.0;
            self.vel_hover_weight[i] = 0.0;
            self.target_scale[i] = 1.0;
            self.target_delta_s[i] = 0.0;
            self.target_hover_weight[i] = 0.0;
        }
        self.item_count = count;
        if let Some(fi) = self.focal_index {
            if fi >= count {
                self.focal_index = None;
            }
        }
    }

    pub fn set_hover_scale(&mut self, hover_scale: f32) {
        self.hover_scale = hover_scale.max(1.0);
    }

    pub fn set_nominal_slot_spacing(&mut self, spacing_px: f32) {
        self.nominal_slot_spacing = spacing_px.max(24.0);
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active
    }

    #[inline]
    pub fn focal_index(&self) -> Option<usize> {
        self.focal_index
    }

    #[inline]
    pub fn focus_arc_s(&self) -> Option<f32> {
        if self.active {
            Some(self.last_active_s_star)
        } else {
            None
        }
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        self.settled && !self.active && !self.intent_candidate
    }

    #[inline]
    pub fn has_pending_intent(&self) -> bool {
        !self.active && self.intent_candidate
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.intent_dwell_sec = 0.0;
        self.intent_candidate = false;
        self.outside_since_ms = None;
        self.focal_index = None;
        for i in 0..self.item_count {
            self.vis_scale[i] = 1.0;
            self.vel_scale[i] = 0.0;
            self.vis_delta_s[i] = 0.0;
            self.vel_delta_s[i] = 0.0;
            self.vis_hover_weight[i] = 0.0;
            self.vel_hover_weight[i] = 0.0;
            self.target_scale[i] = 1.0;
            self.target_delta_s[i] = 0.0;
            self.target_hover_weight[i] = 0.0;
        }
        self.settled = true;
    }

    pub fn step(
        &mut self,
        dt_sec: f32,
        pointer: FisheyePointerInput,
        rest_item_arc_s: &[f32],
        total_rest_arc_length: f32,
    ) {
        let n = self.item_count.min(rest_item_arc_s.len());
        if n == 0 {
            self.active = false;
            self.intent_dwell_sec = 0.0;
            self.intent_candidate = false;
            self.focal_index = None;
            self.settled = true;
            return;
        }

        let dt = dt_sec.clamp(0.0001, 0.05);

        // 1) 70ms Hover Intent Debounce + Schmitt-trigger hysteresis
        //    (R_enter = 38px, R_exit = 72px, 160ms grace)
        if !self.active {
            if pointer.present && pointer.dist_to_rest_curve <= self.enter_radius_px {
                self.intent_candidate = true;
                if pointer.pointer_speed_px_s <= self.hover_intent_max_speed_px_s {
                    self.intent_dwell_sec += dt;
                    if self.intent_dwell_sec >= self.hover_intent_delay_sec {
                        self.active = true;
                        self.intent_dwell_sec = 0.0;
                        self.intent_candidate = false;
                        self.outside_since_ms = None;
                        self.last_active_s_star = pointer.rest_arc_s;
                    }
                } else {
                    // Fast cursor sweep: reset dwell so accidental grazes never explode fisheye
                    self.intent_dwell_sec = 0.0;
                }
            } else {
                self.intent_dwell_sec = 0.0;
                self.intent_candidate = false;
            }
        } else if pointer.present && pointer.dist_to_rest_curve <= self.exit_radius_px {
            self.intent_dwell_sec = 0.0;
            self.intent_candidate = false;
            self.outside_since_ms = None;
            self.last_active_s_star = pointer.rest_arc_s;
        } else {
            self.intent_dwell_sec = 0.0;
            self.intent_candidate = false;
            match self.outside_since_ms {
                None => self.outside_since_ms = Some(pointer.now_ms),
                Some(since) => {
                    if pointer.now_ms - since >= self.collapse_grace_ms {
                        self.active = false;
                        self.outside_since_ms = None;
                        self.focal_index = None;
                    }
                }
            }
        }

        // 2) Focal-icon tracking with 5px switch deadband
        if self.active {
            let s_star = self.last_active_s_star;
            let mut best_idx = 0usize;
            let mut best_dist = (rest_item_arc_s[0] - s_star).abs();
            for (i, &s_val) in rest_item_arc_s.iter().enumerate().take(n).skip(1) {
                let d = (s_val - s_star).abs();
                if d < best_dist {
                    best_dist = d;
                    best_idx = i;
                }
            }

            match self.focal_index {
                None => self.focal_index = Some(best_idx),
                Some(cur) if cur >= n => self.focal_index = Some(best_idx),
                Some(cur) if cur != best_idx => {
                    let current_dist = (rest_item_arc_s[cur] - s_star).abs();
                    if best_dist + self.focal_switch_deadband_px < current_dist {
                        self.focal_index = Some(best_idx);
                    }
                }
                _ => {}
            }
        } else {
            self.focal_index = None;
        }

        // 3) Closed-form Gaussian Fisheye + `erf` Integral Arc-Length Repulsion
        let mag = (self.hover_scale - 1.0).max(0.0);
        let sigma = self
            .sigma_override
            .unwrap_or_else(|| (self.nominal_slot_spacing * 1.35).max(46.0));
        let inv_two_sigma_sq = 1.0 / (2.0 * sigma * sigma);
        let inv_sqrt2_sigma = 1.0 / (SQRT_2 * sigma);
        let integral_amp = mag * sigma * SQRT_HALF_PI;

        if self.active && mag > 1e-4 {
            let s_star = self.last_active_s_star;
            let min_arc = self.edge_margin_px.min(total_rest_arc_length * 0.25);
            let max_arc = (total_rest_arc_length - min_arc).max(min_arc);

            for i in 0..n {
                let si = rest_item_arc_s[i];
                let ds = si - s_star;
                let gauss = (-(ds * ds) * inv_two_sigma_sq).exp();

                self.target_scale[i] = 1.0 + mag * gauss;
                self.target_hover_weight[i] = gauss;

                // Exact integral: erf(0) == 0 => hovered icon stays pinned under cursor!
                let raw_delta = integral_amp * fast_erf(ds * inv_sqrt2_sigma);
                let clamped_arc = (si + raw_delta).clamp(min_arc, max_arc);
                self.target_delta_s[i] = clamped_arc - si;
            }
        } else {
            for i in 0..n {
                self.target_scale[i] = 1.0;
                self.target_delta_s[i] = 0.0;
                self.target_hover_weight[i] = 0.0;
            }
        }

        // 4) Critically-damped spring integration (zeta = 1.0, omega_n = 22 rad/s)
        let omega = self.spring_omega_n;
        let e = (-omega * dt).exp();

        let mut all_settled = true;
        for i in 0..n {
            // Scale spring
            {
                let x0 = self.vis_scale[i] - self.target_scale[i];
                let v0 = self.vel_scale[i];
                let k = v0 + omega * x0;
                let nv = self.target_scale[i] + (x0 + k * dt) * e;
                let nd = (v0 - omega * k * dt) * e;
                self.vis_scale[i] = nv;
                self.vel_scale[i] = nd;
                if (nv - self.target_scale[i]).abs() > 1e-4 || nd.abs() > 1e-3 {
                    all_settled = false;
                } else {
                    self.vis_scale[i] = self.target_scale[i];
                    self.vel_scale[i] = 0.0;
                }
            }

            // Arc displacement spring
            {
                let x0 = self.vis_delta_s[i] - self.target_delta_s[i];
                let v0 = self.vel_delta_s[i];
                let k = v0 + omega * x0;
                let nv = self.target_delta_s[i] + (x0 + k * dt) * e;
                let nd = (v0 - omega * k * dt) * e;
                self.vis_delta_s[i] = nv;
                self.vel_delta_s[i] = nd;
                if (nv - self.target_delta_s[i]).abs() > 0.02 || nd.abs() > 0.1 {
                    all_settled = false;
                } else {
                    self.vis_delta_s[i] = self.target_delta_s[i];
                    self.vel_delta_s[i] = 0.0;
                }
            }

            // Hover weight spring
            {
                let x0 = self.vis_hover_weight[i] - self.target_hover_weight[i];
                let v0 = self.vel_hover_weight[i];
                let k = v0 + omega * x0;
                let nv = (self.target_hover_weight[i] + (x0 + k * dt) * e).clamp(0.0, 1.0);
                let nd = (v0 - omega * k * dt) * e;
                self.vis_hover_weight[i] = nv;
                self.vel_hover_weight[i] = nd;
                if (nv - self.target_hover_weight[i]).abs() > 1e-4 || nd.abs() > 1e-3 {
                    all_settled = false;
                } else {
                    self.vis_hover_weight[i] = self.target_hover_weight[i];
                    self.vel_hover_weight[i] = 0.0;
                }
            }
        }

        self.settled = all_settled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_erf_matches_known_values() {
        assert!(fast_erf(0.0).abs() < 1e-6);
        assert!((fast_erf(1.0) - 0.84270079).abs() < 2e-6);
        assert!((fast_erf(-1.0) + 0.84270079).abs() < 2e-6);
        assert!((fast_erf(2.0) - 0.99532227).abs() < 2e-6);
    }

    #[test]
    fn fisheye_zero_fleeing_and_schmitt_hysteresis() {
        let mut engine = FisheyeEngine::new(FisheyeConfig::default());
        engine.set_item_count(3);
        let rest_s = [100.0_f32, 200.0, 300.0];

        // Hover directly on middle icon (s = 200)
        for step in 0..40 {
            engine.step(
                1.0 / 60.0,
                FisheyePointerInput {
                    present: true,
                    rest_arc_s: 200.0,
                    dist_to_rest_curve: 12.0,
                    now_ms: step as f64 * 16.6,
                    pointer_speed_px_s: 0.0,
                },
                &rest_s,
                400.0,
            );
        }
        assert!(engine.is_active());
        assert_eq!(engine.focal_index(), Some(1));
        assert!(engine.vis_delta_s[1].abs() < 1e-4, "focal icon must not flee");
        assert!(engine.vis_delta_s[0] < -5.0, "left neighbor must part left");
        assert!(engine.vis_delta_s[2] > 5.0, "right neighbor must part right");
        assert!(engine.vis_scale[1] > 1.4);

        // Move to 60px (between R_enter=38 and R_exit=72): stays active!
        engine.step(
            1.0 / 60.0,
            FisheyePointerInput {
                present: true,
                rest_arc_s: 200.0,
                dist_to_rest_curve: 60.0,
                now_ms: 800.0,
                pointer_speed_px_s: 120.0,
            },
            &rest_s,
            400.0,
        );
        assert!(engine.is_active());

        // Leave beyond R_exit=72 for >160ms -> collapses and settles
        engine.step(
            1.0 / 60.0,
            FisheyePointerInput {
                present: false,
                rest_arc_s: 200.0,
                dist_to_rest_curve: 200.0,
                now_ms: 900.0,
                pointer_speed_px_s: 0.0,
            },
            &rest_s,
            400.0,
        );
        assert!(engine.is_active(), "must respect 160ms collapse grace");

        for step in 0..80 {
            engine.step(
                1.0 / 60.0,
                FisheyePointerInput {
                    present: false,
                    rest_arc_s: 200.0,
                    dist_to_rest_curve: 200.0,
                    now_ms: 1100.0 + step as f64 * 16.6,
                    pointer_speed_px_s: 0.0,
                },
                &rest_s,
                400.0,
            );
        }
        assert!(!engine.is_active());
        assert!(engine.is_settled());
    }
}
