//! Exact safe-Rust port of v0.16's particle system (`FXparticleSystem.h` and `FXparticleSystem.cpp`).
//!
//! Original C++ by DedeHai (Damian Schneider) 2013-2024.
//! Supports both [`ParticleSystem2D`] and [`ParticleSystem1D`] with:
//! - Fixed-point subpixel physics (`PS_P_RADIUS=64` in 2D, `PS_P_RADIUS_1D=32` in 1D)
//! - X-binned particle-particle collisions with variable mass ratios & sticky soft collisions
//! - Wall bounce with hardness and roughness, wrapping, and out-of-bounds killing
//! - Global and per-particle forces, angular forces, gravity, friction, and point attractors
//! - Spray, flame, and angle emitters (circular rejection sampling for `var > 5`)
//! - Advanced per-particle size control (grow, shrink, pulsate, wobble, asymmetry)
//! - Gamma-linearized 1px, bilinear 2x2 / 2px, and elliptical / gradient large-particle rendering
//! - Motion blur, smear blur, and fire update mode
//! - Zero `unsafe`, zero raw pointers, and zero per-frame heap allocations.

use crate::color::Palette;
use crate::fx_runtime::{
    SegFxCtx, color_add, cos16_t, fast_color_scale, gamma8, gamma8inv, hsv2rgb_spectrum,
    next_hw_rand, rgb2hsv, rgb32, sin16_t,
};

// ============================================================================
// Shared Constants (ESP32 defaults from v0.16 FXparticleSystem.h)
// ============================================================================

/// Maximum particle speed in subpixels/frame (kept below 127 to prevent collision overflows).
pub const PS_P_MAXSPEED: i32 = 120;
/// Maximum idle time in frames before memory deallocation in FX.
pub const MAX_MEMIDLE: u32 = 10;

// 2D defaults & fixed-point dimensions
pub const MAXPARTICLES_2D: usize = 2048;
pub const MAXSOURCES_2D: usize = 128;
pub const SOURCEREDUCTIONFACTOR: usize = 4;

pub const PS_P_RADIUS: i32 = 64;
pub const PS_P_HALFRADIUS: i32 = PS_P_RADIUS >> 1;
pub const PS_P_RADIUS_SHIFT: u32 = 6;
pub const PS_P_SURFACE: u32 = 12;
pub const PS_P_MINHARDRADIUS: u32 = 64;
pub const PS_P_MINSURFACEHARDNESS: i32 = 128;

// 1D defaults & fixed-point dimensions
pub const MAXPARTICLES_1D: usize = 2600;
pub const MAXSOURCES_1D: usize = 64;

pub const PS_P_RADIUS_1D: i32 = 32;
pub const PS_P_HALFRADIUS_1D: i32 = PS_P_RADIUS_1D >> 1;
pub const PS_P_RADIUS_SHIFT_1D: u32 = 5;
pub const PS_P_SURFACE_1D: u32 = 5;
pub const PS_P_MINHARDRADIUS_1D: u32 = 32;
pub const PS_P_MINSURFACEHARDNESS_1D: i32 = 120;

// ============================================================================
// Borrow-checker-friendly rendering & RNG environment
// ============================================================================

/// Temporary view over segment framebuffer, RNG, palette, and frame metadata passed into
/// particle system update/render methods so `ctx.state.ps2d` / `ctx.state.ps1d` can be taken
/// out of `SegFxState` and updated with zero borrow conflicts.
pub struct PsEnv<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    pub is_2d: bool,
    pub rng: &'a mut u64,
    pub call: u32,
    pub palette_id: usize,
    pub palette: &'a Palette,
    pub colors: [u32; 3],
    pub palette_blend: u8,
}

impl<'a> PsEnv<'a> {
    #[inline]
    pub fn from_ctx(ctx: &'a mut SegFxCtx<'_>) -> Self {
        Self {
            pixels: &mut ctx.state.pixels,
            width: ctx.width,
            height: ctx.height,
            is_2d: ctx.is_2d,
            rng: &mut ctx.state.rng,
            call: ctx.state.call,
            palette_id: ctx.palette_id,
            palette: ctx.palette,
            colors: ctx.colors,
            palette_blend: ctx.palette_blend,
        }
    }

    #[inline(always)]
    pub fn color_from_palette(&self, index: u8, _nowrap: bool) -> u32 {
        let rgb = self.palette.sample(index);
        rgb32(rgb[0], rgb[1], rgb[2])
    }
}

// ============================================================================
// Shared Utility Functions
// ============================================================================

#[inline(always)]
pub fn limit_speed(speed: i32) -> i8 {
    speed.clamp(-PS_P_MAXSPEED, PS_P_MAXSPEED) as i8
}

#[inline(always)]
fn ps_rand16(rng: &mut u64) -> u16 {
    next_hw_rand(rng) as u16
}

#[inline(always)]
fn ps_rand16_lim(rng: &mut u64, lim: u16) -> u16 {
    (((ps_rand16(rng) as u32) * (lim as u32)) >> 16) as u16
}

#[inline(always)]
fn ps_rand16_range(rng: &mut u64, min: u16, lim: u16) -> u16 {
    if lim <= min {
        return min;
    }
    let delta = lim - min;
    ps_rand16_lim(rng, delta).wrapping_add(min)
}

/// Exact port of `calcForce_dv` from `FXparticleSystem.cpp`.
/// `force` is in 3.4 fixed-point notation (`+/-127`).
#[inline]
fn calc_force_dv(force: i8, counter: &mut u8) -> i32 {
    if force == 0 {
        return 0;
    }
    let force_abs = (force as i32).abs();
    let mut dv = 0i32;
    if force_abs < 16 {
        *counter = counter.wrapping_add(force_abs as u8);
        if *counter > 15 {
            *counter = counter.wrapping_sub(16);
            dv = if force < 0 { -1 } else { 1 };
        }
    } else {
        dv = (force as i32) / 16;
    }
    dv
}

/// Exact port of `checkBoundsAndWrap` from `FXparticleSystem.cpp`.
/// Returns `false` if out of bounds by more than `particleradius`.
#[inline]
fn wrapped_delta(d: i32, span: i32) -> i32 {
    if span <= 1 {
        return d;
    }
    let m = d.rem_euclid(span);
    if m > (span >> 1) { m - span } else { m }
}

#[inline]
fn in_bin_wrapped(pos: i32, bin_start: i32, bin_end: i32, span: i32, wrap: bool) -> bool {
    if pos >= bin_start && pos <= bin_end {
        return true;
    }
    if wrap && span > 0 {
        if bin_start < 0
            && pos >= bin_start.saturating_add(span)
            && pos <= bin_end.saturating_add(span)
        {
            return true;
        }
        if bin_end >= span
            && pos >= bin_start.saturating_sub(span)
            && pos <= bin_end.saturating_sub(span)
        {
            return true;
        }
    }
    false
}

fn check_bounds_and_wrap(position: &mut i32, max: i32, particleradius: i32, wrap: bool) -> bool {
    if max < 0 {
        return false;
    }
    if *position < 0 || *position > max {
        if wrap {
            let span = max.saturating_add(1).max(1);
            let mut p = *position % span;
            if p < 0 {
                p += span;
            }
            *position = p;
        } else if *position < -particleradius || *position > max.saturating_add(particleradius) {
            return false;
        }
    }
    true
}

/// Fast RGB color addition ignoring the white channel with scaling of `c2` and
/// brightness-preserving scale-down on channel overflow.
/// Exact port of `fast_color_scaleAdd` from `FXparticleSystem.cpp`.
#[inline(always)]
pub fn fast_color_scale_add_ps(c1: u32, c2: u32, scale: u8) -> u32 {
    const MASK_RB: u32 = 0x00FF_00FF;
    const MASK_G: u32 = 0x0000_FF00;

    let s = scale as u32;
    let mut rb = ((c2 & MASK_RB).wrapping_mul(s) >> 8) & MASK_RB;
    let mut g = ((c2 & MASK_G).wrapping_mul(s) >> 8) & MASK_G;

    rb = (c1 & MASK_RB).wrapping_add(rb);
    g = (c1 & MASK_G).wrapping_add(g);

    if ((rb | (g >> 8)) & 0x0100_0100) != 0 {
        g >>= 8;
        let r = rb >> 16;
        let b = rb & 0xFFFF;
        let max_val = r.max(b).max(g).max(1);
        let scale_factor = (255u32 << 8) / max_val;
        rb = (rb.wrapping_mul(scale_factor) >> 8) & MASK_RB;
        g = g.wrapping_mul(scale_factor) & MASK_G;
    }
    rb | g
}

/// Distance-based brightness for ellipse rendering; returns `0..=255`.
/// Exact port of `calculateEllipseBrightness` from `FXparticleSystem.h`.
#[inline(always)]
pub fn calculate_ellipse_brightness(
    dx: i32,
    dy: i32,
    rxsq: u32,
    rysq: u32,
    max_brightness: u8,
) -> u8 {
    let dx_sq = (dx as i64 * dx as i64) as u64;
    let dy_sq = (dy as i64 * dy as i64) as u64;
    let rx = (rxsq as u64).max(1);
    let ry = (rysq as u64).max(1);
    let dist_sq = ((dx_sq << 8) / rx).saturating_add((dy_sq << 8) / ry);
    if dist_sq >= 256 {
        return 0;
    }
    let falloff = 256 - dist_sq;
    (((max_brightness as u64) * falloff) >> 8) as u8
}

/// Exact port of `Segment::blur` for raw 1D pixel slices.
fn blur_1d_slice(pixels: &mut [u32], blur_amount: u8, smear: bool) {
    if blur_amount == 0 || pixels.is_empty() {
        return;
    }
    let keep = if smear { 255 } else { 255 - blur_amount };
    let seep = blur_amount >> 1;
    let cur0 = pixels[0];
    let mut carryover = fast_color_scale(cur0, seep);
    pixels[0] = fast_color_scale(cur0, keep);
    for i in 1..pixels.len() {
        let cur = pixels[i];
        let part = fast_color_scale(cur, seep);
        let new_cur = color_add(fast_color_scale(cur, keep), carryover, false);
        pixels[i - 1] = color_add(pixels[i - 1], part, false);
        pixels[i] = new_cur;
        carryover = part;
    }
}

/// Exact port of `Segment::blur2D` for raw 2D pixel slices.
fn blur_2d_slice(
    pixels: &mut [u32],
    cols: usize,
    rows: usize,
    row_stride: usize,
    blur_x: u8,
    blur_y: u8,
    smear: bool,
) {
    if cols == 0
        || rows == 0
        || row_stride < cols
        || pixels.len() < (rows - 1).saturating_mul(row_stride).saturating_add(cols)
    {
        return;
    }
    if blur_x != 0 && cols > 1 {
        let keepx = if smear { 255 } else { 255 - blur_x };
        let seepx = blur_x >> 1;
        for row in 0..rows {
            let base = row * row_stride;
            let cur0 = pixels[base];
            let mut carryover = fast_color_scale(cur0, seepx);
            pixels[base] = fast_color_scale(cur0, keepx);
            for x in 1..cols {
                let cur = pixels[base + x];
                let part = fast_color_scale(cur, seepx);
                let new_cur = color_add(fast_color_scale(cur, keepx), carryover, false);
                pixels[base + x - 1] = color_add(pixels[base + x - 1], part, false);
                pixels[base + x] = new_cur;
                carryover = part;
            }
        }
    }
    if blur_y != 0 && rows > 1 {
        let keepy = if smear { 255 } else { 255 - blur_y };
        let seepy = blur_y >> 1;
        for col in 0..cols {
            let cur0 = pixels[col];
            let mut carryover = fast_color_scale(cur0, seepy);
            pixels[col] = fast_color_scale(cur0, keepy);
            for y in 1..rows {
                let idx = y * row_stride + col;
                let prev = (y - 1) * row_stride + col;
                let cur = pixels[idx];
                let part = fast_color_scale(cur, seepy);
                let new_cur = color_add(fast_color_scale(cur, keepy), carryover, false);
                pixels[prev] = color_add(pixels[prev], part, false);
                pixels[idx] = new_cur;
                carryover = part;
            }
        }
    }
}

// ============================================================================
// 2D Particle System Types
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct PsSettings2D {
    pub wrap_x: bool,
    pub wrap_y: bool,
    pub bounce_x: bool,
    pub bounce_y: bool,
    pub kill_out_of_bounds: bool,
    pub use_gravity: bool,
    pub use_collisions: bool,
    pub color_by_age: bool,
}

impl PsSettings2D {
    #[inline]
    pub fn as_byte(&self) -> u8 {
        (self.wrap_x as u8)
            | ((self.wrap_y as u8) << 1)
            | ((self.bounce_x as u8) << 2)
            | ((self.bounce_y as u8) << 3)
            | ((self.kill_out_of_bounds as u8) << 4)
            | ((self.use_gravity as u8) << 5)
            | ((self.use_collisions as u8) << 6)
            | ((self.color_by_age as u8) << 7)
    }

    #[inline]
    pub fn from_byte(b: u8) -> Self {
        Self {
            wrap_x: (b & 0x01) != 0,
            wrap_y: (b & 0x02) != 0,
            bounce_x: (b & 0x04) != 0,
            bounce_y: (b & 0x08) != 0,
            kill_out_of_bounds: (b & 0x10) != 0,
            use_gravity: (b & 0x20) != 0,
            use_collisions: (b & 0x40) != 0,
            color_by_age: (b & 0x80) != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsParticle {
    pub x: i16,
    pub y: i16,
    pub ttl: u16,
    pub vx: i8,
    pub vy: i8,
    pub hue: u8,
    pub sat: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsParticleFlags {
    pub outofbounds: bool,
    pub collide: bool,
    pub perpetual: bool,
    pub custom1: bool,
    pub custom2: bool,
    pub custom3: bool,
    pub custom4: bool,
    pub custom5: bool,
}

impl PsParticleFlags {
    #[inline]
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn as_byte(&self) -> u8 {
        (self.outofbounds as u8)
            | ((self.collide as u8) << 1)
            | ((self.perpetual as u8) << 2)
            | ((self.custom1 as u8) << 3)
            | ((self.custom2 as u8) << 4)
            | ((self.custom3 as u8) << 5)
            | ((self.custom4 as u8) << 6)
            | ((self.custom5 as u8) << 7)
    }

    #[inline]
    pub fn from_byte(b: u8) -> Self {
        Self {
            outofbounds: (b & 0x01) != 0,
            collide: (b & 0x02) != 0,
            perpetual: (b & 0x04) != 0,
            custom1: (b & 0x08) != 0,
            custom2: (b & 0x10) != 0,
            custom3: (b & 0x20) != 0,
            custom4: (b & 0x40) != 0,
            custom5: (b & 0x80) != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsAdvancedParticle {
    pub size: u8,
    pub forcecounter: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsSizeControl {
    pub asymmetry: u8,
    pub asymdir: u8,
    pub maxsize: u8,
    pub minsize: u8,
    pub sizecounter: u8,   // 4-bit (0..=15)
    pub wobblecounter: u8, // 4-bit (0..=15)
    pub growspeed: u8,     // 4-bit (0..=15)
    pub shrinkspeed: u8,   // 4-bit (0..=15)
    pub wobblespeed: u8,   // 4-bit (0..=15)
    pub grow: bool,
    pub shrink: bool,
    pub pulsate: bool,
    pub wobble: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsSource {
    pub min_life: u16,
    pub max_life: u16,
    pub source: PsParticle,
    pub source_flags: PsParticleFlags,
    pub var: i8,
    pub vx: i8,
    pub vy: i8,
    pub size: u8,
}

// ============================================================================
// 2D Particle System
// ============================================================================

pub struct ParticleSystem2D {
    pub particles: Vec<PsParticle>,
    pub particle_flags: Vec<PsParticleFlags>,
    pub sources: Vec<PsSource>,
    pub adv_part_props: Option<Vec<PsAdvancedParticle>>,
    pub adv_part_size: Option<Vec<PsSizeControl>>,
    pub max_x: i32,
    pub max_y: i32,
    pub max_x_pixel: i32,
    pub max_y_pixel: i32,
    pub num_sources: usize,
    pub used_particles: usize,
    pub per_particle_size: bool,
    pub num_particles: usize,
    pub settings: PsSettings2D,
    pub emit_index: usize,
    pub collision_hardness: i32,
    pub wall_hardness: u32,
    pub wall_roughness: u32,
    pub particle_hard_radius: u32,
    pub collision_start_idx: u16,
    pub fire_intensity: u8,
    pub forcecounter: u8,
    pub gforcecounter: u8,
    pub gforce: i8,
    pub particlesize: u8,
    pub motion_blur: u8,
    pub smear_blur: u8,
    bin_indices: Vec<u16>,
}

impl ParticleSystem2D {
    pub fn new(
        width: usize,
        height: usize,
        number_of_particles: usize,
        number_of_sources: usize,
        is_advanced: bool,
        size_control: bool,
    ) -> Self {
        let num_particles = number_of_particles.clamp(1, u16::MAX as usize);
        let num_sources = number_of_sources.max(1);
        let adv = is_advanced || size_control;

        let mut particles = vec![PsParticle::default(); num_particles];
        for p in &mut particles {
            p.sat = 255;
        }
        let particle_flags = vec![PsParticleFlags::default(); num_particles];

        let mut sources = vec![PsSource::default(); num_sources];
        for s in &mut sources {
            s.source.sat = 255;
            s.source.ttl = 1;
            s.source_flags.clear();
        }

        let adv_part_props = if adv {
            Some(vec![PsAdvancedParticle::default(); num_particles])
        } else {
            None
        };
        let adv_part_size = if size_control {
            Some(vec![PsSizeControl::default(); num_particles])
        } else {
            None
        };

        let mut ps = Self {
            particles,
            particle_flags,
            sources,
            adv_part_props,
            adv_part_size,
            max_x: 0,
            max_y: 0,
            max_x_pixel: 0,
            max_y_pixel: 0,
            num_sources,
            used_particles: num_particles,
            per_particle_size: false,
            num_particles,
            settings: PsSettings2D::default(),
            emit_index: 0,
            collision_hardness: 256,
            wall_hardness: 255,
            wall_roughness: 0,
            particle_hard_radius: PS_P_MINHARDRADIUS,
            collision_start_idx: 0,
            fire_intensity: 0,
            forcecounter: 0,
            gforcecounter: 0,
            gforce: 0,
            particlesize: 1,
            motion_blur: 0,
            smear_blur: 0,
            bin_indices: Vec::with_capacity(((num_particles + 1) / 2).max(50)),
        };

        ps.set_matrix_size(width, height);
        ps.set_wall_hardness(255);
        ps.set_wall_roughness(0);
        ps.set_gravity(0);
        ps.set_particle_size(1);
        ps.per_particle_size = adv;
        ps
    }

    pub fn update_system(&mut self, width: usize, height: usize) {
        self.set_matrix_size(width, height);
    }

    pub fn update(&mut self, env: &mut PsEnv<'_>) {
        if self.settings.use_gravity {
            self.apply_gravity_all();
        }

        let used = self.used_particles.min(self.particles.len());
        if let (Some(adv_props), Some(adv_size)) =
            (self.adv_part_props.as_mut(), self.adv_part_size.as_mut())
        {
            let count = used.min(adv_props.len()).min(adv_size.len());
            for i in 0..count {
                if !Self::update_size(&mut adv_props[i], &mut adv_size[i]) {
                    self.particles[i].ttl = 0;
                }
            }
        }

        if self.settings.use_collisions {
            self.handle_collisions(env.rng, env.call);
        }

        for i in 0..used {
            let mut part = self.particles[i];
            let mut flags = self.particle_flags[i];
            let mut adv = self.adv_part_props.as_ref().and_then(|v| v.get(i).copied());
            self.particle_move_update(&mut part, &mut flags, None, adv.as_mut(), env.rng);
            self.particles[i] = part;
            self.particle_flags[i] = flags;
            if let (Some(adv_val), Some(adv_vec)) = (adv, self.adv_part_props.as_mut()) {
                if i < adv_vec.len() {
                    adv_vec[i] = adv_val;
                }
            }
        }

        self.render(env);
    }

    pub fn update_fire(&mut self, intensity: u8, env: &mut PsEnv<'_>) {
        self.fire_particle_update();
        self.fire_intensity = if intensity > 0 { intensity } else { 1 };
        self.render(env);
    }

    pub fn set_used_particles(&mut self, percentage: u8) {
        self.used_particles = ((self.num_particles * (percentage as usize + 1)) >> 8)
            .max(1)
            .min(self.particles.len().max(1));
    }

    pub fn set_wall_hardness(&mut self, hardness: u8) {
        self.wall_hardness = hardness as u32;
    }

    pub fn set_wall_roughness(&mut self, roughness: u8) {
        self.wall_roughness = roughness as u32;
    }

    pub fn set_collision_hardness(&mut self, hardness: u8) {
        self.collision_hardness = hardness as i32 + 1;
    }

    pub fn set_matrix_size(&mut self, width: usize, height: usize) {
        let w = width.clamp(1, 511) as i32;
        let h = height.clamp(1, 511) as i32;
        self.max_x_pixel = w - 1;
        self.max_y_pixel = h - 1;
        self.max_x = (w.saturating_mul(PS_P_RADIUS) - 1).min(i16::MAX as i32);
        self.max_y = (h.saturating_mul(PS_P_RADIUS) - 1).min(i16::MAX as i32);
    }

    pub fn set_wrap_x(&mut self, enable: bool) {
        self.settings.wrap_x = enable;
    }

    pub fn set_wrap_y(&mut self, enable: bool) {
        self.settings.wrap_y = enable;
    }

    pub fn set_bounce_x(&mut self, enable: bool) {
        self.settings.bounce_x = enable;
    }

    pub fn set_bounce_y(&mut self, enable: bool) {
        self.settings.bounce_y = enable;
    }

    pub fn set_kill_out_of_bounds(&mut self, enable: bool) {
        self.settings.kill_out_of_bounds = enable;
    }

    pub fn set_saturation(&mut self, sat: u8) {
        for p in &mut self.particles {
            p.sat = sat;
        }
    }

    pub fn set_color_by_age(&mut self, enable: bool) {
        self.settings.color_by_age = enable;
    }

    pub fn set_motion_blur(&mut self, blur_amount: u8) {
        self.motion_blur = blur_amount;
    }

    pub fn set_smear_blur(&mut self, blur_amount: u8) {
        self.smear_blur = blur_amount;
    }

    pub fn set_particle_size(&mut self, size: u8) {
        self.particlesize = size;
        self.particle_hard_radius = PS_P_MINHARDRADIUS;
        self.per_particle_size = false;
        if self.particlesize > 1 {
            self.particle_hard_radius =
                PS_P_MINHARDRADIUS + (((self.particlesize as u32) * 52) >> 6);
        } else if self.particlesize == 0 {
            self.particle_hard_radius = PS_P_MINHARDRADIUS >> 1;
        }
    }

    pub fn set_gravity(&mut self, force: i8) {
        if force != 0 {
            self.gforce = force;
            self.settings.use_gravity = true;
        } else {
            self.gforce = 0;
            self.settings.use_gravity = false;
        }
    }

    pub fn enable_particle_collisions(&mut self, enable: bool, hardness: u8) {
        self.settings.use_collisions = enable;
        self.collision_hardness = hardness as i32 + 1;
    }

    /// Emits one particle with speed variation; returns index of emitted particle or `-1`.
    pub fn spray_emit(&mut self, emitter: PsSource, rng: &mut u64) -> i32 {
        let used = self.used_particles.min(self.particles.len());
        if used == 0 {
            return -1;
        }
        for _ in 0..used {
            self.emit_index += 1;
            if self.emit_index >= used {
                self.emit_index = 0;
            }
            let idx = self.emit_index;
            if self.particles[idx].ttl == 0 {
                let var = (emitter.var as i32).max(0);
                let var2 = (var << 1).min(u16::MAX as i32) as u16;
                let mut dx = ps_rand16_lim(rng, var2) as i32 - var;
                let mut dy = ps_rand16_lim(rng, var2) as i32 - var;
                if var > 5 {
                    let r2 = var * var;
                    for _ in 0..64 {
                        if dx * dx + dy * dy <= r2 {
                            break;
                        }
                        dx = ps_rand16_lim(rng, var2) as i32 - var;
                        dy = ps_rand16_lim(rng, var2) as i32 - var;
                    }
                }
                self.particles[idx].vx = (emitter.vx as i32 + dx).clamp(-127, 127) as i8;
                self.particles[idx].vy = (emitter.vy as i32 + dy).clamp(-127, 127) as i8;
                self.particles[idx].x = emitter.source.x;
                self.particles[idx].y = emitter.source.y;
                self.particles[idx].hue = emitter.source.hue;
                self.particles[idx].sat = emitter.source.sat;
                self.particle_flags[idx].collide = emitter.source_flags.collide;
                self.particles[idx].ttl = ps_rand16_range(rng, emitter.min_life, emitter.max_life);
                if let Some(adv) = self.adv_part_props.as_mut() {
                    if idx < adv.len() {
                        adv[idx].size = emitter.size;
                    }
                }
                return idx as i32;
            }
        }
        -1
    }

    /// Spray emitter for flames (particle TTL depends on source TTL).
    pub fn flame_emit(&mut self, emitter: PsSource, rng: &mut u64) {
        let idx = self.spray_emit(emitter, rng);
        if idx >= 0 {
            let ui = idx as usize;
            self.particles[ui].ttl = self.particles[ui].ttl.saturating_add(emitter.source.ttl);
        }
    }

    /// Emits a particle at `angle` (`0..=65535` = 0..360 deg, 0 = +x) and `speed`.
    pub fn angle_emit(
        &mut self,
        emitter: &mut PsSource,
        angle: u16,
        speed: i32,
        rng: &mut u64,
    ) -> i32 {
        emitter.vx = (((cos16_t(angle) as i32).wrapping_mul(speed)) / 32600).clamp(-127, 127) as i8;
        emitter.vy = (((sin16_t(angle) as i32).wrapping_mul(speed)) / 32600).clamp(-127, 127) as i8;
        self.spray_emit(*emitter, rng)
    }

    pub fn particle_move_update(
        &mut self,
        part: &mut PsParticle,
        part_flags: &mut PsParticleFlags,
        options: Option<PsSettings2D>,
        advanced_properties: Option<&mut PsAdvancedParticle>,
        rng: &mut u64,
    ) {
        let opts = options.unwrap_or(self.settings);

        if part.ttl > 0 {
            if !part_flags.perpetual {
                part.ttl -= 1;
            }
            if opts.color_by_age {
                part.hue = part.ttl.min(255) as u8;
            }

            let mut render_radius = PS_P_HALFRADIUS - 1 + self.particlesize as i32;
            let mut new_x = part.x as i32 + part.vx as i32;
            let mut new_y = part.y as i32 + part.vy as i32;
            part_flags.outofbounds = false;

            let mut hard_radius = self.particle_hard_radius;
            if self.per_particle_size {
                if let Some(adv) = advanced_properties {
                    render_radius = PS_P_HALFRADIUS - 1 + adv.size as i32;
                    hard_radius = if adv.size > 0 {
                        PS_P_MINHARDRADIUS + (((adv.size as u32) * 52) >> 6)
                    } else {
                        PS_P_MINHARDRADIUS
                    };
                }
            }

            let hr = hard_radius as i32;
            let upward_grav = opts.use_gravity && self.gforce < 0;
            if opts.bounce_y {
                if hr.saturating_mul(2) >= self.max_y {
                    new_y = (self.max_y / 2).max(0);
                    part.vy = 0;
                } else {
                    let bounce_top = new_y < hr && part.vy < 0 && !upward_grav;
                    let bounce_bot = new_y > self.max_y - hr
                        && part.vy > 0
                        && (!opts.use_gravity || upward_grav);
                    if bounce_top || bounce_bot {
                        self.bounce(
                            &mut part.vy,
                            &mut part.vx,
                            &mut new_y,
                            self.max_y.max(0) as u32,
                            hard_radius,
                            rng,
                        );
                    }
                }
            }

            if !check_bounds_and_wrap(&mut new_y, self.max_y, render_radius, opts.wrap_y) {
                part_flags.outofbounds = true;
                let falling_out = (upward_grav && new_y > self.max_y) || (!upward_grav && new_y < 0);
                if opts.kill_out_of_bounds && (falling_out || !opts.use_gravity) {
                    part.ttl = 0;
                }
            }

            if part.ttl > 0 {
                if opts.bounce_x {
                    if hr.saturating_mul(2) >= self.max_x {
                        new_x = (self.max_x / 2).max(0);
                        part.vx = 0;
                    } else if (new_x < hr && part.vx < 0)
                        || (new_x > self.max_x - hr && part.vx > 0)
                    {
                        self.bounce(
                            &mut part.vx,
                            &mut part.vy,
                            &mut new_x,
                            self.max_x.max(0) as u32,
                            hard_radius,
                            rng,
                        );
                    }
                } else if !check_bounds_and_wrap(&mut new_x, self.max_x, render_radius, opts.wrap_x)
                {
                    part_flags.outofbounds = true;
                    if opts.kill_out_of_bounds {
                        part.ttl = 0;
                    }
                }
            }

            part.x = new_x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            part.y = new_y.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }

    fn fire_particle_update(&mut self) {
        let used = self.used_particles.min(self.particles.len());
        let span_x = self.max_x.saturating_add(1).max(1);
        for i in 0..used {
            if self.particles[i].ttl > 0 {
                self.particles[i].ttl -= 1;
                let new_y = self.particles[i].y as i32
                    + self.particles[i].vy as i32
                    + (self.particles[i].ttl as i32 >> 2);
                let mut new_x = self.particles[i].x as i32 + self.particles[i].vx as i32;
                self.particle_flags[i].outofbounds = false;
                if new_y < -PS_P_HALFRADIUS {
                    self.particle_flags[i].outofbounds = true;
                } else if new_y > self.max_y.saturating_add(PS_P_HALFRADIUS) {
                    self.particles[i].ttl = 0;
                } else {
                    if new_x < 0 || new_x > self.max_x {
                        if self.settings.wrap_x {
                            new_x %= span_x;
                            if new_x < 0 {
                                new_x += span_x;
                            }
                        } else if new_x < -PS_P_HALFRADIUS
                            || new_x > self.max_x.saturating_add(PS_P_HALFRADIUS)
                        {
                            self.particles[i].ttl = 0;
                        }
                    }
                    self.particles[i].x = new_x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                }
                self.particles[i].y = new_y.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            }
        }
    }

    fn update_size(advprops: &mut PsAdvancedParticle, advsize: &mut PsSizeControl) -> bool {
        let mut newsize = advprops.size as i32;
        let mut counter = (advsize.sizecounter & 0x0F) as u32;
        let mut increment: u32 = if advsize.grow {
            (advsize.growspeed & 0x0F) as u32
        } else if advsize.shrink {
            (advsize.shrinkspeed & 0x0F) as u32
        } else {
            0
        };

        if increment < 9 {
            counter += increment;
            if counter > 7 {
                counter -= 8;
                increment = 1;
            } else {
                increment = 0;
            }
            advsize.sizecounter = (counter & 0x0F) as u8;
        } else {
            increment = (increment - 8) << 1;
        }

        if advsize.grow {
            if newsize >= advsize.maxsize as i32 {
                advsize.grow = false;
                newsize = advsize.maxsize as i32;
                if advsize.pulsate {
                    advsize.shrink = true;
                }
            } else {
                newsize += increment as i32;
                if newsize >= advsize.maxsize as i32 {
                    advsize.grow = false;
                    newsize = advsize.maxsize as i32;
                    if advsize.pulsate {
                        advsize.shrink = true;
                    }
                }
            }
        } else if advsize.shrink {
            if newsize <= advsize.minsize as i32 {
                if advsize.minsize == 0 {
                    return false;
                }
                advsize.shrink = false;
                newsize = advsize.minsize as i32;
                if advsize.pulsate {
                    advsize.grow = true;
                }
            } else {
                newsize -= increment as i32;
                if newsize <= advsize.minsize as i32 {
                    if advsize.minsize == 0 {
                        return false;
                    }
                    advsize.shrink = false;
                    newsize = advsize.minsize as i32;
                    if advsize.pulsate {
                        advsize.grow = true;
                    }
                }
            }
        }

        advprops.size = newsize.clamp(0, 255) as u8;
        if advsize.wobble {
            advsize.asymdir = advsize.asymdir.wrapping_add(advsize.wobblespeed & 0x0F);
        }
        true
    }

    fn get_particle_xy_size(
        advprops: &PsAdvancedParticle,
        advsize: &PsSizeControl,
    ) -> (u32, u32) {
        let size = advprops.size as i32;
        let asymdir = advsize.asymdir as i32;
        let mut deviation = (((size as u32) * (advsize.asymmetry as u32) + 255) >> 8) as i32;
        if asymdir < 64 {
            deviation = (asymdir * deviation) >> 6;
        } else if asymdir < 192 {
            deviation = ((128 - asymdir) * deviation) >> 6;
        } else {
            deviation = ((asymdir - 255) * deviation) >> 6;
        }
        let xsize = (size - deviation).clamp(0, 255) as u32;
        let ysize = (size + deviation).clamp(0, 255) as u32;
        (xsize, ysize)
    }

    fn bounce(
        &self,
        incoming_speed: &mut i8,
        parallel_speed: &mut i8,
        position: &mut i32,
        max_position: u32,
        hard_radius: u32,
        rng: &mut u64,
    ) {
        let mut inc = -(*incoming_speed as i32);
        inc = (inc * self.wall_hardness as i32 + 128) >> 8;
        let hr = hard_radius as i32;
        let max_pos = max_position as i32;
        if hr.saturating_mul(2) >= max_pos {
            *position = (max_pos / 2).max(0);
        } else if *position < hr {
            *position = hr;
        } else {
            *position = (max_pos - hr).max(0);
        }
        if self.wall_roughness != 0 {
            let inc_abs = inc.abs();
            let total_speed = inc_abs + (*parallel_speed as i32).abs();
            let lim = (inc_abs << 1).min(u16::MAX as i32) as u16;
            let mut donate = ((ps_rand16_lim(rng, lim) as i32 - inc_abs)
                * self.wall_roughness as i32)
                / 255;
            *parallel_speed = limit_speed(*parallel_speed as i32 + donate);
            donate = (total_speed - (*parallel_speed as i32).abs()).clamp(0, 127);
            inc = if inc > 0 { donate } else { -donate };
        }
        *incoming_speed = inc.clamp(-127, 127) as i8;
    }

    pub fn apply_force_part(
        &self,
        part: &mut PsParticle,
        xforce: i8,
        yforce: i8,
        counter: &mut u8,
    ) {
        let mut xcounter = *counter & 0x0F;
        let mut ycounter = *counter >> 4;
        let dvx = calc_force_dv(xforce, &mut xcounter);
        let dvy = calc_force_dv(yforce, &mut ycounter);
        *counter = (xcounter & 0x0F) | ((ycounter << 4) & 0xF0);
        part.vx = limit_speed(part.vx as i32 + dvx);
        part.vy = limit_speed(part.vy as i32 + dvy);
    }

    pub fn apply_force_idx(&mut self, particle_index: usize, xforce: i8, yforce: i8) {
        if particle_index >= self.particles.len() {
            return;
        }
        let mut counter = match self.adv_part_props.as_ref().and_then(|v| v.get(particle_index)) {
            Some(adv) => adv.forcecounter,
            None => return,
        };
        let mut part = self.particles[particle_index];
        self.apply_force_part(&mut part, xforce, yforce, &mut counter);
        self.particles[particle_index] = part;
        if let Some(adv) = self.adv_part_props.as_mut() {
            if particle_index < adv.len() {
                adv[particle_index].forcecounter = counter;
            }
        }
    }

    pub fn apply_force_all(&mut self, xforce: i8, yforce: i8) {
        let used = self.used_particles.min(self.particles.len());
        if used == 0 {
            return;
        }
        let mut xcounter = self.forcecounter & 0x0F;
        let mut ycounter = self.forcecounter >> 4;
        let dvx = calc_force_dv(xforce, &mut xcounter);
        let dvy = calc_force_dv(yforce, &mut ycounter);
        self.forcecounter = (xcounter & 0x0F) | ((ycounter << 4) & 0xF0);
        if dvx == 0 && dvy == 0 {
            return;
        }
        for i in 0..used {
            self.particles[i].vx = limit_speed(self.particles[i].vx as i32 + dvx);
            self.particles[i].vy = limit_speed(self.particles[i].vy as i32 + dvy);
        }
    }

    pub fn apply_angle_force_part(
        &self,
        part: &mut PsParticle,
        force: i8,
        angle: u16,
        counter: &mut u8,
    ) {
        let xforce = (((force as i32) * cos16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        let yforce = (((force as i32) * sin16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        self.apply_force_part(part, xforce, yforce, counter);
    }

    pub fn apply_angle_force_idx(&mut self, particle_index: usize, force: i8, angle: u16) {
        if self.adv_part_props.is_none() || particle_index >= self.particles.len() {
            return;
        }
        let xforce = (((force as i32) * cos16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        let yforce = (((force as i32) * sin16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        self.apply_force_idx(particle_index, xforce, yforce);
    }

    pub fn apply_angle_force_all(&mut self, force: i8, angle: u16) {
        let xforce = (((force as i32) * cos16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        let yforce = (((force as i32) * sin16_t(angle) as i32) / 32767).clamp(-127, 127) as i8;
        self.apply_force_all(xforce, yforce);
    }

    fn apply_gravity_all(&mut self) {
        let dv = calc_force_dv(self.gforce, &mut self.gforcecounter);
        if dv == 0 {
            return;
        }
        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            self.particles[i].vy = limit_speed(self.particles[i].vy as i32 - dv);
        }
    }

    /// Applies system gravity to a single particle without advancing `gforcecounter`.
    pub fn apply_gravity_part(&self, part: &mut PsParticle) {
        if !self.settings.use_gravity {
            return;
        }
        let mut temp_counter = self.gforcecounter;
        let dv = calc_force_dv(self.gforce, &mut temp_counter);
        part.vy = limit_speed(part.vy as i32 - dv);
    }

    pub fn apply_friction_part(&self, part: &mut PsParticle, coefficient: i32) {
        let friction = 255 - coefficient;
        part.vx = ((part.vx as i32 * friction) / 255).clamp(-127, 127) as i8;
        part.vy = ((part.vy as i32 * friction) / 255).clamp(-127, 127) as i8;
    }

    pub fn apply_friction_all(&mut self, coefficient: i32) {
        let friction = 255 - coefficient;
        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            self.particles[i].vx =
                ((self.particles[i].vx as i32 * friction) / 255).clamp(-127, 127) as i8;
            self.particles[i].vy =
                ((self.particles[i].vy as i32 * friction) / 255).clamp(-127, 127) as i8;
        }
    }

    pub fn point_attractor(
        &mut self,
        particle_index: usize,
        attractor: PsParticle,
        strength: u8,
        swallow: bool,
    ) {
        if self.adv_part_props.is_none() || particle_index >= self.particles.len() {
            return;
        }
        let dx = attractor.x as i32 - self.particles[particle_index].x as i32;
        let dy = attractor.y as i32 - self.particles[particle_index].y as i32;
        let mut distance_squared = (dx as i64 * dx as i64) + (dy as i64 * dy as i64);
        if distance_squared < 8192 {
            if swallow {
                if self.particles[particle_index].ttl > 7 {
                    self.particles[particle_index].ttl -= 8;
                } else {
                    self.particles[particle_index].ttl = 0;
                    return;
                }
            }
            distance_squared = (2 * PS_P_RADIUS * PS_P_RADIUS) as i64;
        }

        let force = ((strength as i64) << 16) / distance_squared.max(1);
        let xforce = ((force * dx as i64) / 1024).clamp(-127, 127) as i8;
        let yforce = ((force * dy as i64) / 1024).clamp(-127, 127) as i8;
        self.apply_force_idx(particle_index, xforce, yforce);
    }

    fn render(&self, env: &mut PsEnv<'_>) {
        if env.width == 0 || env.height == 0 || env.pixels.is_empty() {
            return;
        }
        let stride = env.width;
        let max_rows = env.pixels.len() / stride;
        let total_rows = env.height.min(max_rows);
        let cols = (self.max_x_pixel + 1).min(env.width as i32).max(0) as usize;
        let rows = (self.max_y_pixel + 1).min(total_rows as i32).max(0) as usize;
        if cols == 0 || rows == 0 {
            return;
        }
        let clear_len = stride.saturating_mul(total_rows).min(env.pixels.len());

        if self.motion_blur != 0 {
            for px in &mut env.pixels[..clear_len] {
                *px = fast_color_scale(*px, self.motion_blur);
            }
        } else {
            env.pixels[..clear_len].fill(0);
        }

        let nowrap = self.settings.color_by_age;
        let used = self.used_particles.min(self.particles.len());

        for i in 0..used {
            let p = self.particles[i];
            if p.ttl == 0 || self.particle_flags[i].outofbounds {
                continue;
            }
            let (brightness, mut base_rgb) = if self.fire_intensity != 0 {
                let b = ((p.ttl as u32) * (3 + (self.fire_intensity as u32 >> 5)) + 5).min(255);
                (b as u8, env.color_from_palette(b as u8, true))
            } else {
                let b = ((p.ttl as u32) << 1).min(255) as u8;
                (b, env.color_from_palette(p.hue, nowrap))
            };
            if self.fire_intensity == 0 && p.sat < 255 {
                let (h, s, v) = rgb2hsv(base_rgb);
                base_rgb = hsv2rgb_spectrum(h, s.min(p.sat), v);
            }
            let gamma_bri = gamma8(brightness);
            self.render_particle(
                i,
                gamma_bri,
                base_rgb,
                self.settings.wrap_x,
                self.settings.wrap_y,
                env.pixels,
                cols as i32 - 1,
                rows as i32 - 1,
                stride,
            );
        }

        if self.smear_blur != 0 {
            blur_2d_slice(
                env.pixels,
                cols,
                rows,
                stride,
                self.smear_blur,
                self.smear_blur,
                true,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_particle(
        &self,
        particle_index: usize,
        brightness: u8,
        color: u32,
        wrap_x: bool,
        wrap_y: bool,
        pixels: &mut [u32],
        max_x_pixel: i32,
        max_y_pixel: i32,
        row_stride: usize,
    ) {
        let mut size = self.particlesize as u32;
        if self.per_particle_size {
            if let Some(adv) = self.adv_part_props.as_ref().and_then(|v| v.get(particle_index)) {
                size = 1 + adv.size as u32;
            }
        }

        if size == 0 {
            let x = (self.particles[particle_index].x as i32) >> PS_P_RADIUS_SHIFT;
            let y = (self.particles[particle_index].y as i32) >> PS_P_RADIUS_SHIFT;
            if x >= 0 && x <= max_x_pixel && y >= 0 && y <= max_y_pixel {
                let idx = x as usize + (max_y_pixel - y) as usize * row_stride;
                if idx < pixels.len() {
                    pixels[idx] = fast_color_scale_add_ps(pixels[idx], color, gamma8inv(brightness));
                }
            }
            return;
        }

        if size > 1 {
            self.render_large_particle(
                size,
                particle_index,
                brightness,
                color,
                wrap_x,
                wrap_y,
                pixels,
                max_x_pixel,
                max_y_pixel,
                row_stride,
            );
            return;
        }

        // size == 1: standard 2x2 bilinear interpolation
        let xoffset = self.particles[particle_index].x as i32 + PS_P_HALFRADIUS;
        let yoffset = self.particles[particle_index].y as i32 + PS_P_HALFRADIUS;
        let dx = xoffset & (PS_P_RADIUS - 1);
        let dy = yoffset & (PS_P_RADIUS - 1);
        let mut x = xoffset >> PS_P_RADIUS_SHIFT;
        let mut y = yoffset >> PS_P_RADIUS_SHIFT;

        let mut pix_x = [0i32; 4];
        let mut pix_y = [0i32; 4];
        let mut valid = [true; 4];
        pix_x[1] = x;
        pix_x[2] = x;
        pix_y[2] = y;
        pix_y[3] = y;
        x -= 1;
        y -= 1;
        pix_x[0] = x;
        pix_x[3] = x;
        pix_y[0] = y;
        pix_y[1] = y;

        let precal1 = PS_P_RADIUS - dx;
        let precal2 = (PS_P_RADIUS - dy) * brightness as i32;
        let precal3 = dy * brightness as i32;
        let pxl_bri = [
            gamma8inv(((precal1 * precal2) >> PS_P_SURFACE).clamp(0, 255) as u8),
            gamma8inv(((dx * precal2) >> PS_P_SURFACE).clamp(0, 255) as u8),
            gamma8inv(((dx * precal3) >> PS_P_SURFACE).clamp(0, 255) as u8),
            gamma8inv(((precal1 * precal3) >> PS_P_SURFACE).clamp(0, 255) as u8),
        ];

        if pix_x[0] < 0 {
            if wrap_x {
                pix_x[0] = max_x_pixel;
                pix_x[3] = max_x_pixel;
            } else {
                valid[0] = false;
                valid[3] = false;
                if pix_x[0] < -1 {
                    return;
                }
            }
        } else if pix_x[1] > max_x_pixel {
            if wrap_x {
                pix_x[1] = 0;
                pix_x[2] = 0;
            } else {
                valid[1] = false;
                valid[2] = false;
                if pix_x[0] > max_x_pixel {
                    return;
                }
            }
        }

        if pix_y[0] < 0 {
            if wrap_y {
                pix_y[0] = max_y_pixel;
                pix_y[1] = max_y_pixel;
            } else {
                valid[0] = false;
                valid[1] = false;
                if pix_y[0] < -1 {
                    return;
                }
            }
        } else if pix_y[2] > max_y_pixel {
            if wrap_y {
                pix_y[2] = 0;
                pix_y[3] = 0;
            } else {
                valid[2] = false;
                valid[3] = false;
                if pix_y[2] > max_y_pixel + 1 {
                    return;
                }
            }
        }

        for i in 0..4 {
            if valid[i]
                && pix_x[i] >= 0
                && pix_x[i] <= max_x_pixel
                && pix_y[i] >= 0
                && pix_y[i] <= max_y_pixel
            {
                let idx = pix_x[i] as usize + (max_y_pixel - pix_y[i]) as usize * row_stride;
                if idx < pixels.len() {
                    pixels[idx] = fast_color_scale_add_ps(pixels[idx], color, pxl_bri[i]);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_large_particle(
        &self,
        size: u32,
        particle_index: usize,
        brightness: u8,
        color: u32,
        wrap_x: bool,
        wrap_y: bool,
        pixels: &mut [u32],
        max_x_pixel: i32,
        max_y_pixel: i32,
        row_stride: usize,
    ) {
        let x_subcenter = self.particles[particle_index].x as i32;
        let y_subcenter = self.particles[particle_index].y as i32;
        let x_center = x_subcenter >> PS_P_RADIUS_SHIFT;
        let y_center = y_subcenter >> PS_P_RADIUS_SHIFT;

        let mut xsize = size;
        let mut ysize = size;
        if let (Some(adv_props), Some(adv_size)) =
            (self.adv_part_props.as_ref(), self.adv_part_size.as_ref())
        {
            if particle_index < adv_props.len()
                && particle_index < adv_size.len()
                && adv_size[particle_index].asymmetry > 0
            {
                let (xs, ys) =
                    Self::get_particle_xy_size(&adv_props[particle_index], &adv_size[particle_index]);
                xsize = xs;
                ysize = ys;
            }
        }

        let rx_subpixel = xsize as i32 + PS_P_RADIUS + 1;
        let ry_subpixel = ysize as i32 + PS_P_RADIUS + 1;
        let rx_pixels = rx_subpixel >> PS_P_RADIUS_SHIFT;
        let ry_pixels = ry_subpixel >> PS_P_RADIUS_SHIFT;

        let x_min = x_center - rx_pixels - 1;
        let x_max = x_center + rx_pixels + 1;
        let y_min = y_center - ry_pixels - 1;
        let y_max = y_center + ry_pixels + 1;

        let matrix_x = (max_x_pixel + 1).max(1);
        let matrix_y = (max_y_pixel + 1).max(1);
        let rx_sq = (rx_subpixel as i64 * rx_subpixel as i64) as u32;
        let ry_sq = (ry_subpixel as i64 * ry_subpixel as i64) as u32;

        for py in y_min..=y_max {
            let mut render_y = py;
            if render_y < 0 || render_y > max_y_pixel {
                if !wrap_y {
                    continue;
                }
                render_y = render_y.rem_euclid(matrix_y);
            }
            let dy_subpixel = (py << PS_P_RADIUS_SHIFT) - y_subcenter + PS_P_HALFRADIUS;
            let row_base = (max_y_pixel - render_y) as usize * row_stride;

            for px in x_min..=x_max {
                let mut render_x = px;
                if render_x < 0 || render_x > max_x_pixel {
                    if !wrap_x {
                        continue;
                    }
                    render_x = render_x.rem_euclid(matrix_x);
                }
                let dx_subpixel = (px << PS_P_RADIUS_SHIFT) - x_subcenter + PS_P_HALFRADIUS;
                let mut pixel_brightness =
                    calculate_ellipse_brightness(dx_subpixel, dy_subpixel, rx_sq, ry_sq, brightness);
                if pixel_brightness == 0 {
                    continue;
                }
                pixel_brightness = gamma8inv(pixel_brightness);
                let idx = render_x as usize + row_base;
                if idx < pixels.len() {
                    pixels[idx] = fast_color_scale_add_ps(pixels[idx], color, pixel_brightness);
                }
            }
        }
    }

    fn handle_collisions(&mut self, rng: &mut u64, call: u32) {
        let used = self.used_particles.min(self.particles.len());
        if used < 2 {
            return;
        }
        let mut coll_dist_sq: u64 = (self.particle_hard_radius as u64) << 1;
        coll_dist_sq = coll_dist_sq.saturating_mul(coll_dist_sq);

        let mut bin_width = 6 * PS_P_RADIUS;
        let use_per_size = self.per_particle_size && self.adv_part_props.is_some();
        let overlap = if use_per_size {
            512i32
        } else {
            ((self.particle_hard_radius as i32) << 1).saturating_add(PS_P_MAXSPEED << 1)
        };

        let max_bin_particles = ((used + 1) / 2).max(50);
        if self.bin_indices.capacity() < max_bin_particles {
            self.bin_indices
                .reserve(max_bin_particles - self.bin_indices.capacity());
        }

        let span_x = self.max_x.saturating_add(1).max(1);
        let span_y = self.max_y.saturating_add(1).max(1);
        let wrap_x = self.settings.wrap_x;
        let wrap_y = self.settings.wrap_y;
        let mut num_bins = ((self.max_x.max(0) + (bin_width - 1)) / bin_width).max(1) as u32;
        if used < max_bin_particles {
            num_bins = 1;
            bin_width = span_x;
        }

        let mut next_frame_start_idx = ps_rand16_lim(rng, used.min(u16::MAX as usize) as u16) as usize;
        let mut pidx = (self.collision_start_idx as usize) % used;

        for bin in 0..num_bins {
            self.bin_indices.clear();
            let bin_start = (bin as i32).saturating_mul(bin_width).saturating_sub(overlap);
            let bin_end = bin_start
                .saturating_add(bin_width)
                .saturating_add(overlap << 1);

            for _ in 0..used {
                let p = self.particles[pidx];
                if p.ttl > 0 && in_bin_wrapped(p.x as i32, bin_start, bin_end, span_x, wrap_x) {
                    let f = self.particle_flags[pidx];
                    if !f.outofbounds && f.collide {
                        if self.bin_indices.len() >= max_bin_particles {
                            next_frame_start_idx = pidx;
                            break;
                        }
                        if pidx <= u16::MAX as usize {
                            self.bin_indices.push(pidx as u16);
                        }
                    }
                }
                pidx += 1;
                if pidx >= used {
                    pidx = 0;
                }
            }

            let bin_count = self.bin_indices.len();
            let mut massratio1 = 0i32;
            let mut massratio2 = 0i32;

            for i in 0..bin_count {
                let idx_i = self.bin_indices[i] as usize;
                for j in (i + 1)..bin_count {
                    let idx_j = self.bin_indices[j] as usize;
                    if idx_i == idx_j {
                        continue;
                    }
                    if use_per_size {
                        if let Some(adv) = self.adv_part_props.as_ref() {
                            let s_i = adv[idx_i].size as u32;
                            let s_j = adv[idx_j].size as u32;
                            let cd = ((PS_P_MINHARDRADIUS << 1)
                                + (((s_i + s_j) * 52) >> 6)) as u64;
                            coll_dist_sq = cd * cd;
                            let mut mass1 = (PS_P_RADIUS as u32 + s_i) as u64;
                            let mut mass2 = (PS_P_RADIUS as u32 + s_j) as u64;
                            mass1 *= mass1;
                            mass2 *= mass2;
                            let totalmass = (mass1 + mass2).max(1);
                            massratio1 = ((mass2 << 8) / totalmass) as i32;
                            massratio2 = ((mass1 << 8) / totalmass) as i32;
                        }
                    }

                    let mut p1 = self.particles[idx_i];
                    let mut p2 = self.particles[idx_j];
                    let raw_dx = (p2.x as i32 + p2.vx as i32) - (p1.x as i32 + p1.vx as i32);
                    let dx = if wrap_x { wrapped_delta(raw_dx, span_x) } else { raw_dx };
                    if (dx as i64 * dx as i64) < coll_dist_sq as i64 {
                        let raw_dy = (p2.y as i32 + p2.vy as i32) - (p1.y as i32 + p1.vy as i32);
                        let dy = if wrap_y { wrapped_delta(raw_dy, span_y) } else { raw_dy };
                        if (dy as i64 * dy as i64) < coll_dist_sq as i64 {
                            Self::collide_particles(
                                &mut p1,
                                &mut p2,
                                dx,
                                dy,
                                coll_dist_sq,
                                massratio1,
                                massratio2,
                                self.collision_hardness,
                                call,
                            );
                            self.particles[idx_i] = p1;
                            self.particles[idx_j] = p2;
                        }
                    }
                }
            }
        }

        self.collision_start_idx = next_frame_start_idx as u16;
    }

    #[allow(clippy::too_many_arguments)]
    fn collide_particles(
        particle1: &mut PsParticle,
        particle2: &mut PsParticle,
        mut dx: i32,
        mut dy: i32,
        coll_dist_sq: u64,
        massratio1: i32,
        massratio2: i32,
        collision_hardness: i32,
        call: u32,
    ) {
        let mut distance_squared = dx as i64 * dx as i64 + dy as i64 * dy as i64;
        let mut rel_vx = particle2.vx as i32 - particle1.vx as i32;
        let mut rel_vy = particle2.vy as i32 - particle1.vy as i32;

        if distance_squared == 0 {
            dx = -1;
            if rel_vx < 0 {
                dx = 1;
            } else if rel_vx == 0 {
                rel_vx = 1;
            }
            dy = -1;
            if rel_vy < 0 {
                dy = 1;
            } else if rel_vy == 0 {
                rel_vy = 1;
            }
            distance_squared = 2;
        }

        let dot_product = dx as i64 * rel_vx as i64 + dy as i64 * rel_vy as i64;

        if distance_squared >= coll_dist_sq as i64 {
            return;
        }
        if dot_product < 0 {
            let surface_hardness = collision_hardness.max(PS_P_MINSURFACEHARDNESS >> 1) as i64;
            let impulse = ((((-dot_product) << 15) / distance_squared) * surface_hardness) >> 8;
            let ximpulse = (impulse * dx as i64) / 32767;
            let yimpulse = (impulse * dy as i64) / 32767;

            if massratio1 != 0 {
                let vx1 = particle1.vx as i64 - ((ximpulse * massratio1 as i64) >> 7);
                let vy1 = particle1.vy as i64 - ((yimpulse * massratio1 as i64) >> 7);
                let vx2 = particle2.vx as i64 + ((ximpulse * massratio2 as i64) >> 7);
                let vy2 = particle2.vy as i64 + ((yimpulse * massratio2 as i64) >> 7);
                particle1.vx = limit_speed(vx1.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                particle1.vy = limit_speed(vy1.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                particle2.vx = limit_speed(vx2.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                particle2.vy = limit_speed(vy2.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
            } else {
                particle1.vx = (particle1.vx as i64 - ximpulse).clamp(-127, 127) as i8;
                particle1.vy = (particle1.vy as i64 - yimpulse).clamp(-127, 127) as i8;
                particle2.vx = (particle2.vx as i64 + ximpulse).clamp(-127, 127) as i8;
                particle2.vy = (particle2.vy as i64 + yimpulse).clamp(-127, 127) as i8;
            }

            if collision_hardness < PS_P_MINSURFACEHARDNESS && (call & 0x07) == 0 {
                let coeff = collision_hardness + (255 - PS_P_MINSURFACEHARDNESS);
                particle1.vx = ((particle1.vx as i32 * coeff) / 255).clamp(-127, 127) as i8;
                particle1.vy = ((particle1.vy as i32 * coeff) / 255).clamp(-127, 127) as i8;
                particle2.vx = ((particle2.vx as i32 * coeff) / 255).clamp(-127, 127) as i8;
                particle2.vy = ((particle2.vy as i32 * coeff) / 255).clamp(-127, 127) as i8;
            }
        }

        if (distance_squared as u64) < coll_dist_sq && (rel_vx * rel_vx + rel_vy * rel_vy) < 50 {
            let fairly_random = (dot_product & 0x01) != 0;
            let push_amount =
                (1 + ((coll_dist_sq - distance_squared as u64) >> 13)).min(127) as i32;
            let push_x = if dx > 0 { -push_amount } else { push_amount };
            let push_y = if dy > 0 { -push_amount } else { push_amount };

            if collision_hardness < 5 {
                if fairly_random {
                    particle1.vx = 0;
                    particle1.vy = 0;
                    particle2.vx = 0;
                    particle2.vy = 0;
                    particle1.x = particle1.x.saturating_add(push_x as i16);
                    particle1.y = particle1.y.saturating_add(push_y as i16);
                }
            } else if fairly_random {
                particle1.vx = (particle1.vx as i32 + push_x).clamp(-127, 127) as i8;
                particle1.vy = (particle1.vy as i32 + push_y).clamp(-127, 127) as i8;
            } else {
                particle2.vx = (particle2.vx as i32 - push_x).clamp(-127, 127) as i8;
                particle2.vy = (particle2.vy as i32 - push_y).clamp(-127, 127) as i8;
            }
        }
    }
}

// ============================================================================
// 2D Initialization Helpers
// ============================================================================

pub fn calculate_number_of_particles_2d(
    pixels: usize,
    is_advanced: bool,
    size_control: bool,
) -> usize {
    let mut n = pixels.clamp(4, MAXPARTICLES_2D);
    // Match ESP32 struct sizes: sizeof(PSparticle)=10, sizeof(PSadvancedParticle)=2
    if is_advanced {
        n = (n * 10) / (10 + 2);
    }
    if size_control {
        n /= 8;
    }
    ((n + 3) & !0x03).max(4)
}

pub fn calculate_number_of_sources_2d(pixels: usize, requested_sources: usize) -> usize {
    let n = (pixels / SOURCEREDUCTIONFACTOR)
        .min(requested_sources)
        .clamp(1, MAXSOURCES_2D);
    (n + 3) & !0x03
}

/// Allocates and stores a [`ParticleSystem2D`] in `ctx.state.ps2d`.
/// Extra per-FX state can be stored in `ctx.state.data` (instead of the reference `PSdataEnd`).
pub fn init_ps2d(
    ctx: &mut SegFxCtx<'_>,
    requested_sources: usize,
    advanced: bool,
    size_control: bool,
) -> bool {
    if !ctx.is_2d || ctx.width == 0 || ctx.height == 0 {
        ctx.state.ps2d = None;
        return false;
    }
    let adv = advanced || size_control;
    let pixels = ctx.width.saturating_mul(ctx.height);
    let num_particles = calculate_number_of_particles_2d(pixels, adv, size_control);
    let num_sources = calculate_number_of_sources_2d(pixels, requested_sources);
    ctx.state.ps2d = Some(Box::new(ParticleSystem2D::new(
        ctx.width,
        ctx.height,
        num_particles,
        num_sources,
        adv,
        size_control,
    )));
    true
}

// ============================================================================
// 1D Particle System Types
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct PsSettings1D {
    pub wrap: bool,
    pub bounce: bool,
    pub kill_out_of_bounds: bool,
    pub use_gravity: bool,
    pub use_collisions: bool,
    pub color_by_age: bool,
    pub color_by_position: bool,
}

impl PsSettings1D {
    #[inline]
    pub fn as_byte(&self) -> u8 {
        (self.wrap as u8)
            | ((self.bounce as u8) << 1)
            | ((self.kill_out_of_bounds as u8) << 2)
            | ((self.use_gravity as u8) << 3)
            | ((self.use_collisions as u8) << 4)
            | ((self.color_by_age as u8) << 5)
            | ((self.color_by_position as u8) << 6)
    }

    #[inline]
    pub fn from_byte(b: u8) -> Self {
        Self {
            wrap: (b & 0x01) != 0,
            bounce: (b & 0x02) != 0,
            kill_out_of_bounds: (b & 0x04) != 0,
            use_gravity: (b & 0x08) != 0,
            use_collisions: (b & 0x10) != 0,
            color_by_age: (b & 0x20) != 0,
            color_by_position: (b & 0x40) != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsParticle1D {
    pub x: i32,
    pub ttl: u16,
    pub vx: i8,
    pub hue: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsParticleFlags1D {
    pub outofbounds: bool,
    pub collide: bool,
    pub perpetual: bool,
    pub reversegrav: bool,
    pub forcedirection: bool,
    pub fixed: bool,
    pub custom1: bool,
    pub custom2: bool,
}

impl PsParticleFlags1D {
    #[inline]
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn as_byte(&self) -> u8 {
        (self.outofbounds as u8)
            | ((self.collide as u8) << 1)
            | ((self.perpetual as u8) << 2)
            | ((self.reversegrav as u8) << 3)
            | ((self.forcedirection as u8) << 4)
            | ((self.fixed as u8) << 5)
            | ((self.custom1 as u8) << 6)
            | ((self.custom2 as u8) << 7)
    }

    #[inline]
    pub fn from_byte(b: u8) -> Self {
        Self {
            outofbounds: (b & 0x01) != 0,
            collide: (b & 0x02) != 0,
            perpetual: (b & 0x04) != 0,
            reversegrav: (b & 0x08) != 0,
            forcedirection: (b & 0x10) != 0,
            fixed: (b & 0x20) != 0,
            custom1: (b & 0x40) != 0,
            custom2: (b & 0x80) != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsAdvancedParticle1D {
    pub sat: u8,
    pub size: u8,
    pub forcecounter: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PsSource1D {
    pub min_life: u16,
    pub max_life: u16,
    pub source: PsParticle1D,
    pub source_flags: PsParticleFlags1D,
    pub var: i8,
    pub v: i8,
    pub sat: u8,
    pub size: u8,
}

// ============================================================================
// 1D Particle System
// ============================================================================

pub struct ParticleSystem1D {
    pub particles: Vec<PsParticle1D>,
    pub particle_flags: Vec<PsParticleFlags1D>,
    pub sources: Vec<PsSource1D>,
    pub adv_part_props: Option<Vec<PsAdvancedParticle1D>>,
    pub max_x: i32,
    pub max_x_pixel: i32,
    pub num_sources: usize,
    pub used_particles: usize,
    pub per_particle_size: bool,
    pub num_particles: usize,
    pub settings: PsSettings1D,
    pub emit_index: usize,
    pub collision_hardness: i32,
    pub particle_hard_radius: u32,
    pub wall_hardness: u32,
    pub collision_start_idx: u16,
    pub gforcecounter: u8,
    pub gforce: i8,
    pub forcecounter: u8,
    pub particlesize: u8,
    pub motion_blur: u8,
    pub smear_blur: u8,
    bin_indices: Vec<u16>,
}

impl ParticleSystem1D {
    pub fn new(
        length: usize,
        number_of_particles: usize,
        number_of_sources: usize,
        is_advanced: bool,
    ) -> Self {
        let num_particles = number_of_particles.clamp(1, u16::MAX as usize);
        let num_sources = number_of_sources.max(1);

        let particles = vec![PsParticle1D::default(); num_particles];
        let particle_flags = vec![PsParticleFlags1D::default(); num_particles];

        let mut sources = vec![PsSource1D::default(); num_sources];
        for s in &mut sources {
            s.source.ttl = 1;
            s.source_flags.clear();
        }

        let adv_part_props = if is_advanced {
            let mut v = vec![PsAdvancedParticle1D::default(); num_particles];
            for p in &mut v {
                p.sat = 255;
            }
            Some(v)
        } else {
            None
        };

        let mut ps = Self {
            particles,
            particle_flags,
            sources,
            adv_part_props,
            max_x: 0,
            max_x_pixel: 0,
            num_sources,
            used_particles: num_particles,
            per_particle_size: false,
            num_particles,
            settings: PsSettings1D::default(),
            emit_index: 0,
            collision_hardness: 255,
            particle_hard_radius: PS_P_MINHARDRADIUS_1D,
            wall_hardness: 255,
            collision_start_idx: 0,
            gforcecounter: 0,
            gforce: 0,
            forcecounter: 0,
            particlesize: 0,
            motion_blur: 0,
            smear_blur: 0,
            bin_indices: Vec::with_capacity(((num_particles + 1) / 4).max(50)),
        };

        ps.set_size(length);
        ps.set_wall_hardness(255);
        ps.set_gravity(0);
        ps.set_particle_size(0);
        ps.per_particle_size = is_advanced;
        ps
    }

    pub fn update_system(&mut self, length: usize) {
        self.set_size(length);
    }

    pub fn update(&mut self, env: &mut PsEnv<'_>) {
        if self.settings.use_gravity {
            self.apply_gravity_all();
        }

        if self.settings.use_collisions {
            self.handle_collisions(env.rng, env.call);
            if self.per_particle_size {
                self.handle_collisions(env.rng, env.call);
            }
        }

        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            let mut part = self.particles[i];
            let mut flags = self.particle_flags[i];
            let adv = self.adv_part_props.as_ref().and_then(|v| v.get(i).copied());
            self.particle_move_update(&mut part, &mut flags, None, adv.as_ref());
            self.particles[i] = part;
            self.particle_flags[i] = flags;
        }

        if self.settings.color_by_position {
            let scale = (255u64 << 16) / self.max_x.max(1) as u64;
            for i in 0..used {
                let x_pos = self.particles[i].x.max(0) as u64;
                self.particles[i].hue = ((scale.saturating_mul(x_pos)) >> 16).min(255) as u8;
            }
        }

        self.render(env);
    }

    pub fn set_used_particles(&mut self, percentage: u8) {
        self.used_particles = ((self.num_particles * (percentage as usize + 1)) >> 8)
            .max(1)
            .min(self.particles.len().max(1));
    }

    pub fn set_wall_hardness(&mut self, hardness: u8) {
        self.wall_hardness = hardness as u32;
    }

    pub fn set_size(&mut self, length: usize) {
        let len = length.max(1) as i32;
        self.max_x_pixel = len - 1;
        self.max_x = len.saturating_mul(PS_P_RADIUS_1D) - 1;
    }

    pub fn set_wrap(&mut self, enable: bool) {
        self.settings.wrap = enable;
    }

    pub fn set_bounce(&mut self, enable: bool) {
        self.settings.bounce = enable;
    }

    pub fn set_kill_out_of_bounds(&mut self, enable: bool) {
        self.settings.kill_out_of_bounds = enable;
    }

    pub fn set_saturation(&mut self, sat: u8) {
        if let Some(adv) = self.adv_part_props.as_mut() {
            for p in adv {
                p.sat = sat;
            }
        }
    }

    pub fn set_color_by_age(&mut self, enable: bool) {
        self.settings.color_by_age = enable;
    }

    pub fn set_color_by_position(&mut self, enable: bool) {
        self.settings.color_by_position = enable;
    }

    pub fn set_motion_blur(&mut self, blur_amount: u8) {
        self.motion_blur = blur_amount;
    }

    pub fn set_smear_blur(&mut self, blur_amount: u8) {
        self.smear_blur = blur_amount;
    }

    pub fn set_particle_size(&mut self, size: u8) {
        self.particlesize = size;
        self.particle_hard_radius = PS_P_MINHARDRADIUS_1D;
        self.per_particle_size = false;
        if self.particlesize > 1 {
            self.particle_hard_radius =
                PS_P_MINHARDRADIUS_1D + (((self.particlesize as u32) * 52) >> 6);
        } else if self.particlesize == 0 {
            self.particle_hard_radius = PS_P_MINHARDRADIUS_1D >> 1;
        }
    }

    pub fn set_gravity(&mut self, force: i8) {
        if force != 0 {
            self.gforce = force;
            self.settings.use_gravity = true;
        } else {
            self.gforce = 0;
            self.settings.use_gravity = false;
        }
    }

    pub fn enable_particle_collisions(&mut self, enable: bool, hardness: u8) {
        self.settings.use_collisions = enable;
        self.collision_hardness = hardness as i32;
    }

    pub fn spray_emit(&mut self, emitter: PsSource1D, rng: &mut u64) -> i32 {
        let used = self.used_particles.min(self.particles.len());
        if used == 0 {
            return -1;
        }
        for _ in 0..used {
            self.emit_index += 1;
            if self.emit_index >= used {
                self.emit_index = 0;
            }
            let idx = self.emit_index;
            if self.particles[idx].ttl == 0 {
                let var = (emitter.var as i32).max(0);
                let var2 = (var << 1).min(u16::MAX as i32) as u16;
                let dv = ps_rand16_lim(rng, var2) as i32 - var;
                self.particles[idx].vx = (emitter.v as i32 + dv).clamp(-127, 127) as i8;
                self.particles[idx].x = emitter.source.x;
                self.particles[idx].hue = emitter.source.hue;
                self.particles[idx].ttl = ps_rand16_range(rng, emitter.min_life, emitter.max_life);
                self.particle_flags[idx].collide = emitter.source_flags.collide;
                self.particle_flags[idx].reversegrav = emitter.source_flags.reversegrav;
                self.particle_flags[idx].perpetual = emitter.source_flags.perpetual;
                if let Some(adv) = self.adv_part_props.as_mut() {
                    if idx < adv.len() {
                        adv[idx].sat = emitter.sat;
                        adv[idx].size = emitter.size;
                    }
                }
                return idx as i32;
            }
        }
        -1
    }

    pub fn particle_move_update(
        &mut self,
        part: &mut PsParticle1D,
        part_flags: &mut PsParticleFlags1D,
        options: Option<PsSettings1D>,
        advanced_properties: Option<&PsAdvancedParticle1D>,
    ) {
        let opts = options.unwrap_or(self.settings);

        if part.ttl > 0 {
            if !part_flags.perpetual {
                part.ttl -= 1;
            }
            if opts.color_by_age {
                part.hue = part.ttl.min(255) as u8;
            }

            let mut render_radius = PS_P_HALFRADIUS_1D - 1 + self.particlesize as i32;
            let mut new_x = part.x.saturating_add(part.vx as i32);
            part_flags.outofbounds = false;

            let mut hard_radius = self.particle_hard_radius;
            if self.per_particle_size {
                if let Some(adv) = advanced_properties {
                    render_radius = PS_P_HALFRADIUS_1D - 1 + adv.size as i32;
                    hard_radius = if adv.size > 0 {
                        PS_P_MINHARDRADIUS_1D + (((adv.size as u32) * 52) >> 6)
                    } else {
                        PS_P_MINHARDRADIUS_1D
                    };
                }
            }

            let hr = hard_radius as i32;
            if opts.bounce {
                if hr.saturating_mul(2) >= self.max_x {
                    new_x = (self.max_x / 2).max(0);
                    part.vx = 0;
                } else {
                    let hit_left = new_x < hr && part.vx < 0;
                    let hit_right = new_x > self.max_x - hr && part.vx > 0;
                    if hit_left || hit_right {
                        let mut bounce_this = true;
                        if opts.use_gravity {
                            if part_flags.reversegrav {
                                if hit_left {
                                    bounce_this = false;
                                }
                            } else if hit_right {
                                bounce_this = false;
                            }
                        }
                        if bounce_this {
                            let nvx = -((part.vx as i32 * self.wall_hardness as i32) / 255);
                            part.vx = nvx.clamp(-127, 127) as i8;
                            new_x = if hit_left {
                                hr
                            } else {
                                (self.max_x - hr).max(0)
                            };
                        }
                    }
                }
            }

            if !check_bounds_and_wrap(&mut new_x, self.max_x, render_radius, opts.wrap) {
                part_flags.outofbounds = true;
                if opts.kill_out_of_bounds {
                    let mut kill_this = true;
                    if opts.use_gravity {
                        let max4 = self.max_x.saturating_mul(4);
                        if part_flags.reversegrav {
                            if new_x > self.max_x.saturating_sub(max4) && new_x < self.max_x {
                                kill_this = false;
                            }
                        } else if new_x > 0 && new_x < max4 {
                            kill_this = false;
                        }
                    }
                    if kill_this {
                        part.ttl = 0;
                    }
                }
            }

            if !part_flags.fixed {
                part.x = new_x;
            } else {
                part.vx = 0;
            }
        }
    }

    pub fn apply_force_part(&self, part: &mut PsParticle1D, xforce: i8, counter: &mut u8) {
        let dv = calc_force_dv(xforce, counter);
        part.vx = limit_speed(part.vx as i32 + dv);
    }

    pub fn apply_force_all(&mut self, xforce: i8) {
        let dv = calc_force_dv(xforce, &mut self.forcecounter);
        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            if !self.particle_flags[i].fixed {
                self.particles[i].vx = limit_speed(self.particles[i].vx as i32 + dv);
            }
        }
    }

    fn apply_gravity_all(&mut self) {
        let dv_raw = calc_force_dv(self.gforce, &mut self.gforcecounter);
        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            if self.particle_flags[i].fixed {
                continue;
            }
            let dv = if self.particle_flags[i].reversegrav {
                -dv_raw
            } else {
                dv_raw
            };
            self.particles[i].vx = limit_speed(self.particles[i].vx as i32 - dv);
        }
    }

    /// Applies system gravity to a single particle without advancing `gforcecounter`.
    pub fn apply_gravity_part(&self, part: &mut PsParticle1D, part_flags: &PsParticleFlags1D) {
        if !self.settings.use_gravity {
            return;
        }
        let mut temp_counter = self.gforcecounter;
        let mut dv = calc_force_dv(self.gforce, &mut temp_counter);
        if part_flags.reversegrav {
            dv = -dv;
        }
        part.vx = limit_speed(part.vx as i32 - dv);
    }

    pub fn apply_friction_part(&self, part: &mut PsParticle1D, coefficient: i32) {
        let friction = 255 - coefficient;
        part.vx = ((part.vx as i32 * friction) / 255).clamp(-127, 127) as i8;
    }

    pub fn apply_friction_all(&mut self, coefficient: i32) {
        let friction = 255 - coefficient;
        let used = self.used_particles.min(self.particles.len());
        for i in 0..used {
            if self.particles[i].ttl != 0 && !self.particle_flags[i].fixed {
                self.particles[i].vx =
                    ((self.particles[i].vx as i32 * friction) / 255).clamp(-127, 127) as i8;
            }
        }
    }

    fn render(&self, env: &mut PsEnv<'_>) {
        if env.pixels.is_empty() {
            return;
        }
        let max_x_px = self.max_x_pixel.min(env.pixels.len() as i32 - 1);
        if max_x_px < 0 {
            return;
        }
        let len = (max_x_px + 1) as usize;

        if self.motion_blur != 0 {
            for px in &mut env.pixels[..len] {
                *px = fast_color_scale(*px, self.motion_blur);
            }
        } else {
            env.pixels[..len].fill(0);
        }

        let nowrap = self.settings.color_by_age || self.settings.color_by_position;
        let used = self.used_particles.min(self.particles.len());

        for i in 0..used {
            let p = self.particles[i];
            if p.ttl == 0 || self.particle_flags[i].outofbounds {
                continue;
            }
            let brightness = ((p.ttl as u32) << 1).min(255) as u8;
            let mut base_rgb = env.color_from_palette(p.hue, nowrap);
            if let Some(adv) = self.adv_part_props.as_ref() {
                if i < adv.len() && adv[i].sat < 255 {
                    let (h, s, v) = rgb2hsv(base_rgb);
                    base_rgb = hsv2rgb_spectrum(h, s.min(adv[i].sat), v);
                }
            }
            let gamma_bri = gamma8(brightness);
            self.render_particle(
                i,
                gamma_bri,
                base_rgb,
                self.settings.wrap,
                &mut env.pixels[..len],
                max_x_px,
            );
        }

        if self.smear_blur != 0 {
            blur_1d_slice(&mut env.pixels[..len], self.smear_blur, true);
        }

        let bg_color = env.colors[1];
        if bg_color > 0 {
            let bg_scale = if self.motion_blur != 0 {
                255u8.saturating_sub(self.motion_blur)
            } else {
                255
            };
            for px in &mut env.pixels[..len] {
                *px = fast_color_scale_add_ps(*px, bg_color, bg_scale);
            }
        }
    }

    fn render_particle(
        &self,
        particle_index: usize,
        brightness: u8,
        color: u32,
        wrap: bool,
        pixels: &mut [u32],
        max_x_pixel: i32,
    ) {
        let mut size = self.particlesize as u32;
        if self.per_particle_size {
            if let Some(adv) = self.adv_part_props.as_ref().and_then(|v| v.get(particle_index)) {
                size = 1 + adv.size as u32;
            }
        }

        if size == 0 {
            let x = self.particles[particle_index].x >> PS_P_RADIUS_SHIFT_1D;
            if x >= 0 && x <= max_x_pixel {
                let ux = x as usize;
                if ux < pixels.len() {
                    pixels[ux] = fast_color_scale_add_ps(pixels[ux], color, gamma8inv(brightness));
                }
            }
            return;
        }

        if size > 1 {
            self.render_large_particle(size, particle_index, brightness, color, wrap, pixels, max_x_pixel);
            return;
        }

        // Standard 2-pixel linear interpolation
        let xoffset = self.particles[particle_index].x.saturating_add(PS_P_HALFRADIUS_1D);
        let dx = xoffset & (PS_P_RADIUS_1D - 1);
        let mut x = xoffset >> PS_P_RADIUS_SHIFT_1D;

        let mut pix_x = [0i32; 2];
        let mut valid = [true; 2];
        pix_x[1] = x;
        x -= 1;
        pix_x[0] = x;

        let pxl_bri = [
            gamma8inv((((PS_P_RADIUS_1D - dx) * brightness as i32) >> PS_P_SURFACE_1D).clamp(0, 255) as u8),
            gamma8inv(((dx * brightness as i32) >> PS_P_SURFACE_1D).clamp(0, 255) as u8),
        ];

        if pix_x[0] < 0 {
            if wrap {
                pix_x[0] = max_x_pixel;
            } else {
                valid[0] = false;
                if pix_x[0] < -1 {
                    return;
                }
            }
        } else if pix_x[1] > max_x_pixel {
            if wrap {
                pix_x[1] = 0;
            } else {
                valid[1] = false;
                if pix_x[0] > max_x_pixel {
                    return;
                }
            }
        }

        for i in 0..2 {
            if valid[i] && pix_x[i] >= 0 && pix_x[i] <= max_x_pixel {
                let ux = pix_x[i] as usize;
                if ux < pixels.len() {
                    pixels[ux] = fast_color_scale_add_ps(pixels[ux], color, pxl_bri[i]);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_large_particle(
        &self,
        size: u32,
        particle_index: usize,
        brightness: u8,
        color: u32,
        wrap: bool,
        pixels: &mut [u32],
        max_x_pixel: i32,
    ) {
        let x_subcenter = self.particles[particle_index].x;
        let x_center = x_subcenter >> PS_P_RADIUS_SHIFT_1D;

        let r_subpixel = size as i32 + PS_P_RADIUS_1D + 1;
        let r_pixels = r_subpixel >> PS_P_RADIUS_SHIFT_1D;

        let x_min = x_center - r_pixels - 1;
        let x_max = x_center + r_pixels + 1;
        let matrix_x = (max_x_pixel + 1).max(1);
        let rx_sq = (r_subpixel as i64 * r_subpixel as i64).max(1) as u64;

        for px in x_min..=x_max {
            let mut render_x = px;
            if render_x < 0 || render_x > max_x_pixel {
                if !wrap {
                    continue;
                }
                render_x = render_x.rem_euclid(matrix_x);
            }
            let dx = (px << PS_P_RADIUS_SHIFT_1D)
                .wrapping_sub(x_subcenter)
                .wrapping_add(PS_P_HALFRADIUS_1D);
            let dx_sq = (dx as i64 * dx as i64) as u64;
            let dist_sq = (dx_sq << 8) / rx_sq;
            let pixel_brightness = if dist_sq >= 256 {
                0
            } else {
                (((256 - dist_sq) * brightness as u64) >> 8) as u8
            };
            let ux = render_x as usize;
            if ux < pixels.len() {
                pixels[ux] = fast_color_scale_add_ps(pixels[ux], color, gamma8inv(pixel_brightness));
            }
        }
    }

    fn handle_collisions(&mut self, rng: &mut u64, call: u32) {
        let used = self.used_particles.min(self.particles.len());
        if used < 2 {
            return;
        }
        let collision_distance = self.particle_hard_radius << 1;
        let use_per_size = self.per_particle_size && self.adv_part_props.is_some();
        let max_cd = if use_per_size {
            (PS_P_MINHARDRADIUS_1D * 2) + ((510 * 52) >> 6)
        } else {
            collision_distance
        };
        let reach = max_cd as i32 + 2 * PS_P_MAXSPEED;
        let check_dist_sq: u64 = (reach as u64).saturating_mul(reach as u64);

        let mut bin_width = 64 * PS_P_RADIUS_1D;
        let overlap = reach;

        let max_bin_particles = ((used + 1) / 4).max(50);
        if self.bin_indices.capacity() < max_bin_particles {
            self.bin_indices
                .reserve(max_bin_particles - self.bin_indices.capacity());
        }

        let span_x = self.max_x.saturating_add(1).max(1);
        let wrap = self.settings.wrap;
        let mut num_bins = ((self.max_x.max(0) + (bin_width - 1)) / bin_width).max(1) as u32;
        if used < max_bin_particles {
            num_bins = 1;
            bin_width = span_x;
        }

        let mut next_frame_start_idx = ps_rand16_lim(rng, used.min(u16::MAX as usize) as u16) as usize;
        let mut pidx = (self.collision_start_idx as usize) % used;

        for bin in 0..num_bins {
            self.bin_indices.clear();
            let bin_start = (bin as i32).saturating_mul(bin_width).saturating_sub(overlap);
            let bin_end = bin_start
                .saturating_add(bin_width)
                .saturating_add(overlap << 1);

            for _ in 0..used {
                let p = self.particles[pidx];
                if p.ttl > 0 && in_bin_wrapped(p.x, bin_start, bin_end, span_x, wrap) {
                    let f = self.particle_flags[pidx];
                    if !f.outofbounds && f.collide {
                        if self.bin_indices.len() >= max_bin_particles {
                            next_frame_start_idx = pidx;
                            break;
                        }
                        if pidx <= u16::MAX as usize {
                            self.bin_indices.push(pidx as u16);
                        }
                    }
                }
                pidx += 1;
                if pidx >= used {
                    pidx = 0;
                }
            }

            let bin_count = self.bin_indices.len();
            for i in 0..bin_count {
                let idx_i = self.bin_indices[i] as usize;
                for j in (i + 1)..bin_count {
                    let idx_j = self.bin_indices[j] as usize;
                    if idx_i == idx_j {
                        continue;
                    }
                    let raw_dx = self.particles[idx_j].x.wrapping_sub(self.particles[idx_i].x);
                    let dx = if wrap { wrapped_delta(raw_dx, span_x) } else { raw_dx };
                    let dx_sq = (dx as i64 * dx as i64) as u64;
                    if dx_sq <= check_dist_sq {
                        self.collide_particles(idx_i, idx_j, dx, collision_distance, call);
                    }
                }
            }
        }

        self.collision_start_idx = next_frame_start_idx as u16;
    }

    fn collide_particles(
        &mut self,
        part_idx1: usize,
        part_idx2: usize,
        dx: i32,
        mut collision_distance: u32,
        call: u32,
    ) {
        let mut massratio1 = 0i32;
        let mut massratio2 = 0i32;
        if self.per_particle_size {
            if let Some(adv) = self.adv_part_props.as_ref() {
                let s1 = adv[part_idx1].size as u32;
                let s2 = adv[part_idx2].size as u32;
                collision_distance = (PS_P_MINHARDRADIUS_1D * 2) + (((s1 + s2) * 52) >> 6);
                let mass1 = PS_P_RADIUS_1D as u32 + s1;
                let mass2 = PS_P_RADIUS_1D as u32 + s2;
                let totalmass = (mass1 + mass2).max(1);
                massratio1 = ((mass2 << 8) / totalmass) as i32;
                massratio2 = ((mass1 << 8) / totalmass) as i32;
            }
        }

        let mut p1 = self.particles[part_idx1];
        let mut p2 = self.particles[part_idx2];
        let f1 = self.particle_flags[part_idx1];
        let f2 = self.particle_flags[part_idx2];

        if f1.fixed && f2.fixed {
            return;
        }

        let dv = p2.vx as i32 - p1.vx as i32;
        let abs_dv = dv.abs() as u32;
        let dot_product = dx as i64 * dv as i64;
        let dx_abs = dx.unsigned_abs();

        if dot_product < 0 {
            let lookahead_distance = collision_distance.saturating_add(abs_dv);
            if dx_abs <= lookahead_distance {
                if f1.fixed {
                    p2.vx = (-((p2.vx as i32 * self.collision_hardness) / 255)).clamp(-127, 127) as i8;
                    p2.x = p1.x.saturating_add(if dx < 0 {
                        -(collision_distance as i32)
                    } else {
                        collision_distance as i32
                    });
                    self.particles[part_idx2] = p2;
                    return;
                } else if f2.fixed {
                    p1.vx = (-((p1.vx as i32 * self.collision_hardness) / 255)).clamp(-127, 127) as i8;
                    p1.x = p2.x.saturating_add(if dx < 0 {
                        collision_distance as i32
                    } else {
                        -(collision_distance as i32)
                    });
                    self.particles[part_idx1] = p1;
                    return;
                }

                let surface_hardness = self.collision_hardness.max(PS_P_MINSURFACEHARDNESS_1D);
                let impulse = (dv * surface_hardness) / 255;

                if massratio1 != 0 {
                    let vx1 = p1.vx as i32 + ((impulse * massratio1) >> 7);
                    let vx2 = p2.vx as i32 - ((impulse * massratio2) >> 7);
                    p1.vx = limit_speed(vx1);
                    p2.vx = limit_speed(vx2);
                } else {
                    p1.vx = (p1.vx as i32 + impulse).clamp(-127, 127) as i8;
                    p2.vx = (p2.vx as i32 - impulse).clamp(-127, 127) as i8;
                }

                if self.collision_hardness < PS_P_MINSURFACEHARDNESS_1D && (call & 0x07) == 0 {
                    let coeff = self.collision_hardness + (250 - PS_P_MINSURFACEHARDNESS_1D);
                    p1.vx = ((p1.vx as i32 * coeff) / 255).clamp(-127, 127) as i8;
                    p2.vx = ((p2.vx as i32 * coeff) / 255).clamp(-127, 127) as i8;
                }
            } else {
                return;
            }
        }

        if dx_abs < collision_distance {
            let mut push_amount = (1 + ((collision_distance - dx_abs) >> 3)) as i32;
            let mut add_speed = 1i32;
            if dx < 0 {
                push_amount = -push_amount;
                add_speed = -add_speed;
            }
            if abs_dv < 4 {
                if !f1.fixed {
                    p1.vx = (p1.vx as i32 - add_speed).clamp(-127, 127) as i8;
                }
                if !f2.fixed {
                    p2.vx = (p2.vx as i32 + add_speed).clamp(-127, 127) as i8;
                }
            }
            if f1.fixed {
                p2.x = p2.x.saturating_add(push_amount);
            } else if f2.fixed {
                p1.x = p1.x.saturating_sub(push_amount);
            } else {
                let fairly_random = (dot_product & 0x01) != 0;
                if fairly_random {
                    p1.x = p1.x.saturating_sub(push_amount);
                } else {
                    p2.x = p2.x.saturating_add(push_amount);
                }
            }
        }

        self.particles[part_idx1] = p1;
        self.particles[part_idx2] = p2;
    }
}

// ============================================================================
// 1D Initialization Helpers
// ============================================================================

pub fn calculate_number_of_particles_1d(
    seg_len: usize,
    fraction: u32,
    is_advanced: bool,
) -> usize {
    let mut n = seg_len.min(MAXPARTICLES_1D);
    // Match ESP32 struct sizes: sizeof(PSparticle1D)=8, sizeof(PSadvancedParticle1D)=3
    if is_advanced {
        n = (n * 8) / (8 + 3);
    }
    n = (n * (fraction as usize + 1)) >> 8;
    if n < 10 {
        n = 10;
    }
    (n + 3) & !0x03
}

pub fn calculate_number_of_sources_1d(requested_sources: usize) -> usize {
    let n = requested_sources.clamp(1, MAXSOURCES_1D);
    (n + 3) & !0x03
}

/// Allocates and stores a [`ParticleSystem1D`] in `ctx.state.ps1d`.
/// Extra per-FX state can be stored in `ctx.state.data` (instead of the reference `PSdataEnd`).
pub fn init_ps1d(
    ctx: &mut SegFxCtx<'_>,
    requested_sources: usize,
    fraction_of_particles: u8,
    advanced: bool,
) -> bool {
    if ctx.len <= 1 {
        ctx.state.ps1d = None;
        return false;
    }
    let num_particles =
        calculate_number_of_particles_1d(ctx.len, fraction_of_particles as u32, advanced);
    let num_sources = calculate_number_of_sources_1d(requested_sources);
    ctx.state.ps1d = Some(Box::new(ParticleSystem1D::new(
        ctx.len,
        num_particles,
        num_sources,
        advanced,
    )));
    true
}
