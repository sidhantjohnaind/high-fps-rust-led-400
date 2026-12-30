use std::cell::RefCell;
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

thread_local! {
    static TEXT_CHARS_CACHE: RefCell<(String, Vec<char>)> = const { RefCell::new((String::new(), Vec::new())) };
}

/// Compact 5x7 column-major bitmap glyphs for printable ASCII characters.
fn builtin_glyph(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        'A' => [0x7E, 0x09, 0x09, 0x09, 0x7E],
        'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        'F' => [0x7F, 0x09, 0x09, 0x09, 0x01],
        'G' => [0x3E, 0x41, 0x49, 0x49, 0x7A],
        'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        'J' => [0x20, 0x40, 0x41, 0x3F, 0x01],
        'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        'L' => [0x7F, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7F, 0x02, 0x0C, 0x02, 0x7F],
        'N' => [0x7F, 0x04, 0x08, 0x10, 0x7F],
        'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        'P' => [0x7F, 0x09, 0x09, 0x09, 0x06],
        'Q' => [0x3E, 0x41, 0x51, 0x21, 0x5E],
        'R' => [0x7F, 0x09, 0x19, 0x29, 0x46],
        'S' => [0x46, 0x49, 0x49, 0x49, 0x31],
        'T' => [0x01, 0x01, 0x7F, 0x01, 0x01],
        'U' => [0x3F, 0x40, 0x40, 0x40, 0x3F],
        'V' => [0x1F, 0x20, 0x40, 0x20, 0x1F],
        'W' => [0x3F, 0x40, 0x38, 0x40, 0x3F],
        'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        'Y' => [0x07, 0x08, 0x70, 0x08, 0x07],
        'Z' => [0x61, 0x51, 0x49, 0x45, 0x43],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7F, 0x40, 0x00],
        '2' => [0x42, 0x61, 0x51, 0x49, 0x46],
        '3' => [0x21, 0x41, 0x45, 0x4B, 0x31],
        '4' => [0x18, 0x14, 0x12, 0x7F, 0x10],
        '5' => [0x27, 0x45, 0x45, 0x45, 0x39],
        '6' => [0x3C, 0x4A, 0x49, 0x49, 0x30],
        '7' => [0x01, 0x71, 0x09, 0x05, 0x03],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x29, 0x1E],
        '!' => [0x00, 0x00, 0x5F, 0x00, 0x00],
        '-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        ':' => [0x00, 0x36, 0x36, 0x00, 0x00],
        '.' => [0x00, 0x60, 0x60, 0x00, 0x00],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextMediaState {
    pub text: String,
    pub custom_font: BTreeMap<char, [u8; 5]>,
    pub gif: GifAnimation,
}

impl Default for TextMediaState {
    fn default() -> Self {
        Self {
            text: "HFRL400".into(),
            custom_font: BTreeMap::new(),
            gif: GifAnimation::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GifAnimation {
    pub width: usize,
    pub height: usize,
    pub frame_delay_ms: u32,
    pub frames: Vec<Vec<[u8; 3]>>,
}

impl Default for GifAnimation {
    fn default() -> Self {
        // Default 8x8 animated PixelForge checkerboard/heart frame pair
        let mut f0 = vec![[0, 0, 0]; 64];
        let mut f1 = vec![[0, 0, 0]; 64];
        for y in 0..8 {
            for x in 0..8 {
                if (x + y) % 2 == 0 {
                    f0[y * 8 + x] = [0, 140, 255];
                    f1[y * 8 + x] = [255, 0, 128];
                }
            }
        }
        Self {
            width: 8,
            height: 8,
            frame_delay_ms: 250,
            frames: vec![f0, f1],
        }
    }
}

impl TextMediaState {
    pub fn render_text_pixel_cached(
        &self,
        chars: &[char],
        mx: usize,
        my: usize,
        frame_idx: u64,
        speed: u8,
        fg: [u8; 3],
        bg: [u8; 3],
    ) -> [u8; 3] {
        if chars.is_empty() || my >= 7 {
            return bg;
        }
        let scroll = ((frame_idx.saturating_mul(speed.max(1) as u64)) >> 7) as usize;
        let total_cols = chars.len().saturating_mul(6);
        let col_pos = mx.saturating_add(scroll) % total_cols.max(1);
        let col_in_char = col_pos % 6;
        if col_in_char == 5 {
            return bg;
        }
        let char_idx = col_pos / 6;
        if let Some(&ch) = chars.get(char_idx) {
            let glyph = self
                .custom_font
                .get(&ch)
                .copied()
                .unwrap_or_else(|| builtin_glyph(ch));
            if (glyph[col_in_char] >> my) & 1 == 1 {
                return fg;
            }
        }
        bg
    }

    pub fn render_text_pixel(
        &self,
        mx: usize,
        my: usize,
        frame_idx: u64,
        speed: u8,
        fg: [u8; 3],
        bg: [u8; 3],
    ) -> [u8; 3] {
        if self.text.is_empty() || my >= 7 {
            return bg;
        }
        let scroll = ((frame_idx.saturating_mul(speed.max(1) as u64)) >> 7) as usize;
        let (col_in_char, ch_opt) = if self.text.is_ascii() {
            let total_cols = self.text.len().saturating_mul(6);
            let col_pos = mx.saturating_add(scroll) % total_cols.max(1);
            let col_in_char = col_pos % 6;
            if col_in_char == 5 {
                return bg;
            }
            let char_idx = col_pos / 6;
            (col_in_char, self.text.as_bytes().get(char_idx).map(|&b| b as char))
        } else {
            let mut res = None;
            TEXT_CHARS_CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                if cache.0 != self.text {
                    cache.0.clear();
                    cache.0.push_str(&self.text);
                    cache.1.clear();
                    cache.1.extend(self.text.chars());
                }
                let total_cols = cache.1.len().saturating_mul(6);
                let col_pos = mx.saturating_add(scroll) % total_cols.max(1);
                let col_in_char = col_pos % 6;
                if col_in_char != 5 {
                    let char_idx = col_pos / 6;
                    res = Some((col_in_char, cache.1.get(char_idx).copied()));
                }
            });
            match res {
                Some(v) => v,
                None => return bg,
            }
        };
        if let Some(ch) = ch_opt {
            let glyph = self
                .custom_font
                .get(&ch)
                .copied()
                .unwrap_or_else(|| builtin_glyph(ch));
            if (glyph[col_in_char] >> my) & 1 == 1 {
                return fg;
            }
        }
        bg
    }

    pub fn render_gif_pixel(&self, mx: usize, my: usize, frame_idx: u64) -> [u8; 3] {
        self.render_gif_pixel_at_fps(mx, my, frame_idx, 400)
    }

    pub fn render_gif_pixel_at_fps(
        &self,
        mx: usize,
        my: usize,
        frame_idx: u64,
        fps: u32,
    ) -> [u8; 3] {
        if self.gif.frames.is_empty() || self.gif.width == 0 || self.gif.height == 0 {
            return [0, 0, 0];
        }
        let frames_per_gif = ((self.gif.frame_delay_ms.max(10) as u64)
            .saturating_mul(fps.max(1) as u64)
            / 1000)
            .max(1);
        let g_idx = ((frame_idx / frames_per_gif) as usize) % self.gif.frames.len();
        let gx = mx % self.gif.width;
        let gy = my % self.gif.height;
        let Some(idx) = gy.checked_mul(self.gif.width).and_then(|r| r.checked_add(gx)) else {
            return [0, 0, 0];
        };
        self.gif.frames[g_idx]
            .get(idx)
            .copied()
            .unwrap_or([0, 0, 0])
    }
}
