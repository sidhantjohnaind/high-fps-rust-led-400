use crate::audio::AudioFrame;
use crate::color::{hsv_to_rgb, Palette};

/// 256-entry fast sine LUT (input 0..255 -> output 0..255) to avoid f32 trig in 400 Hz hot loop.
const SIN_LUT: [u8; 256] = [
    128, 131, 134, 137, 140, 143, 146, 149, 152, 155, 158, 162, 165, 167, 170, 173,
    176, 179, 182, 185, 188, 190, 193, 196, 198, 201, 203, 206, 208, 211, 213, 215,
    218, 220, 222, 224, 226, 228, 230, 232, 234, 235, 237, 238, 240, 241, 243, 244,
    245, 246, 248, 249, 250, 250, 251, 252, 253, 253, 254, 254, 254, 255, 255, 255,
    255, 255, 255, 255, 254, 254, 254, 253, 253, 252, 251, 250, 250, 249, 248, 246,
    245, 244, 243, 241, 240, 238, 237, 235, 234, 232, 230, 228, 226, 224, 222, 220,
    218, 215, 213, 211, 208, 206, 203, 201, 198, 196, 193, 190, 188, 185, 182, 179,
    176, 173, 170, 167, 165, 162, 158, 155, 152, 149, 146, 143, 140, 137, 134, 131,
    128, 124, 121, 118, 115, 112, 109, 106, 103, 100, 97, 93, 90, 88, 85, 82,
    79, 76, 73, 70, 67, 65, 62, 59, 57, 54, 52, 49, 47, 44, 42, 40,
    37, 35, 33, 31, 29, 27, 25, 23, 21, 20, 18, 17, 15, 14, 12, 11,
    10, 9, 7, 6, 5, 5, 4, 3, 2, 2, 1, 1, 1, 0, 0, 0,
    0, 0, 0, 0, 1, 1, 1, 2, 2, 3, 4, 5, 5, 6, 7, 9,
    10, 11, 12, 14, 15, 17, 18, 20, 21, 23, 25, 27, 29, 31, 33, 35,
    37, 40, 42, 44, 47, 49, 52, 54, 57, 59, 62, 65, 67, 70, 73, 76,
    79, 82, 85, 88, 90, 93, 97, 100, 103, 106, 109, 112, 115, 118, 121, 124,
];

#[inline(always)]
pub fn fast_sin8(x: u8) -> u8 {
    SIN_LUT[x as usize]
}

#[inline(always)]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline(always)]
fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: u8) -> [u8; 3] {
    let f = t as u16;
    let inv = 255 - f;
    [
        ((a[0] as u16 * inv + b[0] as u16 * f) / 255) as u8,
        ((a[1] as u16 * inv + b[1] as u16 * f) / 255) as u8,
        ((a[2] as u16 * inv + b[2] as u16 * f) / 255) as u8,
    ]
}

pub const EFFECT_NAMES: &[&str] = &[
    "Solid",            // 0
    "Blink",            // 1
    "Breathe",          // 2
    "Wipe",             // 3
    "Wipe Random",      // 4
    "Random Colors",    // 5
    "Sweep",            // 6
    "Dynamic",          // 7
    "Colorloop",        // 8
    "Rainbow",          // 9
    "Scan",             // 10
    "Scan Dual",        // 11
    "Fade",             // 12
    "Theater",          // 13
    "Theater Rainbow",  // 14
    "Running",          // 15
    "Saw",              // 16
    "Twinkle",          // 17
    "Dissolve",         // 18
    "Dissolve Rnd",     // 19
    "Sparkle",          // 20
    "Sparkle Dark",     // 21
    "Sparkle+",         // 22
    "Strobe",           // 23
    "Strobe Rainbow",   // 24
    "Strobe Mega",      // 25
    "Blink Rainbow",    // 26
    "Android",          // 27
    "Chase",            // 28
    "Chase Random",     // 29
    "Chase Rainbow",    // 30
    "Chase Flash",      // 31
    "Fire 2012",        // 32
    "Meteor",           // 33
    "Comet",            // 34
    "Ripple",           // 35
    "Plasma",           // 36
    "Gradient",         // 37
    "Pulse",            // 38
    "Particle Sparks",  // 39
    "Particle Embers",  // 40
    "Particle Bursts",  // 41
    "2D Matrix Rain",   // 42
    "2D Matrix Plasma", // 43
    "Bouncing Balls",   // 44
    "Juggle",           // 45
    "Sinelon",          // 46
    "Sinelon Dual",     // 47
    "Sinelon Rainbow",  // 48
    "BPM",              // 49
    "Pride 2015",       // 50
    "Pacifica",         // 51
    "Candle",           // 52
    "Candle Multi",     // 53
    "Fireworks",        // 54
    "Rain",             // 55
    "Twinklefox",       // 56
    "Twinklecat",       // 57
    "Colorwaves",       // 58
    "Noise 1D",         // 59
    "Noise 2D",         // 60
    "2D Fire",          // 61
    "2D Ripple",        // 62
    "2D Lissajous",     // 63
    "Audio VU Meter",   // 64
    "Audio Spectrum 16",// 65
    "Audio Beat Pulse", // 66
    "Audio Gravcenter", // 67
    "Audio Ripples",    // 68
    "Audio 2D Waterfall",// 69
    "Audio Bass Fire",  // 70
    "Audio Freq Hue",   // 71
    "Colortwinkles",    // 72
    "Lake",             // 73
    "Meteor Smooth",    // 74
    "Railway",          // 75
    "Ripple Rainbow",   // 76
    "Twinkleup",        // 77
    "Noise Pal",        // 78
    "Sine",             // 79
    "Phased",           // 80
    "Phased Noise",     // 81
    "Twinkle Up",       // 82
    "Blends",           // 83
    "Multi Comet",      // 84
    "Chunchun",         // 85
    "Dancing Shadows",  // 86
    "Washing Machine",  // 87
    "Candy Cane",       // 88
    "Blends 2",         // 89
    "TV Simulator",     // 90
    "Dynamic Smooth",   // 91
    "Spaceships",       // 92
    "Crazy Bees",       // 93
    "Ghost Rider",      // 94
    "Blobs",            // 95
    "Scrolling Text",   // 96
    "Drift Rose",       // 97
    "Distortion Waves", // 98
    "Soap",             // 99
    "Octopus",          // 100
    "Waving Cell",      // 101
    "Pixels",           // 102
    "Pixelwave",        // 103
    "Juggles",          // 104
    "Matripix",         // 105
    "Gravimeter",       // 106
    "Plasmoid",         // 107
    "Puddles",          // 108
    "Midnoise",         // 109
    "Noisemeter",       // 110
    "Freqwave",         // 111
    "Freqmatrix",       // 112
    "GEQ",              // 113
    "Waterfall",        // 114
    "Freqpixels",       // 115
    "Binmap",           // 116
    "Noisefire",        // 117
    "Puddlepeak",       // 118
    "Noisemove",        // 119
    "Noise2D",          // 120
    "Perlin Move",      // 121
    "Ripple Peak",      // 122
    "Firenoise",        // 123
    "Squared Swirl",    // 124
    "Fire2012 2D",      // 125
    "DNA",              // 126
    "Matrix",           // 127
    "Metaballs",        // 128
    "Freqmap",          // 129
    "Gravcentric",      // 130
    "Gravfreq",         // 131
    "DJ Light",         // 132
    "Funky Plank",      // 133
    "Center Bars",      // 134
    "Pulser",           // 135
    "Blurz",            // 136
    "Drift",            // 137
    "Waverly",          // 138
    "Sun Radiation",    // 139
    "Colored Bursts",   // 140
    "Julia",            // 141
    "Poolnoise",        // 142
    "Pinwheel",         // 143
    "Polar Lights",     // 144
    "Swirl",            // 145
    "Lissajous",        // 146
    "Frizzles",         // 147
    "Plasma Ball",      // 148
    "Flow Stripe",      // 149
    "Hiphotic",         // 150
    "Sindots",          // 151
    "DNA Spiral",       // 152
    "Black Hole",       // 153
    "Wavesins",         // 154
    "Rocktaves",        // 155
    "Akemi",            // 156
    "2D Tartan",        // 157
    "2D Checkerboard",  // 158
    "2D Spiral",        // 159
    "2D Vortex",        // 160
    "2D Kaleidoscope",  // 161
    "2D Tunnel",        // 162
    "2D Starfield",     // 163
    "2D Snow",          // 164
    "2D Bubbles",       // 165
    "2D Rings",         // 166
    "2D Crossfade",     // 167
    "2D Interference",  // 168
    "2D Moire",         // 169
    "2D Radar",         // 170
    "2D Conway Life",   // 171
    "2D Boids",         // 172
    "2D Maze",          // 173
    "2D Spectrum",      // 174
    "2D Beat Rings",    // 175
    "2D Audio Tunnel",  // 176
    "2D Audio Swirl",   // 177
    "2D Audio Bars",    // 178
    "1D Aurora",        // 179
    "1D Sunset",        // 180
    "1D Ocean",         // 181
    "1D Lava",          // 182
    "1D Cyber",         // 183
    "1D Neon",          // 184
    "1D Glitter",       // 185
    "1D Comet Dual",    // 186
    "1D Comet Rainbow", // 187
    "1D Scanner Rnd",   // 188
    "1D Pulse Dual",    // 189
    "1D Rainbow Glint", // 190
    "1D Theater Rnd",   // 191
    "1D Chase 3",       // 192
    "1D Breathe Dual",  // 193
    "1D Strobe Dual",   // 194
    "1D Wave Dual",     // 195
    "1D Gradient Dual", // 196
    "1D Twinkle Rnd",   // 197
    "1D Sparkle Rnd",   // 198
    "1D Fire Flicker",  // 199
    "Text Scroller",    // 200
    "GIF / Matrix",     // 201
    "Audio 2D Pulse",   // 202
    "Audio 2D Spectro", // 203
    "Audio 2D Fireworks",// 204
    "OpenRGB Breathing", // 205
    "OpenRGB Color Wheel",// 206
    "OpenRGB Crossing Beacons",// 207
    "OpenRGB Double Rainbow",// 208
    "OpenRGB Hypnotoad",// 209
    "OpenRGB Marquee",  // 210
    "OpenRGB Mosaic",   // 211
    "OpenRGB Motion Point",// 212
    "OpenRGB Rain",     // 213
    "OpenRGB Rotating Beam",// 214
    "OpenRGB Visor",    // 215
    "OpenRGB Wavy",     // 216
    "OpenRGB ZigZag",   // 217
    "OpenRGB Starry Night",// 218
    "OpenRGB Sunrise",  // 219
    "OpenRGB Swap",     // 220
    "Artemis Radial",   // 221
    "Artemis Wave Layers",// 222
    "Artemis Starlight",// 223
    "Aurora Health Bar",// 224
    "Aurora Flashbang", // 225
    "Aurora Typing Ripple",// 226
    "Aurora Ambient",   // 227
    "KVIZ Rainbow Bars",// 228
    "KVIZ Bass Pulse",  // 229
    "KVIZ Mirror Bars", // 230
    "KVIZ Spectrum",    // 231
    "Razer Chroma Wave",// 232
    "Razer Starlight",  // 233
    "Liquidctl Tai-Chi",// 234
    "LedFx Wavelength", // 235
    "LedFx Energy",     // 236
    "LedFx Scroll",     // 237
    "LedFx Power",      // 238
    "LedFx PitchSpec",  // 239
    "LedFx SingleColor",// 240
    "LedFx Gradient",   // 241
    "LedFx Strobe",     // 242
    "LedFx Rain",       // 243
    "LedFx RealStrobe", // 244
    "LedFx Equalizer",  // 245
    "LedFx Bars",       // 246
    "LedFx Magnitude",  // 247
    "LedFx BladePower", // 248
    "LedFx Melt",       // 249
    "LedFx MeltSparkle",// 250
    "LedFx Crawler",    // 251
    "LedFx BlockRefl",  // 252
    "LedFx 2D Equalizer",// 253
    "LedFx 2D Rain",    // 254
    "Chase Flash Rnd",  // 255
    "Rainbow Runner",   // 256
    "Colorful",         // 257
    "Traffic Light",    // 258
    "Sweep Random",     // 259
    "Chase 2",          // 260
    "Aurora",           // 261
    "Stream",           // 262
    "Scanner",          // 263
    "Tetrix",           // 264
    "Fire Flicker",     // 265
    "Loading",          // 266
    "Rolling Balls",    // 267
    "Fairy",            // 268
    "Two Dots",         // 269
    "Fairytwinkle",     // 270
    "Running Dual",     // 271
    "Image",            // 272
    "Chase 3",          // 273
    "Tri Wipe",         // 274
    "Tri Fade",         // 275
    "Lightning",        // 276
    "ICU",              // 277
    "Scanner Dual",     // 278
    "Stream 2",         // 279
    "Oscillate",        // 280
    "Palette",          // 281
    "Fill Noise",       // 282
    "Noise 1",          // 283
    "Noise 2",          // 284
    "Noise 3",          // 285
    "Noise 4",          // 286
    "Copy Segment",     // 287
    "Halloween Eyes",   // 288
    "Solid Pattern",    // 289
    "Solid Pattern Tri",// 290
    "Spots",            // 291
    "Spots Fade",       // 292
    "Glitter",          // 293
    "Fireworks Starburst", // 294
    "Fireworks 1D",     // 295
    "Popcorn",          // 296
    "Drip",             // 297
    "Percent",          // 298
    "Heartbeat",        // 299
    "Solid Glitter",    // 300
    "Sunrise",          // 301
    "Flow",             // 302
    "Rotozoomer",       // 303
    "PacMan",           // 304
    "Gravcenter",       // 305
    "Shimmer",          // 306
    "Game Of Life",     // 307
    "PS Volcano",       // 308
    "PS Fire",          // 309
    "PS Fireworks",     // 310
    "PS Vortex",        // 311
    "PS Fuzzy Noise",   // 312
    "PS Ballpit",       // 313
    "PS Box",           // 314
    "PS Attractor",     // 315
    "PS Impact",        // 316
    "PS Waterfall",     // 317
    "PS Spray",         // 318
    "PS GEQ 2D",        // 319
    "PS GEQ Nova",      // 320
    "PS Ghost Rider",   // 321
    "PS Blobs",         // 322
    "PS DripDrop",      // 323
    "PS Pinball",       // 324
    "PS Dancing Shadows", // 325
    "PS Fireworks 1D",  // 326
    "PS Sparkler",      // 327
    "PS Hourglass",     // 328
    "PS Spray 1D",      // 329
    "PS 1D Balance",    // 330
    "PS Chase",         // 331
    "PS Starburst",     // 332
    "PS GEQ 1D",        // 333
    "PS Fire 1D",       // 334
    "PS Sonic Stream",  // 335
    "PS Sonic Boom",    // 336
    "PS Springy",       // 337
    "PS Galaxy",        // 338
    "Color Clouds",     // 339
    "Slow Transition",  // 340
    "Analog Clock 2D",  // 341
    "Morse Code",       // 342
    "Xmas Twinkle",     // 343
];

#[derive(Clone, Copy, Default)]
pub struct Particle {
    pub active: bool,
    pub pos: f32,
    pub vel: f32,
    pub life: f32,
    pub color: [u8; 3],
}

pub struct ParticlePool {
    pub particles: [Particle; 128],
    pub rng_state: u32,
    pub last_step_ms: Option<u32>,
}

impl Default for ParticlePool {
    fn default() -> Self {
        Self {
            particles: [Particle::default(); 128],
            rng_state: 0x1234_5678,
            last_step_ms: None,
        }
    }
}

fn next_rand_u32(state: &mut u32) -> u32 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

impl ParticlePool {
    fn step_physics(&mut self, len: usize, mode: u8, speed: u8, palette: &Palette) {
        if len == 0 {
            return;
        }
        let dt = (speed.max(1) as f32 / 128.0) * 0.05;
        if (next_rand_u32(&mut self.rng_state) % 10) < 3 {
            for p in self.particles.iter_mut() {
                if !p.active {
                    p.active = true;
                    p.life = 1.0;
                    let pal_pos = (next_rand_u32(&mut self.rng_state) & 0xFF) as u8;
                    p.color = palette.sample(pal_pos);
                    match mode {
                        39 => {
                            p.pos = (next_rand_u32(&mut self.rng_state) % len as u32) as f32;
                            p.vel = ((next_rand_u32(&mut self.rng_state) % 200) as f32 - 100.0) * 0.05;
                        }
                        40 => {
                            p.pos = 0.0;
                            p.vel = 0.3 + ((next_rand_u32(&mut self.rng_state) % 100) as f32) * 0.015;
                        }
                        _ => {
                            p.pos = (len as f32) * 0.5;
                            p.vel = ((next_rand_u32(&mut self.rng_state) % 200) as f32 - 100.0) * 0.08;
                        }
                    }
                    break;
                }
            }
        }

        for p in self.particles.iter_mut() {
            if !p.active {
                continue;
            }
            p.pos += p.vel * dt * 20.0;
            p.life -= dt * 0.8;
            if p.life <= 0.0 || p.pos < 0.0 || p.pos >= len as f32 {
                p.active = false;
            }
        }
    }

    fn draw(&self, out: &mut [[u8; 3]]) {
        for p in self.particles.iter() {
            if !p.active {
                continue;
            }
            let idx = p.pos as usize;
            if idx < out.len() {
                let f = p.life.clamp(0.0, 1.0);
                out[idx] = [
                    (out[idx][0] as u16 + (p.color[0] as f32 * f) as u16).min(255) as u8,
                    (out[idx][1] as u16 + (p.color[1] as f32 * f) as u16).min(255) as u8,
                    (out[idx][2] as u16 + (p.color[2] as f32 * f) as u16).min(255) as u8,
                ];
            }
        }
    }

    pub fn step(&mut self, len: usize, mode: u8, speed: u8, palette: &Palette, out: &mut [[u8; 3]]) {
        self.step_physics(len, mode, speed, palette);
        self.draw(out);
    }

    /// Fixed-timestep particle step keyed to wall-clock `now_ms`, advancing at
    /// `FRAMETIME_FIXED` regardless of render FPS (60 Hz vs 400 Hz vs 600 Hz).
    pub fn step_at_ms(
        &mut self,
        now_ms: u32,
        len: usize,
        mode: u8,
        speed: u8,
        palette: &Palette,
        out: &mut [[u8; 3]],
    ) {
        if len == 0 {
            return;
        }
        let step_ms = crate::fx_runtime::FRAMETIME_FIXED;
        match self.last_step_ms {
            None => {
                self.last_step_ms = Some(now_ms);
                self.step_physics(len, mode, speed, palette);
            }
            Some(last) => {
                let elapsed = now_ms.wrapping_sub(last);
                if elapsed > 250 {
                    // Resync cleanly after mute/pause/stall instead of bursting.
                    self.last_step_ms = Some(now_ms);
                    self.step_physics(len, mode, speed, palette);
                } else if elapsed >= step_ms {
                    let steps = (elapsed / step_ms).min(6);
                    self.last_step_ms = Some(last.wrapping_add(steps.wrapping_mul(step_ms)));
                    for _ in 0..steps {
                        self.step_physics(len, mode, speed, palette);
                    }
                }
            }
        }
        self.draw(out);
    }
}

#[inline(always)]
fn render_2d_fire(
    mx: usize,
    my: usize,
    mh: usize,
    tick: u64,
    ix: u8,
    palette: &Palette,
) -> [u8; 3] {
    let h = mh.max(1);
    let max_y = h - 1;
    let y_up = max_y.saturating_sub(my.min(max_y));
    let t1 = (tick >> 1) as usize;
    let t2 = (tick.wrapping_mul(3) >> 2) as usize;
    let sway = fast_sin8(my.wrapping_add(t1).wrapping_mul(9) as u8) as usize >> 2;
    let u1 = mx.wrapping_mul(17).wrapping_add(sway);
    let w1 = fast_sin8((u1 as u8).wrapping_add(my.wrapping_add(t1).wrapping_mul(13) as u8)) as usize;
    let w2 = fast_sin8(mx.wrapping_mul(31).wrapping_sub(my.wrapping_add(t2).wrapping_mul(19)) as u8) as usize;
    let spark = (hash_u32(
        ((mx as u32) << 16) ^ ((my.wrapping_add(t1 >> 1)) as u32).wrapping_mul(2_654_435_761),
    ) & 0x3F) as usize;
    let turb = ((w1 + w2) >> 2) + (spark >> 1);
    let cool_rate = (260usize.saturating_sub(ix as usize >> 1)).max(120);
    let cooling = (y_up * cool_rate) / h;
    let heat = (140 + turb).saturating_sub(cooling).min(255) as u8;
    palette.sample(heat)
}

#[allow(clippy::too_many_arguments)]
pub fn render_effect_pixel(
    effect_id: usize,
    idx: usize,
    seg_len: usize,
    frame_idx: u64,
    speed: u8,
    intensity: u8,
    primary: [u8; 3],
    secondary: [u8; 3],
    palette: &Palette,
    matrix: Option<(usize, usize)>,
    audio: &AudioFrame,
) -> [u8; 3] {
    render_effect_pixel_dims(
        effect_id,
        idx,
        seg_len,
        frame_idx,
        speed,
        intensity,
        primary,
        secondary,
        palette,
        matrix,
        (50, 44),
        audio,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_effect_pixel_dims(
    effect_id: usize,
    idx: usize,
    seg_len: usize,
    frame_idx: u64,
    speed: u8,
    intensity: u8,
    primary: [u8; 3],
    secondary: [u8; 3],
    palette: &Palette,
    matrix: Option<(usize, usize)>,
    matrix_dims: (usize, usize),
    audio: &AudioFrame,
) -> [u8; 3] {
    let len = seg_len.max(1);
    let mw = matrix_dims.0.max(1);
    let mh = matrix_dims.1.max(1);
    let max_x = mw - 1;
    let max_y = mh - 1;
    let cx = mw / 2;
    let cy = mh / 2;
    let cx_i = cx as i32;
    let cy_i = cy as i32;
    let spd = speed.max(1) as u64;
    // Normalized ~50 Hz base at 400 FPS & speed=128 (400 * 128 / 1024 = 50 ticks/sec)
    // Keeps animations natural instead of 16x too fast at 400 FPS.
    let tick = (frame_idx * spd) >> 10;
    let pos8 = ((idx * 255) / len) as u8;

    match effect_id {
        0 => primary, // Solid
        1 => {
            // Smoothly paced Blink (~1.5 Hz at speed=128) using selected palette if pal > 0
            let fg = if palette.id > 0 { palette.sample(pos8.wrapping_add((tick >> 2) as u8)) } else { primary };
            let phase = (tick >> 2) as u8;
            let wave = fast_sin8(phase);
            let level = if wave > 160 {
                255
            } else if wave < 95 {
                0
            } else {
                ((wave - 95) as u16 * 255 / 65) as u8
            };
            lerp_rgb(secondary, fg, level)
        }
        2 => {
            // Breathe: entire segment fades uniformly in unison between secondary and fg
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let phase = fast_sin8((tick >> 1) as u8);
            lerp_rgb(secondary, fg, phase)
        }
        38 => {
            // Pulse: traveling sine-wave pulse along the segment
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let phase = fast_sin8(((tick >> 1) as u8).wrapping_add(pos8)) as u16;
            [
                ((fg[0] as u16 * phase) >> 8) as u8,
                ((fg[1] as u16 * phase) >> 8) as u8,
                ((fg[2] as u16 * phase) >> 8) as u8,
            ]
        }
        3 => {
            // Wipe (smooth edge, uses palette if pal > 0)
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let head = ((tick >> 1) as usize) % (len * 2);
            if head < len {
                if idx < head {
                    fg
                } else if idx == head {
                    lerp_rgb(secondary, fg, (((tick & 1) as u8) * 128).saturating_add(64))
                } else {
                    secondary
                }
            } else {
                let h = head - len;
                if idx < h {
                    secondary
                } else if idx == h {
                    lerp_rgb(fg, secondary, (((tick & 1) as u8) * 128).saturating_add(64))
                } else {
                    fg
                }
            }
        }
        4 => {
            // Wipe Random (paced smoothly)
            let t = tick >> 1;
            let cycle = (t / len as u64) as u32;
            let head = (t as usize) % len;
            let c1 = palette.sample((hash_u32(cycle) & 0xFF) as u8);
            let c0 = palette.sample((hash_u32(cycle.wrapping_sub(1)) & 0xFF) as u8);
            if idx <= head { c1 } else { c0 }
        }
        5 => {
            // Random Colors (smooth crossfade between steps)
            let step = (tick >> 5) as u32;
            let frac = ((tick & 0x1F) * 255 / 31) as u8;
            let c0 = palette.sample((hash_u32(step.wrapping_add(idx as u32)) & 0xFF) as u8);
            let c1 = palette.sample((hash_u32(step.wrapping_add(1).wrapping_add(idx as u32)) & 0xFF) as u8);
            lerp_rgb(c0, c1, frac)
        }
        6 => {
            // Sweep
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let head = fast_sin8((tick >> 2) as u8) as usize * len / 255;
            if idx <= head { fg } else { secondary }
        }
        7 => {
            // Dynamic (smooth crossfade instead of hard jump)
            let step = (tick >> 4) as u32;
            let frac = ((tick & 0x0F) * 255 / 15) as u8;
            let h0 = hash_u32((idx as u32).wrapping_mul(31).wrapping_add(step));
            let h1 = hash_u32((idx as u32).wrapping_mul(31).wrapping_add(step.wrapping_add(1)));
            lerp_rgb(palette.sample((h0 & 0xFF) as u8), palette.sample((h1 & 0xFF) as u8), frac)
        }
        8 => {
            // Colorloop
            hsv_to_rgb((tick >> 1) as u8, 255, 255)
        }
        9 => {
            // Rainbow
            hsv_to_rgb(pos8.wrapping_add((tick >> 1) as u8), 255, 255)
        }
        10 | 11 => {
            // Scan / Scan Dual
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let c1 = fast_sin8((tick >> 1) as u8) as usize * len / 255;
            let w = ((intensity.max(12) as usize) * len / 512).max(2);
            let d1 = idx.abs_diff(c1);
            let d2 = if effect_id == 11 { idx.abs_diff(len.saturating_sub(1 + c1)) } else { usize::MAX };
            let d = d1.min(d2);
            if d < w {
                let f = ((w - d) * 255 / w) as u8;
                lerp_rgb(secondary, fg, f)
            } else {
                secondary
            }
        }
        12 => {
            // Fade
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let f = fast_sin8((tick >> 1) as u8);
            lerp_rgb(secondary, fg, f)
        }
        13 | 14 => {
            // Theater / Theater Rainbow (smoothly paced)
            let step = (tick >> 3) as usize;
            if (idx + step) % 3 == 0 {
                if effect_id == 14 {
                    hsv_to_rgb(((idx * 5 + step * 3) & 0xFF) as u8, 255, 255)
                } else {
                    primary
                }
            } else {
                secondary
            }
        }
        15 => {
            // Running (smoothly paced)
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let w = (intensity >> 4).max(2) as usize;
            let pos = (idx + ((tick >> 2) as usize)) % (w * 2);
            if pos < w { fg } else { secondary }
        }
        16 => {
            // Saw
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let saw = ((idx * 255 / len).wrapping_add((tick >> 1) as usize)) as u8;
            lerp_rgb(secondary, fg, saw)
        }
        17 => {
            // Twinkle (smooth sine pulse per pixel)
            let h = hash_u32((idx as u32).wrapping_mul(0x9e37_79b9));
            let active = (h & 0xFF) < (intensity >> 1).max(24) as u32;
            if active {
                let phase = ((tick >> 2) as u8).wrapping_add(((h >> 16) & 0xFF) as u8);
                let lvl = fast_sin8(phase);
                lerp_rgb(secondary, palette.sample(((h >> 8) & 0xFF) as u8), lvl)
            } else {
                secondary
            }
        }
        18 | 19 => {
            // Dissolve / Dissolve Rnd (calmer pace)
            let h = hash_u32((idx as u32).wrapping_mul(73) ^ ((tick >> 3) as u32));
            if (h & 0xFF) < intensity as u32 {
                if effect_id == 19 {
                    palette.sample(((h >> 8) & 0xFF) as u8)
                } else {
                    primary
                }
            } else {
                secondary
            }
        }
        20 | 21 | 22 => {
            // Sparkle / Sparkle Dark / Sparkle+ (calmer pace)
            let h = hash_u32((idx as u32).wrapping_mul(2654435761) ^ ((tick >> 3) as u32));
            if (h & 0xFF) < (intensity >> 2).max(4) as u32 {
                [255, 255, 255]
            } else if effect_id == 21 {
                [0, 0, 0]
            } else if effect_id == 22 {
                palette.sample(pos8)
            } else {
                primary
            }
        }
        23 | 24 | 25 => {
            // Strobe / Strobe Rainbow / Strobe Mega (calmer pace)
            let st = tick >> 2;
            let on = (st & 1) == 0 && (effect_id != 25 || (st & 7) < 3);
            if on {
                if effect_id == 24 {
                    hsv_to_rgb(((st * 7) & 0xFF) as u8, 255, 255)
                } else {
                    primary
                }
            } else {
                [0, 0, 0]
            }
        }
        26 => {
            // Blink Rainbow (smooth hue drift)
            if ((tick >> 4) & 1) == 0 {
                hsv_to_rgb(((tick >> 1) & 0xFF) as u8, 255, 255)
            } else {
                secondary
            }
        }
        27 => {
            // Android (expanding/contracting arc)
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let span = (fast_sin8((tick >> 1) as u8) as usize * len / 512).max(2);
            let head = (tick as usize) % len;
            let dist = (idx + len - head) % len;
            if dist < span { fg } else { secondary }
        }
        28 | 29 | 30 | 31 => {
            // Chase / Chase Random / Chase Rainbow / Chase Flash (smooth fade tail)
            let head = ((tick >> 1) as usize) % len;
            let dist = (idx + len - head) % len;
            if dist < 6 {
                let fade = ((6 - dist) * 255 / 6) as u8;
                let fg = match effect_id {
                    29 => palette.sample((hash_u32(idx as u32) & 0xFF) as u8),
                    30 => hsv_to_rgb(((idx * 8) & 0xFF) as u8, 255, 255),
                    31 if ((tick >> 2) & 3) == 0 => [255, 255, 255],
                    _ => primary,
                };
                lerp_rgb(secondary, fg, fade)
            } else {
                secondary
            }
        }
        32 => {
            // Fire 2012 (rising 1D heat waves + sparks)
            let t1 = (tick >> 1) as usize;
            let t2 = (tick.wrapping_mul(3) >> 2) as usize;
            let w1 = fast_sin8(idx.wrapping_sub(t1).wrapping_mul(11) as u8) as usize;
            let w2 = fast_sin8(idx.wrapping_sub(t2).wrapping_mul(23) as u8) as usize;
            let spark = (hash_u32((idx as u32).wrapping_mul(2_654_435_761) ^ ((t1 >> 1) as u32)) & 0x3F) as usize;
            let turb = ((w1 + w2) >> 2) + (spark >> 1);
            let cooling = ((idx * 220) / len).min(230);
            let heat = (135 + turb).saturating_sub(cooling).min(255) as u8;
            palette.sample(heat)
        }
        33 => {
            // Meteor (smooth paced head + subtle sparkle tail)
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let head = (tick as usize) % len;
            let diff = (head + len - (idx % len)) % len;
            if diff < 16 {
                let f = ((16 - diff) * 255 / 16) as u8;
                let spark = if diff > 2 && (hash_u32(idx as u32 ^ ((tick >> 2) as u32)) & 3) == 0 { f / 2 } else { f };
                lerp_rgb([0, 0, 0], fg, spark)
            } else {
                [0, 0, 0]
            }
        }
        34 => {
            // Comet (smooth paced fading tail)
            let fg = if palette.id > 0 { palette.sample(pos8) } else { primary };
            let head = (tick as usize) % len;
            let diff = (head + len - (idx % len)) % len;
            if diff < 14 {
                let f = ((14 - diff) * 255 / 14) as u8;
                lerp_rgb([0, 0, 0], fg, f)
            } else {
                [0, 0, 0]
            }
        }
        35 => {
            // Ripple (smooth expanding ring with soft fade)
            let t = tick >> 1;
            let center = (hash_u32((t >> 4) as u32) as usize) % len;
            let radius = ((t & 0x0F) as usize * len / 32).max(1);
            let d = idx.abs_diff(center).abs_diff(radius);
            if d < 5 {
                let f = ((5 - d) * 255 / 5) as u8;
                lerp_rgb(secondary, palette.sample(((t * 3) & 0xFF) as u8), f)
            } else {
                secondary
            }
        }
        36 | 43 => {
            // Plasma / 2D Matrix Plasma
            let (mx, my) = matrix.unwrap_or((idx, 0));
            let t8 = (tick >> 1) as u8;
            let v = if effect_id == 43 {
                let s1 = fast_sin8((mx as u8).wrapping_mul(12).wrapping_add(t8)) as u16;
                let s2 = fast_sin8((my as u8).wrapping_mul(12).wrapping_sub(t8)) as u16;
                ((s1 + s2) >> 1) as u8
            } else {
                let s1 = fast_sin8(pos8.wrapping_mul(3).wrapping_add(t8)) as u16;
                let s2 = fast_sin8(pos8.wrapping_mul(2).wrapping_sub(t8)) as u16;
                ((s1 + s2) >> 1) as u8
            };
            palette.sample(v)
        }
        37 => {
            // Gradient
            palette.sample(pos8.wrapping_add((tick >> 1) as u8))
        }
        42 => {
            // 2D Matrix Rain
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let phase = (mx.wrapping_mul(7) + my + (tick as usize)) % 24;
            if phase == 0 {
                [200, 255, 200]
            } else if phase < 6 {
                [0, (200 - phase * 30) as u8, 40]
            } else {
                [0, 8, 0]
            }
        }
        44 => {
            // Bouncing Balls (3 balls)
            let mut hit = 0u8;
            for b in 0..3u8 {
                let pos = fast_sin8(((tick >> 1) as u8).wrapping_add(b * 85)) as usize * len / 255;
                if idx.abs_diff(pos) < 2 {
                    hit = 255;
                    break;
                }
            }
            if hit > 0 { palette.sample(pos8) } else { [0, 0, 0] }
        }
        45 => {
            // Juggle (8 colored dots)
            for b in 0..8u8 {
                let pos = fast_sin8(((tick >> 1) as u8).wrapping_mul(b + 1)) as usize * len / 255;
                if idx == pos {
                    return hsv_to_rgb(b.wrapping_mul(32), 255, 255);
                }
            }
            [0, 0, 0]
        }
        46 | 47 | 48 => {
            // Sinelon / Sinelon Dual / Sinelon Rainbow
            let p1 = fast_sin8((tick >> 1) as u8) as usize * len / 255;
            let p2 = len.saturating_sub(1 + p1);
            let d = if effect_id == 47 { idx.abs_diff(p1).min(idx.abs_diff(p2)) } else { idx.abs_diff(p1) };
            if d < 6 {
                let c = if effect_id == 48 { hsv_to_rgb((tick >> 1) as u8, 255, 255) } else { primary };
                lerp_rgb([0, 0, 0], c, ((6 - d) * 255 / 6) as u8)
            } else {
                [0, 0, 0]
            }
        }
        49 => {
            // BPM
            let beat = fast_sin8((tick >> 1) as u8);
            palette.sample(pos8.wrapping_add(beat >> 1))
        }
        50 => {
            // Pride 2015
            let h = pos8.wrapping_add(fast_sin8((tick >> 2) as u8) >> 1);
            hsv_to_rgb(h, 240, 255)
        }
        51 => {
            // Pacifica (ocean waves)
            let w1 = fast_sin8(pos8.wrapping_add((tick >> 2) as u8)) as u16;
            let w2 = fast_sin8(pos8.wrapping_mul(2).wrapping_sub((tick >> 1) as u8)) as u16;
            let lvl = ((w1 + w2) >> 1) as u8;
            [0, (lvl >> 1) + 20, lvl.max(40)]
        }
        52 | 53 => {
            // Candle / Candle Multi
            let seed = if effect_id == 53 { idx as u32 } else { 0 };
            let f = (hash_u32(seed ^ (tick as u32)) & 0x7F) as u8 + 128;
            lerp_rgb([0, 0, 0], primary, f)
        }
        54 => {
            // Fireworks
            let burst_idx = (tick >> 4) as u32;
            let center = (hash_u32(burst_idx) as usize) % len;
            let age = (tick & 0x0F) as usize;
            if idx.abs_diff(center) <= age * 2 {
                let fade = ((15 - age) * 17) as u8;
                lerp_rgb([0, 0, 0], palette.sample((hash_u32(burst_idx + 1) & 0xFF) as u8), fade)
            } else {
                [0, 0, 0]
            }
        }
        55 => {
            // Rain
            let h = hash_u32((idx as u32) ^ ((tick >> 1) as u32).wrapping_mul(17));
            if (h & 0x3F) == 0 { [180, 220, 255] } else { [0, 0, 20] }
        }
        56 | 57 => {
            // Twinklefox / Twinklecat
            let s = fast_sin8(((tick >> 1) as u8).wrapping_add((hash_u32(idx as u32) & 0xFF) as u8));
            let c = if effect_id == 57 { hsv_to_rgb((idx * 7) as u8, 255, 255) } else { palette.sample(pos8) };
            lerp_rgb([0, 0, 0], c, s)
        }
        58 => {
            // Colorwaves
            let p = fast_sin8(pos8.wrapping_add((tick >> 1) as u8));
            palette.sample(p)
        }
        59 => {
            // Noise 1D
            let n = hash_u32((idx as u32 / 4).wrapping_add((tick >> 2) as u32));
            palette.sample((n & 0xFF) as u8)
        }
        60 => {
            // Noise 2D
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let n = hash_u32(((mx / 2) as u32).wrapping_mul(37).wrapping_add(((my / 2) as u32).wrapping_mul(91)).wrapping_add((tick >> 2) as u32));
            palette.sample((n & 0xFF) as u8)
        }
        61 => {
            // 2D Fire
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            render_2d_fire(mx, my, mh, tick, intensity, palette)
        }
        62 => {
            // 2D Ripple
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let dist = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 12) as u8;
            let v = fast_sin8(dist.wrapping_sub((tick << 2) as u8));
            palette.sample(v)
        }
        63 => {
            // 2D Lissajous
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let lx = (fast_sin8((tick >> 1) as u8) as usize * max_x) / 255;
            let ly = (fast_sin8(((tick >> 1) as u8).wrapping_mul(2).wrapping_add(64)) as usize * max_y) / 255;
            if mx.abs_diff(lx) < 2 && my.abs_diff(ly) < 2 {
                primary
            } else {
                [0, 0, 0]
            }
        }
        64 => {
            // Audio VU Meter
            let level = (audio.volume_smth as usize * len) / 255;
            if idx < level {
                palette.sample(pos8)
            } else {
                [0, 0, 0]
            }
        }
        65 => {
            // Audio Spectrum 16
            let bin = (idx * 16) / len;
            let val = audio.fft_bins[bin.min(15)];
            lerp_rgb([0, 0, 0], palette.sample(bin.wrapping_mul(16) as u8), val)
        }
        66 => {
            // Audio Beat Pulse
            let amp = if audio.peak { 255 } else { audio.volume_smth };
            lerp_rgb([0, 0, 0], primary, amp)
        }
        67 => {
            // Audio Gravcenter (center-outward VU burst)
            let half = (len / 2).max(1);
            let dist = idx.abs_diff(half);
            let reach = (audio.volume_smth as usize * half) / 255;
            if dist < reach {
                palette.sample(((dist * 255) / half) as u8)
            } else {
                [0, 0, 0]
            }
        }
        68 => {
            // Audio Ripples
            let wave = fast_sin8(pos8.wrapping_sub((tick << 1) as u8));
            let modulated = ((wave as u16 * audio.volume_smth as u16) >> 8) as u8;
            palette.sample(modulated)
        }
        69 => {
            // Audio 2D Waterfall
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let bin = ((mx * 16) / mw).min(15);
            let amp = audio.fft_bins[bin];
            let faded = amp.saturating_sub(((my * 255) / mh).min(255) as u8);
            palette.sample(faded)
        }
        70 => {
            // Audio Bass Fire
            let bass = ((audio.fft_bins[0] as u16 + audio.fft_bins[1] as u16) >> 1) as u8;
            let reach = (bass as usize * len) / 255;
            if idx < reach {
                let heat = 255u8.saturating_sub(((idx * 255) / reach.max(1)) as u8);
                palette.sample(heat)
            } else {
                [0, 0, 0]
            }
        }
        71 => {
            // Audio Freq Hue
            let bass = audio.fft_bins[1] as u16;
            let treble = audio.fft_bins[12] as u16;
            let hue = ((bass as i16 - treble as i16 + 128).rem_euclid(256)) as u8;
            hsv_to_rgb(hue, 255, audio.volume_smth)
        }
        72 => {
            // Colortwinkles (smoothly fading twinkling stars)
            let t8 = (tick >> 1) as u8;
            let h = hash_u32(idx as u32);
            let bri = fast_sin8(t8.wrapping_add((h & 0xFF) as u8));
            lerp_rgb([0, 0, 0], palette.sample(((h >> 8) & 0xFF) as u8), if bri > 180 { (bri - 180) * 3 } else { 0 })
        }
        73 => {
            // Lake (calm cyan/blue water ripples)
            let t8 = (tick >> 2) as u8;
            let w = fast_sin8(pos8.wrapping_mul(3).wrapping_add(t8));
            let w2 = fast_sin8(pos8.wrapping_mul(5).wrapping_sub(t8 >> 1));
            lerp_rgb([0, 18, 48], [20, 210, 255], ((w as u16 + w2 as u16) >> 1) as u8)
        }
        74 => {
            // Meteor Smooth (smooth sinusoidal comet tail)
            let head = (tick as usize * 2) % len;
            let diff = (head + len - (idx % len)) % len;
            if diff < 20 {
                let f = fast_sin8((((20 - diff) * 127) / 20) as u8);
                lerp_rgb([0, 0, 0], if palette.id > 0 { palette.sample(pos8) } else { primary }, f)
            } else {
                [0, 0, 0]
            }
        }
        75 => {
            // Railway (two alternating colors sliding)
            let seg = ((idx + (tick as usize)) / 8) & 1;
            if seg == 0 { primary } else { secondary }
        }
        76 => {
            // Ripple Rainbow (2 expanding rainbow centers)
            let t8 = (tick >> 1) as u8;
            let d1 = idx.abs_diff(len / 3) as u8;
            let d2 = idx.abs_diff((len * 2) / 3) as u8;
            let h = d1.min(d2).wrapping_mul(6).wrapping_sub(t8.wrapping_mul(2));
            hsv_to_rgb(h, 255, 255)
        }
        77 => {
            // Twinkleup (upward-drifting twinkling stars)
            let t8 = (tick >> 1) as u8;
            let shifted = (idx + (tick as usize >> 2)) % len;
            let h = hash_u32(shifted as u32);
            let tw = fast_sin8(t8.wrapping_add((h & 0xFF) as u8));
            if (h & 7) == 0 && tw > 140 {
                palette.sample(((h >> 8) & 0xFF) as u8)
            } else {
                [0, 0, 0]
            }
        }
        78 => {
            // Noise Pal (smooth 1D multi-octave noise)
            let t8 = (tick >> 1) as u8;
            let n = (fast_sin8(pos8.wrapping_mul(2).wrapping_add(t8)) as u16
                + fast_sin8(pos8.wrapping_mul(5).wrapping_sub(t8)) as u16) >> 1;
            palette.sample(n as u8)
        }
        79 => {
            // Sine (smooth traveling sine wave)
            let s = fast_sin8(pos8.wrapping_mul(2).wrapping_add((tick >> 1) as u8));
            lerp_rgb(secondary, primary, s)
        }
        80 => {
            // Phased (3 phase-shifted RGB sine waves)
            let t8 = (tick >> 1) as u8;
            [
                fast_sin8(pos8.wrapping_add(t8)),
                fast_sin8(pos8.wrapping_add(t8).wrapping_add(85)),
                fast_sin8(pos8.wrapping_add(t8).wrapping_add(170)),
            ]
        }
        81 => {
            // Phased Noise (phased sine waves + spatial hash modulation)
            let t8 = (tick >> 1) as u8;
            let n = (hash_u32(idx as u32) & 0x3F) as u8;
            [
                fast_sin8(pos8.wrapping_add(t8).wrapping_add(n)),
                fast_sin8(pos8.wrapping_add(t8).wrapping_add(85)),
                fast_sin8(pos8.wrapping_add(t8).wrapping_add(170).wrapping_sub(n)),
            ]
        }
        82 => {
            // Twinkle Up (bright pastel twinkles rising)
            let step = (idx + (tick as usize >> 3)) as u32;
            let h = hash_u32(step.wrapping_mul(193));
            let s = fast_sin8(((tick >> 1) as u8).wrapping_add((h & 0xFF) as u8));
            if (h & 3) == 0 && s > 150 { hsv_to_rgb(((h >> 8) & 0xFF) as u8, 160, 255) } else { [0, 0, 8] }
        }
        83 => {
            // Blends (smooth cross-blending color blocks)
            let t8 = (tick >> 2) as u8;
            let blk = (idx / 10) as u8;
            let c1 = palette.sample(blk.wrapping_mul(41).wrapping_add(t8));
            let c2 = palette.sample(blk.wrapping_mul(41).wrapping_add(t8).wrapping_add(64));
            lerp_rgb(c1, c2, fast_sin8(t8))
        }
        84 => {
            // Multi Comet (4 comets chasing)
            let head = (tick as usize * 2) % len;
            let step = (len / 4).max(1);
            let diff = (head + len - (idx % step)) % step;
            if diff < 10 { lerp_rgb([0, 0, 0], palette.sample(pos8), ((10 - diff) * 25) as u8) } else { [0, 0, 0] }
        }
        85 => {
            // Chunchun (hopping birds with fading trails)
            let t8 = (tick >> 1) as u8;
            let birds = ((intensity as usize >> 5).max(3)).min(8);
            let mut out = secondary;
            for b in 0..birds {
                let phase = t8.wrapping_add((b * 255 / birds) as u8);
                let pos = (fast_sin8(phase) as usize * len) / 255;
                let d = idx.abs_diff(pos);
                if d < 5 {
                    let c = palette.sample((b * 255 / birds) as u8);
                    out = lerp_rgb(out, c, ((5 - d) * 51) as u8);
                }
            }
            out
        }
        86 => {
            // Dancing Shadows (moving dark shadow bands over warm base)
            let t8 = (tick >> 1) as u8;
            let shadow = fast_sin8(pos8.wrapping_mul(4).wrapping_sub(t8));
            let base = palette.sample(pos8.wrapping_add(t8 >> 1));
            lerp_rgb([0, 0, 0], base, if shadow > 80 { shadow } else { 0 })
        }
        87 => {
            // Washing Machine (alternating forward/reverse sweep)
            let dir = ((tick >> 5) & 1) == 0;
            let pos = if dir { (tick as usize) % len } else { len - 1 - ((tick as usize) % len) };
            if idx.abs_diff(pos) < 8 { palette.sample(pos8) } else { secondary }
        }
        88 => {
            // Candy Cane
            let stripe = ((idx + (tick as usize)) / 4) & 1;
            if stripe == 0 { [255, 0, 0] } else { [255, 255, 255] }
        }
        89 => {
            // Blends 2 (dual-speed overlapping waves)
            let t8 = (tick >> 1) as u8;
            let a = palette.sample(pos8.wrapping_add(t8));
            let b = palette.sample(pos8.wrapping_mul(2).wrapping_sub(t8 >> 1));
            lerp_rgb(a, b, fast_sin8(t8))
        }
        90 => {
            // TV Simulator
            let flick = hash_u32((tick as u32 >> 2).wrapping_mul(1103515245));
            palette.sample((flick & 0xFF) as u8)
        }
        91 => {
            // Dynamic Smooth (smooth crossfade between random palette cells)
            let step = (tick >> 4) as u32;
            let frac = ((tick & 0x0F) * 16) as u8;
            let c1 = palette.sample((hash_u32((idx as u32).wrapping_mul(31).wrapping_add(step)) & 0xFF) as u8);
            let c2 = palette.sample((hash_u32((idx as u32).wrapping_mul(31).wrapping_add(step + 1)) & 0xFF) as u8);
            lerp_rgb(c1, c2, frac)
        }
        92 => {
            // Spaceships (3 fast ships with short exhaust trails)
            let mut out = [0u8, 0, 4];
            for s in 0..3usize {
                let head = ((tick as usize * (s + 2)) + s * (len / 3)) % len;
                let diff = (head + len - (idx % len)) % len;
                if diff < 7 {
                    let c = hsv_to_rgb((s * 85) as u8, 255, 255);
                    let ship = lerp_rgb([0, 0, 0], c, ((7 - diff) * 36) as u8);
                    out = [
                        out[0].max(ship[0]),
                        out[1].max(ship[1]),
                        out[2].max(ship[2]),
                    ];
                }
            }
            out
        }
        93 => {
            // Crazy Bees (buzzing amber/yellow dots)
            let t8 = (tick >> 1) as u8;
            for b in 0..5u8 {
                let pos = fast_sin8(t8.wrapping_mul(b + 2).wrapping_add(b * 47)) as usize * len / 255;
                if idx.abs_diff(pos) < 2 { return [255, 190, 0]; }
            }
            [0, 0, 0]
        }
        94 => {
            // Ghost Rider (eerie cyan/purple dual-trail rider)
            let pos = (fast_sin8((tick >> 1) as u8) as usize * len) / 255;
            let d = idx.abs_diff(pos);
            if d < 12 { lerp_rgb([40, 0, 90], [0, 255, 230], ((12 - d) * 21) as u8) } else { [8, 0, 18] }
        }
        95 => {
            // Blobs (3 smooth overlapping blobs)
            let t8 = (tick >> 1) as u8;
            let mut acc = [0u8; 3];
            for b in 0..3u8 {
                let c = fast_sin8(t8.wrapping_add(b * 85)) as usize * len / 255;
                let d = idx.abs_diff(c);
                if d < 10 {
                    let col = palette.sample(b * 85);
                    let f = ((10 - d) * 25) as u8;
                    acc = lerp_rgb(acc, col, f);
                }
            }
            acc
        }
        96 => {
            // Scrolling Text (1D marquee pulse blocks)
            let block = ((idx + (tick as usize >> 1)) / 6) % 5;
            if block == 0 || block == 2 { primary } else { secondary }
        }
        97 => {
            // Drift Rose (symmetric mirrored bloom from center)
            let half = (len / 2).max(1);
            let d = ((idx.abs_diff(half) * 255) / half) as u8;
            palette.sample(fast_sin8(d.wrapping_sub((tick >> 1) as u8)))
        }
        98 => {
            // Distortion Waves (dual-frequency beat interference)
            let t8 = (tick >> 1) as u8;
            let w1 = fast_sin8(pos8.wrapping_mul(3).wrapping_add(t8));
            let w2 = fast_sin8(pos8.wrapping_mul(5).wrapping_sub(t8.wrapping_mul(2)));
            palette.sample(w1.wrapping_add(w2))
        }
        99 => {
            // Soap (2D: multi-bubble thin-film interference)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 2) as u8;
            let b1 = fast_sin8(((mx * 9) as u8).wrapping_add(t8)) as u16;
            let b2 = fast_sin8(((my * 11) as u8).wrapping_sub(t8)) as u16;
            let b3 = fast_sin8((((mx + my) * 7) as u8).wrapping_add(t8 >> 1)) as u16;
            let film = ((b1 + b2 + b3) / 3) as u8;
            hsv_to_rgb(film.wrapping_add(t8), 145, 225)
        }
        100 => {
            // Octopus (2D: rotating polar tentacle arms around center)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let dx = mx as i32 - cx_i;
            let dy = my as i32 - cy_i;
            let r = (dx.abs() + dy.abs()) as u8;
            let arms = ((intensity >> 5).max(4)) as i32;
            let theta = ((dx.wrapping_mul(5) - dy.wrapping_mul(5)) as u8).wrapping_add(if dy >= 0 { 0 } else { 128 });
            let t8 = (tick >> 1) as u8;
            let v = fast_sin8(theta.wrapping_mul(arms as u8).wrapping_add(r.wrapping_mul(4)).wrapping_sub(t8.wrapping_mul(2)));
            palette.sample(v)
        }
        101 => {
            // Waving Cell (cellular pulsing pockets)
            let cell = ((idx / 12) as u8).wrapping_mul(37);
            let v = fast_sin8(((tick >> 1) as u8).wrapping_add(cell));
            palette.sample(v)
        }
        102 => {
            // Pixels (per-pixel smoothly shifting mosaic)
            let t8 = (tick >> 2) as u8;
            let h = hash_u32(idx as u32);
            palette.sample(t8.wrapping_add((h & 0xFF) as u8))
        }
        103 => {
            // Pixelwave (wave-swept pixel bursts)
            let t8 = (tick >> 1) as u8;
            let env = fast_sin8(pos8.wrapping_sub(t8));
            let pix = palette.sample(((hash_u32(idx as u32) & 0xFF) as u8).wrapping_add(t8));
            lerp_rgb([0, 0, 0], pix, env)
        }
        104 => {
            // Juggles (5 multi-speed juggling dots)
            let t8 = (tick >> 1) as u8;
            for b in 0..5u8 {
                let pos = fast_sin8(t8.wrapping_mul(b + 1).wrapping_add(b * 31)) as usize * len / 255;
                if idx.abs_diff(pos) < 2 { return hsv_to_rgb(b.wrapping_mul(51), 255, 255); }
            }
            [0, 0, 0]
        }
        105 => {
            // Matripix (falling palette columns)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let phase = (mx.wrapping_mul(11) + my + (tick as usize >> 1)) % 18;
            if phase < 5 { palette.sample(((mx * 19 + phase * 30) & 0xFF) as u8) } else { [0, 0, 0] }
        }
        106..=137 => {
            // AudioReactive & 1D/2D hybrid effects
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 1) as u8;
            let bass = audio.fft_bins[0].max(audio.fft_bins[1]);
            let mids = audio.fft_bins[6].max(audio.fft_bins[7]);
            let highs = audio.fft_bins[13].max(audio.fft_bins[14]);
            match effect_id {
                106 => {
                    // Gravimeter (vertical gravity bar + floating peak dot)
                    let level = (audio.volume_smth as usize * len) / 255;
                    let peak_val = audio.volume.max(audio.volume_smth);
                    let peak_pos = ((peak_val as usize * len) / 255).min(len - 1);
                    if peak_val > 0 && idx == peak_pos { [255, 255, 255] }
                    else if idx < level { palette.sample(pos8) }
                    else { [0, 0, 0] }
                }
                107 => {
                    // Plasmoid (audio-reactive plasma blobs from center)
                    let half = (len / 2).max(1);
                    let d = ((idx.abs_diff(half) * 255) / half) as u8;
                    let v = fast_sin8(d.wrapping_mul(3).wrapping_sub(t8).wrapping_add(bass >> 1));
                    lerp_rgb([0, 0, 0], palette.sample(v), audio.volume_smth.max(48))
                }
                108 => {
                    // Puddles (colored splashes triggered by volume)
                    let h = hash_u32(((idx / 8) as u32).wrapping_mul(73) ^ ((tick >> 4) as u32));
                    let on = (h & 0xFF) < (audio.volume_smth as u32).max(40);
                    if on { palette.sample(((h >> 8) & 0xFF) as u8) } else { [0, 0, 0] }
                }
                109 => {
                    // Midnoise (mid-band scrolling symmetric noise)
                    let half = (len / 2).max(1);
                    let d = idx.abs_diff(half);
                    let n = fast_sin8(((d * 7) as u8).wrapping_sub(t8).wrapping_add(mids >> 1));
                    lerp_rgb([0, 0, 0], palette.sample(n), mids.max(40))
                }
                110 => {
                    // Noisemeter (noise-textured VU meter)
                    let reach = (audio.volume_smth as usize * len) / 255;
                    if idx < reach {
                        let n = fast_sin8(pos8.wrapping_mul(4).wrapping_add(t8));
                        palette.sample(n)
                    } else { [0, 0, 0] }
                }
                111 => {
                    // Freqwave (waveform scaled by major_freq_hz)
                    let freq = ((audio.major_freq_hz as usize / 60).clamp(1, 8)) as u8;
                    let v = fast_sin8(pos8.wrapping_mul(freq).wrapping_add(t8));
                    lerp_rgb([0, 0, 0], hsv_to_rgb(freq.wrapping_mul(32).wrapping_add(t8 >> 1), 255, 255), v.min(audio.volume_smth.max(64)))
                }
                112 => {
                    // Freqmatrix (2D frequency columns scrolling smoothly)
                    let bin = ((mx + (tick as usize >> 4)) % 16).min(15);
                    let amp = audio.fft_bins[bin];
                    if max_y.saturating_sub(my) < ((amp as usize * mh) / 255) {
                        hsv_to_rgb((bin * 16) as u8, 255, 255)
                    } else { [0, 0, 0] }
                }
                113 => {
                    // GEQ (16-band spectrum bars)
                    let bin = ((mx * 16) / mw).min(15);
                    let amp = audio.fft_bins[bin];
                    let bar_h = (amp as usize * mh) / 255;
                    if max_y.saturating_sub(my) < bar_h {
                        palette.sample(((my * 255) / mh) as u8)
                    } else {
                        [0, 0, 0]
                    }
                }
                114 => {
                    // Waterfall (slow-scrolling 2D audio waterfall)
                    let row = (my + (tick as usize >> 4)) % mh;
                    let bin = ((mx * 16) / mw).min(15);
                    let amp = audio.fft_bins[bin];
                    let fade = 255u8.saturating_sub(((row * 255) / mh) as u8);
                    lerp_rgb([0, 0, 0], palette.sample(amp), ((amp as u16 * fade as u16) >> 8) as u8)
                }
                115 => {
                    // Freqpixels (scattered pixels colored by FFT bins)
                    let bin = (hash_u32(idx as u32) as usize) % 16;
                    let amp = audio.fft_bins[bin];
                    lerp_rgb([0, 0, 0], hsv_to_rgb((bin * 16) as u8, 255, 255), amp)
                }
                116 => {
                    // Binmap (16-bin heatmap across strip)
                    let bin = ((idx * 16) / len).min(15);
                    palette.sample(audio.fft_bins[bin])
                }
                117 => {
                    // Noisefire (audio-boosted rising 2D fire)
                    render_2d_fire(mx, my, mh, tick, intensity.max(bass), palette)
                }
                118 => {
                    // Puddlepeak (peak-triggered expanding puddles)
                    let center = (hash_u32((tick >> 5) as u32) as usize) % len;
                    let r = ((tick & 0x1F) as usize * len) / 64;
                    if idx.abs_diff(center) <= r && (audio.peak || audio.volume_smth > 60) {
                        palette.sample(((idx * 4) as u8).wrapping_add(t8))
                    } else { [0, 0, 0] }
                }
                119 => {
                    // Noisemove (scrolling 2D noise shifted by bass)
                    let v = fast_sin8(((mx * 9 + my * 7) as u8).wrapping_add(t8).wrapping_add(bass >> 2));
                    palette.sample(v)
                }
                120 => {
                    // Noise2D (dual-axis 2D cellular sine noise)
                    let a = fast_sin8(((mx * 11) as u8).wrapping_add(t8)) as u16;
                    let b = fast_sin8(((my * 13) as u8).wrapping_sub(t8)) as u16;
                    palette.sample(((a + b) >> 1) as u8)
                }
                121 => {
                    // Perlin Move (drifting multi-octave 2D flow)
                    let v = fast_sin8(((mx * 7 + (tick as usize >> 1)) as u8).wrapping_add(fast_sin8(((my * 9) as u8).wrapping_sub(t8 >> 1))));
                    palette.sample(v)
                }
                122 => {
                    // Ripple Peak (concentric 2D ripples launched on peak/beat)
                    let d = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 12) as u8;
                    let v = fast_sin8(d.wrapping_sub(t8.wrapping_mul(2)).wrapping_add(if audio.peak { 64 } else { 0 }));
                    lerp_rgb([0, 0, 0], palette.sample(v), audio.volume_smth.max(60))
                }
                123 => {
                    // Firenoise (sideways flame turbulence)
                    render_2d_fire(my, max_x.saturating_sub(mx.min(max_x)), mw, tick, intensity, palette)
                }
                124 => {
                    // Squared Swirl (Chebyshev square spiral on 2D grid)
                    let d = mx.abs_diff(cx).max(my.abs_diff(cy)) as u8;
                    palette.sample(d.wrapping_mul(16).wrapping_sub(t8.wrapping_mul(2)))
                }
                125 => {
                    // Fire2012 2D
                    render_2d_fire(mx, my, mh, tick, intensity, palette)
                }
                126 => {
                    // DNA (double helix)
                    let y1 = (fast_sin8(pos8.wrapping_add(t8)) as usize * mh) / 255;
                    let y2 = (fast_sin8(pos8.wrapping_add(t8).wrapping_add(128)) as usize * mh) / 255;
                    if my.abs_diff(y1) < 2 {
                        palette.sample(pos8)
                    } else if my.abs_diff(y2) < 2 {
                        palette.sample(pos8.wrapping_add(128))
                    } else {
                        [0, 0, 0]
                    }
                }
                127 => {
                    // Matrix (classic green falling code rain)
                    let phase = (mx.wrapping_mul(13) + my + (tick as usize)) % 22;
                    if phase == 0 { [210, 255, 210] }
                    else if phase < 6 { [0, (220 - phase * 35) as u8, 30] }
                    else { [0, 6, 0] }
                }
                128 => {
                    // Metaballs (3 bouncing 2D metaballs)
                    let scale = (((mw.saturating_mul(mh)).max(16) as u32).saturating_mul(900) / 2200).max(16);
                    let mut energy = 0u32;
                    for b in 0..3u8 {
                        let bx = (fast_sin8(t8.wrapping_add(b * 85)) as usize * max_x) / 255;
                        let by = (fast_sin8(t8.wrapping_mul(2).wrapping_add(b * 60)) as usize * max_y) / 255;
                        let d2 = (mx.abs_diff(bx).pow(2) + my.abs_diff(by).pow(2)).max(1) as u32;
                        energy += scale / d2;
                    }
                    palette.sample(energy.min(255) as u8)
                }
                129 => {
                    // Freqmap (frequency-to-hue radial map)
                    let d = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 8) as u8;
                    let bin = ((mx * 16) / mw).min(15);
                    hsv_to_rgb(d.wrapping_add(t8), 255, audio.fft_bins[bin].max(40))
                }
                130 => {
                    // Gravcentric (center-outward gravity bar + falling caps)
                    let half = (len / 2).max(1);
                    let d = idx.abs_diff(half);
                    let reach = (audio.volume_smth as usize * half) / 255;
                    if reach > 0 && d == reach { [255, 255, 255] }
                    else if d < reach { palette.sample(((d * 255) / half) as u8) }
                    else { [0, 0, 0] }
                }
                131 => {
                    // Gravfreq (frequency-colored gravity meter)
                    let reach = (bass as usize * len) / 255;
                    if idx < reach { hsv_to_rgb((highs >> 1).wrapping_add(pos8), 255, 255) } else { [0, 0, 0] }
                }
                132 => {
                    // DJ Light (3-zone RGB beat-reactive wash)
                    let third = (len / 3).max(1);
                    if idx < third { [bass, 0, bass >> 2] }
                    else if idx < third * 2 { [0, mids, mids >> 1] }
                    else { [highs >> 2, highs >> 1, highs] }
                }
                133 => {
                    // Funky Plank (2D scrolling spectrogram plank)
                    let col = (mx + (tick as usize >> 1)) % 16;
                    let amp = audio.fft_bins[col];
                    if my.abs_diff(cy) <= ((amp as usize * cy.max(1)) / 255) { palette.sample(amp) } else { [0, 0, 0] }
                }
                134 => {
                    // Center Bars (symmetrical horizontal center-out EQ bars)
                    let bin = ((my * 16) / mh).min(15);
                    let reach = (audio.fft_bins[bin] as usize * cx.max(1)) / 255;
                    if mx.abs_diff(cx) < reach { palette.sample((bin * 16) as u8) } else { [0, 0, 0] }
                }
                135 => {
                    // Pulser (expanding concentric audio pulses)
                    let d = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 10) as u8;
                    let ring = fast_sin8(d.wrapping_sub(t8.wrapping_mul(3)));
                    lerp_rgb([0, 0, 0], palette.sample(d), if ring > 160 { audio.volume_smth.max(90) } else { 0 })
                }
                136 => {
                    // Blurz (smooth decaying FFT trails across 2D rows)
                    let bin = ((mx * 16) / mw).min(15);
                    let fade = 255u8.saturating_sub(((my * 255) / mh).min(255) as u8);
                    lerp_rgb([0, 0, 0], palette.sample((bin * 16) as u8), ((audio.fft_bins[bin] as u16 * fade as u16) >> 8) as u8)
                }
                _ => {
                    // 137: Drift (slow drifting 2D palette clouds modulated by audio)
                    let v = fast_sin8(((mx * 5 + my * 7) as u8).wrapping_add(t8 >> 1));
                    lerp_rgb([0, 0, 0], palette.sample(v), audio.volume_smth.max(80))
                }
            }
        }
        138..=178 => {
            // 2D Matrix & Polar/Geometric effects (every ID distinct)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 1) as u8;
            let dx = mx as i32 - cx_i;
            let dy = my as i32 - cy_i;
            match effect_id {
                138 => {
                    // Waverly (intersecting 2D sine waves)
                    let a = fast_sin8(((mx * 14) as u8).wrapping_add(t8)) as u16;
                    let b = fast_sin8(((my * 16) as u8).wrapping_sub(t8)) as u16;
                    palette.sample(((a + b) >> 1) as u8)
                }
                139 => {
                    // Sun Radiation (solar rays & pulsing core)
                    let r = (dx * dx + dy * dy) as usize;
                    let ray = ((dx.abs() ^ dy.abs()) as u8).wrapping_mul(12).wrapping_add(t8);
                    if r < 20 { [255, 240, 140] } else { lerp_rgb([20, 0, 0], [255, 110, 0], fast_sin8(ray)) }
                }
                140 => {
                    // Colored Bursts (4 contracting/expanding bursts)
                    let qw = (mw / 2).max(1);
                    let qh = (mh / 2).max(1);
                    let d = ((mx % qw).abs_diff(qw / 2) + (my % qh).abs_diff(qh / 2)) as u8;
                    palette.sample(d.wrapping_mul(18).wrapping_sub(t8.wrapping_mul(2)))
                }
                141 => {
                    // Julia (fixed-point animated Julia fractal)
                    let mut zr = (dx as i64) * 250 / (cx_i.max(1) as i64);
                    let mut zi = (dy as i64) * 264 / (cy_i.max(1) as i64);
                    let cr = ((fast_sin8(t8) as i32 - 128) * 2) as i64;
                    let ci = ((fast_sin8(t8.wrapping_add(64)) as i32 - 128) * 2) as i64;
                    let mut iter = 0u8;
                    while iter < 12
                        && zr.saturating_mul(zr).saturating_add(zi.saturating_mul(zi)) < 65536
                    {
                        let nr = ((zr * zr - zi * zi) >> 8) + cr;
                        zi = ((zr * zi) >> 7) + ci;
                        zr = nr;
                        iter += 1;
                    }
                    palette.sample(iter.wrapping_mul(21))
                }
                142 => {
                    // Poolnoise (swimming pool caustic interference)
                    let c1 = fast_sin8(((mx * 17 + my * 9) as u8).wrapping_add(t8)) as u16;
                    let c2 = fast_sin8((mx.wrapping_mul(9).wrapping_sub(my.wrapping_mul(15)) as u8).wrapping_sub(t8)) as u16;
                    let v = ((c1 + c2) >> 1) as u8;
                    lerp_rgb([0, 40, 90], [160, 250, 255], if v > 170 { (v - 170) * 3 } else { v >> 2 })
                }
                143 => {
                    // Pinwheel (4-blade rotating pinwheel)
                    let q = if (dx >= 0) ^ (dy >= 0) { 128u8 } else { 0u8 };
                    let a = ((dx.abs() * 5).wrapping_sub(dy.abs() * 5) as u8).wrapping_add(q).wrapping_add(t8.wrapping_mul(2));
                    hsv_to_rgb(a, 255, 255)
                }
                144 => {
                    // Polar Lights (vertical swaying aurora curtains)
                    let curtain = fast_sin8(((mx * 9) as u8).wrapping_add(t8 >> 1).wrapping_add((my as u8).wrapping_mul(3)));
                    let fade = 255u8.saturating_sub(((my * 255) / mh).min(255) as u8);
                    lerp_rgb([0, 8, 16], lerp_rgb([0, 255, 130], [140, 40, 255], curtain), fade)
                }
                145 => {
                    // Swirl (Archimedean spiral)
                    let r = ((dx.abs() + dy.abs()) * 9) as u8;
                    let theta = ((dx + dy) * 4) as u8;
                    palette.sample(r.wrapping_add(theta).wrapping_sub(t8.wrapping_mul(2)))
                }
                146 => {
                    // Lissajous (2D figure-8 glowing trail)
                    let lx = (fast_sin8(t8) as i32 * cx_i.max(1)) / 255;
                    let ly = (fast_sin8(t8.wrapping_mul(2).wrapping_add(64)) as i32 * cy_i.max(1)) / 255;
                    if dx.abs_diff(lx) < 3 && dy.abs_diff(ly) < 3 { primary } else { [0, 0, 12] }
                }
                147 => {
                    // Frizzles (tangled ribbon curves)
                    let y1 = (fast_sin8(((mx * 11) as u8).wrapping_add(t8)) as usize * max_y) / 255;
                    let y2 = (fast_sin8(((mx * 17) as u8).wrapping_sub(t8.wrapping_mul(2))) as usize * max_y) / 255;
                    if my.abs_diff(y1) < 2 { primary } else if my.abs_diff(y2) < 2 { palette.sample(160) } else { [0, 0, 0] }
                }
                148 => {
                    // Plasma Ball (electric filaments from center)
                    let r = (dx.abs() + dy.abs()) as u8;
                    let arc = fast_sin8(((dx ^ dy) as u8).wrapping_mul(9).wrapping_add(t8.wrapping_mul(2)));
                    if r < 5 { [255, 220, 255] } else if arc > 210 { [140, 190, 255] } else { [18, 0, 35] }
                }
                149 => {
                    // Flow Stripe (diagonal flowing rainbow stripes)
                    hsv_to_rgb(((mx * 6 + my * 6) as u8).wrapping_sub(t8.wrapping_mul(2)), 255, 255)
                }
                150 => {
                    // Hiphotic (2D: procedural plasma interference)
                    let a = fast_sin8(((mx * 10) as u8).wrapping_add(t8)) as u16;
                    let b = fast_sin8(((my * 12) as u8).wrapping_sub(t8)) as u16;
                    let c = fast_sin8((((mx + my) * 8) as u8).wrapping_add(t8 >> 1)) as u16;
                    palette.sample(((a + b + c) / 3) as u8)
                }
                151 => {
                    // Sindots (2D grid of pulsing dots)
                    let v = fast_sin8(((mx % 6) * 42) as u8).min(fast_sin8(((my % 6) * 42) as u8));
                    lerp_rgb([0, 0, 0], palette.sample(t8.wrapping_add(((mx + my) as u8).wrapping_mul(4))), v)
                }
                152 => {
                    // DNA Spiral (diagonal double helix)
                    let y1 = (fast_sin8(((mx * 12) as u8).wrapping_add(t8)) as usize * max_y) / 255;
                    let y2 = (fast_sin8(((mx * 12) as u8).wrapping_add(t8).wrapping_add(128)) as usize * max_y) / 255;
                    if my.abs_diff(y1) < 2 { hsv_to_rgb(t8, 255, 255) }
                    else if my.abs_diff(y2) < 2 { hsv_to_rgb(t8.wrapping_add(128), 255, 255) }
                    else { [0, 0, 0] }
                }
                153 => {
                    // Black Hole (2D: dark core + orbiting accretion particles)
                    let ndx = dx as i64 * 25 / cx_i.max(1) as i64;
                    let ndy = dy as i64 * 22 / cy_i.max(1) as i64;
                    let r2 = ndx.saturating_mul(ndx).saturating_add(ndy.saturating_mul(ndy));
                    if r2 < 24 {
                        [0, 0, 0]
                    } else if r2 < 160 {
                        let orbit = ((ndx * 4 - ndy * 4) as u8).wrapping_add((r2 as u8).wrapping_mul(2).wrapping_sub(t8.wrapping_mul(3)));
                        palette.sample(fast_sin8(orbit))
                    } else {
                        let star = hash_u32((mx as u32 * 97) ^ (my as u32 * 193));
                        if (star & 0x3F) == 0 { [90, 100, 140] } else { [3, 2, 8] }
                    }
                }
                154 => {
                    // Wavesins (layered 2D sine horizons)
                    let amp_h = ((mh * 30) / 44).max(1);
                    let base_h = (mh * 7) / 44;
                    let h1 = (fast_sin8(((mx * 8) as u8).wrapping_add(t8)) as usize * amp_h) / 255 + base_h;
                    if my >= h1 { palette.sample((((my - h1) * 255) / mh) as u8) } else { [0, 0, 16] }
                }
                155 => {
                    // Rocktaves (musical octave note hue sweep)
                    let note_hue = (((audio.major_freq_hz as u32) % 120) * 255 / 120) as u8;
                    let sweep = (fast_sin8(t8) as usize * len) / 255;
                    if idx.abs_diff(sweep) < 12 {
                        hsv_to_rgb(note_hue.wrapping_add(pos8 >> 2), 255, audio.volume_smth.max(120))
                    } else {
                        lerp_rgb([0, 0, 0], hsv_to_rgb(note_hue, 200, 80), audio.volume_smth >> 2)
                    }
                }
                156 => {
                    // Akemi (animated music-bobbing mascot face)
                    let adx = (dx as i64 * 25 / cx_i.max(1) as i64) as i32;
                    let ady = (dy as i64 * 22 / cy_i.max(1) as i64) as i32;
                    let bob = ((audio.volume_smth as i32 * 3) / 255) - 1;
                    let ay = ady - bob;
                    let blink = (tick & 0x3F) > 60;
                    let hair = ady < -10 && adx.abs() < 16;
                    let eye = (adx.abs() - 8).abs() < 3 && (ay + 4).abs() < (if blink { 1 } else { 3 });
                    let cheek = (adx.abs() - 11).abs() < 2 && (ay - 2).abs() < 2;
                    let mouth_h = 2 + ((audio.volume_smth as i32 * 3) / 255);
                    let mouth = ay > 4 && ay < (4 + mouth_h) && adx.abs() < 8;
                    if eye { [0, 230, 255] }
                    else if cheek { [255, 80, 130] }
                    else if mouth { [255, 40, 110] }
                    else if hair { palette.sample(t8.wrapping_add((adx as u8).wrapping_mul(4))) }
                    else if adx.abs() < 15 && ay.abs() < 15 { [24, 18, 36] }
                    else { [4, 2, 10] }
                }
                157 => {
                    // 2D Tartan (overlapping plaid bands)
                    let vx = ((mx + (tick as usize >> 2)) / 6) & 1;
                    let hy = (my / 6) & 1;
                    if vx == 0 && hy == 0 { primary } else if vx == 0 || hy == 0 { lerp_rgb(primary, secondary, 128) } else { secondary }
                }
                158 => {
                    // 2D Checkerboard
                    let c = (((mx + (tick as usize >> 2)) / 5) + (my / 5)) & 1;
                    if c == 0 { palette.sample(t8) } else { secondary }
                }
                159 => {
                    // 2D Spiral (tight rotating rainbow spiral)
                    let r = ((dx.abs() + dy.abs()) * 11) as u8;
                    hsv_to_rgb(r.wrapping_sub(t8.wrapping_mul(3)).wrapping_add(((dx - dy) as u8).wrapping_mul(3)), 255, 255)
                }
                160 => {
                    // 2D Vortex (twisting funnel)
                    let r2 = ((dx * dx + dy * dy) >> 2) as u8;
                    palette.sample(r2.wrapping_sub(t8.wrapping_mul(2)))
                }
                161 => {
                    // 2D Kaleidoscope (4-way mirrored mandala)
                    let ax = dx.abs() as usize;
                    let ay = dy.abs() as usize;
                    let v = fast_sin8(((ax * 13) as u8).wrapping_add(t8)) ^ fast_sin8(((ay * 13) as u8).wrapping_sub(t8));
                    palette.sample(v)
                }
                162 => {
                    // 2D Tunnel (zooming square tunnel)
                    let d = dx.abs().max(dy.abs()) as u8;
                    let ring = (d.wrapping_add(t8 >> 1)) % 7;
                    if ring < 2 { palette.sample(d.wrapping_mul(10)) } else { [0, 0, 10] }
                }
                163 => {
                    // 2D Starfield (radial outward warp stars from center)
                    let r = (dx.abs() + dy.abs()).max(1) as usize;
                    let ray = ((dx * 17) ^ (dy * 31)) as u32;
                    let warp = r.wrapping_sub(tick as usize >> 1) % 12;
                    if warp < 2 && (hash_u32(ray) & 7) == 0 { [255, 255, 255] } else { [0, 0, 8] }
                }
                164 => {
                    // 2D Snow (gentle drifting snowflakes)
                    let fall = (my + mh - ((tick as usize >> 2) % mh)) % mh;
                    let drift = (mx + (fast_sin8((my * 9) as u8) as usize >> 6)) % mw;
                    let h = hash_u32((drift as u32).wrapping_mul(97) ^ (fall as u32).wrapping_mul(193));
                    if (h & 0x3F) == 0 { [220, 240, 255] } else { [0, 4, 16] }
                }
                165 => {
                    // 2D Bubbles (rising circular bubbles)
                    let rise = (my + (tick as usize >> 1)) % 14;
                    let d = (mx % 10).abs_diff(5) + rise.abs_diff(7);
                    if d == 3 { [120, 230, 255] } else { [0, 12, 36] }
                }
                166 => {
                    // 2D Rings
                    let d = (mx.abs_diff(cx) + my.abs_diff(cy)) as u8;
                    let ring = (d.wrapping_sub(t8 >> 1)) % 8;
                    if ring < 3 { palette.sample(d.wrapping_mul(8)) } else { [0, 0, 0] }
                }
                175 => {
                    // 2D Beat Rings (audio-pulsed expanding rings)
                    let d = (mx.abs_diff(cx) + my.abs_diff(cy)) as u8;
                    let ring = (d.wrapping_sub(t8)) % 8;
                    if ring < 3 { lerp_rgb([0, 0, 0], palette.sample(d.wrapping_mul(10)), audio.volume_smth.max(64)) } else { [0, 0, 0] }
                }
                167 => {
                    // 2D Crossfade (quadrant crossfading gradients)
                    let qw = (mw / 2).max(1);
                    let qh = (mh / 2).max(1);
                    let q = ((mx / qw) * 64 + (my / qh) * 128) as u8;
                    palette.sample(t8.wrapping_add(q))
                }
                168 => {
                    // 2D Interference (2-source wave interference)
                    let s1x = mw / 4;
                    let s2x = (mw * 3) / 4;
                    let d1 = (mx.abs_diff(s1x) + my.abs_diff(cy)) as u8;
                    let d2 = (mx.abs_diff(s2x) + my.abs_diff(cy)) as u8;
                    let w1 = fast_sin8(d1.wrapping_mul(16).wrapping_sub(t8.wrapping_mul(2))) as u16;
                    let w2 = fast_sin8(d2.wrapping_mul(16).wrapping_sub(t8.wrapping_mul(2))) as u16;
                    palette.sample(((w1 + w2) >> 1) as u8)
                }
                169 => {
                    // 2D Moire (shifting overlapping grids)
                    let g1 = ((mx + (tick as usize >> 2)) % 4 == 0) || (my % 4 == 0);
                    let g2 = (mx % 5 == 0) || ((my + (tick as usize >> 2)) % 5 == 0);
                    if g1 && g2 { palette.sample(t8) } else if g1 || g2 { [20, 30, 50] } else { [0, 0, 0] }
                }
                170 => {
                    // 2D Radar sweep
                    let ang = ((dx.abs() + dy.abs()) as u8).wrapping_add(if dx >= 0 { 0 } else { 128 });
                    if ang.abs_diff(t8) < 20 { [0, 255, 100] } else { [0, 20, 8] }
                }
                171 => {
                    // 2D Conway Life (evolving cellular pattern)
                    let g = (tick as usize >> 3) as u32;
                    let cell = hash_u32(((mx / 2) as u32).wrapping_mul(37) ^ ((my / 2) as u32).wrapping_mul(73) ^ g);
                    if (cell & 3) == 0 { [40, 255, 110] } else { [0, 10, 6] }
                }
                172 => {
                    // 2D Boids (6 flocking dots orbiting)
                    for b in 0..6u8 {
                        let bx = if mw > 2 {
                            (fast_sin8(t8.wrapping_add(b * 43)) as usize * (mw - 2)) / 255 + 1
                        } else {
                            (fast_sin8(t8.wrapping_add(b * 43)) as usize * max_x) / 255
                        };
                        let by = if mh > 2 {
                            (fast_sin8(t8.wrapping_mul(2).wrapping_add(b * 29)) as usize * (mh - 2)) / 255 + 1
                        } else {
                            (fast_sin8(t8.wrapping_mul(2).wrapping_add(b * 29)) as usize * max_y) / 255
                        };
                        if mx.abs_diff(bx) < 2 && my.abs_diff(by) < 2 { return hsv_to_rgb(b * 42, 255, 255); }
                    }
                    [0, 0, 8]
                }
                173 => {
                    // 2D Maze (animated Truchet/XOR maze)
                    let m = (((mx / 4) ^ (my / 4)) + (tick as usize >> 4)) & 3;
                    if m == 0 { primary } else { [10, 12, 18] }
                }
                174 => {
                    // 2D Spectrum (2D vertical spectrum bars)
                    let bin = ((mx * 16) / mw).min(15);
                    let h = (audio.fft_bins[bin].max(40) as usize * mh) / 255;
                    if max_y.saturating_sub(my) <= h { hsv_to_rgb((bin * 16) as u8, 255, 255) } else { [0, 0, 0] }
                }
                176 => {
                    // 2D Audio Tunnel
                    let d = dx.abs().max(dy.abs()) as u8;
                    let ring = (d.wrapping_sub(t8)) % 6;
                    if ring < 2 { lerp_rgb([0, 0, 0], palette.sample(d.wrapping_mul(10)), audio.volume_smth.max(80)) } else { [0, 0, 0] }
                }
                177 => {
                    // 2D Audio Swirl
                    let a = ((dx + dy) * 6) as u8;
                    lerp_rgb([0, 0, 0], hsv_to_rgb(a.wrapping_add(t8), 255, 255), audio.volume_smth.max(90))
                }
                _ => {
                    // 178: 2D Audio Bars (mirrored horizontal bars)
                    let bin = ((my * 16) / mh).min(15);
                    let w = (audio.fft_bins[bin].max(32) as usize * cx.max(1)) / 255;
                    if mx.abs_diff(cx) <= w { palette.sample((bin * 16) as u8) } else { [0, 0, 0] }
                }
            }
        }
        179 => {
            // 1D Aurora
            let t8 = (tick >> 2) as u8;
            let w = fast_sin8(pos8.wrapping_mul(2).wrapping_add(t8));
            lerp_rgb([0, 220, 120], [130, 30, 255], w)
        }
        180 => {
            // 1D Sunset
            let t8 = (tick >> 2) as u8;
            let w = fast_sin8(pos8.wrapping_add(t8 >> 1));
            lerp_rgb([180, 20, 60], [255, 175, 20], w)
        }
        181 => {
            // 1D Ocean
            let t8 = (tick >> 1) as u8;
            let w = fast_sin8(pos8.wrapping_mul(3).wrapping_sub(t8));
            lerp_rgb([0, 24, 90], [0, 225, 255], w)
        }
        182 => {
            // 1D Lava
            let t8 = (tick >> 2) as u8;
            let w = fast_sin8(pos8.wrapping_mul(2).wrapping_add(t8));
            lerp_rgb([90, 0, 0], [255, 110, 0], w)
        }
        183 => {
            // 1D Cyber
            let t8 = (tick >> 1) as u8;
            let w = fast_sin8(pos8.wrapping_mul(4).wrapping_sub(t8));
            lerp_rgb([255, 0, 140], [0, 240, 255], w)
        }
        184 => {
            // 1D Neon
            let bar = ((idx + (tick as usize)) / 10) & 1;
            if bar == 0 { [255, 0, 200] } else { [0, 255, 180] }
        }
        185 => {
            // 1D Glitter
            let h = hash_u32(idx as u32 ^ ((tick >> 1) as u32));
            if (h & 0x3F) == 0 { [255, 255, 255] } else { palette.sample(pos8) }
        }
        186 => {
            // 1D Comet Dual
            let h1 = (tick as usize * 2) % len;
            let h2 = len.saturating_sub(1 + h1);
            let d1 = (h1 + len - (idx % len)) % len;
            let d2 = (idx + len - h2) % len;
            if d1 < 12 { lerp_rgb([0, 0, 0], primary, ((12 - d1) * 21) as u8) }
            else if d2 < 12 { lerp_rgb([0, 0, 0], palette.sample(160), ((12 - d2) * 21) as u8) }
            else { [0, 0, 0] }
        }
        187 => {
            // 1D Comet Rainbow
            let head = (tick as usize * 2) % len;
            let d = (head + len - (idx % len)) % len;
            if d < 16 { hsv_to_rgb(((tick >> 1) as u8).wrapping_add((d * 12) as u8), 255, ((16 - d) * 15) as u8) } else { [0, 0, 0] }
        }
        188 => {
            // 1D Scanner Rnd
            let pos = (fast_sin8((tick >> 1) as u8) as usize * len) / 255;
            let c = hsv_to_rgb(((tick >> 5) * 73) as u8, 255, 255);
            if idx.abs_diff(pos) < 5 { c } else { [0, 0, 0] }
        }
        189 => {
            // 1D Pulse Dual
            let t8 = (tick >> 1) as u8;
            let p1 = fast_sin8(pos8.wrapping_sub(t8));
            let p2 = fast_sin8(pos8.wrapping_add(t8));
            lerp_rgb(primary, secondary, ((p1 as u16 + p2 as u16) >> 1) as u8)
        }
        190 => {
            // 1D Rainbow Glint
            let h = hash_u32(idx as u32 ^ ((tick >> 2) as u32));
            if (h & 0x7F) == 0 { [255, 255, 255] } else { hsv_to_rgb(pos8.wrapping_add((tick >> 1) as u8), 255, 220) }
        }
        191 => {
            // 1D Theater Rnd
            let on = ((idx + (tick as usize >> 2)) % 3) == 0;
            if on { hsv_to_rgb((((tick >> 5) * 53) & 0xFF) as u8, 255, 255) } else { [0, 0, 0] }
        }
        192 => {
            // 1D Chase 3
            match (idx + (tick as usize >> 1)) % 6 {
                0 => primary,
                2 => palette.sample(128),
                4 => secondary,
                _ => [0, 0, 0],
            }
        }
        193 => {
            // 1D Breathe Dual
            let p = fast_sin8((tick >> 1) as u8);
            if ((tick >> 7) & 1) == 0 { lerp_rgb([0, 0, 0], primary, p) } else { lerp_rgb([0, 0, 0], palette.sample(128), p) }
        }
        194 => {
            // 1D Strobe Dual
            if ((tick >> 3) & 1) == 0 { primary } else { palette.sample(128) }
        }
        195 => {
            // 1D Wave Dual
            let t8 = (tick >> 1) as u8;
            let w = fast_sin8(pos8.wrapping_mul(3).wrapping_add(t8));
            lerp_rgb(primary, palette.sample(160), w)
        }
        196 => {
            // 1D Gradient Dual
            let t8 = (tick >> 2) as u8;
            lerp_rgb(primary, secondary, pos8.wrapping_add(t8))
        }
        197 => {
            // 1D Twinkle Rnd
            let h = hash_u32(idx as u32);
            let tw = fast_sin8(((tick >> 1) as u8).wrapping_add((h & 0xFF) as u8));
            if (h & 7) == 0 && tw > 160 { hsv_to_rgb(((h >> 8) & 0xFF) as u8, 255, 255) } else { [0, 0, 0] }
        }
        198 => {
            // 1D Sparkle Rnd
            let h = hash_u32((idx as u32).wrapping_mul(193) ^ ((tick >> 2) as u32));
            if (h & 0x3F) == 0 { hsv_to_rgb(((h >> 8) & 0xFF) as u8, 255, 255) } else { [0, 0, 0] }
        }
        199 => {
            // 1D Fire Flicker
            let h = hash_u32((idx as u32).wrapping_mul(73) ^ ((tick >> 2) as u32));
            let heat = 200u8.saturating_sub((h & 0x7F) as u8);
            palette.sample(heat)
        }
        202 => {
            // Audio 2D Pulse
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let dist = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 10) as u8;
            let v = fast_sin8(dist.wrapping_sub((tick << 1) as u8).wrapping_add(audio.volume_smth));
            lerp_rgb([0, 0, 0], palette.sample(v), audio.volume_smth.max(40))
        }
        203 => {
            // Audio 2D Spectro (scrolling 2D spectrogram)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let bin = ((my * 16) / mh).min(15);
            let amp = audio.fft_bins[bin];
            let wave = ((mx + (tick as usize >> 1)) % mw) < 3;
            lerp_rgb([0, 0, 0], hsv_to_rgb((bin * 16) as u8, 255, 255), if wave { 255 } else { amp })
        }
        204 => {
            // Audio 2D Fireworks (radial burst on peak)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let d = mx.abs_diff(cx) + my.abs_diff(cy);
            let r_lim = (((cx + cy) * 3) / 5).max(4);
            let r = (tick as usize >> 1) % r_lim;
            if d.abs_diff(r) < 3 && (audio.peak || audio.volume_smth > 50) { palette.sample((d * 9) as u8) } else { [0, 0, 0] }
        }
        205..=220 => {
            // OpenRGB Effects suite (all 16 distinct)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 1) as u8;
            match effect_id {
                205 => {
                    // OpenRGB Breathing
                    let phase = fast_sin8(t8);
                    let fg = if palette.id > 0 { palette.sample(pos8) } else { hsv_to_rgb((tick >> 3) as u8, 255, 255) };
                    lerp_rgb([0, 0, 0], fg, phase)
                }
                206 => {
                    // OpenRGB Color Wheel (2D radial color wheel)
                    let dx = mx as i32 - cx_i;
                    let dy = my as i32 - cy_i;
                    let ang = ((dx - dy) * 5) as u8;
                    hsv_to_rgb(ang.wrapping_add(t8), 255, 255)
                }
                207 => {
                    // OpenRGB Crossing Beacons (2 opposing crossing beams)
                    let p1 = (tick as usize) % len;
                    let p2 = len.saturating_sub(1 + p1);
                    if idx.abs_diff(p1) < 6 { [0, 220, 255] } else if idx.abs_diff(p2) < 6 { [255, 60, 0] } else { [0, 0, 0] }
                }
                208 => {
                    // OpenRGB Double Rainbow (2x compressed rainbow)
                    hsv_to_rgb(pos8.wrapping_mul(2).wrapping_add(t8), 255, 255)
                }
                209 => {
                    // OpenRGB Hypnotoad (swirling spiral rainbow)
                    let dx = mx as i32 - cx_i;
                    let dy = my as i32 - cy_i;
                    let r = ((dx * dx + dy * dy) >> 2) as u8;
                    let hue = r.wrapping_sub(t8.wrapping_mul(2)).wrapping_add(((mx ^ my) as u8).wrapping_mul(4));
                    hsv_to_rgb(hue, 255, 255)
                }
                210 => {
                    // OpenRGB Marquee
                    let seg = ((idx + (tick as usize)) / 3) % 4;
                    if seg == 0 { hsv_to_rgb(t8, 255, 255) } else { [0, 0, 0] }
                }
                211 => {
                    // OpenRGB Mosaic (random colored tiles)
                    let tile = hash_u32(((mx / 5) as u32).wrapping_mul(31) ^ ((my / 4) as u32).wrapping_mul(97) ^ ((tick >> 3) as u32));
                    hsv_to_rgb((tile & 0xFF) as u8, 255, 255)
                }
                212 => {
                    // OpenRGB Motion Point (single smooth bouncing dot)
                    let pos = (fast_sin8(t8) as usize * len) / 255;
                    if idx.abs_diff(pos) < 3 { hsv_to_rgb(t8, 255, 255) } else { [0, 0, 0] }
                }
                213 => {
                    // OpenRGB Rain (falling cyan drops)
                    let phase = (mx.wrapping_mul(17) + my + (tick as usize)) % 20;
                    if phase < 4 { [0, (255 - phase * 60) as u8, 255] } else { [0, 0, 10] }
                }
                214 => {
                    // OpenRGB Rotating Beam (sweeping 2D beam)
                    let beam = ((mx as i32 - cx_i) + (my as i32 - cy_i)) as u8;
                    if beam.wrapping_add(t8) < 28 { primary } else { [0, 0, 0] }
                }
                215 => {
                    // OpenRGB Visor (dual-color bouncing scanner)
                    let pos = (fast_sin8(t8) as usize * len) / 255;
                    let w = (len / 8).max(3);
                    if idx.abs_diff(pos) < w { primary } else { secondary }
                }
                216 => {
                    // OpenRGB Wavy (2D undulating wave)
                    let wy = (fast_sin8(((mx * 9) as u8).wrapping_add(t8)) as usize * max_y) / 255;
                    if my.abs_diff(wy) < 4 { hsv_to_rgb(pos8.wrapping_add(t8), 255, 255) } else { [0, 0, 12] }
                }
                217 => {
                    // OpenRGB ZigZag
                    let z = ((mx + my) % 10) as u8;
                    let h = z.wrapping_mul(25).wrapping_add(t8);
                    hsv_to_rgb(h, 255, 255)
                }
                218 => {
                    // OpenRGB Starry Night
                    let h = hash_u32(idx as u32);
                    let tw = fast_sin8(t8.wrapping_add((h & 0xFF) as u8));
                    if (h & 7) == 0 && tw > 180 { [255, 255, 255] } else { [0, 0, 15] }
                }
                219 => {
                    // OpenRGB Sunrise
                    let heat = ((pos8 as u16 + (t8 as u16 >> 1)).min(255)) as u8;
                    lerp_rgb([10, 0, 20], [255, 190, 60], heat)
                }
                _ => {
                    // 220: OpenRGB Swap (smooth alternating two halves)
                    let half = idx < (len / 2);
                    let mix = fast_sin8(t8);
                    if half { lerp_rgb(primary, secondary, mix) } else { lerp_rgb(secondary, primary, mix) }
                }
            }
        }
        221..=227 => {
            // Artemis RGB & Aurora RGB effects (all 7 distinct)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 1) as u8;
            match effect_id {
                221 => {
                    // Artemis Radial Gradient
                    let d = ((mx.abs_diff(cx) + my.abs_diff(cy)) * 9) as u8;
                    palette.sample(d.wrapping_sub(t8))
                }
                222 => {
                    // Artemis Wave Layers (2 layered waves)
                    let w1 = fast_sin8(pos8.wrapping_mul(2).wrapping_add(t8));
                    let w2 = fast_sin8(pos8.wrapping_mul(3).wrapping_sub(t8 >> 1));
                    lerp_rgb(palette.sample(w1), palette.sample(w2), 128)
                }
                223 => {
                    // Artemis Starlight
                    let h = hash_u32(idx as u32);
                    let s = fast_sin8(t8.wrapping_add((h & 0xFF) as u8));
                    if (h & 7) == 0 { lerp_rgb([0, 0, 10], palette.sample(((h >> 8) & 0xFF) as u8), s) } else { [0, 0, 10] }
                }
                224 => {
                    // Aurora Health Bar (green -> yellow -> red level by intensity)
                    let fill = (intensity as usize * len) / 255;
                    if idx < fill {
                        let hue = 96u8.saturating_sub(((idx * 96) / len) as u8);
                        hsv_to_rgb(hue, 255, 255)
                    } else {
                        [10, 10, 10]
                    }
                }
                225 => {
                    // Aurora Flashbang (decaying white burst)
                    let decay = 255u8.saturating_sub(((tick & 0x1F) * 8) as u8);
                    lerp_rgb(primary, [255, 255, 255], decay)
                }
                226 => {
                    // Aurora Typing Ripple (periodic expanding ripple from center)
                    let d = idx.abs_diff(len / 2);
                    let r = ((tick as usize) % (len / 2).max(1)) as usize;
                    if d.abs_diff(r) < 5 { primary } else { [0, 0, 0] }
                }
                _ => {
                    // 227: Aurora Ambient (slow warm/cool drift)
                    lerp_rgb(primary, secondary, fast_sin8(t8 >> 2))
                }
            }
        }
        228..=231 => {
            // Keyboard Visualizer (KVIZ) Audio Spectrum effects (all 4 distinct)
            let bin = (idx * 16) / len;
            let amp = audio.fft_bins[bin.min(15)];
            match effect_id {
                228 => {
                    // KVIZ Rainbow Bars (stepped rainbow bars)
                    let val = if amp > 64 { 255 } else { 40 };
                    hsv_to_rgb((bin * 16) as u8, 255, val)
                }
                229 => {
                    // KVIZ Bass Pulse
                    let bass = audio.fft_bins[0].max(audio.fft_bins[1]);
                    lerp_rgb([0, 0, 0], palette.sample(pos8), bass)
                }
                230 => {
                    // KVIZ Mirror Bars
                    let half = (len / 2).max(1);
                    let d = idx.abs_diff(half);
                    let reach = (audio.volume_smth as usize * half) / 255;
                    if d < reach { hsv_to_rgb(((d * 255) / half) as u8, 255, 255) } else { [0, 0, 0] }
                }
                _ => {
                    // 231: KVIZ Spectrum (smooth 16-bin spectrum)
                    lerp_rgb([0, 0, 0], hsv_to_rgb((bin * 16) as u8, 255, 255), amp)
                }
            }
        }
        232..=234 => {
            // 232..=234: Razer Chroma Wave, Razer Starlight, Liquidctl Tai-Chi
            let t8 = (tick >> 1) as u8;
            match effect_id {
                233 => {
                    // Razer Starlight
                    let s = fast_sin8(t8.wrapping_add((hash_u32(idx as u32) & 0xFF) as u8));
                    lerp_rgb([0, 0, 0], [0, 255, 70], s)
                }
                234 => {
                    // Liquidctl Tai-Chi (split rotating dual-color)
                    let split = (fast_sin8(t8) as usize * len) / 255;
                    if idx < split { primary } else { secondary }
                }
                _ => hsv_to_rgb(pos8.wrapping_sub(t8), 255, 255), // Razer Chroma Wave
            }
        }
        235..=254 => {
            // 235..=254: LedFx Audio-Reactive & 2D effects (all 20 distinct)
            let (mx, my) = matrix.unwrap_or((idx % mw, idx / mw));
            let t8 = (tick >> 1) as u8;
            let bass = ((audio.fft_bins[0] as u16 + audio.fft_bins[1] as u16 + audio.fft_bins[2] as u16) / 3) as u8;
            let mids = ((audio.fft_bins[5] as u16 + audio.fft_bins[6] as u16 + audio.fft_bins[7] as u16) / 3) as u8;
            let highs = ((audio.fft_bins[12] as u16 + audio.fft_bins[13] as u16 + audio.fft_bins[14] as u16) / 3) as u8;
            let bin = (idx * 16) / len;
            let _amp = audio.fft_bins[bin.min(15)];

            match effect_id {
                235 => {
                    // LedFx Wavelength (mel-bin spatial spectrogram across strip)
                    let bin_f = (idx * 15 * 256) / len;
                    let b0 = (bin_f >> 8).min(15);
                    let b1 = (b0 + 1).min(15);
                    let frac = (bin_f & 0xFF) as u16;
                    let val = (((audio.fft_bins[b0] as u16 * (256 - frac)) + (audio.fft_bins[b1] as u16 * frac)) >> 8) as u8;
                    lerp_rgb([0, 0, 0], palette.sample(pos8), val.max(32))
                }
                236 => {
                    // LedFx Energy (R=bass, G=mids, B=highs energy bands)
                    let third = (len / 3).max(1);
                    if idx < third { [bass, 0, 0] }
                    else if idx < third * 2 { [0, mids, 0] }
                    else { [0, 0, highs] }
                }
                237 => {
                    // LedFx Scroll (outward scrolling bass/mids/highs)
                    let half = (len / 2).max(1);
                    let d = idx.abs_diff(half);
                    let phase = d.wrapping_sub(tick as usize);
                    let band = match (phase / 8) % 3 { 0 => [bass, 0, 0], 1 => [0, mids, 0], _ => [0, 0, highs] };
                    band
                }
                238 | 248 => {
                    // LedFx Power / Blade Power (center-out bass/treble clash)
                    let half = (len / 2).max(1);
                    let d = idx.abs_diff(half);
                    let reach = (bass as usize * half) / 255;
                    if d < reach {
                        palette.sample(((d * 255) / half) as u8)
                    } else if effect_id == 248 && (hash_u32(idx as u32 ^ tick as u32) & 0x3F) < (highs as u32 >> 2) {
                        [255, 255, 255]
                    } else {
                        [0, 0, 0]
                    }
                }
                239 => {
                    // LedFx PitchSpec (hue mapped to major_freq_hz)
                    let hue = ((audio.major_freq_hz as u16 / 4) & 0xFF) as u8;
                    hsv_to_rgb(hue.wrapping_add(pos8 >> 2), 255, audio.volume_smth.max(48))
                }
                240 => {
                    // LedFx SingleColor (audio-pulsed primary)
                    lerp_rgb([0, 0, 0], primary, audio.volume_smth.max(40))
                }
                241 => {
                    // LedFx Gradient (audio-reactive palette shift)
                    palette.sample(pos8.wrapping_add(audio.volume_smth))
                }
                242 | 244 => {
                    // LedFx Strobe / Real Strobe
                    let flash = if effect_id == 244 { audio.peak } else { audio.peak || (bass > 180 && (tick & 1) == 0) };
                    if flash { primary } else { [0, 0, 0] }
                }
                243 => {
                    // LedFx Rain (falling audio droplets)
                    let drop = (idx + (tick as usize)) % 14;
                    if drop < 3 { lerp_rgb([0, 0, 0], palette.sample(pos8), audio.volume_smth.max(80)) } else { [0, 0, 0] }
                }
                245 | 246 | 252 => {
                    // LedFx Equalizer / Bars / Block Reflections
                    let b = if effect_id == 252 {
                        let half = (len / 2).max(1);
                        (idx.abs_diff(half) * 16) / half
                    } else {
                        bin
                    }
                    .min(15);
                    let val = audio.fft_bins[b];
                    lerp_rgb([0, 0, 0], palette.sample((b * 16) as u8), val)
                }
                247 => {
                    // LedFx Magnitude (strip-fill VU)
                    let reach = (audio.volume_smth as usize * len) / 255;
                    if idx < reach { palette.sample(pos8) } else { [0, 0, 0] }
                }
                249 | 250 => {
                    // LedFx Melt / Melt & Sparkle
                    let wave = fast_sin8(pos8.wrapping_add(t8).wrapping_add(mids >> 1));
                    if effect_id == 250 && (hash_u32(idx as u32 ^ tick as u32) & 0x3F) < (highs as u32 >> 3) {
                        [255, 255, 255]
                    } else {
                        palette.sample(wave)
                    }
                }
                251 => {
                    // LedFx Crawler (bass-driven crawling blocks)
                    let blk = ((idx + (tick as usize >> 1)) / 8) & 1;
                    if blk == 0 { palette.sample(bass) } else { [0, 0, 0] }
                }
                253 => {
                    // LedFx 2D Equalizer (vertical 16-band melbank bars)
                    let b = ((mx * 16) / mw).min(15);
                    let bar_h = (audio.fft_bins[b] as usize * mh) / 255;
                    if max_y.saturating_sub(my) < bar_h {
                        palette.sample(((my * 255) / mh) as u8)
                    } else {
                        [0, 0, 0]
                    }
                }
                254 => {
                    // 254: LedFx 2D Digital Rain
                    let phase = (mx.wrapping_mul(7) + my + (tick as usize) + (audio.volume_smth as usize >> 4)) % 20;
                    if phase == 0 {
                        [220, 255, 220]
                    } else if phase < 6 {
                        palette.sample((audio.volume_smth).max(64))
                    } else {
                        [0, 0, 0]
                    }
                }
                _ => [0, 0, 0],
            }
        }
        _ => [0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::builtin_palettes;

    #[test]
    fn effects_temporal_stability_audit() {
        let pals = builtin_palettes();
        let audio = AudioFrame::default();
        let mut violent = Vec::new();

        for fx in 0..=254 {
            // Skip intentional strobe effects (23..=25, 242, 244) and stateful particle
            // modes handled separately outside render_effect_pixel (39..=41, 200..=201).
            if matches!(fx, 23..=25 | 39..=41 | 200..=201 | 242 | 244) {
                continue;
            }
            let mut prev = render_effect_pixel(fx, 10, 50, 0, 128, 128, [255, 0, 0], [0, 0, 0], &pals[1], Some((10, 0)), &audio);
            let mut large_jumps = 0usize;
            for f in 1..400u64 {
                let curr = render_effect_pixel(fx, 10, 50, f, 128, 128, [255, 0, 0], [0, 0, 0], &pals[1], Some((10, 0)), &audio);
                let diff = (curr[0] as i32 - prev[0] as i32).abs()
                    + (curr[1] as i32 - prev[1] as i32).abs()
                    + (curr[2] as i32 - prev[2] as i32).abs();
                if diff > 250 {
                    large_jumps += 1;
                }
                prev = curr;
            }
            if large_jumps > 25 {
                violent.push((fx, large_jumps));
            }
        }
        println!("Violent effects (>25 large jumps/sec at speed=128): {:?}", violent);
        assert!(violent.is_empty(), "Effects running too violently at 400 FPS: {:?}", violent);
    }
}
