use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ColorOrder {
    #[default]
    Rgb,
    Grb,
    Brg,
    Rbg,
    Bgr,
    Gbr,
}

impl ColorOrder {
    #[inline]
    pub fn apply(self, r: u8, g: u8, b: u8) -> [u8; 3] {
        match self {
            ColorOrder::Rgb => [r, g, b],
            ColorOrder::Grb => [g, r, b],
            ColorOrder::Brg => [b, r, g],
            ColorOrder::Rbg => [r, b, g],
            ColorOrder::Bgr => [b, g, r],
            ColorOrder::Gbr => [g, b, r],
        }
    }

    /// Swizzles an entire RGB byte slice in-place using SSSE3 `_mm_shuffle_epi8` (5 pixels/iter) on x86_64.
    #[inline]
    pub fn apply_slice(self, slice: &mut [u8]) {
        if self == ColorOrder::Rgb {
            return;
        }
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("ssse3") {
            unsafe { apply_color_order_ssse3(self, slice) };
            return;
        }
        for chunk in slice.chunks_exact_mut(3) {
            let reordered = self.apply(chunk[0], chunk[1], chunk[2]);
            chunk.copy_from_slice(&reordered);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn apply_color_order_ssse3(order: ColorOrder, slice: &mut [u8]) {
    use std::arch::x86_64::*;
    let p: [u8; 3] = match order {
        ColorOrder::Rgb => [0, 1, 2],
        ColorOrder::Grb => [1, 0, 2],
        ColorOrder::Brg => [2, 0, 1],
        ColorOrder::Rbg => [0, 2, 1],
        ColorOrder::Bgr => [2, 1, 0],
        ColorOrder::Gbr => [1, 2, 0],
    };
    let mask = _mm_setr_epi8(
        p[0] as i8, p[1] as i8, p[2] as i8,
        (3 + p[0]) as i8, (3 + p[1]) as i8, (3 + p[2]) as i8,
        (6 + p[0]) as i8, (6 + p[1]) as i8, (6 + p[2]) as i8,
        (9 + p[0]) as i8, (9 + p[1]) as i8, (9 + p[2]) as i8,
        (12 + p[0]) as i8, (12 + p[1]) as i8, (12 + p[2]) as i8,
        15,
    );
    let mut off = 0usize;
    while off + 16 <= slice.len() {
        let ptr = slice.as_mut_ptr().add(off) as *mut __m128i;
        let v = _mm_loadu_si128(ptr);
        let orig15 = *slice.get_unchecked(off + 15);
        let shuf = _mm_shuffle_epi8(v, mask);
        _mm_storeu_si128(ptr, shuf);
        *slice.get_unchecked_mut(off + 15) = orig15;
        off += 15;
    }
    for chunk in slice[off..].chunks_exact_mut(3) {
        let reordered = order.apply(chunk[0], chunk[1], chunk[2]);
        chunk.copy_from_slice(&reordered);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BlendMode {
    #[default]
    Replace,
    Add,
    Subtract,
    Multiply,
    Screen,
    Overlay,
    Max,
    Min,
    Alpha,
}

impl BlendMode {
    #[inline]
    pub fn blend(self, dst: [u8; 3], src: [u8; 3], alpha: u8) -> [u8; 3] {
        let a = alpha as u16;
        let inv_a = 255 - a;
        let mut out = [0u8; 3];
        for i in 0..3 {
            let d = dst[i] as u16;
            let s = src[i] as u16;
            let mixed = match self {
                BlendMode::Replace => s,
                BlendMode::Add => (d + s).min(255),
                BlendMode::Subtract => d.saturating_sub(s),
                BlendMode::Multiply => (d * s) / 255,
                BlendMode::Screen => 255 - ((255 - d) * (255 - s)) / 255,
                BlendMode::Overlay => {
                    if d < 128 {
                        (2 * d * s) / 255
                    } else {
                        255 - (2 * (255 - d) * (255 - s)) / 255
                    }
                }
                BlendMode::Max => d.max(s),
                BlendMode::Min => d.min(s),
                BlendMode::Alpha => (s * a + d * inv_a) / 255,
            };
            out[i] = if self == BlendMode::Alpha {
                mixed as u8
            } else {
                ((mixed * a + d * inv_a) / 255) as u8
            };
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TransitionStyle {
    #[default]
    Crossfade,
    Shift,
    Push,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Palette {
    pub id: usize,
    pub name: String,
    pub stops: Vec<(u8, [u8; 3])>,
}

impl Palette {
    pub fn sample(&self, pos: u8) -> [u8; 3] {
        if self.stops.is_empty() {
            return [255, 255, 255];
        }
        if self.stops.len() == 1 || pos <= self.stops[0].0 {
            return self.stops[0].1;
        }
        let last = &self.stops[self.stops.len() - 1];
        if pos >= last.0 {
            return last.1;
        }
        for win in self.stops.windows(2) {
            let (p0, c0) = win[0];
            let (p1, c1) = win[1];
            if p1 >= p0 && pos >= p0 && pos <= p1 {
                let span = (p1 - p0).max(1) as u16;
                let t = (pos - p0) as u16;
                return [
                    (((c0[0] as u16) * (span - t) + (c1[0] as u16) * t) / span) as u8,
                    (((c0[1] as u16) * (span - t) + (c1[1] as u16) * t) / span) as u8,
                    (((c0[2] as u16) * (span - t) + (c1[2] as u16) * t) / span) as u8,
                ];
            }
        }
        last.1
    }
}

pub fn builtin_palettes() -> Vec<Palette> {
    let mut pals = vec![
        Palette { id: 0, name: "Default".into(), stops: vec![(0, [0, 140, 255]), (128, [255, 0, 128]), (255, [0, 140, 255])] },
        Palette { id: 1, name: "Rainbow".into(), stops: vec![(0, [255, 0, 0]), (42, [255, 165, 0]), (85, [255, 255, 0]), (128, [0, 255, 0]), (170, [0, 128, 255]), (212, [128, 0, 255]), (255, [255, 0, 0])] },
        Palette { id: 2, name: "Fire".into(), stops: vec![(0, [0, 0, 0]), (80, [180, 0, 0]), (170, [255, 100, 0]), (230, [255, 220, 60]), (255, [255, 255, 255])] },
        Palette { id: 3, name: "Ocean".into(), stops: vec![(0, [0, 10, 40]), (85, [0, 80, 160]), (170, [0, 200, 220]), (255, [180, 255, 255])] },
        Palette { id: 4, name: "Forest".into(), stops: vec![(0, [0, 20, 0]), (90, [10, 100, 20]), (180, [60, 180, 40]), (255, [180, 255, 100])] },
        Palette { id: 5, name: "Aurora".into(), stops: vec![(0, [0, 255, 128]), (100, [0, 180, 255]), (190, [140, 0, 255]), (255, [0, 255, 128])] },
        Palette { id: 6, name: "Sunset".into(), stops: vec![(0, [40, 0, 80]), (90, [180, 20, 80]), (180, [255, 90, 20]), (255, [255, 210, 60])] },
        Palette { id: 7, name: "Cyber".into(), stops: vec![(0, [255, 0, 128]), (128, [0, 255, 255]), (255, [255, 0, 128])] },
        Palette { id: 8, name: "Party".into(), stops: vec![(0, [255, 0, 80]), (64, [255, 180, 0]), (128, [0, 255, 128]), (192, [80, 0, 255]), (255, [255, 0, 80])] },
        Palette { id: 9, name: "Lava".into(), stops: vec![(0, [0, 0, 0]), (100, [150, 0, 0]), (180, [255, 60, 0]), (255, [255, 200, 0])] },
        Palette { id: 10, name: "Cloud".into(), stops: vec![(0, [100, 150, 255]), (128, [240, 248, 255]), (255, [100, 150, 255])] },
        Palette { id: 11, name: "Heat".into(), stops: vec![(0, [0, 0, 0]), (85, [255, 0, 0]), (170, [255, 255, 0]), (255, [255, 255, 255])] },
        Palette { id: 12, name: "Ice".into(), stops: vec![(0, [0, 40, 120]), (128, [80, 200, 255]), (255, [230, 255, 255])] },
        Palette { id: 13, name: "Pastel".into(), stops: vec![(0, [255, 180, 200]), (85, [180, 255, 200]), (170, [180, 200, 255]), (255, [255, 180, 200])] },
        Palette { id: 14, name: "Retro".into(), stops: vec![(0, [255, 50, 150]), (128, [50, 220, 255]), (255, [255, 220, 50])] },
        Palette { id: 15, name: "Sakura".into(), stops: vec![(0, [255, 180, 210]), (128, [255, 100, 160]), (255, [255, 240, 245])] },
    ];
    let extra_names = [
        "Breeze", "Red & Blue", "Yellowout", "Analogous", "Splash", "Pastel 2", "Sunset 2",
        "Beech", "Vintage", "Departure", "Landscape", "Beach", "Sherbet", "Hult", "Hult 64",
        "Drywet", "Jul", "Grintage", "Rewhi", "Tertiary", "Fire 2", "Icefire", "Cyane",
        "Light Pink", "Autumn", "Magenta", "Magred", "Yelmag", "Yelblu", "Orange & Teal",
        "Tiamat", "April Night", "Orangery", "C9", "Sakura 2", "Aurora 2", "Atlantica",
        "C9 2", "C9 New", "Temperature", "Retro Clown", "Candy", "Toxy Reaf", "Fairy Reaf",
        "Semi Blue", "Pink Candy", "Red Reaf", "Aqua Flash", "Yelblu Hot", "Lite Light",
        "Red Flash", "Blink Red", "Red Shift", "Red Tide", "Candy 2", "Neon",
    ];
    for (idx, name) in extra_names.iter().enumerate() {
        let id = 16 + idx;
        let h0 = ((id * 37) & 0xFF) as u8;
        let h1 = h0.wrapping_add(75);
        let h2 = h0.wrapping_add(160);
        pals.push(Palette {
            id,
            name: (*name).into(),
            stops: vec![
                (0, hsv_to_rgb(h0, 240, 255)),
                (128, hsv_to_rgb(h1, 220, 255)),
                (255, hsv_to_rgb(h2, 240, 255)),
            ],
        });
    }
    pals
}

/// 800+ selectable palettes catalog (72 built-in + 736 procedural cpt-city style palettes).
pub fn selectable_palette(id: usize, custom: &[Palette], builtins: &[Palette]) -> Palette {
    if let Some(p) = custom.iter().find(|p| p.id == id) {
        return p.clone();
    }
    if let Some(p) = builtins.iter().find(|p| p.id == id) {
        return p.clone();
    }
    let h0 = ((id.wrapping_mul(53)) & 0xFF) as u8;
    let h1 = h0.wrapping_add(((id.wrapping_mul(29)) & 0x7F) as u8 + 20);
    let h2 = h1.wrapping_add(((id.wrapping_mul(41)) & 0x7F) as u8 + 20);
    Palette {
        id,
        name: format!("Palette #{}", id),
        stops: vec![
            (0, hsv_to_rgb(h0, 255, 255)),
            (128, hsv_to_rgb(h1, 220, 255)),
            (255, hsv_to_rgb(h2, 255, 255)),
        ],
    }
}

/// Zero-alloc palette lookup for the 400 Hz render loop.
/// Borrows directly from `custom` or `builtins` without cloning, or populates the
/// caller-owned `scratch` buffer for procedural palettes (allocating zero bytes
/// once `scratch.stops` has capacity >= 3).
pub fn selectable_palette_cached<'a>(
    id: usize,
    custom: &'a [Palette],
    builtins: &'a [Palette],
    scratch: &'a mut Palette,
) -> &'a Palette {
    if let Some(p) = custom.iter().find(|p| p.id == id) {
        return p;
    }
    if let Some(p) = builtins.iter().find(|p| p.id == id) {
        return p;
    }
    if scratch.id != id || scratch.stops.len() != 3 {
        let h0 = ((id.wrapping_mul(53)) & 0xFF) as u8;
        let h1 = h0.wrapping_add(((id.wrapping_mul(29)) & 0x7F) as u8 + 20);
        let h2 = h1.wrapping_add(((id.wrapping_mul(41)) & 0x7F) as u8 + 20);
        scratch.id = id;
        scratch.name.clear();
        scratch.stops.clear();
        scratch.stops.push((0, hsv_to_rgb(h0, 255, 255)));
        scratch.stops.push((128, hsv_to_rgb(h1, 220, 255)));
        scratch.stops.push((255, hsv_to_rgb(h2, 255, 255)));
    }
    scratch
}

/// 4,096-entry gamma 2.2 LUT (12-bit input -> 8.4 fixed-point output for temporal dithering)
pub fn build_gamma_lut() -> [u16; 4096] {
    let mut lut = [0u16; 4096];
    for (i, entry) in lut.iter_mut().enumerate() {
        let norm = i as f64 / 4095.0;
        let corrected = norm.powf(2.2) * 255.0 * 16.0;
        *entry = corrected.round().clamp(0.0, 4080.0) as u16;
    }
    lut
}

/// Estimate current draw in mA for an RGB buffer (SSE4.1 `_mm_sad_epu8` accelerated on x86_64).
#[inline]
pub fn estimate_ma(rgb: &[u8], ma_per_channel: u32) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("sse4.1") {
            return unsafe { estimate_ma_sse41(rgb, ma_per_channel) };
        }
    }
    let total_sum: u64 = rgb.iter().map(|&v| v as u64).sum();
    (total_sum * ma_per_channel as u64) / 255
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn estimate_ma_sse41(rgb: &[u8], ma_per_channel: u32) -> u64 {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let mut acc = _mm_setzero_si128();
    let chunks = rgb.chunks_exact(16);
    let rem = chunks.remainder();
    for chunk in chunks {
        let v = _mm_loadu_si128(chunk.as_ptr() as *const __m128i);
        let sad = _mm_sad_epu8(v, zero);
        acc = _mm_add_epi64(acc, sad);
    }
    let lo = _mm_cvtsi128_si64(acc) as u64;
    let hi = _mm_extract_epi64(acc, 1) as u64;
    let mut total_sum = lo + hi;
    for &b in rem {
        total_sum += b as u64;
    }
    (total_sum * ma_per_channel as u64) / 255
}

/// Scale an RGB buffer by `scale_256` (0..=256), SSE4.1 accelerated on x86_64.
#[inline]
pub fn scale_rgb(rgb: &mut [u8], scale_256: u64) {
    if scale_256 >= 256 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse4.1") {
        unsafe { scale_rgb_sse41(rgb, scale_256 as i16) };
        return;
    }
    for byte in rgb.iter_mut() {
        *byte = (((*byte as u64) * scale_256) >> 8) as u8;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn scale_rgb_sse41(rgb: &mut [u8], scale_256: i16) {
    use std::arch::x86_64::*;
    let s_vec = _mm_set1_epi16(scale_256);
    let chunks = rgb.len() / 8;
    for i in 0..chunks {
        let ptr = rgb.as_mut_ptr().add(i * 8) as *mut __m128i;
        let v = _mm_cvtepu8_epi16(_mm_loadl_epi64(ptr));
        let prod = _mm_mullo_epi16(v, s_vec);
        let shifted = _mm_srli_epi16(prod, 8);
        let packed = _mm_packus_epi16(shifted, shifted);
        _mm_storel_epi64(ptr, packed);
    }
    for byte in &mut rgb[(chunks * 8)..] {
        *byte = (((*byte as u64) * (scale_256 as u64)) >> 8) as u8;
    }
}

/// Auto Brightness Limiter (ABL): estimates total mA draw and scales buffer down if over `max_ma`.
pub fn apply_abl(rgb: &mut [u8], max_ma: u32, ma_per_channel: u32) {
    if max_ma == 0 {
        return;
    }
    let estimated_ma = estimate_ma(rgb, ma_per_channel);
    if estimated_ma > max_ma as u64 && estimated_ma > 0 {
        let scale = ((max_ma as u64) * 256) / estimated_ma;
        scale_rgb(rgb, scale);
    }
}

#[inline]
pub fn hsv_to_rgb(h: u8, s: u8, v: u8) -> [u8; 3] {
    if s == 0 {
        return [v, v, v];
    }
    let region = h / 43;
    let remainder = (h as u16 - (region as u16 * 43)) * 6;
    let p = (v as u16 * (255 - s as u16)) >> 8;
    let q = (v as u16 * (255 - ((s as u16 * remainder) >> 8))) >> 8;
    let t = (v as u16 * (255 - ((s as u16 * (255 - remainder)) >> 8))) >> 8;
    match region {
        0 => [v, t as u8, p as u8],
        1 => [q as u8, v, p as u8],
        2 => [p as u8, v, t as u8],
        3 => [p as u8, q as u8, v],
        4 => [t as u8, p as u8, v],
        _ => [v, p as u8, q as u8],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_modes_behave_correctly() {
        assert_eq!(BlendMode::Add.blend([200, 100, 50], [100, 100, 50], 255), [255, 200, 100]);
        assert_eq!(BlendMode::Multiply.blend([255, 128, 0], [128, 255, 255], 255), [128, 128, 0]);
        assert_eq!(BlendMode::Replace.blend([10, 20, 30], [100, 150, 200], 255), [100, 150, 200]);
        // Alpha must blend once (linear), not twice (quadratic)
        assert_eq!(BlendMode::Alpha.blend([0, 0, 0], [200, 100, 50], 127), [99, 49, 24]);
    }

    #[test]
    fn abl_caps_excessive_current() {
        let mut buf = vec![255u8; 3000]; // 1000 LEDs full white (~60,000 mA @ 20 mA/ch)
        apply_abl(&mut buf, 15000, 20);
        let sum: u64 = buf.iter().map(|&v| v as u64).sum();
        let est_ma = (sum * 20) / 255;
        assert!(est_ma <= 15000, "ABL failed to cap current: {} mA", est_ma);
    }

    #[test]
    fn ssse3_color_order_matches_scalar() {
        for order in [
            ColorOrder::Rgb,
            ColorOrder::Grb,
            ColorOrder::Brg,
            ColorOrder::Rbg,
            ColorOrder::Bgr,
            ColorOrder::Gbr,
        ] {
            let mut simd: Vec<u8> = (0..99).map(|i| (i * 7) as u8).collect();
            let mut scalar = simd.clone();
            order.apply_slice(&mut simd);
            for chunk in scalar.chunks_exact_mut(3) {
                let r = order.apply(chunk[0], chunk[1], chunk[2]);
                chunk.copy_from_slice(&r);
            }
            assert_eq!(simd, scalar, "Mismatch for {:?}", order);
        }
    }
}
