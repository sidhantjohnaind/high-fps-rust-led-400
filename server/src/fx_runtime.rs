//! / FastLED runtime compatibility layer for exact algorithmic ports of v0.16 effects.
//!
//! Ported directly from the reference `fx_math.cpp`, `colors.cpp`, `fastled_slim.cpp`,
//! `util.cpp`, `prng.h`, `FX_fcn.cpp`, and `FX_2Dfcn.cpp`.

use std::sync::OnceLock;

use crate::audio::AudioFrame;
use crate::color::Palette;
use crate::text_gif::TextMediaState;

pub const BLACK: u32 = 0;
pub const WHITE: u32 = 0x00FF_FFFF;
pub const ULTRAWHITE: u32 = 0xFFFF_FFFF;
pub const RED: u32 = 0x00FF_0000;
pub const GREEN: u32 = 0x0000_FF00;
pub const BLUE: u32 = 0x0000_00FF;
pub const YELLOW: u32 = 0x00FF_FF00;
pub const ORANGE: u32 = 0x00FF_A500;
pub const PINK: u32 = 0x00FF_C0CB;
pub const CYAN: u32 = 0x0000_FFFF;

pub const FX_REF_FPS: u32 = 42;
pub const FRAMETIME_FIXED: u32 = 1000 / FX_REF_FPS;
pub const MAX_FREQUENCY: f32 = 11025.0;
pub const MAX_FREQ_LOG10: f32 = 4.04238;

// ============================================================================
// 32-bit RGBW Color packing (0xWWRRGGBB) — identical to colors.h
// ============================================================================

#[inline(always)]
pub fn rgbw32(r: u8, g: u8, b: u8, w: u8) -> u32 {
    ((w as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline(always)]
pub fn rgb32(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline(always)]
pub fn r_of(c: u32) -> u8 {
    (c >> 16) as u8
}

#[inline(always)]
pub fn g_of(c: u32) -> u8 {
    (c >> 8) as u8
}

#[inline(always)]
pub fn b_of(c: u32) -> u8 {
    c as u8
}

#[inline(always)]
pub fn w_of(c: u32) -> u8 {
    (c >> 24) as u8
}

#[inline(always)]
pub fn color_to_rgb(c: u32) -> [u8; 3] {
    [r_of(c), g_of(c), b_of(c)]
}

#[inline(always)]
pub fn rgb_to_color(rgb: [u8; 3]) -> u32 {
    rgb32(rgb[0], rgb[1], rgb[2])
}

#[inline(always)]
pub fn fast_color_scale(c: u32, scale: u8) -> u32 {
    let s = scale as u32;
    let rb = (((c & 0x00FF_00FF).wrapping_mul(s)) >> 8) & 0x00FF_00FF;
    let wg = (((c >> 8) & 0x00FF_00FF).wrapping_mul(s)) & !0x00FF_00FF;
    rb | wg
}

#[inline(always)]
pub fn fast_color_scale_add(c1: u32, c2: u32, scale: u8) -> u32 {
    color_add(c1, fast_color_scale(c2, scale), false)
}

/// Exact port of `color_blend(color1, color2, blend)`.
#[inline(always)]
pub fn color_blend(color1: u32, color2: u32, blend: u8) -> u32 {
    let two = 0x00FF_00FFu32;
    let bl = blend as u32;
    let rb1 = color1 & two;
    let wg1 = (color1 >> 8) & two;
    let rb2 = color2 & two;
    let wg2 = (color2 >> 8) & two;
    let rb3 = ((((rb1 << 8) | rb2)
        .wrapping_add(rb2.wrapping_mul(bl))
        .wrapping_sub(rb1.wrapping_mul(bl)))
        >> 8)
        & two;
    let wg3 = (((wg1 << 8) | wg2)
        .wrapping_add(wg2.wrapping_mul(bl))
        .wrapping_sub(wg1.wrapping_mul(bl)))
        & !two;
    rb3 | wg3
}

#[inline(always)]
pub fn color_blend16(c1: u32, c2: u32, b: u16) -> u32 {
    color_blend(c1, c2, (b >> 8) as u8)
}

/// Exact port of `color_add(c1, c2, preserveCR)`.
#[inline(always)]
pub fn color_add(c1: u32, c2: u32, preserve_cr: bool) -> u32 {
    if c1 == BLACK {
        return c2;
    }
    if c2 == BLACK {
        return c1;
    }
    let two = 0x00FF_00FFu32;
    let mut rb = (c1 & two).wrapping_add(c2 & two);
    let mut wg = ((c1 >> 8) & two).wrapping_add((c2 >> 8) & two);
    if preserve_cr {
        let overflow = (rb | wg) & 0x0100_0100;
        if overflow != 0 {
            let r = rb >> 16;
            let b = rb & 0xFFFF;
            let w = wg >> 16;
            let g = wg & 0xFFFF;
            let maxval = r.max(g).max(b).max(w).max(1);
            let scale = (255u32 << 8) / maxval;
            rb = (rb.wrapping_mul(scale) >> 8) & two;
            wg = wg.wrapping_mul(scale) & !two;
        } else {
            wg <<= 8;
        }
    } else {
        rb = (rb | (((rb & 0x0100_0100).wrapping_sub((rb >> 8) & 0x0001_0001)) & two)) & two;
        wg = (wg | (((wg & 0x0100_0100).wrapping_sub((wg >> 8) & 0x0001_0001)) & two)) & two;
        wg <<= 8;
    }
    rb | wg
}

/// Exact port of `color_fade(c1, amount, video)`.
#[inline(always)]
pub fn color_fade(c1: u32, amount: u8, video: bool) -> u32 {
    if c1 == BLACK {
        return 0;
    }
    if amount == 255 {
        return c1;
    }
    if amount == 0 {
        return BLACK;
    }
    let two = 0x00FF_00FFu32;
    let rb = c1 & two;
    let wg = (c1 >> 8) & two;
    let amt = amount as u32;
    if video {
        let r = (rb >> 16) as u8;
        let g = wg as u8;
        let b = rb as u8;
        let maxc = r.max(g).max(b);
        let thr_ch = (maxc >> 1) as u32 + 1;
        let thr = thr_ch | (thr_ch << 16);
        let dom_rb = (((rb | 0x8000_8000).wrapping_sub(thr)) & 0x8000_8000) >> 15;
        let dom_wg = (((wg | 0x8000_8000).wrapping_sub(thr)) & 0x8000_8000) >> 7;
        let rb_scaled = ((rb.wrapping_mul(amt) >> 8) & two).wrapping_add(dom_rb);
        let wg_scaled = (wg.wrapping_mul(amt) & !two).wrapping_add(dom_wg);
        return rb_scaled | wg_scaled;
    }
    let rb_scaled = ((rb.wrapping_mul(amt + 1)) >> 8) & two;
    let wg_scaled = wg.wrapping_mul(amt + 1) & !two;
    rb_scaled | wg_scaled
}

/// Exact port of FX runtime `hsv2rgb_rainbow(h16, s, v)`.
pub fn hsv2rgb_rainbow(h: u16, sat: u8, v: u8) -> u32 {
    let hue = (h >> 8) as u8;
    let offset = (h & 0x1FFF) as u32;
    let third16 = offset.wrapping_mul(21846);
    let third = (third16 >> 21) as u8;

    let (mut r, mut g, mut b): (u8, u8, u8) = if (hue & 0x80) == 0 {
        if (hue & 0x40) == 0 {
            if (hue & 0x20) == 0 {
                (255 - third, third, 0)
            } else {
                (171, 85 + third, 0)
            }
        } else if (hue & 0x20) == 0 {
            let twothirds = (third16 >> 20) as u8;
            (171 - twothirds, 170 + third, 0)
        } else {
            (0, 255 - third, third)
        }
    } else if (hue & 0x40) == 0 {
        if (hue & 0x20) == 0 {
            let twothirds = (third16 >> 20) as u8;
            (0, 171 - twothirds, 85 + twothirds)
        } else {
            (third, 0, 255 - third)
        }
    } else if (hue & 0x20) == 0 {
        (85 + third, 0, 171 - third)
    } else {
        (170 + third, 0, 85 - third)
    };

    if sat != 255 {
        if sat == 0 {
            r = 255;
            g = 255;
            b = 255;
        } else {
            let d = (255 - sat) as u32;
            let desat = d * d;
            let brightness_floor = (desat >> 8) as u8;
            let satscale = 0xFFFF - desat;
            if r != 0 {
                r = (((r as u32) * satscale) >> 16) as u8;
            }
            if g != 0 {
                g = (((g as u32) * satscale) >> 16) as u8;
            }
            if b != 0 {
                b = (((b as u32) * satscale) >> 16) as u8;
            }
            r = r.wrapping_add(brightness_floor);
            g = g.wrapping_add(brightness_floor);
            b = b.wrapping_add(brightness_floor);
        }
    }

    if v != 255 {
        if v == 0 {
            return 0;
        }
        let val = (v as u32) * (v as u32) + 512;
        if r != 0 {
            r = ((((r as u32) * val) >> 16) + 1).min(255) as u8;
        }
        if g != 0 {
            g = ((((g as u32) * val) >> 16) + 1).min(255) as u8;
        }
        if b != 0 {
            b = ((((b as u32) * val) >> 16) + 1).min(255) as u8;
        }
    }
    rgb32(r, g, b)
}

#[inline(always)]
pub fn chsv_to_rgbw(h: u8, s: u8, v: u8) -> u32 {
    hsv2rgb_rainbow((h as u16) << 8, s, v)
}

/// Exact port of `hsv2rgb_spectrum(CHSV32{h, s, v})`.
pub fn hsv2rgb_spectrum(h: u16, s: u8, v: u8) -> u32 {
    if s == 0 {
        return rgb32(v, v, v);
    }
    let region = ((h as u32) * 6) >> 16;
    let region_start = (region * 65536 + 5) / 6;
    let remainder = ((h as u32).saturating_sub(region_start)).wrapping_mul(6).min(65535);
    let vu = v as u32;
    let su = s as u32;
    let p = ((vu * (255 - su)) >> 8) as u8;
    let q = ((vu * (255 - ((su.wrapping_mul(remainder)) >> 16).min(255))) >> 8) as u8;
    let t = ((vu * (255 - ((su.wrapping_mul(65535u32.saturating_sub(remainder))) >> 16).min(255))) >> 8) as u8;
    match region {
        0 => rgb32(v, t, p),
        1 => rgb32(q, v, p),
        2 => rgb32(p, v, t),
        3 => rgb32(p, q, v),
        4 => rgb32(t, p, v),
        _ => rgb32(v, p, q),
    }
}

/// Exact port of `rgb2hsv(CRGBW, CHSV32)`. Returns `(h16, s, v)`.
pub fn rgb2hsv(c: u32) -> (u16, u8, u8) {
    let r = r_of(c) as i32;
    let g = g_of(c) as i32;
    let b = b_of(c) as i32;
    let maxval = r.max(g).max(b);
    if maxval == 0 {
        return (0, 0, 0);
    }
    let minval = r.min(g).min(b);
    let v = maxval as u8;
    let delta = maxval - minval;
    if delta == 0 {
        return (0, 0, v);
    }
    let s = ((255 * delta) / maxval) as u8;
    let h = if maxval == r {
        (10923i32.wrapping_mul(g - b) / delta) as i16 as u16
    } else if maxval == g {
        (21845i32.wrapping_add(10923i32.wrapping_mul(b - r) / delta)) as i16 as u16
    } else {
        (43690i32.wrapping_add(10923i32.wrapping_mul(r - g) / delta)) as i16 as u16
    };
    (h, s, v)
}

/// Exact port of `adjust_color(CRGBW&, hueShift, satChange, valueChange)`.
pub fn adjust_color(c: u32, hue_shift: i32, sat_change: i32, value_change: i32) -> u32 {
    if c == 0 && value_change <= 0 {
        return 0;
    }
    let (h, s, v) = rgb2hsv(c);
    let nh = h.wrapping_add((hue_shift << 8) as u16);
    let ns = (s as i32 + sat_change).clamp(0, 255) as u8;
    let nv = (v as i32 + value_change).clamp(0, 255) as u8;
    hsv2rgb_spectrum(nh, ns, nv) | ((c >> 24) << 24)
}

/// Exact port of FastLED `HeatColor(temperature)`.
pub fn heat_color(temperature: u8) -> u32 {
    let t192 = (((temperature as u32) * 191) >> 8) as u8 + if temperature != 0 { 1 } else { 0 };
    let heatramp = (t192 & 0x3F) << 2;
    if (t192 & 0x80) != 0 {
        rgb32(255, 255, heatramp)
    } else if (t192 & 0x40) != 0 {
        rgb32(255, heatramp, 0)
    } else {
        rgb32(heatramp, 0, 0)
    }
}

struct GammaTables {
    enc: [u8; 256], // gammaT (linear/sRGB -> LED)
    dec: [u8; 256], // gammaT_inv
}

fn gamma_tables() -> &'static GammaTables {
    static TABLES: OnceLock<GammaTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        const SRGB_BLACK: f32 = 0.0009;
        let g: f32 = 2.8;
        let ginv: f32 = 1.0 / g;
        let t = SRGB_BLACK.powf(ginv);
        let b = t / (g - t * (g - 1.0));
        let c = b * (g - 1.0);
        let c1 = 1.0 + c;
        let k = SRGB_BLACK / b;
        let kinv = b / SRGB_BLACK;
        let mut enc = [0u8; 256];
        let mut dec = [0u8; 256];
        for i in 0..256 {
            let x = i as f32 / 255.0;
            let d = if x <= b { x * k } else { ((x + c) / c1).powf(g) };
            let e = if x <= SRGB_BLACK { x * kinv } else { c1 * x.powf(ginv) - c };
            enc[i] = (d * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            dec[i] = (e * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        GammaTables { enc, dec }
    })
}

#[inline(always)]
pub fn gamma8(c: u8) -> u8 {
    gamma_tables().enc[c as usize]
}

#[inline(always)]
pub fn gamma8inv(c: u8) -> u8 {
    gamma_tables().dec[c as usize]
}

#[inline(always)]
pub fn gamma32inv(c: u32) -> u32 {
    let t = &gamma_tables().dec;
    rgbw32(
        t[r_of(c) as usize],
        t[g_of(c) as usize],
        t[b_of(c) as usize],
        t[w_of(c) as usize],
    )
}

// ============================================================================
// Exact Math (`fx_math.cpp`, `fastled_slim.cpp`, `util.cpp`)
// ============================================================================

#[inline(always)]
pub fn sin16_t(theta: u16) -> i16 {
    let neg = (theta & 0x8000) != 0;
    let mut q = (theta & 0x7FFF) as u32;
    if q > 0x4000 {
        q = 0x8000 - q;
    }
    let q2 = (q * q) >> 12;
    let mut t = 5221u32.wrapping_sub((295u32 * q2) >> 16);
    t = 42332u32.wrapping_sub((t.wrapping_mul(q2)) >> 16);
    t = 102939u32.wrapping_sub((t.wrapping_mul(q2)) >> 16);
    let y = ((q.wrapping_mul(t).wrapping_add(16384)) >> 15) as i32;
    if neg { (-y) as i16 } else { y as i16 }
}

#[inline(always)]
pub fn cos16_t(theta: u16) -> i16 {
    sin16_t(theta.wrapping_add(0x4000))
}

#[inline(always)]
pub fn sin8_t(theta: u8) -> u8 {
    let x = (theta & 0x7F) as u32;
    let p = x * (128 - x);
    let mut v = p.wrapping_mul(101749u32.wrapping_add(p << 3).wrapping_sub(p)) as i32;
    let sign = (theta as i8 as i32) >> 7;
    v = (v ^ sign).wrapping_sub(sign);
    (0x2000_0000i32.wrapping_add(v) as u32 >> 22) as u8
}

#[inline(always)]
pub fn cos8_t(theta: u8) -> u8 {
    sin8_t(theta.wrapping_add(64))
}

#[inline(always)]
pub fn sin_approx(theta: f32) -> f32 {
    let t = if theta.abs() > 1000.0 && theta.is_finite() {
        theta % std::f32::consts::TAU
    } else {
        theta
    };
    let scaled = (t * (65536.0 / std::f32::consts::TAU)) as i32 as u16;
    sin16_t(scaled) as f32 * (1.0 / 32767.0)
}

#[inline(always)]
pub fn cos_approx(theta: f32) -> f32 {
    let t = if theta.abs() > 1000.0 && theta.is_finite() {
        theta % std::f32::consts::TAU
    } else {
        theta
    };
    let scaled = (t * (65536.0 / std::f32::consts::TAU)) as i32 as u16;
    sin16_t(scaled.wrapping_add(0x4000)) as f32 * (1.0 / 32767.0)
}

#[inline(always)]
pub fn atan2_t(y: f32, x: f32) -> f32 {
    let ax = x.abs();
    let ay = y.abs();
    let swap = ay > ax;
    let a = if swap { ax } else { ay } / (if swap { ay } else { ax } + 1e-10);
    let s = a * a;
    let mut r = ((0.079331 * s - 0.288679) * s + 0.995354) * a;
    if swap {
        r = std::f32::consts::FRAC_PI_2 - r;
    }
    if x < 0.0 {
        r = std::f32::consts::PI - r;
    }
    if y < 0.0 { -r } else { r }
}

#[inline(always)]
pub fn sqrt32_bw(x: u32) -> u32 {
    if x <= 1 {
        return x;
    }
    let lz = x.leading_zeros();
    let m = x << lz;
    let t = ((m >> 15) & 0xFFFF) as i32;
    let mut acc: i32 = 921;
    acc = ((acc * t) >> 16) - 4221;
    acc = ((acc * t) >> 16) + 10332;
    acc = ((acc * t) >> 16) - 22912;
    acc = ((acc * t) >> 18) + 23166;
    let mut r = (((acc * t) >> 16) + 46341) as u32;
    if (lz & 1) != 0 {
        r = (r.wrapping_mul(46341).wrapping_add(24576)) >> 16;
    }
    r >>= lz >> 1;
    let sq = r.wrapping_mul(r);
    if sq > x {
        r -= 1;
    } else if x - sq > (r << 1) {
        r += 1;
    }
    r
}

#[inline(always)]
pub fn sin_gap(input: u16) -> u8 {
    if (input & 0x100) != 0 {
        0
    } else {
        sin8_t((input as u8).wrapping_add(192))
    }
}

#[inline(always)]
pub fn tristate_square8(mut x: u8, pulsewidth: u8, attdec: u8) -> i8 {
    let mut a: i16 = 127;
    if x > 127 {
        a = -127;
        x -= 127;
    }
    let ad = attdec.max(1);
    if x < ad {
        ((x as i16 * a) / ad as i16) as i8
    } else if x < pulsewidth.saturating_sub(attdec) {
        a as i8
    } else if x < pulsewidth {
        (((pulsewidth - x) as i16 * a) / ad as i16) as i8
    } else {
        0
    }
}

#[inline(always)]
pub fn scale8(i: u8, scale: u8) -> u8 {
    (((i as u16) * (1 + scale as u16)) >> 8) as u8
}

#[inline(always)]
pub fn scale16(i: u16, scale: u16) -> u16 {
    (((i as u32) * (1 + scale as u32)) >> 16) as u16
}

#[inline(always)]
pub fn qadd8(i: u8, j: u8) -> u8 {
    i.saturating_add(j)
}

#[inline(always)]
pub fn qsub8(i: u8, j: u8) -> u8 {
    i.saturating_sub(j)
}

#[inline(always)]
pub fn ease8_in_out_cubic(i: u8) -> u8 {
    let iu = i as u32;
    let ii = iu * iu;
    let factor = (3 << 8) - (iu << 1);
    ((ii * factor) >> 16) as u8
}

#[inline(always)]
pub fn ease16_in_out_cubic(i: u16) -> u16 {
    let iu = i as u32;
    let ii = (iu * iu) >> 16;
    let factor = (3 << 16) - (iu << 1);
    ((ii * factor) >> 16) as u16
}

#[inline(always)]
pub fn ease8_in_out_quad(i: u8) -> u8 {
    let mut j = i as u32;
    if (j & 0x80) != 0 {
        j = 255 - j;
    }
    let jj = (j * j) >> 7;
    if (i & 0x80) != 0 { (255 - jj) as u8 } else { jj as u8 }
}

#[inline(always)]
pub fn triwave8(mut input: u8) -> u8 {
    if (input & 0x80) != 0 {
        input = 255 - input;
    }
    input << 1
}

#[inline(always)]
pub fn triwave16(input: u16) -> u16 {
    if input < 0x8000 {
        input << 1
    } else {
        0xFFFFu16.wrapping_sub((input - 0x8000) << 1)
    }
}

#[inline(always)]
pub fn quadwave8(input: u8) -> u8 {
    ease8_in_out_quad(triwave8(input))
}

#[inline(always)]
pub fn cubicwave8(input: u8) -> u8 {
    ease8_in_out_cubic(triwave8(input))
}

#[inline(always)]
pub fn map_i64(x: i64, in_min: i64, in_max: i64, out_min: i64, out_max: i64) -> i64 {
    let denom = in_max - in_min;
    if denom == 0 {
        return out_min;
    }
    (x - in_min) * (out_max - out_min) / denom + out_min
}

#[inline(always)]
pub fn beat88(now_ms: u32, bpm88: u16, timebase: u32) -> u16 {
    ((now_ms.wrapping_sub(timebase))
        .wrapping_mul(bpm88 as u32)
        .wrapping_mul(280)
        >> 16) as u16
}

#[inline(always)]
pub fn beat16(now_ms: u32, mut bpm: u16, timebase: u32) -> u16 {
    if bpm < 256 {
        bpm <<= 8;
    }
    beat88(now_ms, bpm, timebase)
}

#[inline(always)]
pub fn beat8(now_ms: u32, bpm: u16, timebase: u32) -> u8 {
    (beat16(now_ms, bpm, timebase) >> 8) as u8
}

#[inline(always)]
pub fn beatsin88_t(now_ms: u32, bpm88: u16, lowest: u16, highest: u16, timebase: u32, phase_offset: u16) -> u16 {
    let beat = beat88(now_ms, bpm88, timebase);
    let beatsin = (sin16_t(beat.wrapping_add(phase_offset)) as i32 + 32768) as u16;
    let rangewidth = highest.wrapping_sub(lowest);
    lowest.wrapping_add(scale16(beatsin, rangewidth))
}

#[inline(always)]
pub fn beatsin16_t(now_ms: u32, bpm: u16, lowest: u16, highest: u16, timebase: u32, phase_offset: u16) -> u16 {
    let beat = beat16(now_ms, bpm, timebase);
    let beatsin = (sin16_t(beat.wrapping_add(phase_offset)) as i32 + 32768) as u16;
    let rangewidth = highest.wrapping_sub(lowest);
    lowest.wrapping_add(scale16(beatsin, rangewidth))
}

#[inline(always)]
pub fn beatsin8_t(now_ms: u32, bpm: u16, lowest: u8, highest: u8, timebase: u32, phase_offset: u8) -> u8 {
    let beat = beat8(now_ms, bpm, timebase);
    let beatsin = sin8_t(beat.wrapping_add(phase_offset));
    let rangewidth = highest.wrapping_sub(lowest);
    lowest.wrapping_add(scale8(beatsin, rangewidth))
}

// ============================================================================
// Exact Perlin Noise (`util.cpp` lines 1192-1361)
// ============================================================================

const PERLIN_SHIFT: u32 = 1;

#[inline(always)]
fn hash_to_gradient(h: u32) -> i32 {
    (h & 0x03) as i32 - 2
}

#[inline(always)]
fn gradient_1d(x0: u32, dx: i32) -> i32 {
    let mut h = x0.wrapping_mul(0x27D4_EB2D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x92C3_412B);
    h ^= h >> 13;
    h ^= h >> 7;
    (hash_to_gradient(h).wrapping_mul(dx)) >> PERLIN_SHIFT
}

#[inline(always)]
fn gradient_2d(x0: u32, dx: i32, y0: u32, dy: i32) -> i32 {
    let mut h = x0.wrapping_mul(0x27D4_EB2D) ^ y0.wrapping_mul(0xB529_7A4D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x92C3_412B);
    h ^= h >> 13;
    (hash_to_gradient(h).wrapping_mul(dx) + hash_to_gradient(h >> PERLIN_SHIFT).wrapping_mul(dy))
        >> (1 + PERLIN_SHIFT)
}

#[inline(always)]
fn gradient_3d(x0: u32, dx: i32, y0: u32, dy: i32, z0: u32, dz: i32) -> i32 {
    let mut h = x0.wrapping_mul(0x27D4_EB2D)
        ^ y0.wrapping_mul(0xB529_7A4D)
        ^ z0.wrapping_mul(0x1B56_C4E9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x92C3_412B);
    h ^= h >> 13;
    ((hash_to_gradient(h).wrapping_mul(dx)
        + hash_to_gradient(h >> (1 + PERLIN_SHIFT)).wrapping_mul(dy)
        + hash_to_gradient(h >> (1 + 2 * PERLIN_SHIFT)).wrapping_mul(dz))
        .wrapping_mul(85))
        >> (8 + PERLIN_SHIFT)
}

#[inline(always)]
fn smoothstep_perlin(t: u32) -> u32 {
    let t_sq = (t.wrapping_mul(t)) >> 16;
    let factor = (3u32 << 16).wrapping_sub(t << 1);
    (t_sq.wrapping_mul(factor)) >> 18
}

#[inline(always)]
fn lerp_perlin(a: i32, b: i32, t: i32) -> i32 {
    a.wrapping_add(((b.wrapping_sub(a)).wrapping_mul(t)) >> 14)
}

pub fn perlin1d_raw(x: u32, is16bit: bool) -> i32 {
    let x0 = x >> 16;
    let mut x1 = x0.wrapping_add(1);
    if is16bit {
        x1 &= 0xFF;
    }
    let dx0 = (x & 0xFFFF) as i32;
    let dx1 = dx0 - 0x10000;
    let g0 = gradient_1d(x0, dx0);
    let g1 = gradient_1d(x1, dx1);
    let tx = smoothstep_perlin(dx0 as u32) as i32;
    lerp_perlin(g0, g1, tx)
}

pub fn perlin2d_raw(x: u32, y: u32, is16bit: bool) -> i32 {
    let x0 = x >> 16;
    let y0 = y >> 16;
    let mut x1 = x0.wrapping_add(1);
    let mut y1 = y0.wrapping_add(1);
    if is16bit {
        x1 &= 0xFF;
        y1 &= 0xFF;
    }
    let dx0 = (x & 0xFFFF) as i32;
    let dy0 = (y & 0xFFFF) as i32;
    let dx1 = dx0 - 0x10000;
    let dy1 = dy0 - 0x10000;
    let g00 = gradient_2d(x0, dx0, y0, dy0);
    let g10 = gradient_2d(x1, dx1, y0, dy0);
    let g01 = gradient_2d(x0, dx0, y1, dy1);
    let g11 = gradient_2d(x1, dx1, y1, dy1);
    let tx = smoothstep_perlin(dx0 as u32) as i32;
    let ty = smoothstep_perlin(dy0 as u32) as i32;
    let nx0 = lerp_perlin(g00, g10, tx);
    let nx1 = lerp_perlin(g01, g11, tx);
    lerp_perlin(nx0, nx1, ty)
}

pub fn perlin3d_raw(x: u32, y: u32, z: u32, is16bit: bool) -> i32 {
    let x0 = x >> 16;
    let y0 = y >> 16;
    let z0 = z >> 16;
    let mut x1 = x0.wrapping_add(1);
    let mut y1 = y0.wrapping_add(1);
    let mut z1 = z0.wrapping_add(1);
    if is16bit {
        x1 &= 0xFF;
        y1 &= 0xFF;
        z1 &= 0xFF;
    }
    let dx0 = (x & 0xFFFF) as i32;
    let dy0 = (y & 0xFFFF) as i32;
    let dz0 = (z & 0xFFFF) as i32;
    let dx1 = dx0 - 0x10000;
    let dy1 = dy0 - 0x10000;
    let dz1 = dz0 - 0x10000;
    let g000 = gradient_3d(x0, dx0, y0, dy0, z0, dz0);
    let g001 = gradient_3d(x0, dx0, y0, dy0, z1, dz1);
    let g010 = gradient_3d(x0, dx0, y1, dy1, z0, dz0);
    let g011 = gradient_3d(x0, dx0, y1, dy1, z1, dz1);
    let g100 = gradient_3d(x1, dx1, y0, dy0, z0, dz0);
    let g101 = gradient_3d(x1, dx1, y0, dy0, z1, dz1);
    let g110 = gradient_3d(x1, dx1, y1, dy1, z0, dz0);
    let g111 = gradient_3d(x1, dx1, y1, dy1, z1, dz1);
    let tx = smoothstep_perlin(dx0 as u32) as i32;
    let ty = smoothstep_perlin(dy0 as u32) as i32;
    let tz = smoothstep_perlin(dz0 as u32) as i32;
    let nx0 = lerp_perlin(g000, g100, tx);
    let nx1 = lerp_perlin(g010, g110, tx);
    let nx2 = lerp_perlin(g001, g101, tx);
    let nx3 = lerp_perlin(g011, g111, tx);
    let ny0 = lerp_perlin(nx0, nx1, ty);
    let ny1 = lerp_perlin(nx2, nx3, ty);
    lerp_perlin(ny0, ny1, tz)
}

#[inline(always)]
pub fn perlin16_1d(x: u32) -> u16 {
    (((perlin1d_raw(x, false).wrapping_mul(1159)) >> 10).wrapping_add(32803)) as u16
}

#[inline(always)]
pub fn perlin16_2d(x: u32, y: u32) -> u16 {
    (((perlin2d_raw(x, y, false).wrapping_mul(1537)) >> 10).wrapping_add(32725)) as u16
}

#[inline(always)]
pub fn perlin16_3d(x: u32, y: u32, z: u32) -> u16 {
    (((perlin3d_raw(x, y, z, false).wrapping_mul(1731)) >> 10).wrapping_add(33147)) as u16
}

#[inline(always)]
pub fn perlin8_1d(x: u16) -> u8 {
    ((((perlin1d_raw((x as u32) << 8, true).wrapping_mul(1353)) >> 10).wrapping_add(32769)) >> 8) as u8
}

#[inline(always)]
pub fn perlin8_2d(x: u16, y: u16) -> u8 {
    ((((perlin2d_raw((x as u32) << 8, (y as u32) << 8, true).wrapping_mul(1620)) >> 10).wrapping_add(32771)) >> 8) as u8
}

#[inline(always)]
pub fn perlin8_3d(x: u16, y: u16, z: u16) -> u8 {
    ((((perlin3d_raw((x as u32) << 8, (y as u32) << 8, (z as u32) << 8, true).wrapping_mul(2015)) >> 10).wrapping_add(33168)) >> 8) as u8
}

// ============================================================================
// Exact PRNG (`prng.h`) + fast deterministic hw_random
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub struct Prng {
    seed: u16,
}

impl Prng {
    #[inline(always)]
    pub fn new(initial_seed: u16) -> Self {
        Self { seed: initial_seed }
    }
    #[inline(always)]
    pub fn set_seed(&mut self, s: u16) {
        self.seed = s;
    }
    #[inline(always)]
    pub fn get_seed(&self) -> u16 {
        self.seed
    }
    #[inline(always)]
    pub fn random16(&mut self) -> u16 {
        self.seed = self.seed.wrapping_mul(3001).wrapping_add(31683);
        self.seed ^= self.seed >> 7;
        self.seed
    }
    #[inline(always)]
    pub fn random16_lim(&mut self, lim: u16) -> u16 {
        (((self.random16() as u32) * (lim as u32)) >> 16) as u16
    }
    #[inline(always)]
    pub fn random16_range(&mut self, min: u16, lim: u16) -> u16 {
        let delta = lim.wrapping_sub(min);
        self.random16_lim(delta).wrapping_add(min)
    }
    #[inline(always)]
    pub fn random8(&mut self) -> u8 {
        self.random16() as u8
    }
    #[inline(always)]
    pub fn random8_lim(&mut self, lim: u8) -> u8 {
        (((self.random8() as u16) * (lim as u16)) >> 8) as u8
    }
    #[inline(always)]
    pub fn random8_range(&mut self, min: u8, lim: u8) -> u8 {
        let delta = lim.wrapping_sub(min);
        self.random8_lim(delta).wrapping_add(min)
    }
}

#[inline(always)]
pub fn next_hw_rand(state: &mut u64) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    (x >> 16) as u32
}

// ============================================================================
// Persistent per-segment runtime state (`SEGENV` + framebuffer + PS state)
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct FxDefaults {
    pub sx: u8,
    pub ix: u8,
    pub pal: usize,
    pub c1: u8,
    pub c2: u8,
    pub c3: u8,
    pub o1: bool,
    pub o2: bool,
    pub o3: bool,
}

pub struct SegFxState {
    pub call: u32,
    pub step: u32,
    pub aux0: u16,
    pub aux1: u16,
    pub data: Vec<u8>,
    pub pixels: Vec<u32>,
    pub rng: u64,
    pub prng: Prng,
    pub last_fx: usize,
    pub last_len: usize,
    pub last_w: usize,
    pub last_h: usize,
    pub last_run_ms: u32,
    pub ps2d: Option<Box<crate::fx_particles::ParticleSystem2D>>,
    pub ps1d: Option<Box<crate::fx_particles::ParticleSystem1D>>,
}

impl SegFxState {
    pub fn new(seed: u64) -> Self {
        let s = if seed == 0 { 0xA5A5_5A5A_1234_5678 } else { seed };
        Self {
            call: 0,
            step: 0,
            aux0: 0,
            aux1: 0,
            data: Vec::new(),
            pixels: Vec::new(),
            rng: s,
            prng: Prng::new((s & 0xFFFF) as u16),
            last_fx: usize::MAX,
            last_len: 0,
            last_w: 0,
            last_h: 0,
            last_run_ms: 0,
            ps2d: None,
            ps1d: None,
        }
    }

    pub fn prepare(&mut self, fx: usize, len: usize, w: usize, h: usize) {
        if self.last_fx != fx || self.last_len != len || self.last_w != w || self.last_h != h {
            self.call = 0;
            self.step = 0;
            self.aux0 = 0;
            self.aux1 = 0;
            self.data.clear();
            self.pixels.clear();
            self.pixels.resize(len, 0);
            self.last_run_ms = 0;
            self.ps2d = None;
            self.ps1d = None;
            self.last_fx = fx;
            self.last_len = len;
            self.last_w = w;
            self.last_h = h;
        }
    }

    pub fn allocate_data(&mut self, size: usize) -> bool {
        if self.data.len() != size {
            self.data.clear();
            self.data.resize(size, 0);
        }
        true
    }

    pub fn deallocate_data(&mut self) {
        self.data.clear();
    }

    #[inline(always)]
    pub fn hw_random(&mut self) -> u32 {
        next_hw_rand(&mut self.rng)
    }
    #[inline(always)]
    pub fn hw_random_lim(&mut self, lim: u32) -> u32 {
        if lim == 0 {
            return 0;
        }
        (((self.hw_random() as u64) * (lim as u64)) >> 32) as u32
    }
    #[inline(always)]
    pub fn hw_random_range(&mut self, min: i32, lim: i32) -> i32 {
        if lim <= min {
            return min;
        }
        min.wrapping_add(self.hw_random_lim(lim.wrapping_sub(min) as u32) as i32)
    }
    #[inline(always)]
    pub fn hw_random8(&mut self) -> u8 {
        self.hw_random() as u8
    }
    #[inline(always)]
    pub fn hw_random8_lim(&mut self, lim: u8) -> u8 {
        (((self.hw_random8() as u16) * (lim as u16)) >> 8) as u8
    }
    #[inline(always)]
    pub fn hw_random8_range(&mut self, min: u8, lim: u8) -> u8 {
        let delta = lim.wrapping_sub(min);
        self.hw_random8_lim(delta).wrapping_add(min)
    }
    #[inline(always)]
    pub fn hw_random16(&mut self) -> u16 {
        self.hw_random() as u16
    }
    #[inline(always)]
    pub fn hw_random16_lim(&mut self, lim: u16) -> u16 {
        (((self.hw_random16() as u32) * (lim as u32)) >> 16) as u16
    }
    #[inline(always)]
    pub fn hw_random16_range(&mut self, min: u16, lim: u16) -> u16 {
        let delta = lim.wrapping_sub(min);
        self.hw_random16_lim(delta).wrapping_add(min)
    }
    #[inline(always)]
    pub fn get_random_wheel_index(&mut self, pos: u8) -> u8 {
        let mut r = 0u8;
        let mut d = 0u8;
        while d < 42 {
            r = self.hw_random8();
            let x = (pos as i32 - r as i32).unsigned_abs() as u8;
            let y = 255 - x;
            d = x.min(y);
        }
        r
    }
}

/// Reusable pool of per-segment states stored on the render thread.
pub struct SegFxPool {
    slots: Vec<(u8, SegFxState)>,
    legacy_particles: Vec<(u8, u8, usize, crate::effects::ParticlePool)>,
}

impl Default for SegFxPool {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            legacy_particles: Vec::new(),
        }
    }
}

impl SegFxPool {
    pub fn get_mut(&mut self, seg_id: u8) -> &mut SegFxState {
        if let Some(pos) = self.slots.iter().position(|(id, _)| *id == seg_id) {
            return &mut self.slots[pos].1;
        }
        let seed = 0x51F1_5EED_0000_0001u64 ^ ((seg_id as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        self.slots.push((seg_id, SegFxState::new(seed)));
        let last = self.slots.len() - 1;
        &mut self.slots[last].1
    }

    /// Per-segment isolated particle pool for legacy particle modes `39..=41`.
    /// Resets automatically when the segment switches mode or changes length.
    pub fn legacy_particles_mut(
        &mut self,
        seg_id: u8,
        mode: u8,
        len: usize,
    ) -> &mut crate::effects::ParticlePool {
        if let Some(pos) = self.legacy_particles.iter().position(|(id, _, _, _)| *id == seg_id) {
            if self.legacy_particles[pos].1 != mode || self.legacy_particles[pos].2 != len {
                let seed = 0x1234_5678u32 ^ ((seg_id as u32 + 1).wrapping_mul(0x9E37_79B9));
                self.legacy_particles[pos].1 = mode;
                self.legacy_particles[pos].2 = len;
                self.legacy_particles[pos].3 = crate::effects::ParticlePool {
                    rng_state: seed.max(1),
                    ..Default::default()
                };
            }
            return &mut self.legacy_particles[pos].3;
        }
        let seed = 0x1234_5678u32 ^ ((seg_id as u32 + 1).wrapping_mul(0x9E37_79B9));
        self.legacy_particles.push((
            seg_id,
            mode,
            len,
            crate::effects::ParticlePool {
                rng_state: seed.max(1),
                ..Default::default()
            },
        ));
        let last = self.legacy_particles.len() - 1;
        &mut self.legacy_particles[last].3
    }

    /// Evicts state slots and legacy particle pools for deleted segments.
    pub fn retain_active(&mut self, active_ids: &[u8]) {
        self.retain_active_split(active_ids, active_ids);
    }

    /// Evicts state slots and legacy particle pools against separate active segment ID sets.
    pub fn retain_active_split(&mut self, fx_ids: &[u8], particle_ids: &[u8]) {
        self.slots.retain(|(id, _)| fx_ids.contains(id));
        self.legacy_particles
            .retain(|(id, _, _, _)| particle_ids.contains(id));
    }
}

// ============================================================================
// Segment context passed into every ported `mode_*` function
// ============================================================================

pub struct SegFxCtx<'a> {
    pub state: &'a mut SegFxState,
    pub seg_id: u8,
    pub len: usize,
    pub width: usize,
    pub height: usize,
    pub is_2d: bool,
    pub speed: u8,
    pub intensity: u8,
    pub palette_id: usize,
    pub palette: &'a Palette,
    pub colors: [u32; 3],
    pub c1: u8,
    pub c2: u8,
    pub c3: u8,
    pub o1: bool,
    pub o2: bool,
    pub o3: bool,
    pub cct: u8,
    pub offset: usize,
    pub reverse: bool,
    pub now_ms: u32,
    pub frametime_ms: u32,
    pub audio: &'a AudioFrame,
    pub tz_offset_mins: i16,
    pub media: Option<&'a TextMediaState>,
    pub all_logical_prev: &'a [[u8; 3]],
    pub all_segments_meta: &'a [(u8, usize, usize)],
    pub palette_blend: u8,
}

impl<'a> SegFxCtx<'a> {
    #[inline(always)]
    pub fn seg_len(&self) -> usize {
        self.len
    }
    #[inline(always)]
    pub fn v_width(&self) -> usize {
        self.width
    }
    #[inline(always)]
    pub fn v_height(&self) -> usize {
        self.height
    }
    #[inline(always)]
    pub fn segcolor(&self, idx: usize) -> u32 {
        self.colors[idx.min(2)]
    }
    #[inline(always)]
    pub fn palette_solid_wrap(&self) -> bool {
        self.palette_blend == 1 || self.palette_blend == 3
    }
    #[inline(always)]
    pub fn palette_moving_wrap(&self) -> bool {
        !(self.palette_blend == 2 || (self.palette_blend == 0 && self.speed == 0))
    }

    #[inline(always)]
    pub fn set_pixel_color(&mut self, idx: usize, color: u32) {
        if idx < self.state.pixels.len() {
            self.state.pixels[idx] = color;
        }
    }

    #[inline(always)]
    pub fn set_pixel_color_i32(&mut self, idx: i32, color: u32) {
        if idx >= 0 && (idx as usize) < self.state.pixels.len() {
            self.state.pixels[idx as usize] = color;
        }
    }

    #[inline(always)]
    pub fn get_pixel_color(&self, idx: usize) -> u32 {
        self.state.pixels.get(idx).copied().unwrap_or(0)
    }

    #[inline(always)]
    pub fn get_pixel_color_xy(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return 0;
        }
        let idx = y as usize * self.width + x as usize;
        self.get_pixel_color(idx)
    }

    #[inline(always)]
    pub fn set_pixel_color_xy(&mut self, x: i32, y: i32, color: u32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        self.set_pixel_color(idx, color);
    }

    #[inline(always)]
    pub fn blend_pixel_color(&mut self, idx: usize, color: u32, blend: u8) {
        if idx < self.state.pixels.len() {
            self.state.pixels[idx] = color_blend(self.state.pixels[idx], color, blend);
        }
    }

    #[inline(always)]
    pub fn blend_pixel_color_xy(&mut self, x: i32, y: i32, color: u32, blend: u8) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        self.blend_pixel_color(idx, color, blend);
    }

    #[inline(always)]
    pub fn add_pixel_color(&mut self, idx: usize, color: u32) {
        if idx < self.state.pixels.len() {
            self.state.pixels[idx] = color_add(self.state.pixels[idx], color, false);
        }
    }

    #[inline(always)]
    pub fn add_pixel_color_xy(&mut self, x: i32, y: i32, color: u32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        self.add_pixel_color(idx, color);
    }

    #[inline(always)]
    pub fn fill(&mut self, color: u32) {
        self.state.pixels.fill(color);
    }

    /// Exact port of `Segment::fade_out(rate)`.
    pub fn fade_out(&mut self, rate: u8) {
        let r = (256u16 - rate as u16) >> 1;
        let mapped_rate = 256i32 / (r as i32 + 1);
        let bg = self.colors[1];
        for px in self.state.pixels.iter_mut() {
            let mut color = *px;
            if color == bg {
                continue;
            }
            for shift in (0..32).step_by(8) {
                let c2 = ((bg >> shift) & 0xFF) as i32;
                let c1 = ((color >> shift) & 0xFF) as i32;
                let mut delta = (c2 - c1) * mapped_rate / 256;
                if delta == 0 {
                    delta = if c2 == c1 {
                        0
                    } else if c2 > c1 {
                        1
                    } else {
                        -1
                    };
                }
                let nv = (c1 + delta).clamp(0, 255) as u32;
                color &= !(0xFF << shift);
                color |= nv << shift;
            }
            *px = color;
        }
    }

    /// Exact port of `Segment::fadeToBlackBy(fadeBy)`.
    pub fn fade_to_black_by(&mut self, fade_by: u8) {
        if fade_by == 0 {
            return;
        }
        let keep = 255 - fade_by;
        for px in self.state.pixels.iter_mut() {
            *px = fast_color_scale(*px, keep);
        }
    }

    /// Exact port of `Segment::fadeToSecondaryBy(fadeBy)`.
    pub fn fade_to_secondary_by(&mut self, fade_by: u8) {
        if fade_by == 0 {
            return;
        }
        let bg = self.colors[1];
        for px in self.state.pixels.iter_mut() {
            *px = color_blend(*px, bg, fade_by);
        }
    }

    /// Exact port of `Segment::blur(blur_amount, smear)`.
    pub fn blur(&mut self, blur_amount: u8, smear: bool) {
        if blur_amount == 0 || self.state.pixels.is_empty() {
            return;
        }
        if self.is_2d && self.width > 1 && self.height > 1 {
            self.blur2d(blur_amount, blur_amount, smear);
            return;
        }
        let keep = if smear { 255 } else { 255 - blur_amount };
        let seep = blur_amount >> 1;
        let len = self.state.pixels.len();
        let cur0 = self.state.pixels[0];
        let mut carryover = fast_color_scale(cur0, seep);
        self.state.pixels[0] = fast_color_scale(cur0, keep);
        for i in 1..len {
            let cur = self.state.pixels[i];
            let part = fast_color_scale(cur, seep);
            let new_cur = color_add(fast_color_scale(cur, keep), carryover, false);
            self.state.pixels[i - 1] = color_add(self.state.pixels[i - 1], part, false);
            self.state.pixels[i] = new_cur;
            carryover = part;
        }
    }

    /// Exact port of `Segment::blur2D(blur_x, blur_y, smear)`.
    pub fn blur2d(&mut self, blur_x: u8, blur_y: u8, smear: bool) {
        let cols = self.width;
        let rows = self.height;
        if cols == 0 || rows == 0 || self.state.pixels.len() < cols.saturating_mul(rows) {
            return;
        }
        if blur_x != 0 && cols > 1 {
            let keepx = if smear { 255 } else { 255 - blur_x };
            let seepx = blur_x >> 1;
            for row in 0..rows {
                let base = row * cols;
                let cur0 = self.state.pixels[base];
                let mut carryover = fast_color_scale(cur0, seepx);
                self.state.pixels[base] = fast_color_scale(cur0, keepx);
                for x in 1..cols {
                    let cur = self.state.pixels[base + x];
                    let part = fast_color_scale(cur, seepx);
                    let new_cur = color_add(fast_color_scale(cur, keepx), carryover, false);
                    self.state.pixels[base + x - 1] =
                        color_add(self.state.pixels[base + x - 1], part, false);
                    self.state.pixels[base + x] = new_cur;
                    carryover = part;
                }
            }
        }
        if blur_y != 0 && rows > 1 {
            let keepy = if smear { 255 } else { 255 - blur_y };
            let seepy = blur_y >> 1;
            for col in 0..cols {
                let cur0 = self.state.pixels[col];
                let mut carryover = fast_color_scale(cur0, seepy);
                self.state.pixels[col] = fast_color_scale(cur0, keepy);
                for y in 1..rows {
                    let idx = y * cols + col;
                    let prev = (y - 1) * cols + col;
                    let cur = self.state.pixels[idx];
                    let part = fast_color_scale(cur, seepy);
                    let new_cur = color_add(fast_color_scale(cur, keepy), carryover, false);
                    self.state.pixels[prev] = color_add(self.state.pixels[prev], part, false);
                    self.state.pixels[idx] = new_cur;
                    carryover = part;
                }
            }
        }
    }

    pub fn draw_circle(&mut self, cx: i32, cy: i32, radius: u8, col: u32, soft: bool) {
        if radius == 0 {
            return;
        }
        if soft {
            let rsq = (radius as i32) * (radius as i32);
            let mut x: i32 = 0;
            let mut y: i32 = radius as i32;
            let mut old_fade: u32 = 0;
            while x < y {
                let yf = ((rsq - x * x).max(0) as f32).sqrt();
                let fade = (255.0 * (yf.ceil() - yf)) as u32;
                if old_fade > fade {
                    y -= 1;
                }
                old_fade = fade;
                for i in 0..16u8 {
                    let swaps = (i & 0x4) != 0;
                    let adj = if i < 8 { 0 } else { 1 };
                    let dx = if (i & 1) != 0 { -1 } else { 1 };
                    let dy = if (i & 2) != 0 { -1 } else { 1 };
                    let (px, py) = if swaps {
                        (cx + (y - adj) * dx, cy + x * dy)
                    } else {
                        (cx + x * dx, cy + (y - adj) * dy)
                    };
                    let pix_col = self.get_pixel_color_xy(px, py);
                    let blended = if adj != 0 {
                        color_blend(pix_col, col, fade as u8)
                    } else {
                        color_blend(col, pix_col, fade as u8)
                    };
                    self.set_pixel_color_xy(px, py, blended);
                }
                x += 1;
            }
        } else {
            let mut d = 3 - (2 * radius as i32);
            let mut y = radius as i32;
            let mut x = 0i32;
            while y >= x {
                for i in 0..4u8 {
                    let dx = if (i & 1) != 0 { -x } else { x };
                    let dy = if (i & 2) != 0 { -y } else { y };
                    self.set_pixel_color_xy(cx + dx, cy + dy, col);
                    self.set_pixel_color_xy(cx + dy, cy + dx, col);
                }
                if d > 0 {
                    d += 4 * (x - y) + 10;
                    y -= 1;
                } else {
                    d += 4 * x + 6;
                }
                x += 1;
            }
        }
    }

    pub fn draw_line(&mut self, mut x0: i32, mut y0: i32, mut x1: i32, mut y1: i32, c: u32, soft: bool) {
        let vw = self.width as i32;
        let vh = self.height as i32;
        if x0 < 0 || x1 < 0 || y0 < 0 || y1 < 0 || x0 >= vw || x1 >= vw || y0 >= vh || y1 >= vh {
            return;
        }
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = (y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        if dx + dy == 0 {
            self.set_pixel_color_xy(x0, y0, c);
            return;
        }
        if soft {
            let steep = dy > dx;
            if steep {
                std::mem::swap(&mut x0, &mut y0);
                std::mem::swap(&mut x1, &mut y1);
            }
            if x0 > x1 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
            }
            let gradient = if x1 == x0 {
                1.0
            } else {
                (y1 - y0) as f32 / (x1 - x0) as f32
            };
            let mut intersect_y = y0 as f32;
            for mut x in x0..=x1 {
                let mut y = intersect_y as i32;
                let keep = (255.0 * (intersect_y - y as f32)) as u8;
                let seep = 255 - keep;
                if steep {
                    std::mem::swap(&mut x, &mut y);
                }
                self.blend_pixel_color_xy(x, y, c, seep);
                self.blend_pixel_color_xy(x + steep as i32, y + (!steep) as i32, c, keep);
                intersect_y += gradient;
            }
        } else {
            let mut err = if dx > dy { dx } else { -dy } / 2;
            loop {
                self.set_pixel_color_xy(x0, y0, c);
                if x0 == x1 && y0 == y1 {
                    break;
                }
                let e2 = err;
                if e2 > -dx {
                    err -= dy;
                    x0 += sx;
                }
                if e2 < dy {
                    err += dx;
                    y0 += sy;
                }
            }
        }
    }

    pub fn color_from_palette(&self, i: u16, mapping: bool, moving: bool, mcol: u8, pbri: u8) -> u32 {
        let color = if (mcol as usize) < 3 {
            self.colors[mcol as usize]
        } else {
            self.colors[0]
        };
        if self.palette_id == 0 && mcol < 3 {
            return color_fade(color, pbri, true);
        }
        let mut idx = if mapping {
            ((i as usize * 255) / self.len.max(1)).min(255) as u8
        } else {
            i as u8
        };
        if !moving {
            idx = ((idx as u16 * 0xF0) >> 8) as u8;
        }
        let rgb = self.palette.sample(idx);
        let packed = rgbw32(rgb[0], rgb[1], rgb[2], w_of(color));
        if pbri < 255 {
            color_fade(packed, pbri, false)
        } else {
            packed
        }
    }

    #[inline(always)]
    pub fn color_from_palette_default(&self, i: u16, mapping: bool, moving: bool, mcol: u8) -> u32 {
        self.color_from_palette(i, mapping, moving, mcol, 255)
    }

    pub fn color_wheel(&self, pos: u8) -> u32 {
        if self.palette_id != 0 {
            return self.color_from_palette(pos as u16, false, true, 0, 255);
        }
        let c = hsv2rgb_spectrum((pos as u16) << 8, 255, 255);
        c | ((w_of(self.colors[0]) as u32) << 24)
    }

    pub fn color_wipe(&mut self, rev: bool, use_random_colors: bool) {
        if self.len <= 1 {
            self.fill(self.colors[0]);
            return;
        }
        let cycle_time = 750u32 + (255u32 - self.speed as u32) * 150;
        let perc = self.now_ms % cycle_time;
        let mut prog = ((perc as u64 * 65535) / cycle_time as u64) as u32;
        let back = prog > 32767;
        if back {
            prog -= 32767;
            if self.state.step == 0 {
                self.state.step = 1;
            }
        } else if self.state.step == 2 {
            self.state.step = 3;
        }
        if use_random_colors {
            if self.state.call == 0 {
                self.state.aux0 = self.state.hw_random8() as u16;
                self.state.step = 3;
            }
            if self.state.step == 1 {
                self.state.aux1 = self.state.get_random_wheel_index(self.state.aux0 as u8) as u16;
                self.state.step = 2;
            }
            if self.state.step == 3 {
                self.state.aux0 = self.state.get_random_wheel_index(self.state.aux1 as u8) as u16;
                self.state.step = 0;
            }
        }
        let led_index = ((prog * self.len as u32) >> 15) as usize;
        let mut rem = (prog.wrapping_mul(self.len as u32).wrapping_mul(2)) & 0xFFFF;
        rem /= self.intensity as u32 + 1;
        if rem > 255 {
            rem = 255;
        }
        let col1 = if use_random_colors {
            self.color_wheel(self.state.aux1 as u8)
        } else {
            self.colors[1]
        };
        let wrap = self.palette_solid_wrap();
        for i in 0..self.len {
            let index = if rev && back { self.len - 1 - i } else { i };
            let col0 = if use_random_colors {
                self.color_wheel(self.state.aux0 as u8)
            } else {
                self.color_from_palette(index as u16, true, wrap, 0, 255)
            };
            if i < led_index {
                self.set_pixel_color(index, if back { col1 } else { col0 });
            } else {
                self.set_pixel_color(index, if back { col0 } else { col1 });
                if i == led_index {
                    let c_a = if back { col0 } else { col1 };
                    let c_b = if back { col1 } else { col0 };
                    self.set_pixel_color(index, color_blend(c_a, c_b, rem as u8));
                }
            }
        }
    }

    pub fn running_base(&mut self, saw: bool, dual: bool) {
        let x_scale = (self.intensity >> 2) as u32;
        let counter = (self.now_ms.wrapping_mul(self.speed as u32)) >> 9;
        let wrap = self.palette_solid_wrap();
        for i in 0..self.len {
            let mut a = (i as u32).wrapping_mul(x_scale).wrapping_sub(counter);
            if saw {
                a &= 0xFF;
                if a < 16 {
                    a = 192 + a * 8;
                } else {
                    a = map_i64(a as i64, 16, 255, 64, 192) as u32;
                }
                a = 255u8.wrapping_sub(a as u8) as u32;
            }
            let s = if dual {
                sin_gap(a as u16)
            } else {
                sin8_t(a as u8)
            };
            let mut ca = color_blend(
                self.colors[1],
                self.color_from_palette(i as u16, true, wrap, 0, 255),
                s,
            );
            if dual {
                let b = ((self.len - 1 - i) as u32).wrapping_mul(x_scale).wrapping_sub(counter);
                let t = sin_gap(b as u16);
                let cb = color_blend(
                    self.colors[1],
                    self.color_from_palette(i as u16, true, wrap, 2, 255),
                    t,
                );
                ca = color_blend(ca, cb, 127);
            }
            self.set_pixel_color(i, ca);
        }
    }

    pub fn gradient_base(&mut self, loading: bool) {
        if self.len <= 1 {
            self.fill(self.colors[0]);
            return;
        }
        let counter = (self.now_ms.wrapping_mul((self.speed as u32 >> 2) + 1)) as u16;
        let pp = if self.state.call == 0 {
            0usize
        } else {
            (((counter as u32) * (self.len as u32)) >> 16) as usize
        };
        // Match the reference exact expression order
        let brd: i32 = 1 + if loading {
            self.intensity as i32 / 2
        } else {
            self.intensity as i32
        };
        let wrap = self.palette_solid_wrap();
        for i in 0..self.len {
            let mut p1 = i as i32 - pp as i32;
            let mut p2 = pp as i32 - i as i32;
            if p1 < 0 {
                p1 += self.len as i32;
            }
            if p2 < 0 {
                p2 += self.len as i32;
            }
            let val = if p1 < p2 {
                if loading {
                    255 - p1 * brd
                } else {
                    p1 * brd
                }
            } else if loading {
                0
            } else {
                p2 * brd
            };
            let clamped = val.clamp(0, 255) as u8;
            let c = color_blend(
                self.color_from_palette(i as u16, true, wrap, 0, 255),
                self.colors[1],
                clamped,
            );
            self.set_pixel_color(i, c);
        }
    }

    pub fn tricolor_chase(&mut self, color1: u32, color2: u32) {
        let cycle_time = 50u32 + ((255 - self.speed as u32) << 1);
        let it = self.now_ms / cycle_time;
        let width = 1usize + (self.intensity as usize >> 4);
        let mut index = (it as usize) % (width * 3);
        let wrap = self.palette_solid_wrap();
        for i in 0..self.len {
            if index > (width * 3) - 1 {
                index = 0;
            }
            let color = if index > (width << 1) - 1 {
                self.color_from_palette(i as u16, true, wrap, 1, 255)
            } else if index > width - 1 {
                color2
            } else {
                color1
            };
            self.set_pixel_color(self.len - i - 1, color);
            index += 1;
        }
    }

    pub fn spots_base(&mut self, threshold: u16) {
        if self.len <= 1 {
            self.fill(self.colors[0]);
            return;
        }
        if !self.o2 {
            self.fill(self.colors[1]);
        }
        let max_zones = self.len >> 2;
        let zones = 1 + ((self.intensity as usize * max_zones) >> 8);
        let zone_len = (self.len / zones).max(1);
        let offset = (self.len - zones * zone_len) >> 1;
        let wrap = self.palette_solid_wrap();
        let denom = (0xFFFFu32.saturating_sub(threshold as u32)).max(1);
        for z in 0..zones {
            let pos = offset + z * zone_len;
            for i in 0..zone_len {
                let wave = triwave16(((i * 0xFFFF) / zone_len) as u16);
                if wave > threshold {
                    let index = pos + i;
                    let s = (((wave - threshold) as u32 * 255) / denom).min(255) as u8;
                    let c = color_blend(
                        self.color_from_palette(index as u16, true, wrap, 0, 255),
                        self.colors[1],
                        255 - s,
                    );
                    self.set_pixel_color(index, c);
                }
            }
        }
    }

    pub fn glitter_base(&mut self, intensity: u8, col: u32) {
        if intensity > self.state.hw_random8() && self.len > 0 {
            let idx = self.state.hw_random16_lim(self.len.min(u16::MAX as usize) as u16) as usize;
            self.set_pixel_color(idx, col);
        }
    }

    /// Returns `(hour_0_23, minute_0_59, second_0_59)` in local timezone (`tz_offset_mins`).
    pub fn local_hms(&self) -> (u32, u32, u32) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            + (self.tz_offset_mins as i64) * 60;
        let sod = secs.rem_euclid(86400) as u32;
        (sod / 3600, (sod % 3600) / 60, sod % 60)
    }

    #[inline(always)]
    pub fn beatsin8(&self, bpm: u16, lowest: u8, highest: u8) -> u8 {
        beatsin8_t(self.now_ms, bpm, lowest, highest, 0, 0)
    }

    #[inline(always)]
    pub fn beatsin8_phase(&self, bpm: u16, lowest: u8, highest: u8, timebase: u32, phase: u8) -> u8 {
        beatsin8_t(self.now_ms, bpm, lowest, highest, timebase, phase)
    }

    #[inline(always)]
    pub fn beatsin16(&self, bpm: u16, lowest: u16, highest: u16) -> u16 {
        beatsin16_t(self.now_ms, bpm, lowest, highest, 0, 0)
    }

    #[inline(always)]
    pub fn beat88(&self, bpm88: u16) -> u16 {
        beat88(self.now_ms, bpm88, 0)
    }

    /// Audio helper: returns `(volume_smth_f32, sample_peak, major_peak_hz, fft_bins_16)`.
    pub fn audio_data(&self) -> (f32, bool, f32, [u8; 16]) {
        (
            self.audio.volume_smth as f32,
            self.audio.peak,
            self.audio.major_freq_hz.max(1.0) as f32,
            self.audio.fft_bins,
        )
    }
}
