use serde::{Deserialize, Serialize};

pub const CHANNELS_TOTAL: usize = 44; // 2 Picos x 22 channels
pub const LEDS_PER_CHANNEL: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Matrix2DConfig {
    pub enabled: bool,
    pub width: usize,
    pub height: usize,
    pub serpentine: bool,
}

impl Default for Matrix2DConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 50,
            height: 44,
            serpentine: true,
        }
    }
}

impl Matrix2DConfig {
    #[inline]
    pub fn xy_to_index(&self, x: usize, y: usize) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let col = if self.serpentine && (y % 2 == 1) {
            self.width - 1 - x
        } else {
            x
        };
        Some(y * self.width + col)
    }

    #[inline]
    pub fn index_to_xy(&self, idx: usize) -> (usize, usize) {
        let w = self.width.max(1);
        let y = idx / w;
        let rem = idx % w;
        let x = if self.serpentine && (y % 2 == 1) {
            w - 1 - rem
        } else {
            rem
        };
        (x, y)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LedMap {
    /// Global null pixels to skip at the start (if uniform)
    pub skip_first: usize,
    /// Per-channel null-pixel skip (e.g. 1 for a 20m run on channel 5, 0 for others)
    pub per_channel_skip: Vec<usize>,
    /// Optional explicit logical -> physical index map (`ledmap.json`)
    pub map: Vec<usize>,
    /// Optional parallel clone indices: `clones[logical_idx]` mirrors `logical_idx`
    /// onto additional physical LEDs in the same frame (used by Parallel chains).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clones: Vec<Vec<usize>>,
    /// Optional per-channel LED counts used by null-pixel skipping when pins differ from 50 LEDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_lengths: Vec<usize>,
    /// Reverse entire strip if true
    pub reverse: bool,
    pub matrix_2d: Matrix2DConfig,
}

impl LedMap {
    #[inline]
    pub fn resolve(&self, logical_idx: usize, total_physical: usize) -> Option<usize> {
        let base = if !self.map.is_empty() {
            *self.map.get(logical_idx)?
        } else if self.reverse {
            total_physical.checked_sub(1 + logical_idx)?
        } else {
            logical_idx
        };

        // Fast path: when no null-pixel skip is configured, allow arbitrary pin lengths (up to 400+/pin)
        if self.skip_first == 0 && self.per_channel_skip.is_empty() {
            return if base < total_physical { Some(base) } else { None };
        }

        let (ch, ch_start, in_ch, ch_len) = if !self.channel_lengths.is_empty() {
            let mut cursor = 0usize;
            let mut found = None;
            for (ci, &cl) in self.channel_lengths.iter().enumerate() {
                if base < cursor + cl {
                    found = Some((ci, cursor, base - cursor, cl));
                    break;
                }
                cursor += cl;
            }
            match found {
                Some(v) => v,
                None => return None,
            }
        } else {
            let ch = base / LEDS_PER_CHANNEL;
            (ch, ch * LEDS_PER_CHANNEL, base % LEDS_PER_CHANNEL, LEDS_PER_CHANNEL)
        };
        let ch_skip = self
            .per_channel_skip
            .get(ch)
            .copied()
            .unwrap_or(self.skip_first);

        let shifted_in_ch = in_ch + ch_skip;
        if shifted_in_ch >= ch_len {
            return None;
        }

        let phys = ch_start + shifted_in_ch;
        if phys < total_physical {
            Some(phys)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_channel_skip_does_not_shift_other_channels() {
        let mut map = LedMap::default();
        map.per_channel_skip = vec![0, 1, 0]; // Only channel 1 has a null pixel
        assert_eq!(map.resolve(0, 2200), Some(0));
        assert_eq!(map.resolve(50, 2200), Some(51)); // Ch 1 pixel 0 -> 51 (50 is null)
        assert_eq!(map.resolve(99, 2200), None);     // Ch 1 pixel 49 clipped at ch boundary
        assert_eq!(map.resolve(100, 2200), Some(100)); // Ch 2 unaffected!
    }

    #[test]
    fn matrix_2d_serpentine_roundtrip() {
        let m = Matrix2DConfig {
            enabled: true,
            width: 10,
            height: 4,
            serpentine: true,
        };
        assert_eq!(m.xy_to_index(0, 1), Some(19));
        assert_eq!(m.index_to_xy(19), (0, 1));
    }

    #[test]
    fn variable_channel_lengths_preserve_leds_past_50_with_skip() {
        let mut map = LedMap::default();
        map.channel_lengths = vec![150, 100];
        map.per_channel_skip = vec![1, 0];
        assert_eq!(map.resolve(0, 250), Some(1));
        assert_eq!(map.resolve(75, 250), Some(76));
        assert_eq!(map.resolve(149, 250), None); // clipped at pin 0 boundary (150), not 50!
        assert_eq!(map.resolve(150, 250), Some(150)); // pin 1 unaffected
    }
}
