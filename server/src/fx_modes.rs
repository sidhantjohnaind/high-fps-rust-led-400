//! Exact algorithmic ports of all 58 non-PS missing v0.16 effects (`server_id` 255..=307, 339..=343).
//!
//! Ported directly from the reference `FX.cpp`, reusing helpers and `SegFxCtx` from `crate::fx_runtime`.
//! Zero `unsafe`, zero per-frame heap allocations (persistent state is packed little-endian inside
//! `ctx.state.data` via `ctx.state.allocate_data`), and debug-mode overflow/bounds safe throughout.

use crate::fx_runtime::{
    adjust_color, b_of, beat88, beatsin8_t, color_add, color_blend, color_fade, cos8_t, cos_approx,
    g_of, gamma8, gamma8inv, hsv2rgb_spectrum, map_i64, perlin16_2d, perlin16_3d,
    perlin8_2d, perlin8_3d, qsub8, r_of, rgb32, rgb_to_color, rgbw32, scale8, sin16_t, sin8_t,
    sin_approx, triwave16, w_of, Prng, FxDefaults, SegFxCtx, BLACK, BLUE, CYAN,
    FRAMETIME_FIXED, GREEN, RED, ULTRAWHITE, WHITE, YELLOW,
};

const DARKGREY: u32 = 0x0033_3333;
#[allow(dead_code)]
const GRAY: u32 = 0x0080_8080;
const MAX_NUM_SEGMENTS: usize = 32;
const FAIR_DATA_PER_SEG: usize = 640;
const FLASH_COUNT: u32 = 4;
const MAX_CHASE_FLASH_DELAY: u32 = 10 + (30 * 255 / 2);

// ============================================================================
// Public API
// ============================================================================

/// Returns the reference default parameter values for the given non-PS `server_id`, or `None` if unknown.
/// Base defaults match FX: `sx=128, ix=128, pal=0, c1=128, c2=128, c3=16, o1=false, o2=false, o3=false`.
pub fn fx_non_ps_defaults(server_id: usize) -> Option<FxDefaults> {
    let mut d = FxDefaults {
        sx: 128,
        ix: 128,
        pal: 0,
        c1: 128,
        c2: 128,
        c3: 16,
        o1: false,
        o2: false,
        o3: false,
    };
    match server_id {
        255 | 256 | 257 | 258 | 259 | 260 | 262 | 265 | 267 | 268 | 269 | 270 | 271 | 273
        | 274 | 275 | 276 | 277 | 279 | 280 | 282 | 288 | 291 | 292 | 296 | 297 | 298 | 299
        | 300 | 302 => {}
        261 => {
            d.sx = 24;
            d.pal = 50;
        }
        263 | 278 => {
            d.c1 = 0;
        }
        264 => {
            d.sx = 0;
            d.ix = 0;
            d.pal = 11;
        }
        266 => {
            d.ix = 16;
        }
        272 => {
            d.sx = 128;
            d.ix = 0;
        }
        281 => {
            d.ix = 112;
            d.c1 = 0;
            d.o1 = true;
            d.o2 = false;
            d.o3 = true;
        }
        283 => {
            d.pal = 20;
        }
        284 => {
            d.pal = 43;
        }
        285 => {
            d.pal = 35;
        }
        286 => {
            d.pal = 26;
        }
        287 => {
            d.ix = 0;
            d.c1 = 0;
            d.c2 = 0;
            d.c3 = 0;
        }
        289 | 290 => {
            d.pal = 0;
        }
        293 | 294 => {
            d.pal = 11;
        }
        295 => {
            d.pal = 11;
            d.ix = 128;
        }
        301 => {
            d.pal = 35;
            d.sx = 60;
        }
        303 => {
            d.pal = 54;
        }
        304 => {
            d.sx = 192;
            d.ix = 64;
            d.c1 = 64;
            d.c2 = 0;
            d.c3 = 12;
            d.o1 = true;
            d.o2 = false;
        }
        305 => {
            d.ix = 128;
        }
        306 => {
            d.pal = 15;
            d.sx = 220;
            d.ix = 10;
            d.c2 = 0;
            d.c3 = 0;
        }
        307 => {
            d.pal = 11;
            d.sx = 128;
        }
        339 => {
            d.sx = 24;
            d.ix = 32;
            d.c1 = 48;
            d.c2 = 64;
            d.c3 = 12;
            d.pal = 0;
        }
        340 => {
            d.pal = 2;
            d.sx = 0;
            d.ix = 0;
        }
        341 => {
            d.o1 = true;
            d.o2 = true;
        }
        342 => {
            d.sx = 192;
            d.c3 = 0;
            d.o2 = true;
        }
        343 => {
            d.c1 = 43;
            d.c2 = 255;
            d.c3 = 0;
        }
        _ => return None,
    }
    Some(d)
}

/// Returns `true` when metadata `flags` includes `'2'` for this non-PS `server_id`.
pub fn fx_non_ps_is_2d(server_id: usize) -> bool {
    matches!(server_id, 272 | 281 | 287 | 288 | 295 | 303 | 307 | 341)
}

/// Executes one frame of the requested non-PS mode. Returns `true` if `server_id` was handled.
pub fn run_fx_non_ps_mode(server_id: usize, ctx: &mut SegFxCtx) -> bool {
    match server_id {
        255 => mode_chase_flash_random(ctx),
        256 => mode_chase_rainbow_white(ctx),
        257 => mode_colorful(ctx),
        258 => mode_traffic_light(ctx),
        259 => mode_color_sweep_random(ctx),
        260 => mode_running_color(ctx),
        261 => mode_aurora(ctx),
        262 => mode_running_random(ctx),
        263 => mode_larson_scanner(ctx, false),
        264 => mode_tetrix(ctx),
        265 => mode_fire_flicker(ctx),
        266 => mode_loading(ctx),
        267 => mode_rolling_balls(ctx),
        268 => mode_fairy(ctx),
        269 => mode_two_dots(ctx),
        270 => mode_fairytwinkle(ctx),
        271 => mode_running_dual(ctx),
        272 => mode_image(ctx),
        273 => mode_tricolor_chase(ctx),
        274 => mode_tricolor_wipe(ctx),
        275 => mode_tricolor_fade(ctx),
        276 => mode_lightning(ctx),
        277 => mode_icu(ctx),
        278 => mode_larson_scanner(ctx, true),
        279 => mode_random_chase(ctx),
        280 => mode_oscillate(ctx),
        281 => mode_palette(ctx),
        282 => mode_fillnoise8(ctx),
        283 => mode_noise16_1(ctx),
        284 => mode_noise16_2(ctx),
        285 => mode_noise16_3(ctx),
        286 => mode_noise16_4(ctx),
        287 => mode_copy_segment(ctx),
        288 => mode_halloween_eyes(ctx),
        289 => mode_static_pattern(ctx),
        290 => mode_tri_static_pattern(ctx),
        291 => mode_spots(ctx),
        292 => mode_spots_fade(ctx),
        293 => mode_glitter(ctx),
        294 => mode_starburst(ctx),
        295 => mode_exploding_fireworks(ctx),
        296 => mode_popcorn(ctx),
        297 => mode_drip(ctx),
        298 => mode_percent(ctx),
        299 => mode_heartbeat(ctx),
        300 => mode_solid_glitter(ctx),
        301 => mode_sunrise(ctx),
        302 => mode_flow(ctx),
        303 => mode_2d_plasma_rotozoom(ctx),
        304 => mode_pacman(ctx),
        305 => mode_gravcenter(ctx),
        306 => mode_shimmer(ctx),
        307 => mode_2d_game_of_life(ctx),
        339 => mode_color_clouds(ctx),
        340 => mode_slow_transition(ctx),
        341 => mode_2d_analog_clock(ctx),
        342 => mode_morsecode(ctx),
        343 => mode_xmas_twinkle(ctx),
        _ => return false,
    }
    true
}

// ============================================================================
// Safe little-endian packing helpers for `ctx.state.data` (zero `unsafe`)
// ============================================================================

#[inline(always)]
fn rd_u16(buf: &[u8], off: usize) -> u16 {
    if off + 2 > buf.len() {
        return 0;
    }
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline(always)]
fn wr_u16(buf: &mut [u8], off: usize, v: u16) {
    if off + 2 <= buf.len() {
        let b = v.to_le_bytes();
        buf[off] = b[0];
        buf[off + 1] = b[1];
    }
}

#[inline(always)]
fn rd_i16(buf: &[u8], off: usize) -> i16 {
    rd_u16(buf, off) as i16
}

#[inline(always)]
fn wr_i16(buf: &mut [u8], off: usize, v: i16) {
    wr_u16(buf, off, v as u16);
}

#[inline(always)]
fn rd_u32(buf: &[u8], off: usize) -> u32 {
    if off + 4 > buf.len() {
        return 0;
    }
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline(always)]
fn wr_u32(buf: &mut [u8], off: usize, v: u32) {
    if off + 4 <= buf.len() {
        let b = v.to_le_bytes();
        buf[off] = b[0];
        buf[off + 1] = b[1];
        buf[off + 2] = b[2];
        buf[off + 3] = b[3];
    }
}

#[inline(always)]
fn rd_i32(buf: &[u8], off: usize) -> i32 {
    rd_u32(buf, off) as i32
}

#[inline(always)]
fn wr_i32(buf: &mut [u8], off: usize, v: i32) {
    wr_u32(buf, off, v as u32);
}

#[inline(always)]
fn rd_f32(buf: &[u8], off: usize) -> f32 {
    f32::from_bits(rd_u32(buf, off))
}

#[inline(always)]
fn wr_f32(buf: &mut [u8], off: usize, v: f32) {
    wr_u32(buf, off, v.to_bits());
}

#[inline(always)]
fn map_f32(x: f32, in_min: f32, in_max: f32, out_min: f32, out_max: f32) -> f32 {
    let denom = in_max - in_min;
    if denom == 0.0 {
        return out_min;
    }
    (x - in_min) * (out_max - out_min) / denom + out_min
}

#[inline(always)]
fn speed_formula_l(speed: u8, len: usize) -> u32 {
    5u32 + (50u32 * (255u32 - speed as u32)) / (len.max(1) as u32)
}

#[inline(always)]
fn set_bit8(arr: &mut [u8], i: usize) {
    let byte = i >> 3;
    if byte < arr.len() {
        arr[byte] |= 1u8 << (i & 7);
    }
}

#[inline(always)]
fn get_bit8(arr: &[u8], i: usize) -> bool {
    let byte = i >> 3;
    if byte < arr.len() {
        (arr[byte] & (1u8 << (i & 7))) != 0
    } else {
        false
    }
}

#[inline(always)]
fn is_matrix_ctx(ctx: &SegFxCtx) -> bool {
    ctx.is_2d && ctx.width > 1 && ctx.height > 1
}

// ============================================================================
// Shared base helpers matching FX.cpp (`running`, `chase`)
// ============================================================================

fn running(ctx: &mut SegFxCtx, mut color1: u32, color2: u32, theatre: bool) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let width = (if theatre { 3usize } else { 1usize }) + (ctx.intensity as usize >> 4);
    let cycle_time = 50u32 + (255u32 - ctx.speed as u32);
    let it = ctx.now_ms / cycle_time;
    let use_palette = color1 == ctx.segcolor(0);
    let wrap = ctx.palette_solid_wrap();
    let w_i = width as i32;
    let w2 = width << 1;

    for i in 0..len {
        let mut col = color2;
        if use_palette {
            color1 = ctx.color_from_palette_default(i as u16, true, wrap, 0);
        }
        if theatre {
            if (i % width) == ((ctx.state.aux0 as usize) % width) {
                col = color1;
            }
        } else {
            let aux = ((ctx.state.aux0 as usize) % w2) as i32;
            let pos = (i % w2) as i32;
            if pos < aux - w_i || (pos >= aux && pos < aux + w_i) {
                col = color1;
            }
        }
        ctx.set_pixel_color(i, col);
    }

    if it != ctx.state.step {
        let modulus = if theatre { width } else { width << 1 }.max(1);
        ctx.state.aux0 = ((ctx.state.aux0 as usize + 1) % modulus) as u16;
        ctx.state.step = it;
    }
}

fn chase(ctx: &mut SegFxCtx, color1: u32, color2: u32, color3: u32, do_palette: bool) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let counter = (ctx.now_ms.wrapping_mul(((ctx.speed as u32) >> 2) + 1)) as u16;
    let a = (((counter as u32) * (len as u32)) >> 16) as usize;
    ctx.state.step = a as u32;

    let size = 1usize + (((ctx.intensity as usize) * len) >> 10);
    let mut b = a + size;
    while b > len {
        b -= len;
    }
    let mut c = b + size;
    while c > len {
        c -= len;
    }

    if do_palette {
        let wrap = ctx.palette_solid_wrap();
        for i in 0..len {
            let col = ctx.color_from_palette_default(i as u16, true, wrap, 1);
            ctx.set_pixel_color(i, col);
        }
    } else {
        ctx.fill(color1);
    }

    if a < b {
        for i in a..b {
            ctx.set_pixel_color(i, color2);
        }
    } else {
        for i in a..len {
            ctx.set_pixel_color(i, color2);
        }
        for i in 0..b {
            ctx.set_pixel_color(i, color2);
        }
    }

    if b < c {
        for i in b..c {
            ctx.set_pixel_color(i, color3);
        }
    } else {
        for i in b..len {
            ctx.set_pixel_color(i, color3);
        }
        for i in 0..c {
            ctx.set_pixel_color(i, color3);
        }
    }
}

// ============================================================================
// Ported v0.16 non-PS effects
// ============================================================================

/// 32 / server_id 255 — Chase Flash Rnd (`mode_chase_flash_random`)
fn mode_chase_flash_random(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let now = ctx.now_ms;
    let mut advance = true;
    let step_delta = now.wrapping_sub(ctx.state.step);
    if step_delta > u32::MAX - MAX_CHASE_FLASH_DELAY {
        ctx.state.call = ctx.state.call.wrapping_sub(1);
        advance = false;
    }
    let flash_step = ctx.state.call % ((FLASH_COUNT * 2) + 1);
    let wheel_col = ctx.color_wheel(ctx.state.aux0 as u8);
    let aux1 = (ctx.state.aux1 as usize).min(len);
    for i in 0..aux1 {
        ctx.set_pixel_color(i, wheel_col);
    }

    let mut delay = 1u32 + ((10u32 * (255u32 - ctx.speed as u32)) / len as u32);
    if flash_step < FLASH_COUNT * 2 {
        let n = aux1;
        let m = (aux1 + 1) % len;
        if (flash_step & 1) == 0 {
            let c0 = ctx.segcolor(0);
            ctx.set_pixel_color(n, c0);
            ctx.set_pixel_color(m, c0);
            delay = 20;
        } else {
            let c1 = ctx.segcolor(1);
            ctx.set_pixel_color(n, wheel_col);
            ctx.set_pixel_color(m, c1);
            delay = 30;
        }
    } else if advance {
        ctx.state.aux1 = ((aux1 + 1) % len) as u16;
        if ctx.state.aux1 == 0 {
            ctx.state.aux0 = ctx.state.get_random_wheel_index(ctx.state.aux0 as u8) as u16;
        }
    }
    if advance {
        ctx.state.step = now.wrapping_add(delay);
    }
}

/// 33 / server_id 256 — Rainbow Runner (`mode_chase_rainbow_white`)
fn mode_chase_rainbow_white(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let n = ctx.state.step as usize;
    let m = (n + 1) % len;
    let call_idx = (ctx.state.call & 0xFF) as usize;
    let color2 = ctx.color_wheel((((n * 256) / len) + call_idx) as u8);
    let color3 = ctx.color_wheel((((m * 256) / len) + call_idx) as u8);
    chase(ctx, ctx.segcolor(0), color2, color3, false);
}

/// 34 / server_id 257 — Colorful (`mode_colorful`)
fn mode_colorful(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let mut num_colors: usize = 4;
    let mut cols = [0u32; 9];
    cols[0] = 0x00FF_0000;
    cols[1] = 0x00EE_BB00;
    cols[2] = 0x0000_EE00;
    cols[3] = 0x0000_77CC;

    if ctx.intensity > 160 || ctx.palette_id != 0 {
        if ctx.palette_id == 0 {
            num_colors = 3;
            cols[0] = ctx.segcolor(0);
            cols[1] = ctx.segcolor(1);
            cols[2] = ctx.segcolor(2);
        } else {
            let fac = if ctx.palette_id == 52 {
                num_colors = 5;
                61usize
            } else {
                80usize
            };
            for i in 0..num_colors {
                cols[i] = ctx.color_from_palette_default((i * fac) as u16, false, true, 255);
            }
        }
    } else if ctx.intensity < 80 {
        cols[0] = 0x00FF_8040;
        cols[1] = 0x00E5_D241;
        cols[2] = 0x0077_FF77;
        cols[3] = 0x0077_F0F0;
    }
    for i in num_colors..(num_colors * 2 - 1) {
        cols[i] = cols[i - num_colors];
    }

    let cycle_time = 50u32 + (8u32 * (255u32 - ctx.speed as u32));
    let it = ctx.now_ms / cycle_time;
    if it != ctx.state.step {
        if ctx.speed > 0 {
            ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
        }
        if (ctx.state.aux0 as usize) >= num_colors {
            ctx.state.aux0 = 0;
        }
        ctx.state.step = it;
    }
    let start_off = (ctx.state.aux0 as usize) % num_colors;

    let mut i = 0;
    while i < len {
        for j in 0..num_colors {
            ctx.set_pixel_color(i + j, cols[start_off + j]);
        }
        i += num_colors;
    }
}

/// 35 / server_id 258 — Traffic Light (`mode_traffic_light`)
fn mode_traffic_light(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let wrap = ctx.palette_solid_wrap();
    for i in 0..len {
        let c = ctx.color_from_palette_default(i as u16, true, wrap, 1);
        ctx.set_pixel_color(i, c);
    }
    let mut mdelay: u32 = 500;
    let speed_inv = (255 - ctx.speed) as u32;
    if len <= 2 {
        match ctx.state.aux0 {
            0 => {
                ctx.set_pixel_color(0, 0x00FF_0000);
                mdelay = 150 + 100 * speed_inv;
            }
            1 => {
                ctx.set_pixel_color(0, 0x00FF_0000);
                if len == 2 {
                    ctx.set_pixel_color(1, 0x00EE_CC00);
                }
                mdelay = 150 + 20 * speed_inv;
            }
            2 => {
                ctx.set_pixel_color(len - 1, 0x0000_FF00);
                mdelay = 150 + 100 * speed_inv;
            }
            3 => {
                ctx.set_pixel_color(len - 1, 0x00EE_CC00);
                mdelay = 150 + 20 * speed_inv;
            }
            _ => {}
        }
    } else {
        let mut i = 0;
        while i + 2 < len {
            match ctx.state.aux0 {
                0 => {
                    ctx.set_pixel_color(i, 0x00FF_0000);
                    mdelay = 150 + 100 * speed_inv;
                }
                1 => {
                    ctx.set_pixel_color(i, 0x00FF_0000);
                    mdelay = 150 + 20 * speed_inv;
                    ctx.set_pixel_color(i + 1, 0x00EE_CC00);
                }
                2 => {
                    ctx.set_pixel_color(i + 2, 0x0000_FF00);
                    mdelay = 150 + 100 * speed_inv;
                }
                3 => {
                    ctx.set_pixel_color(i + 1, 0x00EE_CC00);
                    mdelay = 150 + 20 * speed_inv;
                }
                _ => {}
            }
            i += 3;
        }
    }
    if ctx.now_ms.wrapping_sub(ctx.state.step) > mdelay {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
        if ctx.state.aux0 == 1 && ctx.intensity > 140 {
            ctx.state.aux0 = 2;
        }
        if ctx.state.aux0 > 3 {
            ctx.state.aux0 = 0;
        }
        ctx.state.step = ctx.now_ms;
    }
}

/// 36 / server_id 259 — Sweep Random (`mode_color_sweep_random`)
fn mode_color_sweep_random(ctx: &mut SegFxCtx) {
    ctx.color_wipe(true, true);
}

/// 37 / server_id 260 — Chase 2 (`mode_running_color`)
fn mode_running_color(ctx: &mut SegFxCtx) {
    running(ctx, ctx.segcolor(0), ctx.segcolor(1), false);
}

/// 38 / server_id 261 — Aurora (`mode_aurora`)
fn mode_aurora(ctx: &mut SegFxCtx) {
    const W_MAX_COUNT: usize = 20;
    const W_MAX_SPEED: u32 = 6;
    const W_WIDTH_FACTOR: usize = 6;
    const AW_SHIFT: u32 = 16;
    const AW_SCALE: u32 = 1 << AW_SHIFT;
    const WAVE_BYTES: usize = 28;
    // Layout per wave (28 bytes):
    // 0..4   center: i32
    // 4..8   age_factor_cached: u32
    // 8..10  ttl: u16
    // 10..12 age: u16
    // 12..14 width: u16
    // 14..16 basealpha: u16
    // 16..18 speed_factor: u16
    // 18..20 wave_start: i16
    // 20..22 wave_end: i16
    // 22     goingleft: u8
    // 23     alive: u8
    // 24..28 basecolor: u32

    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let wave_count = map_i64(ctx.intensity as i64, 0, 255, 2, W_MAX_COUNT as i64)
        .clamp(2, W_MAX_COUNT as i64) as usize;
    ctx.state.aux1 = wave_count as u16;
    let needed = W_MAX_COUNT * WAVE_BYTES;
    if !ctx.state.allocate_data(needed) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let speed = ctx.speed as u32;
    let seg_len_u32 = len as u32;

    for i in 0..wave_count {
        let base = i * WAVE_BYTES;
        // Update wave
        let mut center = rd_i32(&ctx.state.data, base);
        let mut age = rd_u16(&ctx.state.data, base + 10);
        let mut ttl = rd_u16(&ctx.state.data, base + 8);
        let mut width = rd_u16(&ctx.state.data, base + 12);
        let mut basealpha = rd_u16(&ctx.state.data, base + 14);
        let mut speed_factor = rd_u16(&ctx.state.data, base + 16);
        let mut goingleft = ctx.state.data[base + 22] != 0;
        let mut alive = ctx.state.data[base + 23] != 0;
        let mut basecolor = rd_u32(&ctx.state.data, base + 24);

        let step = (speed_factor as i32).saturating_mul(speed as i32);
        center = if goingleft {
            center.saturating_sub(step)
        } else {
            center.saturating_add(step)
        };
        age = age.saturating_add(1);
        if age > ttl {
            alive = false;
        } else {
            let width_scaled = (width as i64) << AW_SHIFT;
            let seg_scaled = (seg_len_u32 as i64) << AW_SHIFT;
            let c64 = center as i64;
            if (goingleft && c64 < -width_scaled) || (!goingleft && c64 > seg_scaled + width_scaled)
            {
                alive = false;
            }
        }

        if !alive {
            let mcol = ctx.state.hw_random8_range(0, 3);
            let pal_idx = ctx.state.hw_random8();
            basecolor = ctx.color_from_palette_default(pal_idx as u16, false, false, mcol);
            ttl = ctx.state.hw_random16_range(500, 1501);
            basealpha = ((ctx.state.hw_random8_range(60, 100) as u32 * AW_SCALE) / 100) as u16;
            age = 0;
            let w_min = (len / 20).min(u16::MAX as usize - 1) as u16;
            let w_max = (len / W_WIDTH_FACTOR).max(len / 20).min(u16::MAX as usize - 1) as u16;
            width = ctx.state.hw_random16_range(w_min, w_max).saturating_add(1).max(1);
            let pct = ctx.state.hw_random8_lim(101) as u64;
            center = (((pct << AW_SHIFT) / 100) * len as u64).min(i32::MAX as u64) as i32;
            goingleft = (ctx.state.hw_random8() & 1) != 0;
            let sf = ctx.state.hw_random8_range(10, 31) as u32;
            speed_factor = (((sf * W_MAX_SPEED) << AW_SHIFT) / (100 * 255)) as u16;
            alive = true;
        }

        // Update cached values
        let half_ttl = (ttl >> 1).max(1) as u32;
        let mut age_factor_cached = if (age as u32) < half_ttl {
            ((age as u32) << AW_SHIFT) / half_ttl
        } else {
            ((ttl.saturating_sub(age) as u32) << AW_SHIFT) / half_ttl
        };
        if age_factor_cached >= AW_SCALE {
            age_factor_cached = AW_SCALE - 1;
        }
        let center_led = center >> AW_SHIFT;
        let wave_start = center_led.saturating_sub(width as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let wave_end = center_led.saturating_add(width as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;

        let d = &mut ctx.state.data;
        wr_i32(d, base, center);
        wr_u32(d, base + 4, age_factor_cached);
        wr_u16(d, base + 8, ttl);
        wr_u16(d, base + 10, age);
        wr_u16(d, base + 12, width);
        wr_u16(d, base + 14, basealpha);
        wr_u16(d, base + 16, speed_factor);
        wr_i16(d, base + 18, wave_start);
        wr_i16(d, base + 20, wave_end);
        d[base + 22] = goingleft as u8;
        d[base + 23] = alive as u8;
        wr_u32(d, base + 24, basecolor);
    }

    let mut bl = 0u8;
    if ctx.segcolor(0) != 0 {
        bl += 1;
    }
    if ctx.segcolor(1) != 0 {
        bl += 1;
    }
    if ctx.segcolor(2) != 0 {
        bl += 1;
    }
    let backlight = gamma8inv(bl);
    let base_bg = rgb32(backlight, backlight, backlight);

    for i in 0..len {
        let mut mixed = base_bg;
        let li = i as i32;
        for j in 0..wave_count {
            let base = j * WAVE_BYTES;
            let wave_start = rd_i16(&ctx.state.data, base + 18) as i32;
            let wave_end = rd_i16(&ctx.state.data, base + 20) as i32;
            if li < wave_start || li > wave_end {
                continue;
            }
            let center = rd_i32(&ctx.state.data, base);
            let age_factor = rd_u32(&ctx.state.data, base + 4) as u64;
            let width = rd_u16(&ctx.state.data, base + 12).max(1) as u64;
            let basealpha = rd_u16(&ctx.state.data, base + 14) as u64;
            let basecolor = rd_u32(&ctx.state.data, base + 24);

            let offset = ((li as i64) << AW_SHIFT).wrapping_sub(center as i64).unsigned_abs();
            let offset_factor = offset / width;
            if offset_factor > AW_SCALE as u64 {
                continue;
            }
            let mut bf = (AW_SCALE as u64) - offset_factor;
            bf = (bf * age_factor) >> AW_SHIFT;
            bf = (bf * basealpha) >> AW_SHIFT;
            let r = ((r_of(basecolor) as u64 * bf) >> AW_SHIFT).min(255) as u8;
            let g = ((g_of(basecolor) as u64 * bf) >> AW_SHIFT).min(255) as u8;
            let b = ((b_of(basecolor) as u64 * bf) >> AW_SHIFT).min(255) as u8;
            let w = ((w_of(basecolor) as u64 * bf) >> AW_SHIFT).min(255) as u8;
            mixed = color_add(mixed, rgbw32(r, g, b, w), false);
        }
        ctx.set_pixel_color(i, mixed);
    }
}

/// 39 / server_id 262 — Stream (`mode_running_random`)
fn mode_running_random(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let cycle_time = 25u32 + (3u32 * (255u32 - ctx.speed as u32));
    let it = ctx.now_ms / cycle_time;
    if ctx.state.call == 0 {
        ctx.state.aux0 = ctx.state.hw_random16();
    }

    let zone_size = (((255 - ctx.intensity) >> 4) as u32) + 1;
    let mut stream_prng = Prng::new(ctx.state.aux0);
    let mut z = it % zone_size;
    let mut nzone = z == 0 && (it as u16) != ctx.state.aux1;

    for i in (0..len).rev() {
        if nzone || z >= zone_size {
            let lastrand = (stream_prng.get_seed() >> 8) as i32;
            let mut diff: i32 = 0;
            let mut tries = 0u32;
            while diff.abs() < 42 && tries < 64 {
                diff = (stream_prng.random16() >> 8) as i32 - lastrand;
                tries += 1;
            }
            if nzone {
                ctx.state.aux0 = stream_prng.get_seed();
                nzone = false;
            }
            z = 0;
        }
        let col = ctx.color_wheel((stream_prng.get_seed() >> 8) as u8);
        ctx.set_pixel_color(i, col);
        z += 1;
    }
    ctx.state.aux1 = it as u16;
}

/// 40 / server_id 263 — Scanner (`mode_larson_scanner`)
/// 60 / server_id 278 — Scanner Dual (`mode_dual_larson_scanner`, `force_dual = true`)
fn mode_larson_scanner(ctx: &mut SegFxCtx, force_dual: bool) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let check1 = force_dual || ctx.o1;
    let speed = (FRAMETIME_FIXED as i64 * map_i64(ctx.speed as i64, 0, 255, 96, 2)).max(1) as u32;

    ctx.fade_out(255 - ctx.intensity);
    let delay = (ctx.c1 as u32) * 25;
    let _ = ctx.state.allocate_data(4);
    let wait_until = if ctx.state.data.len() >= 4 {
        rd_u32(&ctx.state.data, 0)
    } else {
        0
    };
    let remaining = wait_until.wrapping_sub(ctx.now_ms);
    if wait_until != 0 && remaining < delay {
        return;
    }

    let dt_ms = ctx.frametime_ms.max(1) as u64;
    let accum = (ctx.state.step as u64).saturating_add((len as u64).saturating_mul(dt_ms));
    let advance = (accum / speed as u64) as u32;
    ctx.state.step = (accum % speed as u64) as u32;
    if advance == 0 {
        return;
    }

    let index = (ctx.state.aux1 as u32).saturating_add(advance);

    if index > len as u32 {
        ctx.state.aux0 = if ctx.state.aux0 == 0 { 1 } else { 0 };
        ctx.state.aux1 = 0;
        ctx.state.step = 0;
        if ctx.state.data.len() >= 4 {
            let until = if ctx.state.aux0 != 0 || ctx.o2 {
                ctx.now_ms.wrapping_add(delay)
            } else {
                0
            };
            wr_u32(&mut ctx.state.data, 0, until);
        }
    } else {
        let wrap = ctx.palette_solid_wrap();
        let c2 = ctx.segcolor(2);
        let start = (ctx.state.aux1 as usize).min(len);
        let end = (index as usize).min(len);
        let dir = ctx.state.aux0 != 0;
        for i in start..end {
            let j = if dir { i } else { len - 1 - i };
            let c = ctx.color_from_palette_default(j as u16, true, wrap, 0);
            ctx.set_pixel_color(j, c);
            if check1 {
                ctx.set_pixel_color(len - 1 - j, if c2 != 0 { c2 } else { c });
            }
        }
        ctx.state.aux1 = end as u16;
    }
}

/// 44 / server_id 264 — Tetrix (`mode_tetrix`)
fn mode_tetrix(ctx: &mut SegFxCtx) {
    // Layout (20 bytes):
    // 0..4   pos: f32
    // 4..8   speed: f32
    // 8      col: u8
    // 9      phase: u8 (0 = spawn, 1 = wait, 2 = falling, 3 = clearing)
    // 10..12 brick: u16
    // 12..14 stack: u16
    // 16..20 step: u32
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.state.allocate_data(20) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut pos = rd_f32(&ctx.state.data, 0);
    let mut speed_f = rd_f32(&ctx.state.data, 4);
    let mut col_idx = ctx.state.data[8];
    let mut phase = ctx.state.data[9];
    let mut brick = rd_u16(&ctx.state.data, 10);
    let mut stack = rd_u16(&ctx.state.data, 12);
    let mut step = rd_u32(&ctx.state.data, 16);

    if ctx.state.call == 0 {
        stack = 0;
        phase = 3;
        step = ctx.now_ms.wrapping_add(2000);
        if ctx.o1 {
            col_idx = 0;
        }
    }

    if phase == 0 {
        let spd_in = if ctx.speed != 0 {
            ctx.speed as i64
        } else {
            ctx.state.hw_random8_range(1, 255) as i64
        };
        let drop_ms = map_i64(spd_in, 1, 255, 5000, 250).max(1) as f32;
        speed_f = (len as f32 * FRAMETIME_FIXED as f32) / drop_ms;
        pos = len as f32;
        if !ctx.o1 {
            col_idx = ctx.state.hw_random8_lim(15) << 4;
        }
        phase = 1;
        let base_brick = if ctx.intensity != 0 {
            ((ctx.intensity >> 5) + 1) as u32
        } else {
            ctx.state.hw_random8_range(1, 5) as u32
        };
        brick = (base_brick * (1 + (len as u32 >> 6))).min(u16::MAX as u32) as u16;
    }

    if phase == 1 && (ctx.state.hw_random8() >> 6) != 0 {
        phase = 2;
    }

    let bg = ctx.segcolor(1);
    if phase == 2 {
        if pos > stack as f32 {
            pos -= speed_f;
            if pos < stack as f32 {
                pos = stack as f32;
            }
            let p_u = (pos.max(0.0) as usize).min(len);
            let brick_end = p_u.saturating_add(brick as usize);
            let brick_col = ctx.color_from_palette_default(col_idx as u16, false, false, 0);
            for i in p_u..len {
                ctx.set_pixel_color(i, if i < brick_end { brick_col } else { bg });
            }
        } else {
            phase = 0;
            stack = stack.saturating_add(brick);
            if stack as usize >= len {
                phase = 3;
                step = ctx.now_ms.wrapping_add(2000);
            }
        }
    }

    if phase == 3 {
        brick = 0;
        let remaining = step.wrapping_sub(ctx.now_ms);
        if remaining > 0 && remaining <= 2000 {
            for i in 0..len {
                ctx.blend_pixel_color(i, bg, 25);
            }
        } else {
            stack = 0;
            phase = 0;
            step = 0;
            if ctx.o1 {
                col_idx = col_idx.wrapping_add(8);
            }
        }
    }

    let d = &mut ctx.state.data;
    wr_f32(d, 0, pos);
    wr_f32(d, 4, speed_f);
    d[8] = col_idx;
    d[9] = phase;
    wr_u16(d, 10, brick);
    wr_u16(d, 12, stack);
    wr_u32(d, 16, step);
}

/// 45 / server_id 265 — Fire Flicker (`mode_fire_flicker`)
fn mode_fire_flicker(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let cycle_time = 40u32 + (255u32 - ctx.speed as u32);
    let it = ctx.now_ms / cycle_time;
    if ctx.state.step == it {
        return;
    }

    let c0 = ctx.segcolor(0);
    let w = w_of(c0);
    let r = r_of(c0);
    let g = g_of(c0);
    let b = b_of(c0);
    let mut lum = if ctx.palette_id == 0 {
        w.max(r).max(g).max(b)
    } else {
        255
    };
    let div = (((256u32 - ctx.intensity as u32) / 16) + 1) as u8;
    lum /= div;
    let wrap = ctx.palette_solid_wrap();

    for i in 0..len {
        let flicker = ctx.state.hw_random8_lim(lum);
        let col = if ctx.palette_id == 0 {
            rgbw32(
                r.saturating_sub(flicker),
                g.saturating_sub(flicker),
                b.saturating_sub(flicker),
                w.saturating_sub(flicker),
            )
        } else {
            ctx.color_from_palette(i as u16, true, wrap, 0, 255u8.saturating_sub(flicker))
        };
        ctx.set_pixel_color(i, col);
    }
    ctx.state.step = it;
}

/// 47 / server_id 266 — Loading (`mode_loading`)
fn mode_loading(ctx: &mut SegFxCtx) {
    ctx.gradient_base(true);
}

/// 48 / server_id 267 — Rolling Balls (`mode_rolling_balls`)
fn mode_rolling_balls(ctx: &mut SegFxCtx) {
    const MAX_NUM_BALLS: usize = 16;
    const BALL_BYTES: usize = 16;
    // Layout per ball: 0..4 last_bounce_update: u32, 4..8 mass: f32, 8..12 velocity: f32, 12..16 height: f32
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(MAX_NUM_BALLS * BALL_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let num_balls = ((ctx.intensity as usize / 16) + 1).min(MAX_NUM_BALLS);
    let has_col2 = ctx.segcolor(2) != 0;
    let bg = if has_col2 { BLACK } else { ctx.segcolor(1) };

    if ctx.state.call == 0 {
        ctx.fill(bg);
        for i in 0..MAX_NUM_BALLS {
            let base = i * BALL_BYTES;
            let mut vel = 20.0f32 * (ctx.state.hw_random16_range(1000, 10000) as f32 / 10000.0f32);
            if ctx.state.hw_random8() < 128 {
                vel = -vel;
            }
            let h = ctx.state.hw_random16_lim(10000) as f32 / 10000.0f32;
            let m = ctx.state.hw_random16_range(1000, 10000) as f32 / 10000.0f32;
            let d = &mut ctx.state.data;
            wr_u32(d, base, ctx.now_ms);
            wr_f32(d, base + 4, m);
            wr_f32(d, base + 8, vel);
            wr_f32(d, base + 12, h);
        }
    }

    let cfac = (scale8(8, 255 - ctx.speed) as f32 + 1.0f32) * 20000.0f32;
    if ctx.o3 {
        ctx.fade_out(250);
    } else if !ctx.o2 {
        ctx.fill(bg);
    }

    let now = ctx.now_ms;
    let wrap = ctx.palette_solid_wrap();

    for i in 0..num_balls {
        let bi = i * BALL_BYTES;
        let last_i = rd_u32(&ctx.state.data, bi);
        let mass_i = rd_f32(&ctx.state.data, bi + 4);
        let mut vel_i = rd_f32(&ctx.state.data, bi + 8);
        let mut height_i = rd_f32(&ctx.state.data, bi + 12);

        let dt = now.wrapping_sub(last_i) as f32 / cfac;
        let mut this_height = height_i + vel_i * dt;

        if !(-0.5f32..=1.5f32).contains(&this_height) {
            height_i = ctx.state.hw_random16_lim(10000) as f32 / 10000.0f32;
            this_height = height_i;
            wr_u32(&mut ctx.state.data, bi, now);
        }

        if (this_height <= 0.0 && vel_i < 0.0) || (this_height >= 1.0 && vel_i > 0.0) {
            vel_i = -vel_i;
            height_i = this_height;
            wr_u32(&mut ctx.state.data, bi, now);
        }

        if ctx.o1 {
            for j in (i + 1)..num_balls {
                let bj = j * BALL_BYTES;
                let last_j = rd_u32(&ctx.state.data, bj);
                let mass_j = rd_f32(&ctx.state.data, bj + 4);
                let mut vel_j = rd_f32(&ctx.state.data, bj + 8);
                let mut height_j = rd_f32(&ctx.state.data, bj + 12);

                let dv = vel_j - vel_i;
                if dv != 0.0 {
                    let cur_last_i = rd_u32(&ctx.state.data, bi);
                    let dlast = last_j.wrapping_sub(cur_last_i) as i32 as f32;
                    let tcollided = (cfac * (height_i - height_j) + vel_i * dlast) / dv;
                    let elapsed_j = now.wrapping_sub(last_j) as f32;
                    if tcollided > 2.0 && tcollided < elapsed_j {
                        height_i += vel_i * (tcollided + dlast) / cfac;
                        height_j = height_i;
                        let new_last = last_j.wrapping_add((tcollided + 0.5f32) as u32);
                        let msum = (mass_i + mass_j).max(1e-6);
                        let vtmp = vel_i;
                        vel_i = ((mass_i - mass_j) * vtmp + 2.0 * mass_j * vel_j) / msum;
                        vel_j = ((mass_j - mass_i) * vel_j + 2.0 * mass_i * vtmp) / msum;
                        this_height = height_i + vel_i * (now.wrapping_sub(new_last) as f32) / cfac;

                        let d = &mut ctx.state.data;
                        wr_u32(d, bi, new_last);
                        wr_u32(d, bj, new_last);
                        wr_f32(d, bj + 8, vel_j);
                        wr_f32(d, bj + 12, height_j);
                    }
                }
            }
        }

        let color = if ctx.palette_id != 0 {
            ctx.color_from_palette_default(((i * 255) / num_balls.max(1)) as u16, false, wrap, 0)
        } else if has_col2 {
            ctx.segcolor(i % 3)
        } else {
            ctx.segcolor(0)
        };

        let clamped_h = this_height.clamp(0.0, 1.0);
        let pos = ((clamped_h * (len - 1) as f32).round() as usize).min(len - 1);
        ctx.set_pixel_color(pos, color);

        let d = &mut ctx.state.data;
        wr_u32(d, bi, now);
        wr_f32(d, bi + 8, vel_i);
        wr_f32(d, bi + 12, clamped_h);
    }
}

/// 49 / server_id 268 — Fairy (`mode_fairy`)
fn mode_fairy(ctx: &mut SegFxCtx) {
    const FLASHERS_PER_ZONE: usize = 6;
    const MAX_SHIMMER: u32 = 92;
    const FLASHER_BYTES: usize = 4; // 0..2 state_start: u16, 2 state_dur: u8, 3 state_on: u8

    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let mut fairy_prng = Prng::new(5100u16.wrapping_add(ctx.seg_id as u16));
    for i in 0..len {
        let idx = fairy_prng.random8() as u16;
        let col = ctx.color_from_palette_default(idx, false, false, 0);
        ctx.set_pixel_color(i, col);
    }

    if ctx.intensity == 0 {
        return;
    }
    const MAX_FAIRY_DATA: usize = 16_384;
    let flasher_distance = (((255 - ctx.intensity) as usize) / 28) + 1;
    let max_flashers = (MAX_FAIRY_DATA / FLASHER_BYTES).max(1);
    let num_flashers = ((len / flasher_distance) + 1).min(max_flashers);
    let needed = num_flashers * FLASHER_BYTES;
    if !ctx.state.allocate_data(needed) {
        return;
    }

    let now16 = (ctx.now_ms & 0xFFFF) as u16;
    let zones = (num_flashers / FLASHERS_PER_ZONE).max(1);
    let base_in_zone = num_flashers / zones;
    let mut flasher_bri = [0u8; FLASHERS_PER_ZONE * 2 - 1];
    let bg = ctx.segcolor(1);

    for z in 0..zones {
        let first_flasher = z * base_in_zone;
        let flashers_in_zone = if z == zones - 1 {
            num_flashers - (base_in_zone * (zones - 1))
        } else {
            base_in_zone
        }
        .max(1);
        let mut flasher_bri_sum = 0u32;

        for f in first_flasher..(first_flasher + flashers_in_zone) {
            let off = f * FLASHER_BYTES;
            let mut state_start = rd_u16(&ctx.state.data, off);
            let mut state_dur = ctx.state.data[off + 2];
            let mut state_on = ctx.state.data[off + 3] != 0;

            let mut state_time = now16.wrapping_sub(state_start) as u32;
            if state_time > (state_dur as u32) * 10 {
                state_on = !state_on;
                state_dur = if state_on {
                    12u8.saturating_add(
                        ctx.state.hw_random8_lim(12u8.saturating_add((255 - ctx.speed) >> 2)),
                    )
                } else {
                    20u8.saturating_add(
                        ctx.state.hw_random8_lim(6u8.saturating_add((255 - ctx.speed) >> 2)),
                    )
                };
                state_start = now16;
                if state_time < 255 {
                    state_start = state_start.wrapping_sub((255 - state_time) as u16);
                    state_dur = state_dur.saturating_add((26 - state_time / 10) as u8);
                    state_time = 255 - state_time;
                } else {
                    state_time = 0;
                }
                let d = &mut ctx.state.data;
                wr_u16(d, off, state_start);
                d[off + 2] = state_dur;
                d[off + 3] = state_on as u8;
            }
            if state_time > 255 {
                state_time = 255;
            }
            let bri = if state_on {
                state_time as u8
            } else {
                (255 - state_time) as u8
            };
            let local_idx = (f - first_flasher).min(flasher_bri.len() - 1);
            flasher_bri[local_idx] = bri;
            flasher_bri_sum += bri as u32;
        }

        let avg_flasher_bri = flasher_bri_sum / (flashers_in_zone as u32);
        let global_peak_bri = (255u32.saturating_sub((avg_flasher_bri * MAX_SHIMMER) >> 8)) as u8;

        for f in first_flasher..(first_flasher + flashers_in_zone) {
            let local_idx = (f - first_flasher).min(flasher_bri.len() - 1);
            let bri = ((flasher_bri[local_idx] as u32 * global_peak_bri as u32) / 255) as u8;
            let flasher_pos = f * flasher_distance;
            let p_idx = fairy_prng.random8() as u16;
            let f_col = ctx.color_from_palette_default(p_idx, false, false, 0);
            ctx.set_pixel_color(flasher_pos, color_blend(bg, f_col, bri));
            let end = (flasher_pos + flasher_distance).min(len);
            for i in (flasher_pos + 1)..end {
                let pi = fairy_prng.random8() as u16;
                let c = ctx.color_from_palette(pi, false, false, 0, global_peak_bri);
                ctx.set_pixel_color(i, c);
            }
        }
    }
}

/// 50 / server_id 269 — Two Dots (`mode_two_dots`)
fn mode_two_dots(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let delay = 1i64 + ((FRAMETIME_FIXED as i64) << 3) / (len as i64);
    let step_ms = map_i64(ctx.speed as i64, 0, 255, delay << 4, delay).max(1) as u32;
    let it = ctx.now_ms / step_ms;
    let offset = (it as usize) % len;
    let width = ((len * (ctx.intensity as usize + 1)) >> 9).max(1);
    if !ctx.o2 {
        ctx.fill(ctx.segcolor(2));
    }
    let color1 = ctx.segcolor(0);
    let color2 = if ctx.segcolor(1) == ctx.segcolor(2) {
        color1
    } else {
        ctx.segcolor(1)
    };
    for i in 0..width {
        let index_r = (offset + i) % len;
        let index_b = (offset + i + (len >> 1)) % len;
        ctx.set_pixel_color(index_r, color1);
        ctx.set_pixel_color(index_b, color2);
    }
}

/// 51 / server_id 270 — Fairytwinkle (`mode_fairytwinkle`)
fn mode_fairytwinkle(ctx: &mut SegFxCtx) {
    const FLASHER_BYTES: usize = 4;
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(len * FLASHER_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let now16 = (ctx.now_ms & 0xFFFF) as u16;
    let mut fairy_prng = Prng::new(5100u16.wrapping_add(ctx.seg_id as u16));
    let rise_fall_time = 400u32 + (255u32 - ctx.speed as u32) * 3;
    let inv_ix = (255 - ctx.intensity) as u32;
    let max_dur = (rise_fall_time / 100 + (inv_ix >> 2) + 13 + (inv_ix >> 1)).min(255) as u8;
    let bg = ctx.segcolor(1);

    for f in 0..len {
        let off = f * FLASHER_BYTES;
        let mut state_start = rd_u16(&ctx.state.data, off);
        let mut state_dur = ctx.state.data[off + 2];
        let mut state_on = ctx.state.data[off + 3] != 0;

        let mut state_time = now16.wrapping_sub(state_start) as u32;
        if state_time > (state_dur as u32) * 100 {
            state_on = !state_on;
            let init = state_dur == 0;
            if state_on {
                let dur = rise_fall_time / 100
                    + (inv_ix >> 2)
                    + ctx.state.hw_random8_lim((12 + (inv_ix >> 1)).min(255) as u8) as u32
                    + 1;
                state_dur = dur.min(255) as u8;
            } else {
                let dur = rise_fall_time / 100
                    + ctx.state.hw_random8_lim(3 + ((255 - ctx.speed) >> 6)) as u32
                    + 1;
                state_dur = dur.min(255) as u8;
            }
            state_start = now16;
            state_time = 0;
            if init {
                state_start = state_start.wrapping_sub(rise_fall_time as u16);
                let dur = rise_fall_time / 100
                    + ctx.state.hw_random8_lim((12 + (inv_ix >> 1)).min(255) as u8) as u32
                    + 5;
                state_dur = dur.min(255) as u8;
                state_time = rise_fall_time;
            }
        }
        if state_on && state_dur > max_dur {
            state_dur = max_dur;
        }
        let d = &mut ctx.state.data;
        wr_u16(d, off, state_start);
        d[off + 2] = state_dur;
        d[off + 3] = state_on as u8;

        if state_time > rise_fall_time {
            state_time = rise_fall_time;
        }
        let fadeprog = 255u8.saturating_sub(((state_time * 255) / rise_fall_time.max(1)) as u8);
        let flasher_bri = if state_on {
            255 - gamma8(fadeprog)
        } else {
            gamma8(fadeprog)
        };

        let last_r = fairy_prng.get_seed();
        let mut r = last_r;
        let mut diff = 0u16;
        let mut tries = 0u32;
        while diff < 0x4000 && tries < 64 {
            r = fairy_prng.random16();
            diff = r.abs_diff(last_r);
            tries += 1;
        }
        let col = ctx.color_from_palette_default((r >> 8) as u16, false, false, 0);
        ctx.set_pixel_color(f, color_blend(bg, col, flasher_bri));
    }
}

/// 52 / server_id 271 — Running Dual (`mode_running_dual`)
fn mode_running_dual(ctx: &mut SegFxCtx) {
    ctx.running_base(false, true);
}

/// 53 / server_id 272 — Image (`mode_image`)
fn mode_image(ctx: &mut SegFxCtx) {
    if let Some(media) = ctx.media {
        if !media.gif.frames.is_empty() && media.gif.width > 0 && media.gif.height > 0 {
            let frame_idx = ctx.now_ms as u64 / 24;
            if is_matrix_ctx(ctx) {
                for y in 0..ctx.height {
                    for x in 0..ctx.width {
                        let rgb = media.render_gif_pixel_at_fps(x, y, frame_idx, 42);
                        ctx.set_pixel_color_xy(x as i32, y as i32, rgb_to_color(rgb));
                    }
                }
            } else {
                for i in 0..ctx.len {
                    let rgb = media.render_gif_pixel_at_fps(i, 0, frame_idx, 42);
                    ctx.set_pixel_color(i, rgb_to_color(rgb));
                }
            }
            if ctx.intensity > 0 {
                ctx.blur(ctx.intensity, false);
            }
            return;
        }
    }
    ctx.fill(ctx.segcolor(0));
}

/// 54 / server_id 273 — Chase 3 (`mode_tricolor_chase`)
fn mode_tricolor_chase(ctx: &mut SegFxCtx) {
    let c2 = ctx.segcolor(2);
    let c0 = ctx.segcolor(0);
    ctx.tricolor_chase(c2, c0);
}

/// 55 / server_id 274 — Tri Wipe (`mode_tricolor_wipe`)
fn mode_tricolor_wipe(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let cycle_time = 1000u32 + (255u32 - ctx.speed as u32) * 200;
    let perc = ctx.now_ms % cycle_time;
    let prog = ((perc as u64 * 65535) / cycle_time as u64) as u64;
    let led_index = ((prog * len as u64 * 3) >> 16) as usize;
    let wrap = ctx.palette_solid_wrap();

    for i in 0..len {
        let c = ctx.color_from_palette_default(i as u16, true, wrap, 2);
        ctx.set_pixel_color(i, c);
    }

    let c0 = ctx.segcolor(0);
    let c1 = ctx.segcolor(1);
    if led_index < len {
        let led_offset = led_index;
        for i in 0..len {
            ctx.set_pixel_color(i, if i > led_offset { c0 } else { c1 });
        }
    } else if led_index < len * 2 {
        let led_offset = led_index - len;
        for i in (led_offset + 1)..len {
            ctx.set_pixel_color(i, c1);
        }
    } else {
        let led_offset = (led_index - len * 2).min(len - 1);
        for i in 0..=led_offset {
            ctx.set_pixel_color(i, c0);
        }
    }
}

/// 56 / server_id 275 — Tri Fade (`mode_tricolor_fade`)
fn mode_tricolor_fade(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let counter = (ctx.now_ms.wrapping_mul(((ctx.speed as u32) >> 3) + 1)) as u16;
    let prog = ((counter as u32) * 768) >> 16;

    let (color1, color2, stage) = if prog < 256 {
        (ctx.segcolor(0), ctx.segcolor(1), 0u8)
    } else if prog < 512 {
        (ctx.segcolor(1), ctx.segcolor(2), 1u8)
    } else {
        (ctx.segcolor(2), ctx.segcolor(0), 2u8)
    };

    let stp = prog as u8;
    let wrap = ctx.palette_solid_wrap();
    for i in 0..len {
        let color = match stage {
            2 => {
                let p = ctx.color_from_palette_default(i as u16, true, wrap, 2);
                color_blend(p, color2, stp)
            }
            1 => {
                let p = ctx.color_from_palette_default(i as u16, true, wrap, 2);
                color_blend(color1, p, stp)
            }
            _ => color_blend(color1, color2, stp),
        };
        ctx.set_pixel_color(i, color);
    }
}

/// 57 / server_id 276 — Lightning (`mode_lightning`)
fn mode_lightning(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let ledstart = ctx.state.hw_random16_lim(len.min(u16::MAX as usize) as u16) as usize;
    let rem_len = len.saturating_sub(ledstart).max(1).min(u16::MAX as usize) as u16;
    let ledlen = 1 + ctx.state.hw_random16_lim(rem_len) as usize;
    let div = ctx.state.hw_random8_range(1, 3).max(1);
    let mut bri = 255 / div;

    if ctx.state.aux1 == 0 {
        let flashes = ctx.state.hw_random8_range(4, 4 + ctx.intensity / 20);
        ctx.state.aux1 = (flashes as u16) * 2;
        bri = 52;
        ctx.state.aux0 = 200;
    }

    if !ctx.o2 {
        ctx.fill(ctx.segcolor(1));
    }

    if ctx.state.aux1 > 3 && (ctx.state.aux1 & 1) == 0 {
        let wrap = ctx.palette_solid_wrap();
        let end = (ledstart + ledlen).min(len);
        for i in ledstart..end {
            let c = ctx.color_from_palette(i as u16, true, wrap, 0, bri);
            ctx.set_pixel_color(i, c);
        }
        ctx.state.aux1 -= 1;
        ctx.state.step = ctx.now_ms;
    } else if ctx.now_ms.wrapping_sub(ctx.state.step) > ctx.state.aux0 as u32 {
        ctx.state.aux1 = ctx.state.aux1.saturating_sub(1);
        if ctx.state.aux1 < 2 {
            ctx.state.aux1 = 0;
        }
        ctx.state.aux0 = 50u16 + ctx.state.hw_random8_lim(100) as u16;
        if ctx.state.aux1 == 2 {
            ctx.state.aux0 = (ctx.state.hw_random8_lim(255 - ctx.speed) as u16) * 100;
        }
        ctx.state.step = ctx.now_ms;
    }
}

/// 58 / server_id 277 — ICU (`mode_icu`)
fn mode_icu(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let now16 = ctx.now_ms as u16;
    let space = (ctx.intensity as usize >> 3) + 2;
    let eye_gap = len / space;
    let max_dest = len.saturating_sub(eye_gap).max(1);
    let max_idx = max_dest.saturating_sub(1);
    let mut dest = (ctx.state.aux1 as usize).min(max_idx);
    ctx.state.aux0 = ctx.state.aux0.min(max_idx as u16);
    let mut state = ctx.state.step >> 16;
    let mut next_update = if ctx.state.call == 0 {
        now16
    } else {
        (ctx.state.step & 0xFFFF) as u16
    };

    let pindex = map_i64(dest as i64, 0, max_dest as i64, 0, 255).clamp(0, 255) as u16;
    let col = ctx.color_from_palette_default(pindex, false, false, 0);
    let bgcol = if ctx.o2 { BLACK } else { ctx.segcolor(1) };
    ctx.fill(bgcol);

    if state != 1 {
        ctx.set_pixel_color(dest, col);
        ctx.set_pixel_color(dest + eye_gap, col);
        if state == 3 {
            if ctx.state.aux0 as usize > dest {
                dest = dest.saturating_add(1).min(max_idx);
            } else if (ctx.state.aux0 as usize) < dest {
                dest = dest.saturating_sub(1);
            }
            ctx.set_pixel_color(dest, col);
            ctx.set_pixel_color(dest + eye_gap, col);
        }
    }

    if (now16.wrapping_sub(next_update) as i16) >= 0 {
        match state {
            0 => {
                state += 1;
                if ctx.state.hw_random8_lim(6) == 0 {
                    next_update = now16.wrapping_add(200);
                } else {
                    // Fall through to blink -> pause2
                    next_update = now16.wrapping_add(500).wrapping_add(ctx.state.hw_random16_lim(1000));
                    state += 1;
                }
            }
            1 => {
                next_update = now16.wrapping_add(500).wrapping_add(ctx.state.hw_random16_lim(1000));
                state += 1;
            }
            2 => {
                ctx.state.aux0 = ctx.state.hw_random16_lim(max_dest.min(u16::MAX as usize) as u16);
                next_update = now16;
                state += 1;
            }
            _ => {
                ctx.state.aux1 = dest as u16;
                next_update = now16.wrapping_add(speed_formula_l(ctx.speed, len) as u16);
                if ctx.state.aux0 as usize == dest {
                    next_update =
                        now16.wrapping_add(500).wrapping_add(ctx.state.hw_random16_lim(1000));
                    state = 0;
                }
            }
        }
    }
    ctx.state.step = (state << 16) | (next_update as u32);
}

/// 61 / server_id 279 — Stream 2 (`mode_random_chase`)
fn mode_random_chase(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if ctx.state.call == 0 {
        let r = ctx.state.prng.random8();
        let g = ctx.state.prng.random8();
        let b = ctx.state.prng.random8();
        ctx.state.step = rgb32(r, g, b);
        ctx.state.aux0 = ctx.state.prng.random16();
    }
    let prev_seed = ctx.state.prng.get_seed();
    let cycle_time = 25u32 + (3u32 * (255u32 - ctx.speed as u32));
    let it = ctx.now_ms / cycle_time;
    let mut color = ctx.state.step;
    ctx.state.prng.set_seed(ctx.state.aux0);

    for i in (0..len).rev() {
        let r = if ctx.state.prng.random8_lim(6) != 0 {
            r_of(color)
        } else {
            ctx.state.prng.random8()
        };
        let g = if ctx.state.prng.random8_lim(6) != 0 {
            g_of(color)
        } else {
            ctx.state.prng.random8()
        };
        let b = if ctx.state.prng.random8_lim(6) != 0 {
            b_of(color)
        } else {
            ctx.state.prng.random8()
        };
        color = rgb32(r, g, b);
        ctx.set_pixel_color(i, color);
        if i == len - 1 && ctx.state.aux1 != (it as u16) {
            ctx.state.step = color;
            ctx.state.aux0 = ctx.state.prng.get_seed();
        }
    }
    ctx.state.aux1 = it as u16;
    ctx.state.prng.set_seed(prev_seed);
}

/// 62 / server_id 280 — Oscillate (`mode_oscillate`)
fn mode_oscillate(ctx: &mut SegFxCtx) {
    const NUM_OSC: usize = 3;
    const OSC_BYTES: usize = 5; // 0..2 pos: u16, 2 size: u8, 3 dir: i8, 4 speed: u8
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(NUM_OSC * OSC_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    if ctx.state.call == 0 {
        let init = [
            ((len / 4) as u16, (len / 8) as u8, 1i8, 1u8),
            (((len / 4) * 3) as u16, (len / 8) as u8, 1i8, 2u8),
            (((len / 4) * 2) as u16, (len / 8) as u8, -1i8, 1u8),
        ];
        let d = &mut ctx.state.data;
        for (i, (p, sz, dr, sp)) in init.iter().enumerate() {
            let b = i * OSC_BYTES;
            wr_u16(d, b, *p);
            d[b + 2] = *sz;
            d[b + 3] = *dr as u8;
            d[b + 4] = *sp;
        }
    }

    let cycle_time = 20u32 + (2u32 * (255u32 - ctx.speed as u32));
    let it = ctx.now_ms / cycle_time;
    let moved = it != ctx.state.step;
    let new_size = (len / (3 + (ctx.intensity as usize / 8))).min(255) as u8;

    let mut pos_arr = [0u16; NUM_OSC];
    let mut size_arr = [0u8; NUM_OSC];

    for i in 0..NUM_OSC {
        let b = i * OSC_BYTES;
        let mut pos = rd_u16(&ctx.state.data, b);
        let mut dir = ctx.state.data[b + 3] as i8;
        let mut spd = ctx.state.data[b + 4];
        if moved {
            let delta = (dir as i16).wrapping_mul(spd as i16) as u16;
            pos = pos.wrapping_add(delta);
        }
        if dir == -1 && (pos as usize) > len.saturating_mul(2) {
            pos = 0;
            dir = 1;
            spd = if ctx.speed > 100 {
                ctx.state.hw_random8_range(2, 4)
            } else {
                ctx.state.hw_random8_range(1, 3)
            };
        }
        if dir == 1 && (pos as usize) >= len - 1 {
            pos = (len - 1).min(u16::MAX as usize) as u16;
            dir = -1;
            spd = if ctx.speed > 100 {
                ctx.state.hw_random8_range(2, 4)
            } else {
                ctx.state.hw_random8_range(1, 3)
            };
        }
        let d = &mut ctx.state.data;
        wr_u16(d, b, pos);
        d[b + 2] = new_size;
        d[b + 3] = dir as u8;
        d[b + 4] = spd;
        pos_arr[i] = pos;
        size_arr[i] = new_size;
    }

    for i in 0..len {
        let mut color = BLACK;
        let ii = i as i32;
        for j in 0..NUM_OSC {
            let p = pos_arr[j] as i32;
            let sz = size_arr[j] as i32;
            if ii >= p - sz && ii <= p + sz {
                let cj = ctx.segcolor(j);
                color = if color == BLACK {
                    cj
                } else {
                    color_blend(color, cj, 128)
                };
            }
        }
        ctx.set_pixel_color(i, color);
    }

    ctx.state.step = it;
}

/// 65 / server_id 281 — Palette (`mode_palette`)
fn mode_palette(ctx: &mut SegFxCtx) {
    let is_matrix = is_matrix_ctx(ctx);
    let cols = if is_matrix { ctx.width } else { ctx.len } as i32;
    let rows = if is_matrix {
        ctx.height
    } else {
        ctx.all_segments_meta.len().max(1)
    } as i32;
    if cols <= 0 || rows <= 0 {
        return;
    }

    let input_shift = ctx.speed as i32;
    let input_size = ctx.intensity as i32;
    let input_rotation = ctx.c1 as i32;
    let input_animate_shift = ctx.o1;
    let input_animate_rotation = ctx.o2;
    let input_assume_square = ctx.o3;

    let theta: f32 = if !input_animate_rotation {
        (input_rotation + 128) as f32 * (std::f32::consts::PI / 256.0)
    } else {
        ((ctx.now_ms.wrapping_mul(((input_rotation >> 4) + 1) as u32)) & 0xFFFF) as f32
            * (std::f32::consts::TAU / 65535.0)
    };
    let sin_theta = sin_approx(theta);
    let cos_theta = cos_approx(theta);

    let max_x = (cols - 1).max(1) as f32;
    let max_y = (rows - 1).max(1) as f32;
    let max_x_in = if input_assume_square { max_x } else { 1.0 };
    let max_y_in = if input_assume_square { max_y } else { 1.0 };
    let max_x_out = if !input_assume_square { max_x } else { 1.0 };
    let max_y_out = if !input_assume_square { max_y } else { 1.0 };
    let center_x = max_x_out * 0.5;
    let center_y = max_y_out * 0.5;
    let scale = (sin_theta.abs() + (cos_theta.abs() * max_y_out / max_x_out)).max(1e-6);

    let y_from = if is_matrix {
        0
    } else {
        ctx.all_segments_meta
            .iter()
            .position(|&(id, _, _)| id == ctx.seg_id)
            .unwrap_or(0) as i32
    };
    let y_to = if is_matrix { max_y as i32 } else { y_from };

    let palette_offset: i32 = if !input_animate_shift {
        input_shift
    } else {
        (((ctx.now_ms.wrapping_mul(((input_shift >> 3) + 1) as u32)) & 0xFFFF) >> 8) as i32
    };

    for y in y_from..=y_to {
        let yt_cos_theta = (cos_theta * (y as f32 - center_y * max_y_in)) / (max_y_in * scale);
        for x in 0..cols {
            let xt_sin_theta = (sin_theta * (x as f32 - center_x * max_x_in)) / (max_x_in * scale);
            let source_x = xt_sin_theta + yt_cos_theta + center_x;
            let mut color_index = ((source_x.clamp(0.0, max_x_out) * 255.0) / max_x_out) as i32;
            if input_size <= 128 {
                color_index = (color_index * input_size) / 128;
            } else {
                color_index = ((input_size - 112) * color_index) / 16;
            }
            color_index -= palette_offset;
            let color = ctx.color_wheel(color_index as u8);
            if is_matrix {
                ctx.set_pixel_color_xy(x, y, color);
            } else {
                ctx.set_pixel_color(x as usize, color);
            }
        }
    }
}

/// 69 / server_id 282 — Fill Noise (`mode_fillnoise8`)
fn mode_fillnoise8(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if ctx.state.call == 0 {
        ctx.state.step = ctx.state.hw_random();
    }
    let wrap = ctx.palette_solid_wrap();
    const NOISE_SCALE: usize = 30;
    for i in 0..len {
        let x = (i.wrapping_mul(NOISE_SCALE)) as u16;
        let y = (ctx.state.step as u16).wrapping_add(x);
        let index = perlin8_2d(x, y) as u16;
        let col = ctx.color_from_palette_default(index, false, wrap, 0);
        ctx.set_pixel_color(i, col);
    }
    ctx.state.step = ctx
        .state
        .step
        .wrapping_add(beatsin8_t(ctx.now_ms, ctx.speed as u16, 1, 6, 0, 0) as u32);
}

/// 70 / server_id 283 — Noise 1 (`mode_noise16_1`)
fn mode_noise16_1(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    const SCALE: u32 = 320;
    ctx.state.step = ctx.state.step.wrapping_add(1 + (ctx.speed as u32 / 16));
    let wrap = ctx.palette_solid_wrap();
    let shift_x = beatsin8_t(ctx.now_ms, 11, 0, 255, 0, 0) as u32;
    let shift_y = ctx.state.step / 42;
    let real_z = ctx.state.step;

    for i in 0..len {
        let real_x = (i as u32).wrapping_add(shift_x).wrapping_mul(SCALE);
        let real_y = (i as u32).wrapping_add(shift_y).wrapping_mul(SCALE);
        let noise = (perlin16_3d(real_x, real_y, real_z) >> 8) as u8;
        let index = sin8_t(noise.wrapping_mul(3)) as u16;
        let col = ctx.color_from_palette_default(index, false, wrap, 0);
        ctx.set_pixel_color(i, col);
    }
}

/// 71 / server_id 284 — Noise 2 (`mode_noise16_2`)
fn mode_noise16_2(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    const SCALE: u32 = 1000;
    ctx.state.step = ctx.state.step.wrapping_add(1 + (ctx.speed as u32 >> 1));
    let wrap = ctx.palette_solid_wrap();
    let shift_x = ctx.state.step >> 6;

    for i in 0..len {
        let real_x = (i as u32).wrapping_add(shift_x).wrapping_mul(SCALE);
        let noise = (perlin16_3d(real_x, 0, 4223) >> 8) as u8;
        let index = sin8_t(noise.wrapping_mul(3)) as u16;
        let col = ctx.color_from_palette(index, false, wrap, 0, noise);
        ctx.set_pixel_color(i, col);
    }
}

/// 72 / server_id 285 — Noise 3 (`mode_noise16_3`)
fn mode_noise16_3(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    const SCALE: u32 = 800;
    ctx.state.step = ctx.state.step.wrapping_add(1 + ctx.speed as u32);
    let wrap = ctx.palette_solid_wrap();
    let real_z = ctx.state.step.wrapping_mul(8);

    for i in 0..len {
        let real_x = (i as u32).wrapping_add(4223).wrapping_mul(SCALE);
        let real_y = (i as u32).wrapping_add(1234).wrapping_mul(SCALE);
        let noise = (perlin16_3d(real_x, real_y, real_z) >> 8) as u8;
        let index = sin8_t(noise.wrapping_mul(3)) as u16;
        let col = ctx.color_from_palette(index, false, wrap, 0, noise);
        ctx.set_pixel_color(i, col);
    }
}

/// 73 / server_id 286 — Noise 4 (`mode_noise16_4`)
fn mode_noise16_4(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    let stp = (ctx.now_ms.wrapping_mul(ctx.speed as u32)) >> 7;
    let wrap = ctx.palette_solid_wrap();
    for i in 0..len {
        let index = perlin16_2d((i as u32) << 12, stp);
        let col = ctx.color_from_palette_default(index, false, wrap, 0);
        ctx.set_pixel_color(i, col);
    }
}

/// 77 / server_id 287 — Copy Segment (`mode_copy_segment`)
fn mode_copy_segment(ctx: &mut SegFxCtx) {
    let source_id = ctx.c3;
    let Some((_, src_start, src_len)) = ctx
        .all_segments_meta
        .iter()
        .copied()
        .find(|&(id, _, _)| id == source_id)
    else {
        ctx.fade_to_black_by(5);
        return;
    };
    if source_id == ctx.seg_id {
        ctx.fade_to_black_by(5);
        return;
    }
    let hue_shift = ctx.intensity as i32;
    let sat_change = ctx.c1 as i32;
    let val_change = ctx.c2 as i32;

    if is_matrix_ctx(ctx) {
        let w = ctx.width;
        let h = ctx.height;
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = if ctx.o1 { (y, x) } else { (x, y) };
                let off = sy.saturating_mul(w).saturating_add(sx);
                let raw = if sx < w && sy < h && off < src_len {
                    ctx.all_logical_prev
                        .get(src_start.saturating_add(off))
                        .copied()
                        .unwrap_or([0, 0, 0])
                } else {
                    [0, 0, 0]
                };
                let c = adjust_color(rgb_to_color(raw), hue_shift, sat_change, val_change);
                ctx.set_pixel_color_xy(x as i32, y as i32, c);
            }
        }
    } else {
        let len = ctx.seg_len();
        for i in 0..len {
            let raw = if i < src_len {
                ctx.all_logical_prev
                    .get(src_start.saturating_add(i))
                    .copied()
                    .unwrap_or([0, 0, 0])
            } else {
                [0, 0, 0]
            };
            let c = adjust_color(rgb_to_color(raw), hue_shift, sat_change, val_change);
            ctx.set_pixel_color(i, c);
        }
    }
}

/// 82 / server_id 288 — Halloween Eyes (`mode_halloween_eyes`)
fn mode_halloween_eyes(ctx: &mut SegFxCtx) {
    // Layout (16 bytes):
    // 0     state: u8 (0=initOn, 1=on, 2=blink, 3=initOff, 4=off)
    // 1     color: u8
    // 2..4  start_pos: u16
    // 4..6  duration: u16
    // 6..10 start_time: u32
    // 10..14 blink_end_time: u32
    // 14..16 row_y: u16 (stored here instead of mutating ctx.offset)
    const EYE_INIT_ON: u8 = 0;
    const EYE_ON: u8 = 1;
    const EYE_BLINK: u8 = 2;
    const EYE_INIT_OFF: u8 = 3;
    const EYE_OFF: u8 = 4;

    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let is_matrix = is_matrix_ctx(ctx);
    let max_width = if is_matrix { ctx.width } else { len };
    let eye_space = if is_matrix { ctx.width >> 4 } else { len >> 5 }.max(2);
    let eye_width = eye_space / 2;
    let eye_length = 2 * eye_width + eye_space;
    if eye_length >= max_width {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.state.allocate_data(16) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    if !ctx.o2 {
        ctx.fill(ctx.segcolor(1));
    }

    let mut state = ctx.state.data[0] % 5;
    let mut color_idx = ctx.state.data[1];
    let mut start_pos = rd_u16(&ctx.state.data, 2);
    let mut duration = rd_u16(&ctx.state.data, 4).max(1) as u32;
    let mut start_time = rd_u32(&ctx.state.data, 6);
    let mut blink_end_time = rd_u32(&ctx.state.data, 10);
    let mut row_y = rd_u16(&ctx.state.data, 14);

    let mut elapsed_time = ctx.now_ms.wrapping_sub(start_time).min(u16::MAX as u32);
    let ix = ctx.intensity as u32;
    let spd = ctx.speed as u32;

    if state == EYE_INIT_ON {
        let max_start = max_width.saturating_sub(eye_length + 1).min(u16::MAX as usize) as u16;
        start_pos = ctx.state.hw_random16_lim(max_start);
        color_idx = ctx.state.hw_random8();
        if is_matrix {
            row_y = ctx.state.hw_random16_lim((ctx.height.min(u16::MAX as usize)) as u16);
        }
        duration = 128 + ctx.state.hw_random16_lim((ix * 64).min(u16::MAX as u32) as u16) as u32;
        start_time = ctx.now_ms;
        elapsed_time = 0;
        state = EYE_ON;
    }

    if state == EYE_ON {
        let start_2nd = start_pos as usize + eye_width + eye_space;
        duration = duration.min(128 + ix * 64).max(1);
        let fade_in = (elapsed_time.saturating_mul(256 * 8)) / duration;
        let bg = ctx.segcolor(1);
        let eye_color = ctx.color_from_palette_default(color_idx as u16, false, false, 0);
        let mut c = eye_color;
        if fade_in < 256 {
            c = color_blend(bg, eye_color, fade_in as u8);
        } else if elapsed_time > 1024 {
            let remaining = duration.saturating_sub(elapsed_time);
            if remaining > 1024 && ctx.state.hw_random8() < 4 {
                c = bg;
                state = EYE_BLINK;
                blink_end_time = ctx.now_ms.wrapping_add(ctx.state.hw_random8_range(8, 128) as u32);
            }
        }
        if c != bg {
            for i in 0..eye_width {
                if is_matrix {
                    ctx.set_pixel_color_xy((start_pos as usize + i) as i32, row_y as i32, c);
                    ctx.set_pixel_color_xy((start_2nd + i) as i32, row_y as i32, c);
                } else {
                    ctx.set_pixel_color(start_pos as usize + i, c);
                    ctx.set_pixel_color(start_2nd + i, c);
                }
            }
        }
    } else if state == EYE_BLINK {
        if (ctx.now_ms.wrapping_sub(blink_end_time) as i32) >= 0 {
            state = EYE_ON;
        }
    } else if state == EYE_INIT_OFF {
        let base = (spd * 128).max(128);
        duration = base + ctx.state.hw_random16_lim(base.min(u16::MAX as u32) as u16) as u32;
        state = EYE_OFF;
        duration = duration.min(2 * base);
    } else if state == EYE_OFF {
        let base = (spd * 128).max(128);
        duration = duration.min(2 * base);
    } else {
        state = EYE_INIT_ON;
    }

    if elapsed_time > duration {
        state = match state {
            EYE_INIT_ON | EYE_ON | EYE_BLINK => EYE_INIT_OFF,
            _ => EYE_INIT_ON,
        };
        start_time = ctx.now_ms;
    }

    let d = &mut ctx.state.data;
    d[0] = state;
    d[1] = color_idx;
    wr_u16(d, 2, start_pos);
    wr_u16(d, 4, duration.min(u16::MAX as u32) as u16);
    wr_u32(d, 6, start_time);
    wr_u32(d, 10, blink_end_time);
    wr_u16(d, 14, row_y);
}

/// 83 / server_id 289 — Solid Pattern (`mode_static_pattern`)
fn mode_static_pattern(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    let lit = 1usize + ctx.speed as usize;
    let unlit = 1usize + ctx.intensity as usize;
    let mut drawing_lit = true;
    let mut cnt = 0usize;
    let wrap = ctx.palette_solid_wrap();
    let bg = ctx.segcolor(1);

    for i in 0..len {
        let c = if drawing_lit {
            ctx.color_from_palette_default(i as u16, true, wrap, 0)
        } else {
            bg
        };
        ctx.set_pixel_color(i, c);
        cnt += 1;
        if cnt >= if drawing_lit { lit } else { unlit } {
            cnt = 0;
            drawing_lit = !drawing_lit;
        }
    }
}

/// 84 / server_id 290 — Solid Pattern Tri (`mode_tri_static_pattern`)
fn mode_tri_static_pattern(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    let seg_size = (ctx.intensity as usize >> 5) + 1;
    let mut curr_seg = 0usize;
    let mut curr_seg_count = 0usize;
    for i in 0..len {
        let c = ctx.segcolor(curr_seg % 3);
        ctx.set_pixel_color(i, c);
        curr_seg_count += 1;
        if curr_seg_count >= seg_size {
            curr_seg += 1;
            curr_seg_count = 0;
        }
    }
}

/// 85 / server_id 291 — Spots (`mode_spots`)
fn mode_spots(ctx: &mut SegFxCtx) {
    ctx.spots_base(((255 - ctx.speed) as u16) << 8);
}

/// 86 / server_id 292 — Spots Fade (`mode_spots_fade`)
fn mode_spots_fade(ctx: &mut SegFxCtx) {
    let counter = (ctx.now_ms.wrapping_mul(((ctx.speed as u32) >> 2) + 8)) as u16;
    let t = triwave16(counter);
    let tr = (t >> 1) + (t >> 2);
    ctx.spots_base(tr);
}

/// 87 / server_id 293 — Glitter (`mode_glitter`)
fn mode_glitter(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.o2 {
        let mut counter = 0u32;
        if ctx.speed != 0 {
            counter = (ctx.now_ms.wrapping_mul(((ctx.speed as u32) >> 3) + 1)) & 0xFFFF;
            counter >>= 8;
        }
        let no_wrap = ctx.palette_blend == 2 || (ctx.palette_blend == 0 && ctx.speed == 0);
        for i in 0..len {
            let mut color_index = (((i * 255) / len) as u32).wrapping_sub(counter) & 0xFF;
            if no_wrap {
                color_index = map_i64(color_index as i64, 0, 255, 0, 240) as u32;
            }
            let c = ctx.color_from_palette_default(color_index as u16, false, true, 255);
            ctx.set_pixel_color(i, c);
        }
    }
    let gc = if ctx.segcolor(2) != 0 {
        ctx.segcolor(2)
    } else {
        ULTRAWHITE
    };
    ctx.glitter_base(ctx.intensity, gc);
}

/// 89 / server_id 294 — Fireworks Starburst (`mode_starburst`)
fn mode_starburst(ctx: &mut SegFxCtx) {
    const STARBURST_MAX_FRAG: usize = 10;
    const STAR_BYTES: usize = 20 + STARBURST_MAX_FRAG * 4; // 60 bytes
    // 0..4   color: u32
    // 4..8   birth: u32
    // 8..12  last: u32
    // 12..16 vel: f32
    // 16..18 pos: u16
    // 20..60 fragment: [f32; 10]

    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut max_data = FAIR_DATA_PER_SEG;
    let segs = ctx.all_segments_meta.len().max(1);
    if segs <= MAX_NUM_SEGMENTS / 2 {
        max_data *= 2;
    }
    if segs <= MAX_NUM_SEGMENTS / 4 {
        max_data *= 2;
    }
    let max_stars = (max_data / STAR_BYTES).max(1);
    let num_stars = (1 + (len >> 3)).min(max_stars);
    let needed = num_stars * STAR_BYTES;
    if !ctx.state.allocate_data(needed) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let it = ctx.now_ms.max(1);
    const MAX_SPEED: f32 = 375.0;
    const PARTICLE_IGNITION: f32 = 250.0;
    const PARTICLE_FADE_TIME: f32 = 1500.0;

    let chance = 144u8.saturating_sub(ctx.speed >> 1).max(1);
    for j in 0..num_stars {
        let base = j * STAR_BYTES;
        let birth = rd_u32(&ctx.state.data, base + 4);
        if ctx.state.hw_random8_lim(chance) == 0 && birth == 0 {
            let start_pos = ctx
                .state
                .hw_random16_lim((len - 1).min(u16::MAX as usize) as u16);
            let multiplier = ctx.state.hw_random8() as f32 / 255.0;
            let r_col = ctx.state.hw_random8();
            let color = ctx.color_wheel(r_col) & 0x00FF_FFFF;
            let vel = MAX_SPEED * (ctx.state.hw_random8() as f32 / 255.0) * multiplier;
            let num = ctx
                .state
                .hw_random8_range(3, 6 + (ctx.intensity >> 5))
                .min(STARBURST_MAX_FRAG as u8) as usize;

            let d = &mut ctx.state.data;
            wr_u32(d, base, color);
            wr_u32(d, base + 4, it);
            wr_u32(d, base + 8, it);
            wr_f32(d, base + 12, vel);
            wr_u16(d, base + 16, start_pos);
            for i in 0..STARBURST_MAX_FRAG {
                wr_f32(d, base + 20 + i * 4, if i < num { start_pos as f32 } else { -1.0 });
            }
        }
    }

    let bg = ctx.segcolor(1);
    if !ctx.o2 {
        ctx.fill(bg);
    }

    for j in 0..num_stars {
        let base = j * STAR_BYTES;
        let birth = rd_u32(&ctx.state.data, base + 4);
        let last = rd_u32(&ctx.state.data, base + 8);
        let mut vel = rd_f32(&ctx.state.data, base + 12);
        let pos = rd_u16(&ctx.state.data, base + 16) as f32;
        let star_col = rd_u32(&ctx.state.data, base) & 0x00FF_FFFF;

        if birth != 0 {
            let dt = it.wrapping_sub(last) as f32 / 1000.0;
            for i in 0..STARBURST_MAX_FRAG {
                let fo = base + 20 + i * 4;
                let mut frag = rd_f32(&ctx.state.data, fo);
                if frag >= 0.0 {
                    let var = (i >> 1) as f32;
                    frag += vel * dt * (var / 3.0);
                    wr_f32(&mut ctx.state.data, fo, frag);
                }
            }
            vel -= 3.0 * vel * dt;
            let d = &mut ctx.state.data;
            wr_u32(d, base + 8, it);
            wr_f32(d, base + 12, vel);
        }

        let mut fade = 0.0f32;
        if birth == 0 {
            continue;
        }
        let age = it.wrapping_sub(birth) as f32;
        let c = if age < PARTICLE_IGNITION {
            color_blend(WHITE, star_col, (254.5 * (age / PARTICLE_IGNITION)) as u8)
        } else if age > PARTICLE_IGNITION + PARTICLE_FADE_TIME {
            fade = 1.0;
            wr_u32(&mut ctx.state.data, base + 4, 0);
            for i in 0..STARBURST_MAX_FRAG {
                wr_f32(&mut ctx.state.data, base + 20 + i * 4, -1.0);
            }
            bg
        } else {
            fade = (age - PARTICLE_IGNITION) / PARTICLE_FADE_TIME;
            color_blend(star_col, bg, (254.5 * fade) as u8)
        };

        let particle_size = (1.0 - fade) * 2.0;
        for index in 0..(STARBURST_MAX_FRAG * 2) {
            let mirrored = (index & 1) != 0;
            let i = index >> 1;
            let frag = rd_f32(&ctx.state.data, base + 20 + i * 4);
            if frag >= 0.0 {
                let mut loc = frag;
                if mirrored {
                    loc -= (loc - pos) * 2.0;
                }
                let start = (loc - particle_size).max(0.0) as usize;
                let mut end = (loc + particle_size).max(0.0) as usize;
                if start == end {
                    end += 1;
                }
                let end = end.min(len);
                for p in start..end {
                    ctx.set_pixel_color(p, c);
                }
            }
        }
    }
}

/// 90 / server_id 295 — Fireworks 1D (`mode_exploding_fireworks`)
fn mode_exploding_fireworks(ctx: &mut SegFxCtx) {
    const SPARK_BYTES: usize = 20;
    // 0..4   pos: f32
    // 4..8   pos_x: f32
    // 8..12  vel: f32
    // 12..16 vel_x: f32
    // 16..18 col: u16
    // 18     col_index: u8
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let is_matrix = is_matrix_ctx(ctx);
    let cols = if is_matrix { ctx.width } else { 1 };
    let rows = if is_matrix { ctx.height } else { len };
    if cols == 0 || rows <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut max_data = FAIR_DATA_PER_SEG;
    let segs = ctx.all_segments_meta.len().max(1);
    if segs <= MAX_NUM_SEGMENTS / 2 {
        max_data *= 2;
    }
    if segs <= MAX_NUM_SEGMENTS / 4 {
        max_data *= 2;
    }
    let max_sparks = (max_data / SPARK_BYTES).max(2);
    let num_sparks = (5 + ((rows * cols) >> 1)).min(max_sparks).max(2);
    let data_size = SPARK_BYTES * num_sparks;
    if !ctx.state.allocate_data(data_size + 6) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    if data_size != ctx.state.aux1 as usize {
        wr_f32(&mut ctx.state.data, data_size, 0.0);
        ctx.state.aux0 = 0;
        ctx.state.aux1 = data_size.min(u16::MAX as usize) as u16;
    }

    ctx.fade_out(252);

    let gravity = (-0.0004f32 - (ctx.speed as f32 / 800000.0f32)) * rows as f32;

    if ctx.state.aux0 < 2 {
        if ctx.state.aux0 == 0 {
            let pos_x = if is_matrix {
                if cols > 5 {
                    ctx.state.hw_random16_range(2, (cols - 3) as u16) as f32
                } else {
                    (cols / 2) as f32
                }
            } else if ctx.intensity > ctx.state.hw_random8() {
                1.0
            } else {
                0.0
            };
            let peak_h = ((((75u32 + ctx.state.hw_random8_lim(180) as u32) * (rows as u32 - 1)) >> 8) as f32).max(1.0);
            let vel = (-2.0 * gravity * peak_h).max(0.0).sqrt();
            let vel_x = if is_matrix {
                (ctx.state.hw_random8_lim(9) as i32 - 4) as f32 / 64.0
            } else {
                0.0
            };
            let d = &mut ctx.state.data;
            wr_f32(d, 0, 0.0);
            wr_f32(d, 4, pos_x);
            wr_f32(d, 8, vel);
            wr_f32(d, 12, vel_x);
            wr_u16(d, 16, 255);
            ctx.state.aux0 = 1;
        }

        let mut f_pos = rd_f32(&ctx.state.data, 0);
        let mut f_pos_x = rd_f32(&ctx.state.data, 4);
        let mut f_vel = rd_f32(&ctx.state.data, 8);
        let f_vel_x = rd_f32(&ctx.state.data, 12);
        let mut f_col = rd_u16(&ctx.state.data, 16);

        if f_vel > 12.0 * gravity {
            let br = f_col.min(255) as u8;
            let c = rgb32(br, br, br);
            if is_matrix {
                let x = f_pos_x.clamp(0.0, (cols - 1) as f32) as i32;
                let y = (rows as i32) - (f_pos as i32) - 1;
                ctx.set_pixel_color_xy(x, y, c);
            } else {
                let p = if f_pos_x > 0.0 {
                    (rows as i32) - (f_pos as i32) - 1
                } else {
                    f_pos as i32
                };
                ctx.set_pixel_color_i32(p, c);
            }
            f_pos = (f_pos + f_vel).clamp(0.0, (rows - 1) as f32);
            if is_matrix {
                f_pos_x = (f_pos_x + f_vel_x).clamp(0.0, (cols - 1) as f32);
            }
            f_vel += gravity;
            f_col = f_col.saturating_sub(2);

            let d = &mut ctx.state.data;
            wr_f32(d, 0, f_pos);
            wr_f32(d, 4, f_pos_x);
            wr_f32(d, 8, f_vel);
            wr_u16(d, 16, f_col);
        } else {
            ctx.state.aux0 = 2;
        }
    } else if ctx.state.aux0 < 4 {
        let f_pos = rd_f32(&ctx.state.data, 0);
        let f_pos_x = rd_f32(&ctx.state.data, 4);
        let mut n_sparks = rd_u16(&ctx.state.data, data_size + 4) as usize;

        if ctx.state.aux0 == 2 {
            n_sparks = ((f_pos.max(0.0) as usize) + ctx.state.hw_random8_lim(4) as usize)
                .max(4)
                .min(num_sparks);
            wr_u16(&mut ctx.state.data, data_size + 4, n_sparks as u16);
            for i in 1..n_sparks {
                let b = i * SPARK_BYTES;
                let mut vel = (ctx.state.hw_random16_lim(20001) as f32 / 10000.0) - 0.9;
                if rows < 32 {
                    vel *= 0.5;
                }
                let mut vel_x = if is_matrix {
                    (ctx.state.hw_random16_lim(20001) as f32 / 10000.0) - 1.0
                } else {
                    0.0
                };
                let col_idx = ctx.state.hw_random8();
                vel *= f_pos / rows as f32;
                vel_x *= if is_matrix { f_pos / rows as f32 } else { 0.0 };
                vel *= -gravity * 50.0;

                let d = &mut ctx.state.data;
                wr_f32(d, b, f_pos);
                wr_f32(d, b + 4, f_pos_x);
                wr_f32(d, b + 8, vel);
                wr_f32(d, b + 12, vel_x);
                wr_u16(d, b + 16, 345);
                d[b + 18] = col_idx;
            }
            wr_f32(&mut ctx.state.data, data_size, gravity * 0.5);
            ctx.state.aux0 = 3;
        }
        let n_sparks = n_sparks.min(num_sparks);

        let sp1_col = rd_u16(&ctx.state.data, SPARK_BYTES + 16);
        let mut dying_gravity = rd_f32(&ctx.state.data, data_size);
        if sp1_col > 4 {
            for i in 1..n_sparks {
                let b = i * SPARK_BYTES;
                let mut pos = rd_f32(&ctx.state.data, b);
                let mut pos_x = rd_f32(&ctx.state.data, b + 4);
                let mut vel = rd_f32(&ctx.state.data, b + 8);
                let vel_x = rd_f32(&ctx.state.data, b + 12);
                let mut col = rd_u16(&ctx.state.data, b + 16);
                let col_index = ctx.state.data[b + 18];

                pos += vel;
                pos_x += vel_x;
                vel += dying_gravity;
                if col > 3 {
                    col -= 4;
                }

                let d = &mut ctx.state.data;
                wr_f32(d, b, pos);
                wr_f32(d, b + 4, pos_x);
                wr_f32(d, b + 8, vel);
                wr_f32(d, b + 12, vel_x);
                wr_u16(d, b + 16, col);

                if pos > 0.0 && pos < rows as f32 {
                    if is_matrix && !(pos_x >= 0.0 && pos_x < cols as f32) {
                        continue;
                    }
                    let prog = col;
                    let sp_color = if ctx.palette_id != 0 {
                        ctx.color_wheel(col_index)
                    } else {
                        ctx.segcolor(0)
                    };
                    let mut c = BLACK;
                    if prog > 300 {
                        c = color_blend(sp_color, WHITE, ((prog - 300) * 5).min(255) as u8);
                    } else if prog > 45 {
                        c = color_blend(BLACK, sp_color, (prog - 45).min(255) as u8);
                        let cooling = ((300 - prog) >> 5) as u8;
                        let g = qsub8(g_of(c), cooling);
                        let bl = qsub8(b_of(c), cooling.saturating_mul(2));
                        c = rgbw32(r_of(c), g, bl, w_of(c));
                    }
                    if is_matrix {
                        ctx.set_pixel_color_xy(pos_x as i32, (rows as i32) - (pos as i32) - 1, c);
                    } else {
                        let p = if pos_x as i32 != 0 {
                            (rows as i32) - (pos as i32) - 1
                        } else {
                            pos as i32
                        };
                        ctx.set_pixel_color_i32(p, c);
                    }
                }
            }
            if ctx.o3 {
                ctx.blur(16, false);
            }
            dying_gravity *= 0.8;
            wr_f32(&mut ctx.state.data, data_size, dying_gravity);
        } else {
            ctx.state.aux0 = 6 + ctx.state.hw_random8_lim(10) as u16;
        }
    } else {
        ctx.state.aux0 -= 1;
        if ctx.state.aux0 < 4 {
            ctx.state.aux0 = 0;
        }
    }
}

/// 95 / server_id 296 — Popcorn (`mode_popcorn`)
fn mode_popcorn(ctx: &mut SegFxCtx) {
    const MAX_NUM_POPCORN: usize = 21;
    const SPARK_BYTES: usize = 20;
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.state.allocate_data(MAX_NUM_POPCORN * SPARK_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let has_col2 = ctx.segcolor(2) != 0;
    if !ctx.o2 {
        ctx.fill(if has_col2 { BLACK } else { ctx.segcolor(1) });
    }

    let gravity = (-0.0001f32 - (ctx.speed as f32 / 200000.0f32)) * len as f32;
    let num_popcorn = ((ctx.intensity as usize * MAX_NUM_POPCORN) / 255).max(1);

    for i in 0..num_popcorn {
        let b = i * SPARK_BYTES;
        let mut pos = rd_f32(&ctx.state.data, b);
        let mut vel = rd_f32(&ctx.state.data, b + 8);
        let mut col_idx = ctx.state.data[b + 18];

        if pos >= 0.0 {
            pos += vel;
            vel += gravity;
        } else if ctx.state.hw_random8() < 2 {
            pos = 0.01;
            let peak_h = ((((128u32 + ctx.state.hw_random8_lim(128) as u32) * (len as u32 - 1)) >> 8) as f32).max(1.0);
            vel = (-2.0 * gravity * peak_h).max(0.0).sqrt();
            if ctx.palette_id != 0 {
                col_idx = ctx.state.hw_random8();
            } else {
                let mut col = ctx.state.hw_random8_range(0, 3);
                if !has_col2 || ctx.segcolor(col as usize) == 0 {
                    col = 0;
                }
                col_idx = col;
            }
        }

        let d = &mut ctx.state.data;
        wr_f32(d, b, pos);
        wr_f32(d, b + 8, vel);
        d[b + 18] = col_idx;

        if pos >= 0.0 {
            let col = if ctx.palette_id == 0 && (col_idx as usize) < 3 {
                ctx.segcolor(col_idx as usize)
            } else {
                ctx.color_wheel(col_idx)
            };
            let led_index = pos as usize;
            if led_index < len {
                ctx.set_pixel_color(led_index, col);
            }
        }
    }
}

/// 96 / server_id 297 — Drip (`mode_drip`)
fn mode_drip(ctx: &mut SegFxCtx) {
    const MAX_NUM_DROPS: usize = 4;
    const SPARK_BYTES: usize = 20;
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.state.allocate_data(MAX_NUM_DROPS * SPARK_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.o2 {
        ctx.fill(ctx.segcolor(1));
    }

    let num_drops = 1usize + (ctx.intensity as usize >> 6);
    let gravity = (-0.0005f32 - (ctx.speed as f32 / 50000.0f32)) * (len - 1).max(1) as f32;
    let sourcedrop: u16 = 12;
    let c0 = ctx.segcolor(0);

    for j in 0..num_drops {
        let b = j * SPARK_BYTES;
        let mut pos = rd_f32(&ctx.state.data, b);
        let mut vel = rd_f32(&ctx.state.data, b + 8);
        let mut col = rd_u16(&ctx.state.data, b + 16);
        let mut state = ctx.state.data[b + 18];

        if state == 0 {
            pos = (len - 1) as f32;
            vel = 0.0;
            col = sourcedrop;
            state = 1;
        }

        ctx.set_pixel_color(len - 1, color_blend(BLACK, c0, sourcedrop as u8));

        if state == 1 {
            if col > 255 {
                col = 255;
            }
            let p_idx = (pos.max(0.0) as usize).min(len - 1);
            ctx.set_pixel_color(p_idx, color_blend(BLACK, c0, col as u8));
            col = col.saturating_add(map_i64(ctx.speed as i64, 0, 255, 1, 6) as u16);
            if ctx.state.hw_random8() < (col / 10).min(255) as u8 {
                state = 2;
                col = 255;
            }
        }

        if state > 1 {
            if pos > 0.0 {
                pos += vel;
                if pos < 0.0 {
                    pos = 0.0;
                }
                vel += gravity;
                let tail = 7i32 - state as i32;
                for i in 1..tail {
                    let tp = ((pos as usize).saturating_add(i as usize)).min(len - 1);
                    let br = (col / (i as u16)).min(255) as u8;
                    ctx.set_pixel_color(tp, color_blend(BLACK, c0, br));
                }
                if state > 2 {
                    ctx.set_pixel_color(0, color_blend(c0, BLACK, col.min(255) as u8));
                }
            } else if state > 2 {
                state = 0;
                col = sourcedrop;
            } else {
                if state == 2 {
                    vel = -vel / 4.0;
                    pos += vel;
                }
                col = sourcedrop * 2;
                state = 5;
            }
        }

        let d = &mut ctx.state.data;
        wr_f32(d, b, pos);
        wr_f32(d, b + 8, vel);
        wr_u16(d, b + 16, col);
        d[b + 18] = state;
    }
}

/// 98 / server_id 298 — Percent (`mode_percent`)
fn mode_percent(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let percent = (ctx.intensity as u32).min(200);
    let active_leds = if percent < 100 {
        ((len as f32 * percent as f32) / 100.0).round() as usize
    } else {
        ((len as f32 * (200 - percent) as f32) / 100.0).round() as usize
    }
    .min(len);

    let size = if ctx.speed == 255 {
        255usize
    } else {
        1usize + (((ctx.speed as usize) * len) >> 11)
    };
    let wrap = ctx.palette_solid_wrap();
    let aux1 = ctx.state.aux1 as usize;
    let bg = ctx.segcolor(1);

    if percent <= 100 {
        let p_idx = map_i64(percent as i64, 0, 100, 0, 255) as u16;
        for i in 0..len {
            if i < aux1 {
                let c = if ctx.o1 {
                    ctx.color_from_palette_default(p_idx, false, false, 0)
                } else {
                    ctx.color_from_palette_default(i as u16, true, wrap, 0)
                };
                ctx.set_pixel_color(i, c);
            } else {
                ctx.set_pixel_color(i, bg);
            }
        }
    } else {
        let p_idx = map_i64(percent as i64, 100, 200, 255, 0) as u16;
        let threshold = len.saturating_sub(aux1);
        for i in 0..len {
            if i < threshold {
                ctx.set_pixel_color(i, bg);
            } else {
                let c = if ctx.o1 {
                    ctx.color_from_palette_default(p_idx, false, false, 0)
                } else {
                    ctx.color_from_palette_default(i as u16, true, wrap, 0)
                };
                ctx.set_pixel_color(i, c);
            }
        }
    }

    if active_leds > aux1 {
        let next = aux1.saturating_add(size).min(active_leds).min(u16::MAX as usize);
        ctx.state.aux1 = next as u16;
    } else if active_leds < aux1 {
        let next = aux1.saturating_sub(size).max(active_leds);
        ctx.state.aux1 = next as u16;
    }
}

/// 100 / server_id 299 — Heartbeat (`mode_heartbeat`)
fn mode_heartbeat(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    let bpm = 40u32 + (ctx.speed as u32 >> 3);
    let ms_per_beat = 60000 / bpm;
    let second_beat = ms_per_beat / 3;
    let beat_timer = ctx.now_ms.wrapping_sub(ctx.state.step);

    let bri_lower = ((ctx.state.aux1 as u32) * 2042) / (2048 + ctx.intensity as u32);
    ctx.state.aux1 = bri_lower.min(u16::MAX as u32) as u16;

    if beat_timer > second_beat && ctx.state.aux0 == 0 {
        ctx.state.aux1 = u16::MAX;
        ctx.state.aux0 = 1;
    }
    if beat_timer > ms_per_beat {
        ctx.state.aux1 = u16::MAX;
        ctx.state.aux0 = 0;
        ctx.state.step = ctx.now_ms;
    }

    let wrap = ctx.palette_solid_wrap();
    let bg = ctx.segcolor(1);
    let blend_amt = 255u8.saturating_sub((ctx.state.aux1 >> 8) as u8);
    for i in 0..len {
        let fg = ctx.color_from_palette_default(i as u16, true, wrap, 0);
        ctx.set_pixel_color(i, color_blend(fg, bg, blend_amt));
    }
}

/// 103 / server_id 300 — Solid Glitter (`mode_solid_glitter`)
fn mode_solid_glitter(ctx: &mut SegFxCtx) {
    ctx.fill(ctx.segcolor(0));
    let gc = if ctx.segcolor(2) != 0 {
        ctx.segcolor(2)
    } else {
        ULTRAWHITE
    };
    ctx.glitter_base(ctx.intensity, gc);
}

/// 104 / server_id 301 — Sunrise (`mode_sunrise`)
fn mode_sunrise(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if ctx.state.call == 0 || ctx.speed as u16 != ctx.state.aux0 {
        ctx.state.step = ctx.now_ms;
        ctx.state.aux0 = ctx.speed as u16;
    }

    ctx.fill(BLACK);
    let mut stage: u32 = 0xFFFF;
    let s10_since_start = ctx.now_ms.wrapping_sub(ctx.state.step) / 100;

    if ctx.speed > 120 {
        let counter = (ctx.now_ms >> 1).wrapping_mul(((ctx.speed - 120) as u32 >> 1) + 1) as u16;
        stage = triwave16(counter) as u32;
    } else if ctx.speed != 0 {
        let mut dur_mins = ctx.speed as u32;
        if dur_mins > 60 {
            dur_mins -= 60;
        }
        let s10_target = dur_mins * 600;
        let clamped = s10_since_start.min(s10_target);
        stage = map_i64(clamped as i64, 0, s10_target as i64, 0, 0xFFFF) as u32;
        if ctx.speed > 60 {
            stage = 0xFFFFu32.saturating_sub(stage);
        }
    }

    for i in 0..=(len / 2) {
        let w_in = (((i as u64) * (stage as u64)) / (len as u64)) as u16;
        let mut wave = triwave16(w_in) as u32;
        wave = (wave >> 8) + ((wave * ctx.intensity as u32) >> 15);
        let idx = if wave > 240 { 240 } else { wave as u16 };
        let c = ctx.color_from_palette_default(idx, false, true, 255);
        ctx.set_pixel_color(i, c);
        ctx.set_pixel_color(len - i - 1, c);
    }
}

/// 110 / server_id 302 — Flow (`mode_flow`)
fn mode_flow(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    let counter = if ctx.speed != 0 {
        ctx.now_ms.wrapping_mul(((ctx.speed as u32) >> 2) + 1) >> 8
    } else {
        0
    };
    let max_zones = len / 6;
    let mut zones = ((ctx.intensity as usize) * max_zones) >> 8;
    if (zones & 1) != 0 {
        zones += 1;
    }
    if zones < 2 {
        zones = 2;
    }
    let zone_len = (len / zones).max(1) as i32;
    let required_zones = (len as i32 + zone_len - 1) / zone_len;
    let zones_i = required_zones + 2;
    let offset = (len as i32 - (zones_i * zone_len)) / 2;

    for z in 0..zones_i {
        let pos = offset + z * zone_len;
        for i in 0..zone_len {
            let color_index = (((i * 255) / zone_len) as u32).wrapping_sub(counter) as u8;
            let mut led = if (z & 1) != 0 { i } else { (zone_len - 1) - i };
            if ctx.reverse {
                led = (zone_len - 1) - led;
            }
            let c = ctx.color_from_palette_default(color_index as u16, false, true, 255);
            ctx.set_pixel_color_i32(pos + led, c);
        }
    }
}

/// 114 / server_id 303 — Rotozoomer (`mode_2Dplasmarotozoom`)
fn mode_2d_plasma_rotozoom(ctx: &mut SegFxCtx) {
    if !is_matrix_ctx(ctx) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let cols = ctx.width;
    let rows = ctx.height;
    let data_size = 4 + cols * rows;
    if !ctx.state.allocate_data(data_size) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut a = rd_f32(&ctx.state.data, 0);
    let ms = ctx.now_ms / 15;

    for j in 0..rows {
        let row_off = 4 + j * cols;
        for i in 0..cols {
            let val = if ctx.o1 {
                (((i * 4) ^ (j * 4)) as u32).wrapping_add(ms / 6) as u8
            } else {
                perlin8_3d(
                    (i.wrapping_mul(40)) as u16,
                    (j.wrapping_mul(40)) as u16,
                    ms as u16,
                )
            };
            ctx.state.data[row_off + i] = val;
        }
    }

    let f = (sin_approx(a * 0.5) + ((128.0 - ctx.intensity as f32) / 128.0) + 1.1) / 1.5;
    let kosinus = cos_approx(a) * f;
    let sinus = sin_approx(a) * f;
    let wrap = ctx.palette_solid_wrap();

    for i in 0..cols {
        let u1 = i as f32 * kosinus;
        let v1 = i as f32 * sinus;
        for j in 0..rows {
            let u = ((u1 - j as f32 * sinus) as i32).unsigned_abs() as usize % cols;
            let v = ((v1 + j as f32 * kosinus) as i32).unsigned_abs() as usize % rows;
            let pal_idx = ctx.state.data[4 + v * cols + u] as u16;
            let c = ctx.color_from_palette_default(pal_idx, false, wrap, 255);
            ctx.set_pixel_color_xy(i as i32, j as i32, c);
        }
    }

    a -= 0.03f32 + (ctx.speed as f32 - 128.0) * 0.0002f32;
    if a < -6283.1855f32 {
        a += 6283.1855f32;
    }
    wr_f32(&mut ctx.state.data, 0, a);
}

/// 151 / server_id 304 — PacMan (`mode_pacman`)
fn mode_pacman(ctx: &mut SegFxCtx) {
    const ORANGEYELLOW: u32 = 0x00FF_CC00;
    const PURPLEISH: u32 = 0x00B0_00B0;
    const ORANGEISH: u32 = 0x00FF_8800;
    const WHITEISH: u32 = 0x0099_9999;
    const GHOST_COLORS: [u32; 4] = [RED, PURPLEISH, CYAN, ORANGEISH];
    const CHAR_BYTES: usize = 16;
    // 0..4   pos: i32
    // 4..8   top_pos: i32
    // 8..12  color: u32
    // 12     flags (bit0=direction, bit1=blue, bit2=eaten)

    let len = ctx.seg_len();
    let max_power_dots = (len / 10).min(255);
    let num_ghosts = map_i64(ctx.c3 as i64, 0, 31, 2, 8).clamp(2, 8) as usize;
    if len <= 16 + 2 * num_ghosts || max_power_dots == 0 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let num_power_dots = map_i64(ctx.intensity as i64, 0, 255, 1, max_power_dots as i64)
        .clamp(1, max_power_dots as i64) as usize;
    let smear_mode = ctx.o2;

    let combined = (((num_power_dots & 0xFF) as u16) << 8) | ((num_ghosts & 0xFF) as u16);
    let is_init = ctx.state.call == 0 || combined != ctx.state.aux0;
    ctx.state.aux0 = combined;

    let total_chars = num_ghosts + max_power_dots + 1;
    if !ctx.state.allocate_data(total_chars * CHAR_BYTES) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut max_blink_pos = if is_init {
        len as i32 - 1
    } else {
        rd_i32(&ctx.state.data, 4)
    };
    if max_blink_pos < 20 {
        max_blink_pos = 20;
    }
    let start_blinking_led = if len < 64 {
        (len / 3) as i32
    } else {
        map_i64(ctx.c1 as i64, 0, 255, 20, max_blink_pos as i64) as i32
    };

    if is_init {
        let d = &mut ctx.state.data;
        // PacMan (index 0)
        wr_i32(d, 0, 0);
        wr_i32(d, 4, 0);
        wr_u32(d, 8, YELLOW);
        d[12] = 0x01; // direction=true, blue=false, eaten=false

        for i in 1..=num_ghosts {
            let b = i * CHAR_BYTES;
            wr_i32(d, b, -2 * (i as i32 + 1));
            wr_i32(d, b + 4, 0);
            wr_u32(d, b + 8, GHOST_COLORS[(i - 1) % 4]);
            d[b + 12] = 0x01;
        }
        for i in 0..num_power_dots {
            let b = (i + num_ghosts + 1) * CHAR_BYTES;
            wr_i32(d, b, 0);
            wr_u32(d, b + 8, ORANGEYELLOW);
            d[b + 12] = 0x00;
        }
        wr_i32(d, (num_ghosts + 1) * CHAR_BYTES, len as i32 - 1);
    }

    if (ctx.now_ms.wrapping_sub(ctx.state.step) as i32) > 0 {
        ctx.state.step = ctx.now_ms;
        ctx.state.aux1 = ctx.state.aux1.wrapping_add(1);
    }

    if !smear_mode {
        ctx.fill(BLACK);
    }

    if ctx.o1 {
        let step_sz = if ctx.o3 { 1isize } else { 2isize };
        let top_pos = rd_i32(&ctx.state.data, 4) as isize;
        let mut i = len as isize - 1;
        while i > top_pos {
            ctx.set_pixel_color(i as usize, WHITEISH);
            i -= step_sz;
        }
    }

    let every_x_leds = (((len as u32) - 10) << 8) / (num_power_dots as u32);
    for i in 1..num_power_dots {
        let b = (i + num_ghosts + 1) * CHAR_BYTES;
        wr_i32(&mut ctx.state.data, b, 10 + (((i as u32 * every_x_leds) >> 8) as i32));
    }

    if ctx.state.aux1 % 10 == 0 {
        let first_dot_col = rd_u32(&ctx.state.data, (num_ghosts + 1) * CHAR_BYTES + 8);
        let dot_col = if first_dot_col == ORANGEYELLOW {
            BLACK
        } else {
            ORANGEYELLOW
        };
        for i in 0..num_power_dots {
            wr_u32(&mut ctx.state.data, (i + num_ghosts + 1) * CHAR_BYTES + 8, dot_col);
        }
    }

    let g1_flags = ctx.state.data[CHAR_BYTES + 12];
    let g1_blue = (g1_flags & 0x02) != 0;
    let pm_pos = rd_i32(&ctx.state.data, 0);
    if ctx.state.aux1 % 15 == 0 && g1_blue && pm_pos <= start_blinking_led {
        let g1_col = rd_u32(&ctx.state.data, CHAR_BYTES + 8);
        let ghost_col = if g1_col == BLUE { WHITEISH } else { BLUE };
        for i in 1..=num_ghosts {
            wr_u32(&mut ctx.state.data, i * CHAR_BYTES + 8, ghost_col);
        }
    }

    for i in 0..num_power_dots {
        let b = (i + num_ghosts + 1) * CHAR_BYTES;
        let eaten = (ctx.state.data[b + 12] & 0x04) != 0;
        let dpos = rd_i32(&ctx.state.data, b);
        if !eaten && dpos >= 0 && (dpos as usize) < len {
            let dcol = rd_u32(&ctx.state.data, b + 8);
            ctx.set_pixel_color(dpos as usize, dcol);
        }
    }

    // Power dot collision check
    for j in 0..num_power_dots {
        let db = (j + num_ghosts + 1) * CHAR_BYTES;
        let dpos = rd_i32(&ctx.state.data, db);
        let eaten = (ctx.state.data[db + 12] & 0x04) != 0;
        if pm_pos == dpos && !eaten {
            let d = &mut ctx.state.data;
            for i in 0..=num_ghosts {
                d[i * CHAR_BYTES + 12] &= !0x01; // direction = false
            }
            for i in 1..=num_ghosts {
                wr_u32(d, i * CHAR_BYTES + 8, BLUE);
                d[i * CHAR_BYTES + 12] |= 0x02; // blue = true
            }
            d[db + 12] |= 0x04; // eaten = true
            break;
        }
    }

    // Reset when PacMan reaches start with blue ghosts
    let g1_blue_now = (ctx.state.data[CHAR_BYTES + 12] & 0x02) != 0;
    if g1_blue_now && pm_pos <= 0 {
        let d = &mut ctx.state.data;
        for i in 0..=num_ghosts {
            d[i * CHAR_BYTES + 12] |= 0x01; // direction = true
        }
        for i in 1..=num_ghosts {
            wr_u32(d, i * CHAR_BYTES + 8, GHOST_COLORS[(i - 1) % 4]);
            d[i * CHAR_BYTES + 12] &= !0x02; // blue = false
        }
        if (d[(num_ghosts + 1) * CHAR_BYTES + 12] & 0x04) != 0 {
            for i in 0..num_power_dots {
                d[(i + num_ghosts + 1) * CHAR_BYTES + 12] &= !0x04;
            }
            wr_i32(d, 4, 0); // topPos = 0
        }
    }

    let speed_div = map_i64(ctx.speed as i64, 0, 255, 15, 1).max(1) as u16;
    if ctx.state.aux1 % speed_div == 0 {
        let d = &mut ctx.state.data;
        for i in 0..=num_ghosts {
            let b = i * CHAR_BYTES;
            let dir = (d[b + 12] & 0x01) != 0;
            let p = rd_i32(d, b) + if dir { 1 } else { -1 };
            wr_i32(d, b, p);
        }
    }

    // Draw PacMan and ghosts
    for i in 0..=num_ghosts {
        let b = i * CHAR_BYTES;
        let p = rd_i32(&ctx.state.data, b);
        if p >= 0 && (p as usize) < len {
            let c = rd_u32(&ctx.state.data, b + 8);
            ctx.set_pixel_color(p as usize, c);
        }
    }

    let cur_pm = rd_i32(&ctx.state.data, 0);
    let cur_top = rd_i32(&ctx.state.data, 4);
    if cur_top < cur_pm {
        wr_i32(&mut ctx.state.data, 4, cur_pm);
    }

    ctx.blur(ctx.c2 >> 1, false);
}

/// 156 / server_id 305 — Gravcenter (`mode_gravcenter` -> `mode_gravcenter_base(0)`)
fn mode_gravcenter(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len <= 1 {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    if !ctx.state.allocate_data(8) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let mut top_led = if ctx.state.call == 0 {
        -1
    } else {
        rd_i32(&ctx.state.data, 0)
    };
    let mut grav_counter = rd_i32(&ctx.state.data, 4);

    let (volume_smth, _, _, _) = ctx.audio_data();
    ctx.fade_out(251);

    let segment_sample_avg = volume_smth * (ctx.intensity as f32 / 255.0) * 0.125;
    let my_sample_avg = map_f32(segment_sample_avg * 2.0, 0.0, 32.0, 0.0, len as f32 * 0.5);
    let tempsamp = (my_sample_avg as i32).clamp(0, (len / 2) as i32);

    let gravity = (8 - (ctx.speed as i32 / 32)).max(1);
    if tempsamp >= top_led + 1 {
        top_led = tempsamp - 1;
    } else if grav_counter % gravity == 0 && top_led >= 0 {
        top_led -= 1;
    }

    let wrap = ctx.palette_solid_wrap();
    let half = (len / 2) as i32;
    let bg = ctx.segcolor(1);
    let blend_amt = (segment_sample_avg * 8.0).clamp(0.0, 255.0) as u8;
    let now_u16 = ctx.now_ms as u16;

    for i in 0..tempsamp {
        let off = ((i as f32 * segment_sample_avg) as i32 as u16).wrapping_add(now_u16);
        let idx = perlin8_2d(off, 5000u16.wrapping_add((i as f32 * segment_sample_avg) as i32 as u16)) as u16;
        let pal_c = ctx.color_from_palette_default(idx, false, wrap, 0);
        let c = color_blend(bg, pal_c, blend_amt);
        ctx.set_pixel_color_i32(i + half, c);
        ctx.set_pixel_color_i32(half - i - 1, c);
    }

    if top_led >= 0 {
        let top_c = ctx.color_from_palette_default(now_u16, false, wrap, 0);
        ctx.set_pixel_color_i32(top_led + half, top_c);
        ctx.set_pixel_color_i32(half - 1 - top_led, top_c);
    }

    grav_counter = (grav_counter.wrapping_add(1)) % gravity;
    let d = &mut ctx.state.data;
    wr_i32(d, 0, top_led);
    wr_i32(d, 4, grav_counter);
}

/// 161 / server_id 306 — Shimmer (`mode_shimmer`)
fn mode_shimmer(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(8) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let mut last_time = rd_u32(&ctx.state.data, 0);
    let mut step_rem = rd_u32(&ctx.state.data, 4);
    let radius = (((ctx.c1 as u64 * len as u64) >> 7) + 1) as i64;
    let traversal_distance = (len as i64 + 2 * radius) << 8;
    let traversal_time = 200u64 + (255 - ctx.speed) as u64 * 80;
    let speed = ((traversal_distance as u64) << 5) / traversal_time;
    let mut position = ctx.state.step as i32 as i64;
    let input_state = ((ctx.intensity as u16) << 8) | (ctx.c1 as u16);

    if ctx.state.call == 0 || input_state != ctx.state.aux1 {
        position = -(radius << 8);
        ctx.state.aux0 = 0;
        last_time = ctx.now_ms;
        step_rem = 0;
        ctx.state.aux1 = input_state;
    }

    if ctx.speed != 0 {
        let delta_time = ctx.now_ms.wrapping_sub(last_time).min(0x7F);
        last_time = ctx.now_ms;
        if ctx.state.aux0 > 0 {
            ctx.state.aux0 = if ctx.state.aux0 as u32 > delta_time {
                ctx.state.aux0 - delta_time as u16
            } else {
                0
            };
        } else {
            let acc = step_rem.saturating_add((speed * delta_time as u64).min(u32::MAX as u64) as u32);
            let step = (acc >> 5) as i64;
            step_rem = acc & 0x1F;
            position += step;
            let end_pos = (len as i64 + radius) << 8;
            if position > end_pos {
                let mut pause = ctx.intensity as u32 * 236;
                if ctx.o3 {
                    pause = ctx.state.hw_random_lim(pause + 1000);
                }
                ctx.state.aux0 = pause.min(u16::MAX as u32) as u16;
                position = -(radius << 8);
                step_rem = 0;
            }
            ctx.state.step = position as i32 as u32;
        }
        if ctx.o2 {
            position = ((len as i64) << 8) - position;
        }
    } else {
        position = (len as i64) << 7;
    }
    wr_u32(&mut ctx.state.data, 0, last_time);
    wr_u32(&mut ctx.state.data, 4, step_rem);

    let bg = ctx.segcolor(1);
    let radius_sub = (radius << 8) as u64;
    for i in 0..len {
        let dist = (position - ((i as i64) << 8)).unsigned_abs();
        if dist < radius_sub {
            let mut color =
                ctx.color_from_palette_default(((i * 255) / len) as u16, false, false, 0);
            let blend = (dist / radius as u64).min(255) as u8;
            if ctx.c2 != 0 {
                let mod_val = if ctx.o1 {
                    let a = ((i as u32).wrapping_mul(ctx.c2 as u32) << 6)
                        .wrapping_add(ctx.now_ms.wrapping_mul(ctx.c3 as u32) << 5)
                        as u16;
                    ((sin16_t(a) >> 8) + 128) as u8
                } else {
                    let x = (i as u32).wrapping_mul(ctx.c2 as u32) << 7;
                    let y = ctx.now_ms.wrapping_mul(ctx.c3 as u32) << 5;
                    (perlin16_2d(x, y) >> 8) as u8
                };
                color = color_fade(color, mod_val, true);
            }
            ctx.set_pixel_color(i, color_blend(color, bg, blend));
        } else {
            ctx.set_pixel_color(i, bg);
        }
    }
}

/// 172 / server_id 307 — Game Of Life (`mode_2Dgameoflife`)
fn mode_2d_game_of_life(ctx: &mut SegFxCtx) {
    // Cell bit flags packed 1 byte per cell:
    const ALIVE: u8 = 1 << 0;
    const FADED: u8 = 1 << 1;
    const TOGGLE: u8 = 1 << 2;
    const EDGE: u8 = 1 << 3;
    const OSC_CHK: u8 = 1 << 4;
    const SHIP_CHK: u8 = 1 << 5;

    if !is_matrix_ctx(ctx) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let cols = ctx.width;
    let rows = ctx.height;
    let max_index = cols * rows;
    if !ctx.state.allocate_data(max_index) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut generation = ctx.state.aux0;
    let mut glider_length = ctx.state.aux1;
    let mutate = ctx.o3;
    let blur = map_i64(ctx.c1 as i64, 0, 255, 255, 4) as u8;
    let bg_color = ctx.segcolor(1);
    let wrap = ctx.palette_solid_wrap();
    let mut birth_color = ctx.color_from_palette_default(128, false, wrap, 255);

    let setup = ctx.state.call == 0;
    if setup {
        let mut a = rows;
        let mut b = cols;
        while b != 0 {
            let t = b;
            b = a % b;
            a = t;
        }
        glider_length = (((cols * rows) / a.max(1)) << 2).min(u16::MAX as usize) as u16;
    }

    if (ctx.now_ms.wrapping_sub(ctx.state.step) as i32).unsigned_abs() > 2000 {
        ctx.state.step = ctx.now_ms;
    }
    let mut paused = (ctx.state.step.wrapping_sub(ctx.now_ms) as i32) > 0;

    if (!paused && generation == 0) || setup {
        ctx.state.step = ctx.now_ms.wrapping_add(1280);
        generation = 1;
        paused = true;
        ctx.state.data.fill(0);
        for i in 0..max_index {
            let is_alive = ctx.state.hw_random8_lim(3) == 0;
            let x = i % cols;
            let y = i / cols;
            let edge = x == 0 || x == cols - 1 || y == 0 || y == rows - 1;
            let mut flags = 0u8;
            if is_alive {
                flags |= ALIVE;
            } else {
                flags |= FADED;
            }
            if edge {
                flags |= EDGE;
            }
            ctx.state.data[i] = flags;
            let c = if is_alive {
                let pi = ctx.state.hw_random8() as u16;
                ctx.color_from_palette_default(pi, false, wrap, 0)
            } else {
                bg_color
            };
            ctx.set_pixel_color(i, c);
        }
    }

    let interval = 1000u32 / map_i64(ctx.speed as i64, 0, 255, 1, 42).max(1) as u32;
    if paused || ctx.now_ms.wrapping_sub(ctx.state.step) < interval {
        for i in (0..max_index).rev() {
            let cell = ctx.state.data[i];
            if (cell & ALIVE) == 0 {
                let cell_color = ctx.get_pixel_color(i);
                if cell_color != bg_color {
                    if (cell & FADED) != 0 {
                        ctx.set_pixel_color(i, bg_color);
                    } else {
                        let mut blended = color_blend(cell_color, bg_color, 2);
                        if blended == cell_color {
                            blended = bg_color;
                            ctx.state.data[i] |= FADED;
                        }
                        ctx.set_pixel_color(i, blended);
                    }
                }
            }
        }
        ctx.state.aux0 = generation;
        ctx.state.aux1 = glider_length;
        return;
    }

    let update_osc = generation % 16 == 0;
    let update_ship = glider_length != 0 && generation % glider_length == 0;
    let mut repeating_osc = true;
    let mut repeating_ship = true;
    let mut empty_grid = true;

    let mut c_index = max_index;
    for y in (0..rows).rev() {
        for x in (0..cols).rev() {
            c_index -= 1;
            let mut cell = ctx.state.data[c_index];
            let cell_alive = (cell & ALIVE) != 0;
            if cell_alive {
                empty_grid = false;
            }
            if ((cell & OSC_CHK) != 0) != cell_alive {
                repeating_osc = false;
            }
            if ((cell & SHIP_CHK) != 0) != cell_alive {
                repeating_ship = false;
            }
            if update_osc {
                if cell_alive {
                    cell |= OSC_CHK;
                } else {
                    cell &= !OSC_CHK;
                }
            }
            if update_ship {
                if cell_alive {
                    cell |= SHIP_CHK;
                } else {
                    cell &= !SHIP_CHK;
                }
            }

            let is_edge = (cell & EDGE) != 0;
            let mut neighbors = 0usize;
            let mut alive_parents = 0usize;
            let mut parent_idx = [0usize; 3];

            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dy == 0 && dx == 0 {
                        continue;
                    }
                    let mut nx = x as i32 + dx;
                    let mut ny = y as i32 + dy;
                    if is_edge {
                        nx = (nx + cols as i32).rem_euclid(cols as i32);
                        ny = (ny + rows as i32).rem_euclid(rows as i32);
                    }
                    let n_index = nx as usize + ny as usize * cols;
                    let nb = ctx.state.data[n_index];
                    if (nb & ALIVE) != 0 {
                        neighbors += 1;
                        if (nb & TOGGLE) == 0 && neighbors < 4 && alive_parents < 3 {
                            parent_idx[alive_parents] = n_index;
                            alive_parents += 1;
                        }
                    }
                }
            }

            let mut new_color = 0u32;
            let mut needs_color = false;

            if cell_alive && !(2..=3).contains(&neighbors) {
                cell |= TOGGLE;
                if blur == 255 {
                    cell |= FADED;
                }
                new_color = if (cell & FADED) != 0 {
                    bg_color
                } else {
                    color_blend(ctx.get_pixel_color(c_index), bg_color, blur)
                };
                needs_color = true;
            } else if !cell_alive {
                let mutation_roll = if mutate {
                    ctx.state.hw_random8_lim(128)
                } else {
                    1
                };
                if (neighbors == 3 && mutation_roll != 0)
                    || (mutate && neighbors == 2 && mutation_roll == 0)
                {
                    cell |= TOGGLE;
                    cell &= !FADED;
                    if alive_parents > 0 {
                        let pick = ctx.state.hw_random8_lim(alive_parents as u8) as usize;
                        birth_color = ctx.get_pixel_color(parent_idx[pick]);
                    }
                    new_color = birth_color;
                    needs_color = true;
                } else if (cell & FADED) == 0 {
                    let cell_color = ctx.get_pixel_color(c_index);
                    let mut blended = color_blend(cell_color, bg_color, blur);
                    if blended == cell_color {
                        blended = bg_color;
                        cell |= FADED;
                    }
                    new_color = blended;
                    needs_color = true;
                }
            }

            ctx.state.data[c_index] = cell;
            if needs_color {
                ctx.set_pixel_color(c_index, new_color);
            }
        }
    }

    for i in (0..max_index).rev() {
        let cell = ctx.state.data[i];
        let toggled = (cell & TOGGLE) != 0;
        let next = (cell ^ if toggled { ALIVE } else { 0 }) & !TOGGLE;
        ctx.state.data[i] = next;
    }

    if repeating_osc || repeating_ship || empty_grid {
        ctx.state.aux0 = 0;
        ctx.state.step = ctx.now_ms.wrapping_add(1024);
    } else {
        ctx.state.aux0 = generation.wrapping_add(1);
        ctx.state.step = ctx.now_ms;
    }
    ctx.state.aux1 = glider_length;
}

/// 218 / server_id 339 — Color Clouds (`mode_ColorClouds`)
fn mode_color_clouds(ctx: &mut SegFxCtx) {
    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if ctx.state.call == 0 {
        ctx.state.aux0 = ctx.state.hw_random16();
        ctx.state.aux1 = ctx.state.hw_random16();
    }
    let vol_x0 = ctx.state.aux0 as u32;
    let hue_x0 = ctx.state.aux1 as u32;
    let hue_offset0 = vol_x0.wrapping_add(hue_x0) as u8;
    let cozy = ctx.o3;

    let vol_speed = 1u32 + ctx.speed as u32;
    let hue_speed = 1u32 + ctx.intensity as u32;
    let vol_squeeze = 8u32 + ctx.c1 as u32;
    let hue_squeeze = ctx.c2 as u32;
    let vol_saturate: i32 = 52000;
    let vol_cutoff = (12500 + (ctx.c3 as i32) * 900).min(vol_saturate - 1);

    let now = ctx.now_ms;
    let vol_t = now.wrapping_mul(vol_speed) / 8;
    let hue_t = now.wrapping_mul(hue_speed) / 8;
    let hue_offset = (beat88(now, 64, 0) >> 8) as u8;

    for i in 0..len {
        let vol_x = (i as u32).wrapping_mul(vol_squeeze).wrapping_mul(64);
        let raw_vol = perlin16_2d(vol_x0.wrapping_add(vol_x), vol_t) as i64;
        let vol = map_i64(raw_vol, vol_cutoff as i64, vol_saturate as i64, 0, 255)
            .clamp(0, 255) as u8;

        let hue_x = (i as u32).wrapping_mul(hue_squeeze).wrapping_mul(8);
        let mut hue = (perlin16_2d(hue_x0.wrapping_add(hue_x), hue_t) >> 7) as u8;
        hue = hue.wrapping_add(hue_offset0).wrapping_add(hue_offset);
        if cozy {
            hue = cos8_t(128u8.wrapping_add(hue / 2));
        }

        let mut pixel = if ctx.palette_id != 0 {
            ctx.color_from_palette(hue as u16, false, true, 0, vol)
        } else {
            hsv2rgb_spectrum((hue as u16) << 8, 255, vol)
        };
        if (r_of(pixel) as u16 + g_of(pixel) as u16 + b_of(pixel) as u16) <= 2 {
            pixel = 0;
        }
        ctx.set_pixel_color(i, pixel);
    }
}

/// 219 / server_id 340 — Slow Transition (`mode_slow_transition`)
fn mode_slow_transition(ctx: &mut SegFxCtx) {
    // Layout (151 bytes):
    // 0..48    start_pal:   16 * [u8; 3]
    // 48..96   current_pal: 16 * [u8; 3]
    // 96..144  end_pal:     16 * [u8; 3]
    // 144      start_white
    // 145      current_white
    // 146      end_white
    // 147      start_cct
    // 148      current_cct
    // 149      end_cct
    // 150      last_input_cct (tracks external CCT changes without mutating ctx.cct)
    const PAL_BYTES: usize = 48;
    const DATA_SIZE: usize = PAL_BYTES * 3 + 7;

    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(DATA_SIZE) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let mut target_pal = [0u8; PAL_BYTES];
    for i in 0..16 {
        let rgb = ctx.palette.sample(((i * 255) / 15) as u8);
        target_pal[i * 3] = rgb[0];
        target_pal[i * 3 + 1] = rgb[1];
        target_pal[i * 3 + 2] = rgb[2];
    }
    let target_white = w_of(ctx.segcolor(0));
    let target_cct = ctx.cct;

    let changed = ctx.state.data[96..144] != target_pal
        || ctx.state.aux1 != ctx.speed as u16
        || ctx.state.data[146] != target_white
        || ctx.state.data[150] != target_cct;

    if changed || ctx.state.call == 0 {
        let d = &mut ctx.state.data;
        if ctx.state.call == 0 {
            d[0..48].copy_from_slice(&target_pal);
            d[48..96].copy_from_slice(&target_pal);
            d[96..144].copy_from_slice(&target_pal);
            d[144] = target_white;
            d[145] = target_white;
            d[146] = target_white;
            d[147] = target_cct;
            d[148] = target_cct;
            d[149] = target_cct;
            ctx.state.aux0 = 0xFFFF;
        } else {
            let mut cur_copy = [0u8; PAL_BYTES];
            cur_copy.copy_from_slice(&d[48..96]);
            d[0..48].copy_from_slice(&cur_copy);
            d[96..144].copy_from_slice(&target_pal);
            d[144] = d[145];
            d[146] = target_white;
            d[147] = d[148];
            d[149] = target_cct;
            ctx.state.aux0 = 0;
        }
        d[150] = target_cct;
        ctx.state.aux1 = ctx.speed as u16;
        ctx.state.step = ctx.now_ms;
    }

    let total_steps: u32 = if ctx.o2 { 16 * 255 } else { 255 };
    let duration: u64 = if ctx.speed == 0 {
        10_000
    } else {
        ctx.speed as u64 * 60_000
    };
    let elapsed = ctx.now_ms.wrapping_sub(ctx.state.step) as u64;
    let expected_steps = ((elapsed * total_steps as u64) / duration).min(total_steps as u64) as u16;

    if ctx.state.aux0 > expected_steps {
        ctx.state.aux0 = expected_steps;
    }

    if ctx.state.aux0 < expected_steps {
        let prev_step = ctx.state.aux0;
        ctx.state.aux0 = expected_steps;
        let d = &mut ctx.state.data;
        let blend_amount: u8;
        if ctx.o2 {
            let mut last_blend = (prev_step / 16).min(255) as u8;
            for step in (prev_step + 1)..=expected_steps {
                let i = (step % 16) as usize;
                last_blend = (step / 16).min(255) as u8;
                let o = i * 3;
                let sc = rgb32(d[o], d[o + 1], d[o + 2]);
                let ec = rgb32(d[96 + o], d[96 + o + 1], d[96 + o + 2]);
                let bc = color_blend(sc, ec, last_blend);
                d[48 + o] = r_of(bc);
                d[48 + o + 1] = g_of(bc);
                d[48 + o + 2] = b_of(bc);
            }
            blend_amount = last_blend;
        } else {
            blend_amount = expected_steps.min(255) as u8;
            for i in 0..16 {
                let o = i * 3;
                let sc = rgb32(d[o], d[o + 1], d[o + 2]);
                let ec = rgb32(d[96 + o], d[96 + o + 1], d[96 + o + 2]);
                let bc = color_blend(sc, ec, blend_amount);
                d[48 + o] = r_of(bc);
                d[48 + o + 1] = g_of(bc);
                d[48 + o + 2] = b_of(bc);
            }
        }
        let ba = blend_amount as u32;
        d[145] = ((d[144] as u32 * (255 - ba) + d[146] as u32 * ba) / 255) as u8;
        d[148] = ((d[147] as u32 * (255 - ba) + d[149] as u32 * ba) / 255) as u8;
        if expected_steps as u32 >= total_steps {
            let mut end_copy = [0u8; PAL_BYTES];
            end_copy.copy_from_slice(&d[96..144]);
            d[48..96].copy_from_slice(&end_copy);
            d[145] = d[146];
            d[148] = d[149];
        }
    }

    let cur_white = ctx.state.data[145];
    for i in 0..len {
        let pal_idx = ((i * 255) / len) as u8;
        // LINEARBLEND_NOWRAP across the 16-entry palette
        let scaled = pal_idx as u16 * 15;
        let idx0 = (scaled >> 8).min(15) as usize;
        let idx1 = (idx0 + 1).min(15);
        let frac = (scaled & 0xFF) as u8;
        let d = &ctx.state.data;
        let c0 = rgb32(d[48 + idx0 * 3], d[48 + idx0 * 3 + 1], d[48 + idx0 * 3 + 2]);
        let c1 = rgb32(d[48 + idx1 * 3], d[48 + idx1 * 3 + 1], d[48 + idx1 * 3 + 2]);
        let palcol = color_blend(c0, c1, frac);
        ctx.set_pixel_color(i, rgbw32(r_of(palcol), g_of(palcol), b_of(palcol), cur_white));
    }
}

/// 220 / server_id 341 — Analog Clock 2D (`mode_2DAnalogClock`)
fn mode_2d_analog_clock(ctx: &mut SegFxCtx) {
    if !is_matrix_ctx(ctx) {
        ctx.fill(ctx.segcolor(0));
        return;
    }
    let center_x = (ctx.width as i32 - 1) / 2;
    let center_y = (ctx.height as i32 - 1) / 2;
    let radius = center_x.min(center_y);
    let soft = radius > 6 && ctx.o2;

    ctx.fade_to_black_by(240);
    let r_u8 = radius.clamp(0, 255) as u8;
    ctx.draw_circle(center_x, center_y, r_u8, DARKGREY, soft);
    if radius > 8 {
        ctx.draw_circle(center_x, center_y, r_u8 - 1, DARKGREY, soft);
    }

    let (hours_24, minutes, seconds) = ctx.local_hms();
    let hours = hours_24 % 12;

    let hour_angle = (30.0f32 * (hours as f32 + minutes as f32 / 60.0) - 90.0).to_radians();
    let hour_len = (radius / 2) as f32;
    let hour_x = center_x + (hour_len * cos_approx(hour_angle)) as i32;
    let hour_y = center_y + (hour_len * sin_approx(hour_angle)) as i32;

    let min_angle = (6.0f32 * (minutes as f32 + seconds as f32 / 60.0) - 90.0).to_radians();
    let min_len = ((radius * 7) / 10) as f32;
    let min_x = center_x + (min_len * cos_approx(min_angle)) as i32;
    let min_y = center_y + (min_len * sin_approx(min_angle)) as i32;

    if ctx.o1 {
        let sec_angle = (6.0f32 * seconds as f32 - 90.0).to_radians();
        let sec_len = ((radius * 9) / 10) as f32;
        let sec_x = center_x + (sec_len * cos_approx(sec_angle)) as i32;
        let sec_y = center_y + (sec_len * sin_approx(sec_angle)) as i32;
        let c_sec = if ctx.segcolor(2) != BLACK {
            ctx.segcolor(2)
        } else {
            BLUE
        };
        ctx.draw_line(center_x, center_y, sec_x, sec_y, c_sec, soft);
    }

    let c_min = if ctx.segcolor(1) != BLACK {
        ctx.segcolor(1)
    } else {
        GREEN
    };
    let c_hour = if ctx.segcolor(0) != BLACK {
        ctx.segcolor(0)
    } else {
        RED
    };
    ctx.draw_line(center_x, center_y, min_x, min_y, c_min, soft);
    ctx.draw_line(center_x, center_y, hour_x, hour_y, c_hour, soft);
}

/// 221 / server_id 342 — Morse Code (`mode_morsecode`)
fn mode_morsecode(ctx: &mut SegFxCtx) {
    // Exact binary-tree Morse lookup table from FX.cpp lines 5110-5112 (121 bytes).
    const MORSE_TREE: &[u8] = b"\
  ETIANMSURWDKGO\
HVF L PJBXCYZQ  \
54 3   2& +    1\
6=/   ( 7   8 90\
            ?   \
     .    @   ' \
 -         ! )  \
   ,    :";
    const MORSE_MAX_LEN: usize = 1023;
    const MORSE_WORD_GAP: usize = 7;
    const BITS_BYTES: usize = (MORSE_MAX_LEN + 7) / 8; // 128
    const DATA_SIZE: usize = 5 + BITS_BYTES; // 0..2 hash, 2..4 length, 4 words, 5..133 bits

    fn morse_put(data: &mut [u8], len: &mut u16, on: bool, mut count: u8) {
        while count > 0 && (*len as usize) < MORSE_MAX_LEN {
            if on {
                set_bit8(&mut data[5..DATA_SIZE], *len as usize);
            }
            *len += 1;
            count -= 1;
        }
    }

    fn morse_addchar(data: &mut [u8], len: &mut u16, idx: u8) {
        let mut bit = 0x40u8;
        while bit != 0 && (idx & bit) == 0 {
            bit >>= 1;
        }
        while {
            bit >>= 1;
            bit != 0
        } {
            morse_put(data, len, true, if (idx & bit) != 0 { 3 } else { 1 });
            morse_put(data, len, false, 1);
        }
        morse_put(data, len, false, 2);
    }

    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    if !ctx.state.allocate_data(DATA_SIZE) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let text: &str = ctx
        .media
        .and_then(|m| if m.text.is_empty() { None } else { Some(m.text.as_str()) })
        .unwrap_or("HELLO WORLD");

    let mut hash: u16 = (ctx.o2 as u16) | ((ctx.o3 as u16) << 1);
    for b in text.bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(b as u16);
    }

    let stored_hash = rd_u16(&ctx.state.data, 0);
    if ctx.state.call == 0 || hash != stored_hash {
        let d = &mut ctx.state.data;
        wr_u16(d, 0, hash);
        let mut m_len: u16 = 0;
        d[5..DATA_SIZE].fill(0);
        let mut words: u8 = 1;

        for b in text.bytes() {
            if (m_len as usize) > MORSE_MAX_LEN - 64 {
                break;
            }
            let ch = b.to_ascii_uppercase();
            if ch == b' ' {
                words = words.saturating_add(1);
                morse_put(d, &mut m_len, false, 4);
                continue;
            }
            if !ch.is_ascii_alphanumeric() && !ctx.o2 {
                continue;
            }
            let mut idx = 0u8;
            for i in 2..MORSE_TREE.len() {
                if MORSE_TREE[i] == ch {
                    idx = i as u8;
                    break;
                }
            }
            if idx == 0 {
                continue;
            }
            morse_addchar(d, &mut m_len, idx);
        }

        if ctx.o3 {
            morse_addchar(d, &mut m_len, 42); // end of message ".-.-."
        }
        morse_put(d, &mut m_len, false, (MORSE_WORD_GAP + 4) as u8);
        wr_u16(d, 2, m_len);
        d[4] = words.max(1);
        ctx.state.aux0 = 0;
    }

    let tick_ms = 50u32 + (255u32 - ctx.speed as u32) * 3;
    let it = ctx.now_ms / tick_ms;
    if ctx.state.step != it {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
        ctx.state.step = it;
    }

    let m_len = (rd_u16(&ctx.state.data, 2) as usize).max(1);
    let words = ctx.state.data[4].max(1) as u32;
    let scroll = (ctx.state.aux0 as usize) % m_len;
    let word_spacing = (255 / words) as u8;
    let hue_step = ctx.c3;
    let use_wheel = ctx.palette_id > 0;

    if ctx.o1 {
        let light_up = get_bit8(&ctx.state.data[5..DATA_SIZE], scroll);
        for i in 0..len {
            let color_pos = (i as u8).wrapping_mul(hue_step);
            let c = if light_up {
                ctx.color_wheel(color_pos)
            } else {
                BLACK
            };
            ctx.set_pixel_color(i, c);
        }
        return;
    }

    ctx.fill(BLACK);
    let mut word = 0u8;
    let mut empty_run = 0usize;

    for index in 0..m_len {
        if !get_bit8(&ctx.state.data[5..DATA_SIZE], index) {
            empty_run += 1;
            if empty_run == MORSE_WORD_GAP {
                word = word.wrapping_add(1);
            }
            continue;
        }
        empty_run = 0;
        let first_pixel = (index + m_len - scroll) % m_len;
        let mut pixel = first_pixel;
        while pixel < len {
            let color_pos = if hue_step == 0 {
                let mut p = word.wrapping_mul(word_spacing);
                if use_wheel {
                    p = p.wrapping_add((ctx.state.aux0 / 4) as u8);
                }
                p
            } else {
                let mut p = (pixel as u8).wrapping_mul(hue_step);
                if use_wheel {
                    p = p.wrapping_add(ctx.state.aux0 as u8);
                }
                p
            };
            let c = ctx.color_wheel(color_pos);
            ctx.set_pixel_color(pixel, c);
            pixel += m_len;
        }
    }
}

/// 222 / server_id 343 — Xmas Twinkle (`mode_XmasTwinkle`)
fn mode_xmas_twinkle(ctx: &mut SegFxCtx) {
    const TW_FAST: [u8; 10] = [23, 20, 12, 10, 6, 2, 2, 2, 5, 18];
    const TW_SLOW: [u8; 10] = [0, 0, 0, 0, 0, 11, 14, 17, 24, 34];
    const LIGHT_BYTES: usize = 4; // 0..2 next_event: i16, 2 color_idx: u8, 3 (is_on:1 | cycle_q:7)

    let len = ctx.seg_len();
    if len == 0 {
        return;
    }
    const MAX_TWINKLE_DATA: usize = 16_384;
    let max_lights = (MAX_TWINKLE_DATA / LIGHT_BYTES).max(1);
    let num_lights = ((len * ctx.intensity as usize) / 255).clamp(1, max_lights);
    let needed = num_lights * LIGHT_BYTES;
    let reallocated = ctx.state.data.len() != needed;
    if !ctx.state.allocate_data(needed) {
        ctx.fill(ctx.segcolor(0));
        return;
    }

    let init = ctx.state.call == 0 || reallocated;
    let prev_lights = if init {
        0
    } else {
        ctx.state.aux0 as usize
    };
    let speed_changed = ctx.state.aux1 != ctx.speed as u16;
    let mut interval = ctx.now_ms.wrapping_sub(ctx.state.step);
    if init || interval > 1500 {
        interval = 0;
    }

    let stored_color = ctx.o1 || ctx.c2 == 255;
    let color_spread = 256u32 + ((num_lights as u32 >> 2) * ctx.c2 as u32);
    let fade = ctx.c3;
    let rate = if fade != 0 {
        (interval * 12 + fade as u32 + 1) / (fade as u32 + 2)
    } else {
        0
    };
    let fade_on = (rate << 2).min(255) as u8;
    let fade_off = rate.min(255) as u8;

    if init || fade == 0 {
        ctx.fill(BLACK);
    }

    let roll_cycle = |ctx: &mut SegFxCtx| -> u8 {
        let slow = 255i32 - ctx.speed as i32;
        let tbl = if slow > 192 && (ctx.state.hw_random8() as i32) < (slow - 192) * 4 {
            &TW_SLOW
        } else {
            &TW_FAST
        };
        let mut r = ctx.state.hw_random_lim(100) as u8;
        let mut idx = 0u32;
        while idx < 9 {
            let w = tbl[idx as usize];
            if r < w {
                break;
            }
            r -= w;
            idx += 1;
        }
        let num = (1000u32 + (slow as u32) * 35) * ((idx << 8) + ctx.state.hw_random8() as u32);
        (num / 204_800).min(127) as u8
    };

    let c1 = ctx.c1 as i32;
    let wrap = ctx.palette_solid_wrap();

    for i in 0..num_lights {
        let b = i * LIGHT_BYTES;
        let mut next_event = rd_i16(&ctx.state.data, b);
        let mut color_idx = ctx.state.data[b + 2];
        let packed = ctx.state.data[b + 3];
        let mut is_on = (packed & 0x01) != 0;
        let mut cycle_q = packed >> 1;

        let init_light = init || i >= prev_lights;
        if init_light || speed_changed {
            cycle_q = roll_cycle(ctx);
        }
        if init_light {
            color_idx = ctx.state.hw_random8();
            is_on = false;
            next_event = ctx
                .state
                .hw_random_lim(200u32 + (cycle_q as u32) * 80)
                .min(i16::MAX as u32) as i16;
        }

        let mut t = next_event as i32 - interval as i32;
        if t <= 0 {
            is_on = !is_on;
            let min_cycle: u16 = if is_on { 100 } else { 500 };
            let scale = if is_on {
                c1.min(128)
            } else {
                (256 - c1).min(128)
            };
            let max_cycle = (((200i32 + (cycle_q as i32) * 80) * scale) >> 7)
                .clamp(min_cycle as i32, u16::MAX as i32) as u16;
            let delay = ctx.state.hw_random16_range(min_cycle, max_cycle);
            if is_on && ctx.o1 {
                color_idx = ctx.state.hw_random8();
            }
            t += delay as i32;
            if ctx.state.hw_random_lim(20_000) < delay as u32 {
                cycle_q = roll_cycle(ctx);
            }
        }
        next_event = t.clamp(i16::MIN as i32, i16::MAX as i32) as i16;

        let d = &mut ctx.state.data;
        wr_i16(d, b, next_event);
        d[b + 2] = color_idx;
        d[b + 3] = (is_on as u8) | (cycle_q << 1);

        if is_on || fade != 0 {
            let px = (i * len) / num_lights;
            let mut col = if is_on {
                let p_idx = if stored_color {
                    color_idx
                } else {
                    (((i as u64) * (color_spread as u64)) / (num_lights as u64)) as u8
                };
                ctx.color_from_palette_default(p_idx as u16, false, wrap, 0)
            } else {
                BLACK
            };
            if fade != 0 {
                let prev = ctx.get_pixel_color(px);
                col = color_blend(prev, col, if is_on { fade_on } else { fade_off });
            }
            ctx.set_pixel_color(px, col);
        }
    }

    ctx.state.aux0 = num_lights.min(u16::MAX as usize) as u16;
    ctx.state.step = ctx.now_ms;
    ctx.state.aux1 = ctx.speed as u16;
}
