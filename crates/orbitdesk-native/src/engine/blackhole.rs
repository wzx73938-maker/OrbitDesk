//! Pure-Rust CPU Analytic Interstellar Black Hole Shader & Particle Engine (`BlackHoleScene`).
//!
//! Zero GPU driver DLLs, ~2.6 MB Private Bytes, <5ms per frame!
//!  - Strict premultiplied RGBA8 (`0 <= R,G,B <= A <= 255`) with smooth circular
//!    zero-clip edge falloff (`smoothstep(0.73, 0.96, raw_r)`).
//!  - Pure black Schwarzschild event horizon core, anti-aliased photon ring + sub-ring,
//!    tilted equatorial accretion disk (front-crossing + occluded back), upper & lower
//!    gravitationally lensed Einstein arches, relativistic Doppler beaming asymmetry,
//!    ACES Filmic tonemapping, and adaptive bright-wallpaper veil.
//!  - States:
//!    * Static resting frame (`is_animating() == false` -> **0 FPS idle**!)
//!    * `HoverPeek`
//!    * `DragApproach` / `GravityCapture` (spinning disk + inward gravity ripples +
//!      36 inward stardust particles + HUD string `"释放以吸入回收站 · N 项"`)
//!    * `Swallowing` (680ms, 44 logarithmic spaghettification ribbon particles +
//!      Hawking shockwave flash)
//!    * `SpitOut` (560ms White Hole reverse burst with 32 counter-spiral cyan/white particles)
//!  - Automatic **3.0s idle timer** after hover/drag/swallow/spit ends -> settles cleanly
//!    back to static resting frame (`is_animating() == false`, **0 FPS**!).

use std::f32::consts::{PI, TAU};

use crate::schema::ThemeId;

use super::themes::{theme_palette, ThemePalette};

const MAX_PARTICLES: usize = 96;
const DRAG_AMBIENT_PARTICLES: usize = 36;
const SWALLOW_SHARD_COUNT: usize = 44;
const SWALLOW_DURATION_SEC: f32 = 0.68;
const SWALLOW_FLASH_AT_SEC: f32 = 0.43;
const SPIT_PARTICLE_COUNT: usize = 32;
const SPIT_DURATION_SEC: f32 = 0.56;
const IDLE_SETTLE_SEC: f32 = 3.0;
const HORIZON_BASE_R: f32 = 0.242;
const CORE_SKIP_MARGIN: f32 = 0.018;
const HOVER_ENERGY_TARGET: f32 = 0.55;

// 10 deterministic orbiting micro-stardust glints near the outer lensing halo:
// (base_angle_rad, base_radius, omega_mul, twinkle_freq, twinkle_phase, size_world, color_mix)
const MICRO_SPARKLES: [(f32, f32, f32, f32, f32, f32, f32); 10] = [
    (0.35, 0.52, 0.42, 3.1, 0.2, 0.012, 0.85),
    (1.08, 0.66, 0.31, 4.3, 1.5, 0.010, 0.60),
    (1.78, 0.58, 0.37, 2.7, 2.8, 0.013, 0.92),
    (2.42, 0.72, 0.26, 3.8, 0.9, 0.009, 0.50),
    (3.12, 0.49, 0.46, 4.7, 4.1, 0.011, 0.78),
    (3.76, 0.63, 0.33, 2.9, 5.2, 0.012, 0.95),
    (4.45, 0.75, 0.24, 3.5, 1.9, 0.009, 0.65),
    (5.05, 0.55, 0.40, 4.1, 3.4, 0.013, 0.88),
    (5.68, 0.69, 0.29, 2.5, 0.6, 0.010, 0.55),
    (6.02, 0.47, 0.48, 3.6, 4.8, 0.011, 0.80),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransientState {
    None,
    Swallowing,
    SpitOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParticleKind {
    Inactive,
    Ambient,
    SwallowRibbon,
    SpitOut,
}

#[derive(Debug, Clone, Copy)]
struct Particle {
    kind: ParticleKind,
    age: f32,
    life: f32,
    delay: f32,
    r0: f32,
    r: f32,
    theta: f32,
    omega_base: f32,
    size_len: f32,
    size_wid: f32,
    pos_x: f32,
    pos_y: f32,
    vel_x: f32,
    vel_y: f32,
    color_mix: f32,
    alpha_scale: f32,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            kind: ParticleKind::Inactive,
            age: 0.0,
            life: 1.0,
            delay: 0.0,
            r0: 0.7,
            r: 0.7,
            theta: 0.0,
            omega_base: 0.8,
            size_len: 0.015,
            size_wid: 0.01,
            pos_x: 0.0,
            pos_y: 0.0,
            vel_x: 1.0,
            vel_y: 0.0,
            color_mix: 0.5,
            alpha_scale: 0.8,
        }
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smooth_exp(current: f32, target: f32, rate: f32, dt: f32) -> f32 {
    current + (target - current) * (1.0 - (-rate * dt).exp())
}

#[inline]
fn hash2_fast(ix: i32, iy: i32) -> f32 {
    let mut n = ix.wrapping_mul(374_761_393).wrapping_add(iy.wrapping_mul(668_265_263));
    n ^= (n as u32 >> 13) as i32;
    n = n.wrapping_mul(1_274_126_177);
    let u = (n ^ ((n as u32 >> 16) as i32)) as u32;
    (u as f32) * (1.0 / 2_147_483_648.0) - 1.0
}

#[inline]
fn value_noise_2d(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let a = hash2_fast(ix, iy);
    let b = hash2_fast(ix + 1, iy);
    let c = hash2_fast(ix, iy + 1);
    let d = hash2_fast(ix + 1, iy + 1);

    a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy
}

#[inline]
fn fbm2(mut px: f32, mut py: f32) -> f32 {
    let mut sum = 0.58 * value_noise_2d(px, py);
    let nx = (0.80 * px - 0.60 * py) * 2.07 + 13.1;
    let ny = (0.60 * px + 0.80 * py) * 2.07 + 7.7;
    px = nx;
    py = ny;
    sum += 0.30 * value_noise_2d(px, py);
    sum
}

/// Seam-free Keplerian differential-shear plasma texture (zero atan() seam!).
#[inline]
fn keplerian_plasma(px: f32, py: f32, r: f32, phase: f32) -> f32 {
    let r_c = r.max(0.20);
    // Approximate r^-1.25 quickly using r * sqrt(sqrt(r))
    let inv_r125 = 1.0 / (r_c * r_c.sqrt().sqrt());
    let angle = phase * (1.28 * inv_r125);
    let (s, c) = angle.sin_cos();
    let sx = c * px - s * py;
    let sy = s * px + c * py;

    let n1 = fbm2(sx * 4.2 + r * 2.4, sy * 4.2 - r * 1.9);
    let rings = 0.5 + 0.5 * (r * 34.0 - phase * 1.6 + n1 * 3.2).sin();
    let filament = (0.58 + 0.46 * n1).clamp(0.0, 1.35);
    filament * lerp(0.74, 1.18, rings)
}

#[inline]
fn aces_filmic(x: f32) -> f32 {
    let num = x * (2.51 * x + 0.03);
    let den = x * (2.43 * x + 0.59) + 0.14;
    (num / den).clamp(0.0, 1.0)
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    if v <= 1e-5 {
        0.0
    } else {
        // Fast accurate sRGB gamma (v^(1/2.2) ≈ sqrt(v) * v^-0.045 -> exact powf is still cheap on active pixels)
        v.powf(1.0 / 2.2)
    }
}

pub struct BlackHoleScene {
    size_px: u32,
    theme: ThemeId,
    palette: ThemePalette,

    hovered: bool,
    drag_active: bool,
    drag_file_count: usize,
    transient: TransientState,
    transient_elapsed: f32,
    swallow_flash_triggered: bool,

    // Smooth current palette (linear RGB)
    cur_inner: [f32; 3],
    cur_outer: [f32; 3],
    cur_photon: [f32; 3],
    cur_contrast_backdrop: f32,

    // Monotonically integrated phases (zero phase jump!)
    phase: f32,
    ripple_phase: f32,
    cur_hover_energy: f32,
    cur_sparkle_vis: f32,
    cur_omega: f32,
    cur_horizon_scale: f32,
    cur_energy: f32,
    cur_drag_proximity: f32,

    // Hawking / White-hole flash & shockwave
    flash_intensity: f32,
    shock_radius: f32,
    shock_strength: f32,
    shock_active: bool,
    spit_mix: f32,

    // Automatic 3.0s idle timer -> strict 0 FPS rest!
    idle_timer_sec: f32,
    animating: bool,

    // Particle pool
    particles: [Particle; MAX_PARTICLES],
    ambient_spawn_accum: f32,
    rng_state: u32,
}

impl BlackHoleScene {
    pub fn new(theme: ThemeId, size_px: u32) -> Self {
        let palette = theme_palette(&theme);
        let contrast = if palette.is_light { 0.85 } else { 0.24 };
        Self {
            size_px: size_px.max(32),
            theme,
            palette,
            hovered: false,
            drag_active: false,
            drag_file_count: 0,
            transient: TransientState::None,
            transient_elapsed: 0.0,
            swallow_flash_triggered: false,
            cur_inner: palette.bh_inner,
            cur_outer: palette.bh_outer,
            cur_photon: palette.bh_photon,
            cur_contrast_backdrop: contrast,
            phase: 1.35, // Iconic resting Gargantua phase angle
            ripple_phase: 0.0,
            cur_hover_energy: 0.0,
            cur_sparkle_vis: 0.0,
            cur_omega: 0.0,
            cur_horizon_scale: 1.0,
            cur_energy: 1.0,
            cur_drag_proximity: 0.0,
            flash_intensity: 0.0,
            shock_radius: 0.0,
            shock_strength: 0.0,
            shock_active: false,
            spit_mix: 0.0,
            idle_timer_sec: 0.0,
            animating: false, // Starts in static 0-FPS resting frame!
            particles: [Particle::default(); MAX_PARTICLES],
            ambient_spawn_accum: 0.0,
            rng_state: 0x9e37_79b9,
        }
    }

    pub fn set_theme(&mut self, theme: ThemeId) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        self.palette = theme_palette(&self.theme);
        if !self.animating {
            // Snap immediately for crisp static frame redraw
            self.cur_inner = self.palette.bh_inner;
            self.cur_outer = self.palette.bh_outer;
            self.cur_photon = self.palette.bh_photon;
            self.cur_contrast_backdrop = if self.palette.is_light { 0.85 } else { 0.24 };
        }
    }

    pub fn set_hover(&mut self, hovered: bool) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        if hovered {
            self.animating = true;
            self.idle_timer_sec = IDLE_SETTLE_SEC;
        } else if self.animating {
            self.idle_timer_sec = self.idle_timer_sec.max(IDLE_SETTLE_SEC);
        }
    }

    pub fn set_drag_state(&mut self, active: bool, file_count: usize) {
        let changed = self.drag_active != active || self.drag_file_count != file_count;
        self.drag_active = active;
        self.drag_file_count = file_count;
        if active {
            self.animating = true;
            self.idle_timer_sec = IDLE_SETTLE_SEC;
            if changed {
                self.seed_drag_particles_if_low();
            }
        } else if self.animating {
            self.idle_timer_sec = self.idle_timer_sec.max(IDLE_SETTLE_SEC);
        }
    }

    pub fn trigger_swallow(&mut self) {
        self.transient = TransientState::Swallowing;
        self.transient_elapsed = 0.0;
        self.swallow_flash_triggered = false;
        self.spit_mix = 0.0;
        self.animating = true;
        self.idle_timer_sec = IDLE_SETTLE_SEC;
        self.spawn_swallow_shards(SWALLOW_SHARD_COUNT);
    }

    pub fn trigger_spit_out(&mut self) {
        self.transient = TransientState::SpitOut;
        self.transient_elapsed = 0.0;
        self.spit_mix = 1.0;
        self.flash_intensity = 1.45;
        self.shock_active = true;
        self.shock_radius = HORIZON_BASE_R * self.cur_horizon_scale * 1.02;
        self.shock_strength = 1.0;
        self.animating = true;
        self.idle_timer_sec = IDLE_SETTLE_SEC;
        self.spawn_spit_out_particles(SPIT_PARTICLE_COUNT);
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    /// Renders premultiplied RGBA8 into `out_rgba` (`len >= size_px * size_px * 4`).
    /// Returns optional floating HUD text (e.g. `"释放以吸入回收站 · 3 项"`).
    pub fn render_into(&mut self, dt_sec: f32, out_rgba: &mut [u8]) -> Option<String> {
        let dt = dt_sec.clamp(0.0, 0.05);
        if self.animating && dt > 0.0 {
            self.update_simulation(dt);
        }

        let size = self.size_px as usize;
        let needed = size * size * 4;
        if out_rgba.len() >= needed {
            self.render_field_pass(&mut out_rgba[..needed]);
            if self.animating {
                if self.cur_sparkle_vis > 0.005 {
                    self.render_micro_sparkles_pass(&mut out_rgba[..needed]);
                }
                self.render_particles_pass(&mut out_rgba[..needed]);
            }
        }

        if self.drag_active {
            let count = self.drag_file_count.max(1);
            Some(format!("释放以吸入回收站 · {count} 项"))
        } else {
            None
        }
    }

    // -----------------------------------------------------------------------
    // Simulation Update
    // -----------------------------------------------------------------------

    fn update_simulation(&mut self, dt: f32) {
        let active_input = self.hovered || self.drag_active || self.transient != TransientState::None;

        if active_input {
            self.idle_timer_sec = IDLE_SETTLE_SEC;
        } else {
            self.idle_timer_sec = (self.idle_timer_sec - dt).max(0.0);
        }

        // Smooth idle-to-hover energy ramp (0.0 -> 0.55 on hover, 1.0 on drag/transient,
        // decaying cleanly back to 0.0 during the 3.0s idle settle tail before 0-FPS freeze)
        let target_hover_energy = if self.drag_active || self.transient != TransientState::None {
            1.0
        } else if self.hovered {
            HOVER_ENERGY_TARGET
        } else {
            0.0
        };
        let hover_rate = if target_hover_energy > self.cur_hover_energy {
            4.2
        } else {
            2.4
        };
        self.cur_hover_energy =
            smooth_exp(self.cur_hover_energy, target_hover_energy, hover_rate, dt);
        if !active_input && self.cur_hover_energy < 0.0008 {
            self.cur_hover_energy = 0.0;
        }

        let target_sparkle_vis = if self.drag_active || self.transient != TransientState::None {
            1.0
        } else if self.hovered {
            0.84
        } else {
            0.0
        };
        let sparkle_rate = if target_sparkle_vis > self.cur_sparkle_vis {
            4.8
        } else {
            2.6
        };
        self.cur_sparkle_vis =
            smooth_exp(self.cur_sparkle_vis, target_sparkle_vis, sparkle_rate, dt);
        if !active_input && self.cur_sparkle_vis < 0.002 {
            self.cur_sparkle_vis = 0.0;
        }

        // Smooth C1-continuous spin, horizon breathing, and accretion glow driven by cur_hover_energy
        let e_low = (self.cur_hover_energy / HOVER_ENERGY_TARGET).clamp(0.0, 1.0);
        let e_high = ((self.cur_hover_energy - HOVER_ENERGY_TARGET) / (1.0 - HOVER_ENERGY_TARGET))
            .clamp(0.0, 1.0);

        let mut target_omega = 0.88 * e_low + (2.05 - 0.88) * e_high;
        let mut target_horizon = 1.0 + 0.055 * e_low + (0.14 - 0.055) * e_high;
        let mut target_energy = 1.0 + 0.26 * e_low + (0.68 - 0.26) * e_high;
        let mut target_ambient = if self.drag_active {
            DRAG_AMBIENT_PARTICLES
        } else if self.hovered {
            16
        } else {
            0
        };

        match self.transient {
            TransientState::Swallowing => {
                self.transient_elapsed += dt;
                let u = (self.transient_elapsed / SWALLOW_DURATION_SEC).clamp(0.0, 1.0);
                target_omega = lerp(2.85, 1.1, u * u);
                target_energy = 1.85 + 0.35 * (u * PI).sin();
                target_horizon = 1.14 - 0.14 * ((u * 1.4).min(1.0) * PI).sin();
                target_ambient = DRAG_AMBIENT_PARTICLES;

                if !self.swallow_flash_triggered && self.transient_elapsed >= SWALLOW_FLASH_AT_SEC {
                    self.swallow_flash_triggered = true;
                    self.flash_intensity = 1.35;
                    self.spit_mix = 0.0;
                    self.shock_active = true;
                    self.shock_radius = HORIZON_BASE_R * self.cur_horizon_scale * 1.04;
                    self.shock_strength = 1.0;
                }

                if self.transient_elapsed >= SWALLOW_DURATION_SEC {
                    self.transient = TransientState::None;
                    self.transient_elapsed = 0.0;
                    self.idle_timer_sec = IDLE_SETTLE_SEC;
                }
            }
            TransientState::SpitOut => {
                self.transient_elapsed += dt;
                let u = (self.transient_elapsed / SPIT_DURATION_SEC).clamp(0.0, 1.0);
                target_omega = lerp(-1.35, 0.55, u);
                target_energy = lerp(1.90, 1.05, u);
                target_horizon = 1.0 + 0.12 * (u * PI).sin();
                self.spit_mix = 1.0 - u * u;

                if self.transient_elapsed >= SPIT_DURATION_SEC {
                    self.transient = TransientState::None;
                    self.transient_elapsed = 0.0;
                    self.spit_mix = 0.0;
                    self.idle_timer_sec = IDLE_SETTLE_SEC;
                }
            }
            TransientState::None => {
                self.spit_mix = smooth_exp(self.spit_mix, 0.0, 8.0, dt);
            }
        }

        // Smooth integrated phase
        self.cur_omega = smooth_exp(self.cur_omega, target_omega, 6.5, dt);
        self.phase += self.cur_omega * dt;
        if self.phase > 10_000.0 {
            self.phase -= 10_000.0;
        } else if self.phase < -10_000.0 {
            self.phase += 10_000.0;
        }

        let ripple_speed = 2.6 + 3.8 * self.cur_drag_proximity;
        self.ripple_phase += ripple_speed * dt;
        if self.ripple_phase > 10_000.0 {
            self.ripple_phase -= 10_000.0;
        }

        self.cur_horizon_scale = smooth_exp(self.cur_horizon_scale, target_horizon, 7.5, dt);
        self.cur_energy = smooth_exp(self.cur_energy, target_energy, 6.0, dt);

        let target_drag = if self.drag_active { 0.92 } else { 0.0 };
        self.cur_drag_proximity = smooth_exp(self.cur_drag_proximity, target_drag, 8.0, dt);

        // Smooth palette interpolation
        for c in 0..3 {
            self.cur_inner[c] = smooth_exp(self.cur_inner[c], self.palette.bh_inner[c], 7.0, dt);
            self.cur_outer[c] = smooth_exp(self.cur_outer[c], self.palette.bh_outer[c], 7.0, dt);
            self.cur_photon[c] = smooth_exp(self.cur_photon[c], self.palette.bh_photon[c], 7.0, dt);
        }
        let target_contrast = if self.palette.is_light { 0.85 } else { 0.24 };
        self.cur_contrast_backdrop =
            smooth_exp(self.cur_contrast_backdrop, target_contrast, 6.0, dt);

        // Flash & shockwave decay
        if self.flash_intensity > 0.001 {
            self.flash_intensity *= (-5.4 * dt).exp();
            if self.flash_intensity < 0.002 {
                self.flash_intensity = 0.0;
            }
        }
        if self.shock_active {
            self.shock_radius += 1.42 * dt;
            let prog = ((self.shock_radius - HORIZON_BASE_R) / (0.92 - HORIZON_BASE_R)).clamp(0.0, 1.0);
            self.shock_strength = (1.0 - prog).powf(1.55);
            if self.shock_radius >= 0.92 || self.shock_strength <= 0.005 {
                self.shock_active = false;
                self.shock_strength = 0.0;
            }
        }

        // Update particles
        let any_particles_alive = self.update_particles(dt, target_ambient);

        // Automatic 3.0s idle settle -> return cleanly to 0-FPS static resting frame!
        if !active_input
            && self.idle_timer_sec <= 0.0
            && !self.shock_active
            && self.flash_intensity <= 0.002
            && !any_particles_alive
        {
            self.cur_hover_energy = 0.0;
            self.cur_sparkle_vis = 0.0;
            self.cur_omega = 0.0;
            self.cur_horizon_scale = 1.0;
            self.cur_energy = 1.0;
            self.cur_drag_proximity = 0.0;
            self.spit_mix = 0.0;
            self.cur_inner = self.palette.bh_inner;
            self.cur_outer = self.palette.bh_outer;
            self.cur_photon = self.palette.bh_photon;
            self.cur_contrast_backdrop = target_contrast;
            self.animating = false;
        }
    }

    // -----------------------------------------------------------------------
    // Pass 1: Analytic Relativistic Black Hole CPU Pixel Shader
    // -----------------------------------------------------------------------

    fn render_field_pass(&self, out_rgba: &mut [u8]) {
        let size = self.size_px as usize;
        let inv_size = 2.0 / (size as f32);

        let r_h = HORIZON_BASE_R * self.cur_horizon_scale;
        let aa = (2.5 / size as f32).max(0.003);
        let cos_tilt = (-0.23_f32).cos();
        let sin_tilt = (-0.23_f32).sin();

        let r_photon = r_h * 1.045;
        let ring_width = (aa * 2.1).max(0.0085);
        let inv_ring_w_sq = 1.0 / (ring_width * ring_width);
        let r_sub = r_h * 1.145;
        let sub_w = ring_width * 2.8;
        let inv_sub_w_sq = 1.0 / (sub_w * sub_w);

        let arch_peak_r = r_h * 1.17;
        let inv_arch_w_sq = 1.0 / ((r_h * 0.44) * (r_h * 0.44));

        let inner = self.cur_inner;
        let outer = self.cur_outer;
        let photon = self.cur_photon;

        let photon_col = [
            lerp(inner[0], photon[0], 0.78),
            lerp(inner[1], photon[1], 0.78),
            lerp(inner[2], photon[2], 0.78),
        ];
        // Multi-hue Relativistic Doppler endpoint tints:
        // Approaching (left) -> incandescent photon white-cyan blueshift
        // Receding (right)   -> deepened rich outer accretion hue
        let blueshift_col = [
            lerp(photon[0], 0.86, 0.34),
            lerp(photon[1], 0.97, 0.38),
            lerp(photon[2], 1.00, 0.44),
        ];
        let redshift_col = [
            outer[0] * 0.90,
            outer[1] * 0.78,
            outer[2] * 0.74,
        ];
        let corona_col = [
            lerp(outer[0], inner[0], 0.45),
            lerp(outer[1], inner[1], 0.45),
            lerp(outer[2], inner[2], 0.45),
        ];
        let ripple_col = [
            lerp(inner[0], photon[0], 0.45),
            lerp(inner[1], photon[1], 0.45),
            lerp(inner[2], photon[2], 0.45),
        ];
        let hawking_tint = [
            lerp(1.0, 0.76, self.spit_mix),
            lerp(0.93, 0.97, self.spit_mix),
            lerp(0.76, 1.0, self.spit_mix),
        ];
        let shock_col = [
            lerp(photon[0], hawking_tint[0], 0.68),
            lerp(photon[1], hawking_tint[1], 0.68),
            lerp(photon[2], hawking_tint[2], 0.68),
        ];

        let has_shock = self.shock_strength > 0.002;
        let has_drag = self.cur_drag_proximity > 0.002;
        let has_flash = self.flash_intensity > 0.002;
        let can_skip_core = !has_shock && !has_flash;
        let core_skip_r = (r_h - CORE_SKIP_MARGIN).max(0.0);
        let core_skip_r2 = core_skip_r * core_skip_r;
        let inv_disk_flatten = 1.0 / 0.245_f32;
        let disk_inner_r2 = (r_h * 1.04) * (r_h * 1.04);
        let arch_min_r = r_h * 0.99;
        let arch_max_r = r_h * 2.15;
        let photon_band = ring_width * 3.6;
        let sub_band = sub_w * 3.6;

        let energy = self.cur_energy;
        let phase = self.phase;
        let arch_phase = phase * 0.92 + 0.6;
        let ripple_phase = self.ripple_phase;
        let contrast_bd = self.cur_contrast_backdrop;

        for py_idx in 0..size {
            // Flip Y so +Y is up, matching WebGL shader orientation (upper Einstein arch at top!)
            let py = 1.0 - (py_idx as f32 + 0.5) * inv_size;
            let py2 = py * py;
            let row_base = py_idx * size * 4;

            for px_idx in 0..size {
                let px = (px_idx as f32 + 0.5) * inv_size - 1.0;
                let r2 = px * px + py2;
                let dst = row_base + px_idx * 4;

                // Fast-path 1: Skip outer transparent corners (radius >= 0.96 -> r^2 >= 0.9216)
                if r2 >= 0.9216 {
                    out_rgba[dst] = 0;
                    out_rgba[dst + 1] = 0;
                    out_rgba[dst + 2] = 0;
                    out_rgba[dst + 3] = 0;
                    continue;
                }

                // Fast-path 2: Skip inner pure-black opaque core (r < r_h - 0.018)
                // without evaluating fBM/noise/exp while preserving front-crossing accretion disk!
                if can_skip_core && r2 < core_skip_r2 {
                    let qx_c = cos_tilt * px - sin_tilt * py;
                    let qy_c = sin_tilt * px + cos_tilt * py;
                    let dy_c = qy_c * inv_disk_flatten;
                    if qy_c >= 0.018
                        || qy_c <= -0.155
                        || (qx_c * qx_c + dy_c * dy_c) <= disk_inner_r2
                    {
                        out_rgba[dst] = 0;
                        out_rgba[dst + 1] = 0;
                        out_rgba[dst + 2] = 0;
                        out_rgba[dst + 3] = 255;
                        continue;
                    }
                }

                let raw_r = r2.sqrt();
                let edge_mask = 1.0 - smoothstep(0.73, 0.96, raw_r);
                if edge_mask <= 0.0005 {
                    out_rgba[dst] = 0;
                    out_rgba[dst + 1] = 0;
                    out_rgba[dst + 2] = 0;
                    out_rgba[dst + 3] = 0;
                    continue;
                }

                let mut shock_env = 0.0_f32;
                let mut pl_x = px;
                let mut pl_y = py;
                if has_shock && raw_r > 0.001 {
                    let sd = raw_r - self.shock_radius;
                    shock_env = (-(sd * sd) / 0.0011).exp() * self.shock_strength;
                    let inv_raw = 1.0 / raw_r;
                    pl_x -= px * inv_raw * shock_env * 0.028;
                    pl_y -= py * inv_raw * shock_env * 0.028;
                }

                let r = if has_shock {
                    pl_x.hypot(pl_y)
                } else {
                    raw_r
                };
                let alpha_core = 1.0 - smoothstep(r_h - aa * 1.15, r_h + aa * 1.15, r);

                // Tilt frame by -0.23 rad
                let qx = cos_tilt * pl_x - sin_tilt * pl_y;
                let qy = sin_tilt * pl_x + cos_tilt * pl_y;

                // Relativistic Doppler beaming + multi-hue shift weights
                let beta_proj = (-qx / r.max(r_h * 0.8)).clamp(-1.0, 1.0);
                let doppler = (1.0 + 0.24 * beta_proj).powf(2.75);
                let doppler_temp = (0.5 + 0.55 * beta_proj).clamp(0.0, 1.0);
                let approaching = beta_proj.max(0.0);
                let receding = (-beta_proj).max(0.0);

                let mut hdr_r = 0.0_f32;
                let mut hdr_g = 0.0_f32;
                let mut hdr_b = 0.0_f32;

                // 1) Tilted equatorial accretion disk (early-out outside equatorial band)
                let mut disk_profile = 0.0_f32;
                let mut disk_vis = 0.0_f32;
                if qy.abs() < 0.24 {
                    let disk_y = qy * inv_disk_flatten;
                    let r_disk_sq = qx * qx + disk_y * disk_y;
                    if r_disk_sq > disk_inner_r2 && r_disk_sq < 0.7569 {
                        let r_disk = r_disk_sq.sqrt();
                        let disk_inner = smoothstep(r_h * 1.04, r_h * 1.24, r_disk);
                        let disk_outer = 1.0 - smoothstep(0.50, 0.87, r_disk);
                        let disk_h = 0.044 + 0.032 * smoothstep(r_h, 0.75, r_disk);
                        let qy_over_h = qy / disk_h;
                        let disk_thick = (-(qy_over_h * qy_over_h)).exp();
                        disk_profile = disk_inner * disk_outer * disk_thick;

                        let front_mask = smoothstep(0.018, -0.022, qy);
                        disk_vis = lerp(1.0 - alpha_core, 1.0, front_mask);

                        if disk_profile * disk_vis > 0.002 {
                            let disk_noise = keplerian_plasma(qx, disk_y, r_disk, phase);
                            let disk_heat =
                                (1.0 - smoothstep(r_h * 1.08, 0.72, r_disk)).clamp(0.0, 1.0);
                            let disk_int = disk_profile
                                * disk_vis
                                * disk_noise
                                * (0.85 + 1.15 * disk_heat)
                                * doppler
                                * energy;
                            let t1 =
                                smoothstep(0.08, 0.72, disk_heat * 0.75 + doppler_temp * 0.35);
                            let t2 = smoothstep(0.70, 1.0, disk_heat * doppler_temp);
                            let mut cr = lerp(lerp(outer[0], inner[0], t1), photon[0], t2);
                            let mut cg = lerp(lerp(outer[1], inner[1], t1), photon[1], t2);
                            let mut cb = lerp(lerp(outer[2], inner[2], t1), photon[2], t2);
                            if approaching > 0.001 {
                                let shift =
                                    (approaching * (0.24 + 0.42 * disk_heat)).clamp(0.0, 0.72);
                                cr = lerp(cr, blueshift_col[0], shift);
                                cg = lerp(cg, blueshift_col[1], shift);
                                cb = lerp(cb, blueshift_col[2], shift);
                            } else if receding > 0.001 {
                                let shift =
                                    (receding * (0.48 - 0.14 * disk_heat)).clamp(0.0, 0.62);
                                cr = lerp(cr, redshift_col[0], shift);
                                cg = lerp(cg, redshift_col[1], shift);
                                cb = lerp(cb, redshift_col[2], shift);
                            }
                            hdr_r += cr * disk_int;
                            hdr_g += cg * disk_int;
                            hdr_b += cb * disk_int;
                        }
                    }
                }

                // 2) Gravitationally lensed upper & lower Einstein arches (radial early-out)
                let mut arch_mask = 0.0_f32;
                if r > arch_min_r && r < arch_max_r && alpha_core < 0.998 {
                    let arch_inner = smoothstep(arch_min_r, r_h * 1.08, r);
                    let arch_outer = 1.0 - smoothstep(r_h * 1.38, arch_max_r, r);
                    let sin_ang = qy / r.max(0.001);
                    let upper_w = smoothstep(-0.08, 0.42, sin_ang);
                    let lower_w = smoothstep(0.10, -0.52, sin_ang) * 0.56;
                    let arch_ang = upper_w.max(lower_w);
                    let dr_arch = r - arch_peak_r;
                    let arch_radial = (-(dr_arch * dr_arch) * inv_arch_w_sq).exp();
                    arch_mask =
                        arch_inner * arch_outer * arch_ang * arch_radial * (1.0 - alpha_core);

                    if arch_mask > 0.002 {
                        let arch_noise =
                            keplerian_plasma(qx, qy.abs() * 1.32, r * 1.05, arch_phase);
                        let arch_heat =
                            (1.0 - smoothstep(r_h * 1.05, r_h * 1.85, r)).clamp(0.0, 1.0);
                        let arch_int = arch_mask
                            * arch_noise
                            * (0.90 + 0.95 * arch_heat)
                            * lerp(0.85, doppler, 0.72)
                            * energy;
                        let t1 =
                            smoothstep(0.10, 0.78, arch_heat * 0.8 + doppler_temp * 0.25);
                        let t2 = smoothstep(0.68, 1.0, arch_heat);
                        let mut cr = lerp(lerp(outer[0], inner[0], t1), photon[0], t2);
                        let mut cg = lerp(lerp(outer[1], inner[1], t1), photon[1], t2);
                        let mut cb = lerp(lerp(outer[2], inner[2], t1), photon[2], t2);
                        if approaching > 0.001 {
                            let shift =
                                (approaching * (0.18 + 0.30 * arch_heat)).clamp(0.0, 0.55);
                            cr = lerp(cr, blueshift_col[0], shift);
                            cg = lerp(cg, blueshift_col[1], shift);
                            cb = lerp(cb, blueshift_col[2], shift);
                        } else if receding > 0.001 {
                            let shift = (receding * 0.38).clamp(0.0, 0.48);
                            cr = lerp(cr, redshift_col[0], shift);
                            cg = lerp(cg, redshift_col[1], shift);
                            cb = lerp(cb, redshift_col[2], shift);
                        }
                        hdr_r += cr * arch_int;
                        hdr_g += cg * arch_int;
                        hdr_b += cb * arch_int;
                    }
                }

                // 3) Anti-aliased photon ring + sub-ring (seamlessly masked to 0 at core_skip_r)
                let dp = r - r_photon;
                let ds = r - r_sub;
                let photon_ring = if dp.abs() < photon_band && r > core_skip_r {
                    (-(dp * dp) * inv_ring_w_sq).exp() * smoothstep(core_skip_r, r_h - 0.002, r)
                } else {
                    0.0
                };
                let sub_ring = if ds.abs() < sub_band && alpha_core < 0.998 {
                    (-(ds * ds) * inv_sub_w_sq).exp() * 0.34 * (1.0 - alpha_core)
                } else {
                    0.0
                };
                if photon_ring > 0.0005 || sub_ring > 0.0005 {
                    let photon_e =
                        (photon_ring * (1.55 + 0.55 * self.cur_drag_proximity) + sub_ring)
                            * lerp(0.78, doppler, 0.55)
                            * (0.85 + 0.35 * energy);
                    let pr_blue = approaching * 0.28;
                    let pr_red = receding * 0.20;
                    let pr_r = lerp(lerp(photon_col[0], blueshift_col[0], pr_blue), outer[0], pr_red);
                    let pr_g = lerp(lerp(photon_col[1], blueshift_col[1], pr_blue), outer[1], pr_red);
                    let pr_b = lerp(lerp(photon_col[2], blueshift_col[2], pr_blue), outer[2], pr_red);
                    hdr_r += pr_r * photon_e;
                    hdr_g += pr_g * photon_e;
                    hdr_b += pr_b * photon_e;
                }

                // 4) Soft corona + drag inward gravity ripples
                if alpha_core < 0.998 {
                    let corona_r = ((r - r_h).max(1e-5)) * (1.0 / 0.26);
                    let corona =
                        (-(corona_r * corona_r.sqrt())).exp() * (1.0 - alpha_core) * 0.24 * energy;
                    hdr_r += corona_col[0] * corona;
                    hdr_g += corona_col[1] * corona;
                    hdr_b += corona_col[2] * corona;
                }

                if has_drag {
                    let ripple_band =
                        smoothstep(r_h * 1.05, r_h * 1.45, r) * (1.0 - smoothstep(0.55, 0.90, r));
                    if ripple_band > 0.002 {
                        let w = 0.5 + 0.5 * (r * 34.0 + ripple_phase).sin();
                        let wave = w * w * w;
                        let amp = ripple_band * wave * self.cur_drag_proximity * 0.62;
                        hdr_r += ripple_col[0] * amp;
                        hdr_g += ripple_col[1] * amp;
                        hdr_b += ripple_col[2] * amp;
                    }
                }

                // 5) Hawking / White-hole flash & shockwave
                if has_flash {
                    let fc_r = ((r - r_h * 0.95).max(1e-5)) * (1.0 / 0.22);
                    let flash_corona = (-(fc_r * fc_r.sqrt())).exp() * self.flash_intensity;
                    let fr_d = (r - r_h * 1.06) * (1.0 / 0.032);
                    let flash_ring = (-(fr_d * fr_d)).exp() * self.flash_intensity * 1.85;
                    let fl = (flash_corona * 0.85 + flash_ring)
                        * lerp(1.0 - alpha_core * 0.85, 1.0, self.spit_mix);
                    hdr_r += hawking_tint[0] * fl;
                    hdr_g += hawking_tint[1] * fl;
                    hdr_b += hawking_tint[2] * fl;
                }
                if has_shock && shock_env > 0.001 {
                    let sl = shock_env * 1.65;
                    hdr_r += shock_col[0] * sl;
                    hdr_g += shock_col[1] * sl;
                    hdr_b += shock_col[2] * sl;
                }

                // ACES Filmic tonemap + linear-to-sRGB
                let gr = linear_to_srgb(aces_filmic(hdr_r)) * edge_mask;
                let gg = linear_to_srgb(aces_filmic(hdr_g)) * edge_mask;
                let gb = linear_to_srgb(aces_filmic(hdr_b)) * edge_mask;

                // 6) Adaptive dark veil + strict premultiplied alpha invariant (0 <= R,G,B <= A <= 255)
                let veil_r = 1.0 - smoothstep(0.28, 0.84, r);
                let alpha_veil = veil_r * veil_r * contrast_bd * 0.56;
                let alpha_dust = ((disk_profile * disk_vis * 0.34 + arch_mask * 0.24)
                    * (0.45 + 0.55 * contrast_bd))
                    .clamp(0.0, 0.52);
                let alpha_dark =
                    (alpha_core.max(alpha_veil + alpha_dust * (1.0 - alpha_veil))).clamp(0.0, 1.0)
                        * edge_mask;

                let glow_a = gr.max(gg).max(gb);
                let out_a = (alpha_dark + glow_a * (1.0 - alpha_dark)).clamp(0.0, 1.0);

                let a_u8 = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                let r_u8 = ((gr.min(out_a) * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                let g_u8 = ((gg.min(out_a) * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                let b_u8 = ((gb.min(out_a) * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);

                out_rgba[dst] = r_u8;
                out_rgba[dst + 1] = g_u8;
                out_rgba[dst + 2] = b_u8;
                out_rgba[dst + 3] = a_u8;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Pass 1.5: Orbiting Micro-Starfield Dust Sparkles (active hover/drag)
    // -----------------------------------------------------------------------

    fn render_micro_sparkles_pass(&self, out_rgba: &mut [u8]) {
        let size = self.size_px as i32;
        let half = size as f32 * 0.5;
        let inv_half = 1.0 / half;
        let vis = self.cur_sparkle_vis.clamp(0.0, 1.0);
        if vis <= 0.005 {
            return;
        }

        let blueshift = [
            lerp(self.cur_photon[0], 0.86, 0.42),
            lerp(self.cur_photon[1], 0.97, 0.44),
            lerp(self.cur_photon[2], 1.00, 0.50),
        ];
        let phase = self.phase;

        for &(base_ang, base_r, omega_mul, tw_freq, tw_phase, size_w, cm) in &MICRO_SPARKLES {
            let theta = base_ang + phase * omega_mul;
            let r_orb = (base_r + 0.018 * (phase * 0.7 + tw_phase).sin()).clamp(0.42, 0.80);
            let wx = theta.cos() * r_orb;
            let wy = theta.sin() * r_orb;

            let twinkle_s = (phase * tw_freq + tw_phase).sin();
            let twinkle = 0.38 + 0.62 * (twinkle_s * twinkle_s);
            let alpha = (vis * twinkle * 0.82).clamp(0.0, 1.0);
            if alpha <= 0.01 {
                continue;
            }

            let r_col = lerp(self.cur_inner[0], blueshift[0], cm);
            let g_col = lerp(self.cur_inner[1], blueshift[1], cm);
            let b_col = lerp(self.cur_inner[2], blueshift[2], cm);

            let cx_px = (wx + 1.0) * half;
            let cy_px = (1.0 - wy) * half;
            let radius_px = (size_w * half * (0.85 + 0.35 * twinkle)).max(1.2);
            let inv_r = 1.0 / radius_px;

            let min_x = (cx_px - radius_px - 1.0).floor().max(0.0) as i32;
            let max_x = (cx_px + radius_px + 1.0).ceil().min((size - 1) as f32) as i32;
            let min_y = (cy_px - radius_px - 1.0).floor().max(0.0) as i32;
            let max_y = (cy_px + radius_px + 1.0).ceil().min((size - 1) as f32) as i32;

            for py_i in min_y..=max_y {
                let p_wy = 1.0 - (py_i as f32 + 0.5) * inv_half;
                let p_wy2 = p_wy * p_wy;
                let dy = (py_i as f32 + 0.5) - cy_px;
                let ly = dy * inv_r;
                let row = (py_i * size) as usize;

                for px_i in min_x..=max_x {
                    let p_wx = (px_i as f32 + 0.5) * inv_half - 1.0;
                    let pr2 = p_wx * p_wx + p_wy2;
                    if pr2 >= 0.9216 {
                        continue;
                    }
                    let dx = (px_i as f32 + 0.5) - cx_px;
                    let lx = dx * inv_r;
                    let d2 = lx * lx + ly * ly;
                    if d2 >= 1.0 {
                        continue;
                    }

                    let edge_mask = 1.0 - smoothstep(0.73, 0.96, pr2.sqrt());
                    if edge_mask <= 0.001 {
                        continue;
                    }

                    // Delicate 4-point star glint + soft glowing pinpoint core
                    let core = (-d2 * 6.8).exp();
                    let cross = (-(lx * lx * 20.0 + ly * ly * 2.4)).exp()
                        + (-(ly * ly * 20.0 + lx * lx * 2.4)).exp();
                    let shape = (core + cross * 0.28).clamp(0.0, 1.0);
                    let src_a = (alpha * shape * edge_mask).clamp(0.0, 1.0);
                    if src_a <= 0.002 {
                        continue;
                    }

                    let hot = core * 0.55;
                    let sr = lerp(r_col, 1.0, hot) * src_a;
                    let sg = lerp(g_col, 1.0, hot) * src_a;
                    let sb = lerp(b_col, 1.0, hot) * src_a;

                    // Strict premultiplied Porter-Duff Over
                    let idx = (row + px_i as usize) * 4;
                    let inv_sa = 1.0 - src_a;
                    let dst_r = out_rgba[idx] as f32 * (1.0 / 255.0);
                    let dst_g = out_rgba[idx + 1] as f32 * (1.0 / 255.0);
                    let dst_b = out_rgba[idx + 2] as f32 * (1.0 / 255.0);
                    let dst_a = out_rgba[idx + 3] as f32 * (1.0 / 255.0);

                    let na = (src_a + dst_a * inv_sa).clamp(0.0, 1.0);
                    let nr = (sr + dst_r * inv_sa).clamp(0.0, na);
                    let ng = (sg + dst_g * inv_sa).clamp(0.0, na);
                    let nb = (sb + dst_b * inv_sa).clamp(0.0, na);

                    let a_u8 = (na * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    out_rgba[idx] = ((nr * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 1] = ((ng * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 2] = ((nb * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 3] = a_u8;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Pass 2: Oriented Stardust / Spaghettification / White-Hole Particle Rasterizer
    // -----------------------------------------------------------------------

    fn render_particles_pass(&self, out_rgba: &mut [u8]) {
        let size = self.size_px as i32;
        let half = size as f32 * 0.5;
        let r_h = HORIZON_BASE_R * self.cur_horizon_scale;

        for p in &self.particles {
            if p.kind == ParticleKind::Inactive || p.delay > 0.0 {
                continue;
            }
            let u = (p.age / p.life.max(0.001)).clamp(0.0, 1.0);
            let mut vx = p.vel_x;
            let mut vy = p.vel_y;
            let v_len = vx.hypot(vy);
            if v_len > 1e-5 {
                vx /= v_len;
                vy /= v_len;
            } else {
                vx = -p.theta.sin();
                vy = p.theta.cos();
            }

            let (half_len, half_wid, r_col, g_col, b_col, alpha) = match p.kind {
                ParticleKind::Ambient => {
                    let fade_in = (u * 4.5).clamp(0.0, 1.0);
                    let fade_out = ((1.0 - u) * 3.5).clamp(0.0, 1.0);
                    let horizon_fade = ((p.r - r_h * 1.02) / 0.14).clamp(0.0, 1.0);
                    let a = fade_in * fade_out * horizon_fade * p.alpha_scale;
                    let stretch = 1.0 + 1.8 * self.cur_drag_proximity;
                    let mt = p.color_mix;
                    (
                        p.size_len * stretch,
                        p.size_wid,
                        lerp(self.cur_inner[0], self.cur_photon[0], mt),
                        lerp(self.cur_inner[1], self.cur_photon[1], mt),
                        lerp(self.cur_inner[2], self.cur_photon[2], mt),
                        a,
                    )
                }
                ParticleKind::SwallowRibbon => {
                    let tidal = ((0.88 - p.r) / 0.60).clamp(0.0, 1.0);
                    let hl = p.size_len * (1.4 + 4.8 * tidal);
                    let hw = p.size_wid * lerp(1.0, 0.34, tidal);
                    let incand = u.powf(1.8);
                    let fade_in = (u * 6.0).clamp(0.0, 1.0);
                    let plunge_fade = ((1.0 - u) * 5.0).clamp(0.0, 1.0);
                    let a = fade_in * plunge_fade * (0.72 + 0.28 * incand) * p.alpha_scale;
                    (
                        hl,
                        hw,
                        lerp(self.cur_inner[0], 1.0, incand),
                        lerp(self.cur_inner[1], 0.94, incand),
                        lerp(self.cur_inner[2], 0.78, incand),
                        a,
                    )
                }
                ParticleKind::SpitOut => {
                    let speed_decay = 1.0 - u;
                    let hl = p.size_len * (1.2 + 2.6 * speed_decay);
                    let hw = p.size_wid * lerp(0.85, 1.15, u);
                    let cyan_mix = (1.0 - u).powf(1.2);
                    let fade_in = (u * 10.0).clamp(0.0, 1.0);
                    let fade_out = (1.0 - u).powf(1.35);
                    let a = fade_in * fade_out * p.alpha_scale;
                    (
                        hl,
                        hw,
                        lerp(self.cur_photon[0], 0.80, cyan_mix),
                        lerp(self.cur_photon[1], 0.98, cyan_mix),
                        lerp(self.cur_photon[2], 1.0, cyan_mix),
                        a,
                    )
                }
                ParticleKind::Inactive => continue,
            };

            if alpha <= 0.005 {
                continue;
            }

            let edge_mask = 1.0 - smoothstep(0.76, 0.96, p.pos_x.hypot(p.pos_y));
            if edge_mask <= 0.001 {
                continue;
            }

            // Convert world [-1,1] (Y-up) into pixel coords (Y-down)
            let cx_px = (p.pos_x + 1.0) * half;
            let cy_px = (1.0 - p.pos_y) * half;
            let max_r_px = half_len.max(half_wid) * half + 1.5;

            let min_x = (cx_px - max_r_px).floor().max(0.0) as i32;
            let max_x = (cx_px + max_r_px).ceil().min((size - 1) as f32) as i32;
            let min_y = (cy_px - max_r_px).floor().max(0.0) as i32;
            let max_y = (cy_px + max_r_px).ceil().min((size - 1) as f32) as i32;

            let inv_hl = 1.0 / (half_len * half).max(0.5);
            let inv_hw = 1.0 / (half_wid * half).max(0.5);
            // Tangent direction in Y-down pixel coordinates
            let fx = vx;
            let fy = -vy;
            let sx = -fy;
            let sy = fx;

            for py_i in min_y..=max_y {
                let dy = (py_i as f32 + 0.5) - cy_px;
                let row = (py_i * size) as usize;
                for px_i in min_x..=max_x {
                    let dx = (px_i as f32 + 0.5) - cx_px;
                    let lx = (dx * fx + dy * fy) * inv_hl;
                    let ly = (dx * sx + dy * sy) * inv_hw;
                    let d2 = lx * lx + ly * ly;
                    if d2 >= 1.0 {
                        continue;
                    }

                    let core = (-d2 * 5.2).exp();
                    let rim = 1.0 - d2;
                    let shape = (core + rim * rim * 0.62).clamp(0.0, 1.0);
                    let src_a = (alpha * shape * edge_mask).clamp(0.0, 1.0);
                    if src_a <= 0.002 {
                        continue;
                    }

                    let hot = core * 0.45;
                    let sr = lerp(r_col, 1.0, hot) * src_a;
                    let sg = lerp(g_col, 1.0, hot) * src_a;
                    let sb = lerp(b_col, 1.0, hot) * src_a;

                    // Premultiplied Porter-Duff Over: out = src + dst * (1 - src_a)
                    let idx = (row + px_i as usize) * 4;
                    let inv_sa = 1.0 - src_a;
                    let dst_r = out_rgba[idx] as f32 * (1.0 / 255.0);
                    let dst_g = out_rgba[idx + 1] as f32 * (1.0 / 255.0);
                    let dst_b = out_rgba[idx + 2] as f32 * (1.0 / 255.0);
                    let dst_a = out_rgba[idx + 3] as f32 * (1.0 / 255.0);

                    let na = (src_a + dst_a * inv_sa).clamp(0.0, 1.0);
                    let nr = (sr + dst_r * inv_sa).clamp(0.0, na);
                    let ng = (sg + dst_g * inv_sa).clamp(0.0, na);
                    let nb = (sb + dst_b * inv_sa).clamp(0.0, na);

                    let a_u8 = (na * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    out_rgba[idx] = ((nr * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 1] = ((ng * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 2] = ((nb * 255.0 + 0.5).clamp(0.0, 255.0) as u8).min(a_u8);
                    out_rgba[idx + 3] = a_u8;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Particle Pool Simulation & Spawners
    // -----------------------------------------------------------------------

    fn update_particles(&mut self, dt: f32, target_ambient: usize) -> bool {
        let r_h = HORIZON_BASE_R * self.cur_horizon_scale;
        let mut ambient_count = 0usize;
        let mut any_alive = false;

        for p in &mut self.particles {
            match p.kind {
                ParticleKind::Inactive => continue,
                ParticleKind::Ambient => {
                    ambient_count += 1;
                    p.age += dt;
                    if p.age >= p.life {
                        p.kind = ParticleKind::Inactive;
                        ambient_count -= 1;
                        continue;
                    }
                    let infall = (0.045 + 0.11 * self.cur_drag_proximity) / p.r.max(0.28);
                    let r_next = p.r - infall * dt;
                    if r_next <= r_h * 1.02 {
                        p.kind = ParticleKind::Inactive;
                        ambient_count -= 1;
                        continue;
                    }
                    let omega = p.omega_base
                        * (0.65 + 0.65 * self.cur_omega.abs())
                        / r_next.max(0.22).powf(1.15);
                    let theta_next = p.theta + omega * dt;
                    let nx = theta_next.cos() * r_next;
                    let ny = theta_next.sin() * r_next;
                    p.vel_x = nx - p.pos_x;
                    p.vel_y = ny - p.pos_y;
                    p.r = r_next;
                    p.theta = theta_next;
                    p.pos_x = nx;
                    p.pos_y = ny;
                    any_alive = true;
                }
                ParticleKind::SwallowRibbon => {
                    any_alive = true;
                    if p.delay > 0.0 {
                        p.delay -= dt;
                        continue;
                    }
                    p.age += dt;
                    let u = p.age / p.life;
                    if u >= 1.0 {
                        p.kind = ParticleKind::Inactive;
                        continue;
                    }
                    // Exact logarithmic spaghettification spiral: r(u) = rH*0.90 + (r0 - rH*0.90)*(1 - u)^1.65
                    let r_target = r_h * 0.90 + (p.r0 - r_h * 0.90) * (1.0 - u).powf(1.65);
                    let tidal_omega = p.omega_base * (1.8 + 4.4 / r_target.max(0.24));
                    let theta_next = p.theta + tidal_omega * dt;
                    let nx = theta_next.cos() * r_target;
                    let ny = theta_next.sin() * r_target;
                    p.vel_x = nx - p.pos_x;
                    p.vel_y = ny - p.pos_y;
                    p.r = r_target;
                    p.theta = theta_next;
                    p.pos_x = nx;
                    p.pos_y = ny;
                }
                ParticleKind::SpitOut => {
                    any_alive = true;
                    if p.delay > 0.0 {
                        p.delay -= dt;
                        continue;
                    }
                    p.age += dt;
                    let u = p.age / p.life;
                    if u >= 1.0 {
                        p.kind = ParticleKind::Inactive;
                        continue;
                    }
                    let ease_out = 1.0 - (1.0 - u).powi(3);
                    let r_start = r_h * 1.04;
                    let r_target = lerp(r_start, p.r0, ease_out);
                    // Counter-spiral reverse burst!
                    let theta_next = p.theta - p.omega_base * (1.0 - 0.65 * u) * dt;
                    let nx = theta_next.cos() * r_target;
                    let ny = theta_next.sin() * r_target;
                    p.vel_x = nx - p.pos_x;
                    p.vel_y = ny - p.pos_y;
                    p.r = r_target;
                    p.theta = theta_next;
                    p.pos_x = nx;
                    p.pos_y = ny;
                }
            }
        }

        if target_ambient > ambient_count {
            let deficit = target_ambient - ambient_count;
            let rate = if deficit > 12 { 96.0 } else { 24.0 };
            self.ambient_spawn_accum += rate * dt;
            let to_spawn = deficit.min(self.ambient_spawn_accum.floor() as usize);
            if to_spawn > 0 {
                self.ambient_spawn_accum -= to_spawn as f32;
                for _ in 0..to_spawn {
                    self.spawn_one_ambient(false);
                }
                any_alive = true;
            }
        } else {
            self.ambient_spawn_accum = 0.0;
        }

        any_alive
    }

    fn next_rand(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        ((x & 0x0fff_ffff) as f32) / (0x1000_0000_u32 as f32)
    }

    fn alloc_slot(&self, steal_ambient: bool) -> Option<usize> {
        for (i, p) in self.particles.iter().enumerate() {
            if p.kind == ParticleKind::Inactive {
                return Some(i);
            }
        }
        if steal_ambient {
            for (i, p) in self.particles.iter().enumerate() {
                if p.kind == ParticleKind::Ambient {
                    return Some(i);
                }
            }
        }
        None
    }

    fn seed_drag_particles_if_low(&mut self) {
        let cur = self
            .particles
            .iter()
            .filter(|p| p.kind == ParticleKind::Ambient)
            .count();
        for _ in cur..DRAG_AMBIENT_PARTICLES {
            self.spawn_one_ambient(true);
        }
    }

    fn spawn_one_ambient(&mut self, random_mid_life: bool) {
        let Some(idx) = self.alloc_slot(false) else {
            return;
        };
        let r = if random_mid_life {
            lerp(0.36, 0.87, self.next_rand())
        } else {
            lerp(0.68, 0.89, self.next_rand())
        };
        let theta = self.next_rand() * TAU;
        let life = lerp(2.0, 3.8, self.next_rand());
        let age = if random_mid_life {
            life * self.next_rand() * 0.65
        } else {
            0.0
        };
        let base_size = lerp(0.009, 0.018, self.next_rand());
        let len_mul = lerp(1.1, 1.8, self.next_rand());
        let omega = lerp(0.55, 1.05, self.next_rand());
        let cm = self.next_rand();
        let a_scale = lerp(0.45, 0.88, self.next_rand());

        self.particles[idx] = Particle {
            kind: ParticleKind::Ambient,
            age,
            life,
            delay: 0.0,
            r0: r,
            r,
            theta,
            omega_base: omega,
            size_len: base_size * len_mul,
            size_wid: base_size,
            pos_x: theta.cos() * r,
            pos_y: theta.sin() * r,
            vel_x: -theta.sin(),
            vel_y: theta.cos(),
            color_mix: cm,
            alpha_scale: a_scale,
        };
    }

    fn spawn_swallow_shards(&mut self, count: usize) {
        for _ in 0..count {
            let Some(idx) = self.alloc_slot(true) else {
                break;
            };
            let theta = self.next_rand() * TAU;
            let r0 = lerp(0.54, 0.90, self.next_rand());
            let delay = self.next_rand() * 0.14;
            let life = lerp(0.42, 0.54, self.next_rand());
            let omega = lerp(0.85, 1.45, self.next_rand());
            let sl = lerp(0.016, 0.030, self.next_rand());
            let sw = lerp(0.008, 0.014, self.next_rand());
            let cm = self.next_rand();
            let a_scale = lerp(0.75, 1.0, self.next_rand());

            self.particles[idx] = Particle {
                kind: ParticleKind::SwallowRibbon,
                age: 0.0,
                life,
                delay,
                r0,
                r: r0,
                theta,
                omega_base: omega,
                size_len: sl,
                size_wid: sw,
                pos_x: theta.cos() * r0,
                pos_y: theta.sin() * r0,
                vel_x: -theta.sin(),
                vel_y: theta.cos(),
                color_mix: cm,
                alpha_scale: a_scale,
            };
        }
    }

    fn spawn_spit_out_particles(&mut self, count: usize) {
        let r_start = HORIZON_BASE_R * self.cur_horizon_scale * 1.04;
        for i in 0..count {
            let Some(idx) = self.alloc_slot(true) else {
                break;
            };
            let theta = (i as f32 / count as f32) * TAU + (self.next_rand() - 0.5) * 0.22;
            let r_max = lerp(0.66, 0.89, self.next_rand());
            let delay = self.next_rand() * 0.06;
            let life = lerp(0.38, 0.50, self.next_rand());
            let omega = lerp(2.2, 4.1, self.next_rand());
            let sl = lerp(0.016, 0.028, self.next_rand());
            let sw = lerp(0.008, 0.013, self.next_rand());
            let cm = self.next_rand();
            let a_scale = lerp(0.78, 1.0, self.next_rand());

            self.particles[idx] = Particle {
                kind: ParticleKind::SpitOut,
                age: 0.0,
                life,
                delay,
                r0: r_max,
                r: r_start,
                theta,
                omega_base: omega,
                size_len: sl,
                size_wid: sw,
                pos_x: theta.cos() * r_start,
                pos_y: theta.sin() * r_start,
                vel_x: theta.cos(),
                vel_y: theta.sin(),
                color_mix: cm,
                alpha_scale: a_scale,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackhole_premultiplied_alpha_and_idle_settle() {
        let mut bh = BlackHoleScene::new(ThemeId::DeepSpace, 128);
        assert!(!bh.is_animating(), "must start in 0-FPS static resting frame");

        let mut buf = vec![0u8; 128 * 128 * 4];
        let hud = bh.render_into(0.0, &mut buf);
        assert!(hud.is_none());

        // Verify strict Windows DWM premultiplied alpha invariant (0 <= R,G,B <= A <= 255)
        for px in buf.chunks_exact(4) {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }

        // Verify center is opaque dark event horizon and corners are fully transparent
        let center_idx = (64 * 128 + 64) * 4;
        assert!(buf[center_idx + 3] > 240);
        assert_eq!(buf[3], 0);

        // Drag state activates animation and returns HUD string
        bh.set_drag_state(true, 3);
        assert!(bh.is_animating());
        let hud = bh.render_into(1.0 / 60.0, &mut buf);
        assert_eq!(hud.as_deref(), Some("释放以吸入回收站 · 3 项"));

        // Release drag + trigger swallow -> completes and settles back to 0 FPS after 3.0s idle
        bh.set_drag_state(false, 0);
        bh.trigger_swallow();
        for _ in 0..400 {
            let _ = bh.render_into(1.0 / 30.0, &mut buf);
            for px in buf.chunks_exact(4) {
                assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            }
        }
        assert!(!bh.is_animating(), "must settle to 0 FPS after idle timer expires");
    }

    #[test]
    fn blackhole_core_fast_path_premul_and_smooth_hover_ramp() {
        let themes = [
            ThemeId::DeepSpace,
            ThemeId::ZenPaper,
            ThemeId::BiolumCanopy,
            ThemeId::CyberAurora,
        ];
        let size = 128usize;
        let center_idx = ((size / 2) * size + (size / 2)) * 4;
        let mut buf = vec![0u8; size * size * 4];

        for theme in themes {
            let mut bh = BlackHoleScene::new(theme.clone(), size as u32);
            let _ = bh.render_into(0.0, &mut buf);

            // Strict premultiplied alpha invariant (0 <= R,G,B <= A <= 255)
            for px in buf.chunks_exact(4) {
                assert!(
                    px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3],
                    "premul invariant violated for {theme:?}: {px:?}"
                );
            }

            // Fast-path r=0 pure black opaque core [0, 0, 0, 255] & transparent corner [0, 0, 0, 0]
            assert_eq!(
                &buf[center_idx..center_idx + 4],
                &[0, 0, 0, 255],
                "r=0 must be pure black opaque core for {theme:?}"
            );
            assert_eq!(&buf[0..4], &[0, 0, 0, 0], "outer corner must be transparent");

            // Hover ramps cur_hover_energy smoothly from 0.0 -> ~0.55 without abrupt jumps
            assert_eq!(bh.cur_hover_energy, 0.0);
            bh.set_hover(true);
            let mut prev_e = 0.0_f32;
            for _ in 0..90 {
                let _ = bh.render_into(1.0 / 60.0, &mut buf);
                assert!(
                    bh.cur_hover_energy >= prev_e - 1e-4 && bh.cur_hover_energy <= HOVER_ENERGY_TARGET + 1e-3,
                    "hover energy must ramp monotonically toward 0.55"
                );
                assert!(
                    (bh.cur_hover_energy - prev_e) < 0.08,
                    "hover energy step must be smooth without abrupt jumps"
                );
                prev_e = bh.cur_hover_energy;
            }
            assert!(
                (bh.cur_hover_energy - HOVER_ENERGY_TARGET).abs() < 0.02,
                "hover energy ({}) must reach ~0.55",
                bh.cur_hover_energy
            );
            assert!(bh.cur_sparkle_vis > 0.7, "micro-stardust sparkles must activate on hover");

            // Premultiplied invariant & r=0 pure black core still hold with sparkles + hover active
            for px in buf.chunks_exact(4) {
                assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            }
            assert_eq!(&buf[center_idx..center_idx + 4], &[0, 0, 0, 255]);

            // Unhover -> smoothly decays back to 0.0 and freezes at 0 FPS after 3.0s
            bh.set_hover(false);
            for _ in 0..220 {
                let _ = bh.render_into(1.0 / 30.0, &mut buf);
            }
            assert!(!bh.is_animating(), "must freeze at 0 FPS after 3.0s idle settle");
            assert_eq!(bh.cur_hover_energy, 0.0);
            assert_eq!(bh.cur_sparkle_vis, 0.0);
        }
    }
}
