use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Serializes synchronous read-modify-write updates to `EngineConfig` / `data/cfg.json`
/// across HTTP handlers, discovery, and the automation tick (never held across `.await`).
pub fn cfg_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn playlist_revisions() -> &'static Mutex<BTreeMap<u8, u64>> {
    static REVS: OnceLock<Mutex<BTreeMap<u8, u64>>> = OnceLock::new();
    REVS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Bumps the in-memory revision counter for a playlist so `AutomationRuntime`
/// resets `playlist_last_id`, entry index, elapsed timer, and repeat count when
/// a playlist is edited, emptied, deleted, or restarted.
pub fn bump_playlist_revision(pl_id: u8) {
    let mut revs = playlist_revisions().lock().unwrap_or_else(|e| e.into_inner());
    let entry = revs.entry(pl_id).or_insert(0);
    *entry = entry.wrapping_add(1);
}

pub fn playlist_revision(pl_id: u8) -> u64 {
    let revs = playlist_revisions().lock().unwrap_or_else(|e| e.into_inner());
    revs.get(&pl_id).copied().unwrap_or(0)
}

use crate::color::{BlendMode, ColorOrder, Palette, TransitionStyle};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SegmentConfig {
    pub id: usize,
    #[serde(default)]
    pub name: String,
    pub start: usize,
    pub len: usize,
    pub offset: usize,
    pub grouping: usize,
    pub spacing: usize,
    pub reverse: bool,
    pub mirror: bool,
    pub on: bool,
    pub bri: u8,
    pub col: [[u8; 3]; 2],
    pub fx: usize,
    pub sx: u8,
    pub ix: u8,
    pub pal: usize,
    pub blend: BlendMode,
    #[serde(default)]
    pub locked: bool,
}

impl Default for SegmentConfig {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            start: 0,
            len: 2200,
            offset: 0,
            grouping: 1,
            spacing: 0,
            reverse: false,
            mirror: false,
            on: true,
            bri: 127,
            col: [[0, 140, 255], [0, 0, 0]],
            fx: 0,
            sx: 128,
            ix: 128,
            pal: 0,
            blend: BlendMode::Replace,
            locked: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChainPinDef {
    pub ch: usize,
    pub cnt: usize,
    #[serde(default)]
    pub skip: usize,
    #[serde(default)]
    pub rev: bool,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChainDef {
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default = "default_chain_mode")]
    pub mode: String,
    #[serde(default)]
    pub shift: usize,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub pins: Vec<ChainPinDef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChainGroupDef {
    pub name: String,
    #[serde(default = "default_chain_mode")]
    pub mode: String, // "series" | "parallel" | "2d"
    #[serde(default)]
    pub shift: usize,
    #[serde(default)]
    pub serpentine: bool,
}

fn default_chain_mode() -> String {
    "series".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NightlightConfig {
    pub on: bool,
    pub dur_mins: u16,
    pub target_bri: u8,
    pub fade: bool,
    pub started_epoch_ms: u64,
    #[serde(default)]
    pub start_bri: Option<u8>,
}

impl Default for NightlightConfig {
    fn default() -> Self {
        Self {
            on: false,
            dur_mins: 60,
            target_bri: 0,
            fade: true,
            started_epoch_ms: 0,
            start_bri: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub id: u8,
    pub name: String,
    pub bri: u8,
    pub segments: Vec<SegmentConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub preset_id: u8,
    pub dur_ds: u16, // deciseconds
    pub transition_ds: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Playlist {
    pub id: u8,
    pub name: String,
    pub entries: Vec<PlaylistEntry>,
    pub repeat: u16, // 0 = infinite
    /// `None` = global playlist (all unpinned segments); `Some(idx)` = only `cfg.segments[idx]`.
    #[serde(default)]
    pub target_seg: Option<usize>,
    /// Seconds to pause between global steps so local per-segment playlists can run.
    #[serde(default)]
    pub gap_secs: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScheduleTrigger {
    #[default]
    Clock,
    Sunrise,
    Sunset,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleRule {
    pub enabled: bool,
    pub hour: u8,
    pub minute: u8,
    pub preset_id: u8,
    pub days_mask: u8,
    #[serde(default)]
    pub trigger: ScheduleTrigger,
    #[serde(default)]
    pub offset_mins: i16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputConfig {
    pub name: String,
    pub addr: String,
    pub led_count: usize,
    #[serde(default)]
    pub pins: usize,
    #[serde(default)]
    pub leds_per_pin: usize,
    #[serde(default)]
    pub pin_lengths: Vec<u16>,
    pub color_order: ColorOrder,
    pub abl_max_ma: u32,
    pub ma_per_channel: u32,
    #[serde(default)]
    pub psu_group: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EngineConfig {
    pub on: bool,
    pub bri: u8,
    #[serde(default = "default_target_fps")]
    pub target_fps: u32,
    #[serde(default = "default_max_fps")]
    pub max_fps: u32,
    #[serde(default)]
    pub auto_fps: bool,
    pub transition_ms: u16,
    #[serde(skip)]
    pub transition_override_ms: Option<u16>,
    pub transition_style: TransitionStyle,
    pub boot_preset: u8,
    #[serde(default = "default_tz_mins")]
    pub tz_offset_mins: i16,
    #[serde(default = "default_lat")]
    pub latitude: f32,
    #[serde(default = "default_lon")]
    pub longitude: f32,
    pub segments: Vec<SegmentConfig>,
    pub custom_palettes: Vec<Palette>,
    pub nightlight: NightlightConfig,
    pub outputs: Vec<OutputConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<ChainDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain_groups: Vec<ChainGroupDef>,
    #[serde(default)]
    pub psu_limits_ma: BTreeMap<u8, u32>,
    pub sync_send: bool,
    pub sync_recv: bool,
    #[serde(default = "default_true")]
    pub stop_udp_when_off: bool,
    #[serde(default)]
    pub hold_last_state: bool,
    #[serde(default = "default_true")]
    pub auto_discover: bool,
    #[serde(default = "default_true")]
    pub solar_auto_daily: bool,
    pub mqtt_broker: Option<String>,
    pub mqtt_topic: String,
}

impl Clone for EngineConfig {
    fn clone(&self) -> Self {
        Self {
            on: self.on,
            bri: self.bri,
            target_fps: self.target_fps,
            max_fps: self.max_fps,
            auto_fps: self.auto_fps,
            transition_ms: self.transition_ms,
            // Never leak a one-shot playlist transition override across non-playlist clones.
            transition_override_ms: None,
            transition_style: self.transition_style,
            boot_preset: self.boot_preset,
            tz_offset_mins: self.tz_offset_mins,
            latitude: self.latitude,
            longitude: self.longitude,
            segments: self.segments.clone(),
            custom_palettes: self.custom_palettes.clone(),
            nightlight: self.nightlight.clone(),
            outputs: self.outputs.clone(),
            chains: self.chains.clone(),
            chain_groups: self.chain_groups.clone(),
            psu_limits_ma: self.psu_limits_ma.clone(),
            sync_send: self.sync_send,
            sync_recv: self.sync_recv,
            stop_udp_when_off: self.stop_udp_when_off,
            hold_last_state: self.hold_last_state,
            auto_discover: self.auto_discover,
            solar_auto_daily: self.solar_auto_daily,
            mqtt_broker: self.mqtt_broker.clone(),
            mqtt_topic: self.mqtt_topic.clone(),
        }
    }
}

fn default_target_fps() -> u32 { 400 }
fn default_max_fps() -> u32 { 400 }
fn default_true() -> bool { true }
fn default_tz_mins() -> i16 { 0 } // UTC (set local offset in UI or cfg.json, e.g. IST = 330)
fn default_lat() -> f32 { 0.0 }
fn default_lon() -> f32 { 0.0 }

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            on: true,
            bri: 127,
            target_fps: default_target_fps(),
            max_fps: default_max_fps(),
            auto_fps: false,
            transition_ms: 700,
            transition_override_ms: None,
            transition_style: TransitionStyle::Crossfade,
            boot_preset: 0,
            tz_offset_mins: default_tz_mins(),
            latitude: default_lat(),
            longitude: default_lon(),
            segments: vec![SegmentConfig::default()],
            custom_palettes: Vec::new(),
            nightlight: NightlightConfig::default(),
            outputs: Vec::new(),
            chains: Vec::new(),
            chain_groups: Vec::new(),
            psu_limits_ma: BTreeMap::new(),
            sync_send: false,
            sync_recv: false,
            stop_udp_when_off: true,
            hold_last_state: false,
            auto_discover: true,
            solar_auto_daily: true,
            mqtt_broker: None,
            mqtt_topic: "hfrl400/leds".into(),
        }
    }
}

impl EngineConfig {
    /// Compute the maximum safe target FPS from configured chain pin lengths (or segment fallback),
    /// W5500 SPI throughput budget (~1.8 MB/s DDP payload per Pico), and the user's `max_fps` cap.
    pub fn calc_auto_max_fps(&self) -> Option<u32> {
        let max_pico_leds = self
            .outputs
            .iter()
            .map(|o| o.led_count)
            .max()
            .unwrap_or(0);
        let max_chain_pin = self
            .chains
            .iter()
            .flat_map(|c| c.pins.iter())
            .map(|p| p.cnt.saturating_add(p.skip))
            .filter(|&n| n > 0)
            .max();
        let max_out_pin = self
            .outputs
            .iter()
            .filter_map(|o| {
                if o.pin_lengths.is_empty() {
                    (o.leds_per_pin > 0).then_some(o.leds_per_pin)
                } else {
                    o.pin_lengths
                        .iter()
                        .copied()
                        .map(|n| n as usize)
                        .filter(|&n| n > 0)
                        .max()
                }
            })
            .max();
        let max_pin_leds = match (max_chain_pin, max_out_pin) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let max_leds = match max_pin_leds {
            Some(n) => n,
            None => {
                let seg_max = self
                    .segments
                    .iter()
                    .map(|s| s.len)
                    .filter(|&n| n > 0)
                    .max();
                match seg_max {
                    Some(n) if n <= 4000 => n,
                    Some(n) if max_pico_leds > 0 => n.min(max_pico_leds),
                    Some(n) => n.min(4000),
                    None if max_pico_leds > 0 => max_pico_leds,
                    None => return None,
                }
            }
        };
        let wire_fps = (1_000_000.0 / (max_leds as f64 * 30.72 + 320.0)).floor() as u64;
        let spi_fps = if max_pico_leds > 0 {
            1_800_000u64 / (max_pico_leds as u64).saturating_mul(3).max(1)
        } else {
            1000
        };
        let max_cap = self.max_fps.clamp(10, 1000) as u64;
        Some(wire_fps.min(spi_fps).min(max_cap).max(10) as u32)
    }

    /// Recompute `target_fps` when `auto_fps` is enabled. Returns `true` if `target_fps` changed.
    pub fn apply_auto_fps(&mut self) -> bool {
        if !self.auto_fps {
            return false;
        }
        if let Some(fps) = self.calc_auto_max_fps() {
            if self.target_fps != fps {
                self.target_fps = fps;
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationStore {
    pub presets: BTreeMap<u8, Preset>,
    pub playlists: BTreeMap<u8, Playlist>,
    pub active_playlist: Option<u8>,
    /// Per-segment active playlists: `seg_idx -> playlist_id`.
    #[serde(default)]
    pub segment_playlists: BTreeMap<usize, u8>,
    /// When true and a global playlist is active, global overrides & pauses per-segment playlists until stopped.
    #[serde(default = "default_true")]
    pub global_overrides_segments: bool,
    #[serde(default)]
    pub random_cycle_secs: u16,
    pub schedules: Vec<ScheduleRule>,
}

impl Default for AutomationStore {
    fn default() -> Self {
        let mut presets = BTreeMap::new();
        let seed: &[(u8, &str, u8, usize, usize, [u8; 3], [u8; 3])] = &[
            (1,  "OpenRGB Rainbow Wheel",    180, 206, 1,  [255, 0, 0],   [0, 0, 0]),
            (2,  "OpenRGB Hypnotoad",        180, 209, 1,  [0, 255, 255], [0, 0, 0]),
            (3,  "Artemis Aurora Borealis",  160, 221, 5,  [0, 255, 128], [140, 0, 255]),
            (4,  "Aurora CS2 Health Bar",    180, 224, 0,  [0, 255, 0],   [255, 0, 0]),
            (5,  "KVIZ Audio Spectrum",      200, 228, 1,  [0, 200, 255], [0, 0, 0]),
            (6,  "Razer Chroma Wave",        180, 232, 1,  [0, 255, 70],  [0, 0, 0]),
            (7,  "Hyperion Warm Ambilight",  150, 0,   6,  [255, 140, 40],[0, 0, 0]),
            (8,  "Liquidctl Tai-Chi",        170, 234, 7,  [0, 200, 255], [255, 0, 128]),
            (9,  "Fire 2012",                190, 32,  2,  [255, 80, 0],  [0, 0, 0]),
            (10, "Pacifica Ocean",           160, 51,  3,  [0, 140, 255], [0, 0, 40]),
            (11, "Cyber Strobe",             140, 24,  7,  [255, 0, 128], [0, 255, 255]),
            (12, "2D Matrix Rain",           180, 42,  4,  [0, 255, 80],  [0, 10, 0]),
            (13, "LedFx Wavelength",         200, 235, 1,  [0, 180, 255], [255, 0, 128]),
            (14, "LedFx Blade Power",        200, 248, 2,  [255, 40, 0],  [0, 0, 0]),
            (15, "LedFx Melbank Bars",       200, 245, 5,  [0, 255, 128], [0, 0, 0]),
            (16, "LedFx 2D Equalizer",       200, 253, 7,  [255, 0, 128], [0, 255, 255]),
        ];
        for &(id, name, bri, fx, pal, c0, c1) in seed {
            presets.insert(
                id,
                Preset {
                    id,
                    name: name.into(),
                    bri,
                    segments: vec![SegmentConfig {
                        fx,
                        pal,
                        col: [c0, c1],
                        ..Default::default()
                    }],
                },
            );
        }
        Self {
            presets,
            playlists: BTreeMap::new(),
            active_playlist: None,
            segment_playlists: BTreeMap::new(),
            global_overrides_segments: true,
            random_cycle_secs: 0,
            schedules: Vec::new(),
        }
    }
}

/// Crash-safe atomic JSON write: write to `.tmp`, `sync_all()`, `rename()`, then `fsync` parent dir.
pub fn save_atomic<T: Serialize>(path: &Path, val: &T) -> std::io::Result<()> {
    let parent_nonempty = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent_nonempty {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    let data = serde_json::to_vec_pretty(val)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(&data)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    let dir_to_sync = parent_nonempty.unwrap_or_else(|| Path::new("."));
    if let Ok(dir) = File::open(dir_to_sync) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            eprintln!("Failed to read {}: {}; using defaults", path.display(), e);
            return T::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            let corrupt_path = format!("{}.corrupt", path.display());
            eprintln!(
                "Corrupt JSON in {}: {}; preserving as {} and using defaults",
                path.display(),
                e,
                corrupt_path
            );
            if let Err(re) = fs::rename(path, &corrupt_path) {
                if let Err(ce) = fs::copy(path, &corrupt_path) {
                    eprintln!(
                        "Failed to preserve corrupt file {}: rename={}, copy={}",
                        path.display(),
                        re,
                        ce
                    );
                }
            }
            T::default()
        }
    }
}

#[derive(Default)]
pub struct AutomationRuntime {
    pub playlist_entry_idx: usize,
    pub playlist_repeat_count: u16,
    pub playlist_last_id: Option<u8>,
    pub playlist_last_rev: u64,
    pub playlist_elapsed_ms: u64,
    pub global_in_gap: bool,
    /// Per-segment playlist state: `seg_idx -> (entry_idx, elapsed_ms, active_playlist_id, repeat_count, in_gap)`.
    pub seg_playlist_state: BTreeMap<usize, (usize, u64, u8, u16, bool)>,
    pub seg_playlist_rev: BTreeMap<usize, u64>,
    pub random_elapsed_ms: u64,
    pub random_rng: u32,
    pub last_random_id: Option<u8>,
    pub nightlight_start_bri: Option<u8>,
    pub nightlight_elapsed_ms: u64,
    pub nightlight_last_started_ms: u64,
    pub last_schedule_minute: Option<(u8, u8)>,
    pub last_schedule_fired: bool,
}

impl AutomationRuntime {
    pub fn reset_playlist(&mut self, pl_id: u8) {
        if self.playlist_last_id == Some(pl_id) {
            self.playlist_last_id = None;
            self.playlist_last_rev = 0;
            self.playlist_entry_idx = 0;
            self.playlist_repeat_count = 0;
            self.playlist_elapsed_ms = 0;
            self.global_in_gap = false;
        }
        let stale: Vec<usize> = self
            .seg_playlist_state
            .iter()
            .filter_map(|(&seg_idx, st)| (st.2 == pl_id).then_some(seg_idx))
            .collect();
        for seg_idx in stale {
            self.seg_playlist_state.remove(&seg_idx);
            self.seg_playlist_rev.remove(&seg_idx);
        }
    }
}

fn day_of_year_and_dow_from_unix_secs(unix_secs: i64, tz_offset_mins: i16) -> (u16, u8) {
    let secs = unix_secs + (tz_offset_mins as i64) * 60;
    let days = secs.div_euclid(86_400);
    // Howard Hinnant's civil_from_days algorithm (exact leap years, zero dependencies)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy_mar = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy_mar + 2) / 153;
    let d = doy_mar - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    const CUM: [u16; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let doy = (CUM[(m - 1) as usize] + d as u16 + if is_leap && m > 2 { 1 } else { 0 }).clamp(1, 366);
    // 1970-01-01 was Thursday (index 3 if Mon=0..Sun=6)
    let dow = (days + 3).rem_euclid(7) as u8;
    (doy, dow)
}

/// Returns the current local Gregorian day of year (`1..=366`) for the given timezone offset.
pub fn current_day_of_year(tz_offset_mins: i16) -> u16 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    day_of_year_and_dow_from_unix_secs(secs, tz_offset_mins).0
}

/// Returns local day-of-week bitmask (`Mon = 1<<0 .. Sun = 1<<6`).
pub fn current_weekday_bit(tz_offset_mins: i16) -> u8 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    1u8 << day_of_year_and_dow_from_unix_secs(secs, tz_offset_mins).1
}

fn solar_times_mins_opt(
    day_of_year: u16,
    lat: f32,
    lon: f32,
    tz_offset_mins: i16,
) -> Option<(u16, u16)> {
    if !lat.is_finite() || !lon.is_finite() {
        return None;
    }
    let gamma = 2.0 * std::f32::consts::PI * (day_of_year as f32 - 1.0) / 365.0;
    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin();
    let lat_rad = lat.clamp(-89.9, 89.9).to_radians();
    let denom = lat_rad.cos() * decl.cos();
    if !denom.is_finite() || denom.abs() <= 1e-6 {
        return None;
    }
    let raw_cos_ha = (-0.01454 - lat_rad.sin() * decl.sin()) / denom;
    if !raw_cos_ha.is_finite() || raw_cos_ha.abs() > 1.0 {
        return None;
    }
    let ha_deg = (raw_cos_ha as f64).acos().to_degrees() as f32;
    let solar_noon_utc = 720.0 - 4.0 * lon;
    let sunrise_local =
        ((solar_noon_utc - 4.0 * ha_deg + tz_offset_mins as f32).rem_euclid(1440.0) as u16) % 1440;
    let sunset_local =
        ((solar_noon_utc + 4.0 * ha_deg + tz_offset_mins as f32).rem_euclid(1440.0) as u16) % 1440;
    Some((sunrise_local, sunset_local))
}

/// Approximate local sunrise/sunset (hour, minute) in minutes from midnight.
pub fn solar_times_mins(day_of_year: u16, lat: f32, lon: f32, tz_offset_mins: i16) -> (u16, u16) {
    solar_times_mins_opt(day_of_year, lat, lon, tz_offset_mins).unwrap_or((360, 1080))
}

fn apply_preset_look_to_seg(dst: &mut SegmentConfig, src: &SegmentConfig) {
    dst.on = src.on;
    dst.bri = src.bri;
    dst.fx = src.fx;
    dst.pal = src.pal;
    dst.sx = src.sx;
    dst.ix = src.ix;
    dst.col = src.col;
    dst.blend = src.blend;
    dst.reverse = src.reverse;
    dst.mirror = src.mirror;
    dst.grouping = src.grouping;
    dst.spacing = src.spacing;
    dst.offset = src.offset;
}

fn apply_global_preset_scoped(
    cfg: &mut EngineConfig,
    store: &AutomationStore,
    preset: &Preset,
    global_owns_segments: bool,
) {
    if !cfg.nightlight.on {
        cfg.bri = preset.bri;
    }
    if cfg.segments.is_empty() {
        cfg.segments = preset.segments.clone();
        return;
    }
    for (idx, dst) in cfg.segments.iter_mut().enumerate() {
        if !global_owns_segments && store.segment_playlists.contains_key(&idx) {
            continue; // Conflict rule: per-segment playlist owns this segment
        }
        if let Some(src) = preset.segments.get(idx).or_else(|| preset.segments.first()) {
            apply_preset_look_to_seg(dst, src);
        }
    }
}

/// Applies a global preset while preserving existing segment boundaries/names/locks,
/// skipping segments pinned to a per-segment playlist (unless global overrides),
/// and never fighting Nightlight's global brightness fade.
pub fn apply_global_preset(cfg: &mut EngineConfig, store: &AutomationStore, preset: &Preset) {
    let global_wins = store.global_overrides_segments && store.active_playlist.is_some();
    apply_global_preset_scoped(cfg, store, preset, global_wins);
}

impl AutomationRuntime {
    /// Advances Nightlight dimming, Playlist cycling, and Schedule triggers by `dt_ms`
    /// using a single coherent `unix_secs` snapshot (prevents midnight clock-skew TOCTOU).
    pub fn tick_at(
        &mut self,
        dt_ms: u64,
        cfg: &mut EngineConfig,
        store: &AutomationStore,
        unix_secs: i64,
    ) -> bool {
        let day_secs = unix_secs.rem_euclid(86_400);
        let utc_hour = (day_secs / 3600) as u8;
        let utc_minute = ((day_secs % 3600) / 60) as u8;
        self.tick_inner(dt_ms, cfg, store, utc_hour, utc_minute, unix_secs)
    }

    /// Advances Nightlight dimming, Playlist cycling, and Schedule triggers by `dt_ms`.
    pub fn tick(
        &mut self,
        dt_ms: u64,
        cfg: &mut EngineConfig,
        store: &AutomationStore,
        utc_hour: u8,
        utc_minute: u8,
    ) -> bool {
        let unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.tick_inner(dt_ms, cfg, store, utc_hour, utc_minute, unix_secs)
    }

    fn tick_inner(
        &mut self,
        dt_ms: u64,
        cfg: &mut EngineConfig,
        store: &AutomationStore,
        utc_hour: u8,
        utc_minute: u8,
        unix_secs: i64,
    ) -> bool {
        self.last_schedule_fired = false;
        let utc_mins = utc_hour as i32 * 60 + utc_minute as i32;
        let local_mins = (utc_mins + cfg.tz_offset_mins as i32).rem_euclid(1440) as u16;
        let hour = (local_mins / 60) as u8;
        let minute = (local_mins % 60) as u8;
        let mut changed = false;
        let mut playlist_switched = false;
        let mut global_playlist_switched = false;

        // 1. Nightlight dimming curve (resets cleanly on re-trigger and resumes across restarts)
        if cfg.nightlight.on {
            let mut just_synced_epoch = false;
            if self.nightlight_start_bri.is_none()
                || self.nightlight_last_started_ms != cfg.nightlight.started_epoch_ms
            {
                let start_bri = cfg.nightlight.start_bri.unwrap_or(cfg.bri);
                cfg.nightlight.start_bri = Some(start_bri);
                self.nightlight_last_started_ms = cfg.nightlight.started_epoch_ms;
                self.nightlight_start_bri = Some(start_bri);
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                self.nightlight_elapsed_ms = if cfg.nightlight.started_epoch_ms > 0
                    && now_ms >= cfg.nightlight.started_epoch_ms
                {
                    just_synced_epoch = true;
                    now_ms - cfg.nightlight.started_epoch_ms
                } else {
                    0
                };
            } else if cfg.nightlight.start_bri.is_none() {
                cfg.nightlight.start_bri = self.nightlight_start_bri;
            }
            let start_bri = self.nightlight_start_bri.unwrap_or(cfg.bri);
            if !just_synced_epoch {
                self.nightlight_elapsed_ms = self.nightlight_elapsed_ms.saturating_add(dt_ms);
            }
            let total_ms = (cfg.nightlight.dur_mins.max(1) as u64).saturating_mul(60_000);
            if self.nightlight_elapsed_ms >= total_ms {
                cfg.bri = cfg.nightlight.target_bri;
                if cfg.bri == 0 {
                    cfg.on = false;
                }
                cfg.nightlight.on = false;
                cfg.nightlight.started_epoch_ms = 0;
                cfg.nightlight.start_bri = None;
                self.nightlight_start_bri = None;
                self.nightlight_elapsed_ms = 0;
                self.nightlight_last_started_ms = 0;
                changed = true;
            } else if cfg.nightlight.fade {
                let prog = self.nightlight_elapsed_ms.saturating_mul(256) / total_ms;
                let s = start_bri as i32;
                let t = cfg.nightlight.target_bri as i32;
                let new_bri = (s + ((t - s) * prog as i32) / 256).clamp(0, 255) as u8;
                if new_bri != cfg.bri {
                    cfg.bri = new_bri;
                    changed = true;
                }
            }
        } else {
            self.nightlight_start_bri = None;
            self.nightlight_elapsed_ms = 0;
            self.nightlight_last_started_ms = 0;
        }

        // 2. Active Global Playlist cycling (with optional gap_secs release to local playlists)
        let mut global_playlist_running = false;
        if let Some(pl_id) = store.active_playlist {
            let cur_rev = playlist_revision(pl_id);
            if self.playlist_last_id != Some(pl_id) || self.playlist_last_rev != cur_rev {
                self.playlist_last_id = Some(pl_id);
                self.playlist_last_rev = cur_rev;
                self.playlist_entry_idx = 0;
                self.playlist_repeat_count = 0;
                self.playlist_elapsed_ms = 0;
                self.global_in_gap = false;
            }
            if let Some(pl) = store.playlists.get(&pl_id) {
                let done = pl.repeat > 0 && self.playlist_repeat_count >= pl.repeat;
                if !pl.entries.is_empty() && !done {
                    global_playlist_running = true;
                    let entry = &pl.entries[self.playlist_entry_idx % pl.entries.len()];
                    self.playlist_elapsed_ms = self.playlist_elapsed_ms.saturating_add(dt_ms);
                    if self.global_in_gap {
                        let gap_ms = (pl.gap_secs as u64).saturating_mul(1000);
                        if gap_ms == 0 || self.playlist_elapsed_ms >= gap_ms {
                            self.playlist_elapsed_ms = 0;
                            self.global_in_gap = false;
                            let next_idx = self.playlist_entry_idx + 1;
                            if next_idx >= pl.entries.len() {
                                self.playlist_repeat_count = self.playlist_repeat_count.saturating_add(1);
                                if pl.repeat > 0 && self.playlist_repeat_count >= pl.repeat {
                                    self.playlist_entry_idx = 0;
                                    // Completed requested repeat cycles; fall through so local playlists,
                                    // random cycle, schedules, and stale override clearing still run.
                                    global_playlist_running = false;
                                }
                            }
                            if global_playlist_running {
                                self.playlist_entry_idx = next_idx % pl.entries.len();
                                let next_entry = &pl.entries[self.playlist_entry_idx];
                                if let Some(preset) = store.presets.get(&next_entry.preset_id) {
                                    apply_global_preset_scoped(
                                        cfg,
                                        store,
                                        preset,
                                        store.global_overrides_segments,
                                    );
                                    cfg.transition_override_ms =
                                        Some(next_entry.transition_ds.saturating_mul(100));
                                    playlist_switched = true;
                                    global_playlist_switched = true;
                                    changed = true;
                                }
                            }
                        }
                    } else {
                        let dur_ms = (entry.dur_ds.max(1) as u64).saturating_mul(100);
                        if self.playlist_elapsed_ms >= dur_ms {
                            self.playlist_elapsed_ms = 0;
                            if pl.gap_secs > 0 {
                                self.global_in_gap = true;
                            } else {
                                let next_idx = self.playlist_entry_idx + 1;
                                if next_idx >= pl.entries.len() {
                                    self.playlist_repeat_count = self.playlist_repeat_count.saturating_add(1);
                                }
                                if pl.repeat == 0 || self.playlist_repeat_count < pl.repeat {
                                    self.playlist_entry_idx = next_idx % pl.entries.len();
                                    let next_entry = &pl.entries[self.playlist_entry_idx];
                                    if let Some(preset) = store.presets.get(&next_entry.preset_id) {
                                        apply_global_preset_scoped(
                                            cfg,
                                            store,
                                            preset,
                                            store.global_overrides_segments,
                                        );
                                        cfg.transition_override_ms =
                                            Some(next_entry.transition_ds.saturating_mul(100));
                                        playlist_switched = true;
                                        global_playlist_switched = true;
                                        changed = true;
                                    }
                                } else {
                                    global_playlist_running = false;
                                }
                            }
                        }
                    }
                } else {
                    if pl.entries.is_empty() {
                        self.playlist_last_id = None;
                        self.playlist_last_rev = 0;
                        self.playlist_entry_idx = 0;
                        self.playlist_repeat_count = 0;
                        self.playlist_elapsed_ms = 0;
                    }
                    self.global_in_gap = false;
                }
            } else {
                self.playlist_last_id = None;
                self.playlist_last_rev = 0;
                self.playlist_entry_idx = 0;
                self.playlist_repeat_count = 0;
                self.playlist_elapsed_ms = 0;
                self.global_in_gap = false;
            }
        } else {
            self.playlist_last_id = None;
            self.playlist_last_rev = 0;
            self.playlist_entry_idx = 0;
            self.playlist_repeat_count = 0;
            self.playlist_elapsed_ms = 0;
            self.global_in_gap = false;
        }

        // 2a. Per-Segment Playlist cycling (paused only while an active global playlist overrides
        // AND is not in a gap; completed/empty/missing global playlists never pause local playlists).
        let global_pausing_local =
            store.global_overrides_segments && global_playlist_running && !self.global_in_gap;
        self.seg_playlist_state
            .retain(|seg_idx, _| store.segment_playlists.contains_key(seg_idx));
        self.seg_playlist_rev
            .retain(|seg_idx, _| store.segment_playlists.contains_key(seg_idx));
        if !global_pausing_local {
        for (&seg_idx, &pl_id) in &store.segment_playlists {
            if seg_idx >= cfg.segments.len() {
                continue;
            }
            let Some(pl) = store.playlists.get(&pl_id) else {
                self.seg_playlist_state.remove(&seg_idx);
                self.seg_playlist_rev.remove(&seg_idx);
                continue;
            };
            if pl.entries.is_empty() {
                self.seg_playlist_state.remove(&seg_idx);
                self.seg_playlist_rev.remove(&seg_idx);
                continue;
            }
            let cur_rev = playlist_revision(pl_id);
            let prev_rev = self.seg_playlist_rev.get(&seg_idx).copied().unwrap_or(cur_rev);
            let state = self
                .seg_playlist_state
                .entry(seg_idx)
                .or_insert((0, 0, pl_id, 0, false));
            if state.2 != pl_id || prev_rev != cur_rev {
                *state = (0, 0, pl_id, 0, false); // Latest-start-wins / edit reset
                self.seg_playlist_rev.insert(seg_idx, cur_rev);
            } else {
                self.seg_playlist_rev.entry(seg_idx).or_insert(cur_rev);
            }
            if pl.repeat > 0 && state.3 >= pl.repeat {
                continue;
            }
            let entry = &pl.entries[state.0 % pl.entries.len()];
            state.1 = state.1.saturating_add(dt_ms);
            if state.4 {
                let gap_ms = (pl.gap_secs as u64).saturating_mul(1000);
                if gap_ms == 0 || state.1 >= gap_ms {
                    state.1 = 0;
                    state.4 = false;
                    let next_idx = state.0 + 1;
                    if next_idx >= pl.entries.len() {
                        state.3 = state.3.saturating_add(1);
                        if pl.repeat > 0 && state.3 >= pl.repeat {
                            state.0 = 0;
                            continue;
                        }
                    }
                    state.0 = next_idx % pl.entries.len();
                    let next_entry = &pl.entries[state.0];
                    if let Some(preset) = store.presets.get(&next_entry.preset_id) {
                        if let Some(src) = preset.segments.get(seg_idx).or_else(|| preset.segments.first()) {
                            apply_preset_look_to_seg(&mut cfg.segments[seg_idx], src);
                            if !global_playlist_switched {
                                cfg.transition_override_ms =
                                    Some(next_entry.transition_ds.saturating_mul(100));
                            }
                            playlist_switched = true;
                            changed = true;
                        }
                    }
                }
            } else {
                let dur_ms = (entry.dur_ds.max(1) as u64).saturating_mul(100);
                if state.1 >= dur_ms {
                    state.1 = 0;
                    if pl.gap_secs > 0 {
                        state.4 = true;
                    } else {
                        let next_idx = state.0 + 1;
                        if next_idx >= pl.entries.len() {
                            state.3 = state.3.saturating_add(1);
                        }
                        if pl.repeat == 0 || state.3 < pl.repeat {
                            state.0 = next_idx % pl.entries.len();
                            let next_entry = &pl.entries[state.0];
                            if let Some(preset) = store.presets.get(&next_entry.preset_id) {
                                if let Some(src) = preset.segments.get(seg_idx).or_else(|| preset.segments.first()) {
                                    apply_preset_look_to_seg(&mut cfg.segments[seg_idx], src);
                                    if !global_playlist_switched {
                                        cfg.transition_override_ms =
                                            Some(next_entry.transition_ds.saturating_mul(100));
                                    }
                                    playlist_switched = true;
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        }

        // 2b. Random Preset Cycle (skips segments pinned to a per-segment playlist unless global overrides)
        if store.random_cycle_secs > 0 && !store.presets.is_empty() {
            self.random_elapsed_ms = self.random_elapsed_ms.saturating_add(dt_ms);
            let interval_ms = (store.random_cycle_secs as u64).saturating_mul(1000);
            if self.random_elapsed_ms >= interval_ms {
                self.random_elapsed_ms = 0;
                if self.random_rng == 0 {
                    self.random_rng = 0x9E37_79B9;
                }
                self.random_rng ^= self.random_rng << 13;
                self.random_rng ^= self.random_rng >> 17;
                self.random_rng ^= self.random_rng << 5;
                let keys: Vec<u8> = store.presets.keys().copied().collect();
                let mut pick = keys[(self.random_rng as usize) % keys.len()];
                if keys.len() > 1 && Some(pick) == self.last_random_id {
                    pick = keys[((self.random_rng as usize) + 1) % keys.len()];
                }
                self.last_random_id = Some(pick);
                if let Some(preset) = store.presets.get(&pick) {
                    apply_global_preset_scoped(cfg, store, preset, global_pausing_local);
                    changed = true;
                }
            }
        } else {
            self.random_elapsed_ms = 0;
        }

        // 3. ScheduleRule evaluation (once per minute, supporting Clock, Sunrise, Sunset)
        if utc_hour < 24 && utc_minute < 60 && self.last_schedule_minute != Some((hour, minute)) {
            self.last_schedule_minute = Some((hour, minute));
            let (curr_doy, today_dow) =
                day_of_year_and_dow_from_unix_secs(unix_secs, cfg.tz_offset_mins);
            let doy = if cfg.solar_auto_daily { curr_doy } else { 172 };
            let solar = solar_times_mins_opt(doy, cfg.latitude, cfg.longitude, cfg.tz_offset_mins);
            for rule in &store.schedules {
                if !rule.enabled || rule.days_mask == 0 {
                    continue;
                }
                let (target_mins, day_shift) = match rule.trigger {
                    ScheduleTrigger::Clock => {
                        if rule.hour >= 24 || rule.minute >= 60 {
                            continue;
                        }
                        (rule.hour as u16 * 60 + rule.minute as u16, 0i32)
                    }
                    ScheduleTrigger::Sunrise => {
                        let Some((sr, _)) = solar else {
                            continue;
                        };
                        let raw = sr as i32 + rule.offset_mins as i32;
                        (raw.rem_euclid(1440) as u16, raw.div_euclid(1440))
                    }
                    ScheduleTrigger::Sunset => {
                        let Some((_, ss)) = solar else {
                            continue;
                        };
                        let raw = ss as i32 + rule.offset_mins as i32;
                        (raw.rem_euclid(1440) as u16, raw.div_euclid(1440))
                    }
                };
                if target_mins != local_mins {
                    continue;
                }
                let trigger_dow = (today_dow as i32 - day_shift).rem_euclid(7) as u8;
                let trigger_bit = 1u8 << trigger_dow;
                if (rule.days_mask & trigger_bit) == 0 {
                    continue;
                }
                if rule.preset_id == 0 {
                    cfg.on = false;
                    self.last_schedule_fired = true;
                    changed = true;
                } else if rule.preset_id == 255 {
                    cfg.on = true;
                    self.last_schedule_fired = true;
                    changed = true;
                } else if let Some(preset) = store.presets.get(&rule.preset_id) {
                    cfg.on = true;
                    apply_global_preset_scoped(cfg, store, preset, global_pausing_local);
                    self.last_schedule_fired = true;
                    changed = true;
                }
            }
        }

        if !playlist_switched
            && !global_playlist_running
            && store.segment_playlists.is_empty()
            && cfg.transition_override_ms.is_some()
        {
            cfg.transition_override_ms = None;
            changed = true;
        } else if changed && !playlist_switched {
            cfg.transition_override_ms = None;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightlight_fades_to_target_and_turns_off() {
        let mut cfg = EngineConfig::default();
        cfg.bri = 200;
        cfg.nightlight = NightlightConfig {
            on: true,
            dur_mins: 1,
            target_bri: 0,
            fade: true,
            started_epoch_ms: 0,
            start_bri: None,
        };
        let store = AutomationStore::default();
        let mut rt = AutomationRuntime::default();

        assert!(rt.tick(30_000, &mut cfg, &store, 12, 0));
        assert!(cfg.bri < 200 && cfg.bri > 0);
        assert!(rt.tick(30_000, &mut cfg, &store, 12, 1));
        assert_eq!(cfg.bri, 0);
        assert!(!cfg.on);
        assert!(!cfg.nightlight.on);
    }

    #[test]
    fn playlist_cycles_and_schedule_triggers() {
        let mut cfg = EngineConfig::default();
        let mut store = AutomationStore::default();
        store.presets.insert(1, Preset { id: 1, name: "P1".into(), bri: 50, segments: vec![] });
        store.presets.insert(2, Preset { id: 2, name: "P2".into(), bri: 150, segments: vec![] });
        store.playlists.insert(1, Playlist {
            id: 1,
            name: "PL".into(),
            entries: vec![
                PlaylistEntry { preset_id: 1, dur_ds: 10, transition_ds: 5 },
                PlaylistEntry { preset_id: 2, dur_ds: 10, transition_ds: 5 },
            ],
            repeat: 0,
            target_seg: None,
            gap_secs: 0,
        });
        store.active_playlist = Some(1);
        store.schedules.push(ScheduleRule {
            enabled: true,
            hour: 18,
            minute: 30,
            preset_id: 2,
            days_mask: 0x7F,
            trigger: ScheduleTrigger::Clock,
            offset_mins: 0,
        });

        let mut rt = AutomationRuntime::default();
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0));
        assert_eq!(cfg.bri, 150);
    }

    #[test]
    fn random_cycle_switches_presets() {
        let mut cfg = EngineConfig::default();
        let mut store = AutomationStore::default();
        store.random_cycle_secs = 5;
        let mut rt = AutomationRuntime::default();
        assert!(rt.tick(5000, &mut cfg, &store, 12, 0));
        let first = rt.last_random_id;
        assert!(first.is_some());
        assert!(rt.tick(5000, &mut cfg, &store, 12, 0));
        assert_ne!(rt.last_random_id, first);
    }

    #[test]
    fn per_segment_playlists_isolate_and_beat_global_playlist() {
        let mut cfg = EngineConfig::default();
        cfg.segments = vec![
            SegmentConfig { id: 0, name: "Roof".into(), start: 0, len: 100, fx: 0, ..Default::default() },
            SegmentConfig { id: 1, name: "Balcony".into(), start: 100, len: 50, fx: 0, ..Default::default() },
        ];
        cfg.nightlight.on = true;
        cfg.bri = 120;

        let mut store = AutomationStore::default();
        // Global playlist tries to push presets 1 (fx 206) and 2 (fx 209) every 1s
        store.playlists.insert(1, Playlist {
            id: 1, name: "Global".into(), repeat: 0, target_seg: None, gap_secs: 0,
            entries: vec![
                PlaylistEntry { preset_id: 1, dur_ds: 10, transition_ds: 5 },
                PlaylistEntry { preset_id: 2, dur_ds: 10, transition_ds: 5 },
            ],
        });
        // Segment 0 pinned to playlist 2 (presets 9 fx=32 and 10 fx=51) every 1s
        store.playlists.insert(2, Playlist {
            id: 2, name: "Roof Only".into(), repeat: 0, target_seg: Some(0), gap_secs: 0,
            entries: vec![
                PlaylistEntry { preset_id: 9, dur_ds: 10, transition_ds: 5 },
                PlaylistEntry { preset_id: 10, dur_ds: 10, transition_ds: 5 },
            ],
        });
        store.active_playlist = Some(1);
        store.segment_playlists.insert(0, 2);
        store.global_overrides_segments = false;

        let mut rt = AutomationRuntime::default();
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0));

        // With global_overrides_segments=false, Seg 0 kept its name/start/len and used its own playlist (fx 51)
        assert_eq!(cfg.segments[0].name, "Roof");
        assert_eq!(cfg.segments[0].start, 0);
        assert_eq!(cfg.segments[0].len, 100);
        assert_eq!(cfg.segments[0].fx, 51);
        // Seg 1 is unpinned so global playlist updated it to preset 2 (fx 209)
        assert_eq!(cfg.segments[1].name, "Balcony");
        assert_eq!(cfg.segments[1].start, 100);
        assert_eq!(cfg.segments[1].len, 50);
        assert_eq!(cfg.segments[1].fx, 209);
        // Nightlight wins global brightness over both playlists
        assert!(cfg.bri <= 120);

        // Now enable global_overrides_segments=true -> global pauses & overrides Seg 0
        store.global_overrides_segments = true;
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0));
        assert_eq!(cfg.segments[0].fx, 206); // preset 1 from global playlist

        // Gap period test: gap_secs=2 releases local Seg 0 during gap, then resumes global after gap
        store.playlists.get_mut(&1).unwrap().gap_secs = 2;
        rt.global_in_gap = false;
        rt.playlist_elapsed_ms = 0;
        let _ = rt.tick(1000, &mut cfg, &store, 12, 0); // enters gap; local Seg 0 runs (fx=32)
        assert!(rt.global_in_gap);
        assert_eq!(cfg.segments[0].fx, 32);
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0)); // still in gap; local Seg 0 advances (fx=51)
        assert_eq!(cfg.segments[0].fx, 51);
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0)); // gap ends, global resumes!
        assert!(!rt.global_in_gap);
        assert_eq!(cfg.segments[0].fx, 209); // preset 2 from global playlist
    }

    #[test]
    fn auto_fps_tracks_layout_changes_and_respects_fixed_mode() {
        let mut cfg = EngineConfig::default();
        cfg.max_fps = 400;
        cfg.target_fps = 136;
        cfg.auto_fps = false;
        cfg.chains = vec![ChainDef {
            name: "top".into(),
            group: String::new(),
            mode: "series".into(),
            shift: 0,
            locked: false,
            pins: vec![ChainPinDef {
                ch: 0,
                cnt: 200,
                skip: 0,
                rev: false,
                label: String::new(),
            }],
        }];
        cfg.outputs = vec![OutputConfig {
            name: "Pico 1".into(),
            addr: "192.0.2.10:4048".into(),
            led_count: 4400,
            pins: 22,
            leds_per_pin: 200,
            pin_lengths: Vec::new(),
            color_order: ColorOrder::Rgb,
            abl_max_ma: 0,
            ma_per_channel: 20,
            psu_group: 0,
        }];

        // Fixed mode must never overwrite target_fps
        assert!(!cfg.apply_auto_fps());
        assert_eq!(cfg.target_fps, 136);

        // Enabling auto_fps with 4400 LEDs yields SPI-limited 136 FPS
        cfg.auto_fps = true;
        assert_eq!(cfg.calc_auto_max_fps(), Some(136));
        assert!(!cfg.apply_auto_fps());

        // Shrinking Pico to 3960 LEDs raises auto FPS to 151
        cfg.outputs[0].led_count = 3960;
        assert!(cfg.apply_auto_fps());
        assert_eq!(cfg.target_fps, 151);

        // Shrinking Pico to 800 LEDs raises auto FPS to wire-limited 154 (longest pin = 200)
        cfg.outputs[0].led_count = 800;
        assert!(cfg.apply_auto_fps());
        assert_eq!(cfg.target_fps, 154);

        // max_fps cap always applies
        cfg.max_fps = 120;
        assert!(cfg.apply_auto_fps());
        assert_eq!(cfg.target_fps, 120);
    }

    #[test]
    fn preset_apply_preserves_layout_locks_and_transition_default() {
        let mut cfg = EngineConfig::default();
        cfg.transition_ms = 700;
        cfg.bri = 100;
        cfg.segments = vec![
            SegmentConfig {
                id: 0,
                name: "top edge".into(),
                start: 0,
                len: 200,
                locked: true,
                on: false,
                bri: 20,
                fx: 1,
                ..Default::default()
            },
            SegmentConfig {
                id: 1,
                name: "fall".into(),
                start: 200,
                len: 500,
                locked: true,
                on: true,
                bri: 255,
                fx: 2,
                ..Default::default()
            },
        ];

        let mut store = AutomationStore::default();
        store.presets.insert(
            10,
            Preset {
                id: 10,
                name: "Full Strip".into(),
                bri: 200,
                segments: vec![SegmentConfig {
                    id: 0,
                    name: String::new(),
                    start: 0,
                    len: 2200,
                    locked: false,
                    on: true,
                    bri: 180,
                    fx: 49,
                    pal: 8,
                    ..Default::default()
                }],
            },
        );
        store.playlists.insert(
            1,
            Playlist {
                id: 1,
                name: "PL".into(),
                entries: vec![
                    PlaylistEntry { preset_id: 10, dur_ds: 10, transition_ds: 3 },
                    PlaylistEntry { preset_id: 10, dur_ds: 10, transition_ds: 5 },
                ],
                repeat: 0,
                target_seg: None,
                gap_secs: 0,
            },
        );
        store.active_playlist = Some(1);

        let mut rt = AutomationRuntime::default();
        assert!(rt.tick(1000, &mut cfg, &store, 12, 0));

        // Layout, names, and locks preserved
        assert_eq!(cfg.segments.len(), 2);
        assert_eq!(cfg.segments[0].name, "top edge");
        assert_eq!(cfg.segments[0].start, 0);
        assert_eq!(cfg.segments[0].len, 200);
        assert!(cfg.segments[0].locked);
        assert_eq!(cfg.segments[1].name, "fall");
        assert_eq!(cfg.segments[1].len, 500);
        assert!(cfg.segments[1].locked);

        // Look fields including on/bri were applied
        assert!(cfg.segments[0].on);
        assert_eq!(cfg.segments[0].bri, 180);
        assert_eq!(cfg.segments[0].fx, 49);
        assert_eq!(cfg.segments[0].pal, 8);

        // transition_ms stays untouched; override carries playlist transition duration
        assert_eq!(cfg.transition_ms, 700);
        assert_eq!(cfg.transition_override_ms, Some(500));

        // Nightlight prevents scheduled preset from overriding global brightness
        cfg.bri = 40;
        cfg.nightlight.on = true;
        store.schedules.push(ScheduleRule {
            enabled: true,
            hour: 12,
            minute: 1,
            preset_id: 10,
            days_mask: 0x7F,
            trigger: ScheduleTrigger::Clock,
            offset_mins: 0,
        });
        assert!(rt.tick(0, &mut cfg, &store, 12, 1));
        assert_eq!(cfg.bri, 40);
        assert_eq!(cfg.segments.len(), 2);

        // Non-playlist clones must not leak transition_override_ms
        cfg.transition_override_ms = Some(500);
        assert_eq!(cfg.clone().transition_override_ms, None);
    }

    #[test]
    fn calc_auto_max_fps_uses_max_across_chains_and_outputs() {
        let mut cfg = EngineConfig {
            max_fps: 400,
            chains: vec![ChainDef {
                name: "short".into(),
                group: String::new(),
                mode: "series".into(),
                shift: 0,
                locked: false,
                pins: vec![ChainPinDef {
                    ch: 0,
                    cnt: 50,
                    skip: 0,
                    rev: false,
                    label: String::new(),
                }],
            }],
            outputs: vec![OutputConfig {
                name: "Pico 1".into(),
                addr: "192.0.2.10:4048".into(),
                led_count: 500,
                pins: 2,
                leds_per_pin: 250,
                pin_lengths: vec![50, 300],
                color_order: ColorOrder::Rgb,
                abl_max_ma: 0,
                ma_per_channel: 20,
                psu_group: 0,
            }],
            ..Default::default()
        };
        let expected_300 = (1_000_000.0_f64 / (300.0 * 30.72 + 320.0)).floor() as u32;
        assert_eq!(cfg.calc_auto_max_fps(), Some(expected_300));

        cfg.outputs[0].pin_lengths.clear();
        let expected_250 = (1_000_000.0_f64 / (250.0 * 30.72 + 320.0)).floor() as u32;
        assert_eq!(cfg.calc_auto_max_fps(), Some(expected_250));
    }

    #[test]
    fn nightlight_epoch_sync_skips_double_adding_dt() {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let mut cfg = EngineConfig::default();
        cfg.bri = 200;
        cfg.nightlight = NightlightConfig {
            on: true,
            dur_mins: 1,
            target_bri: 0,
            fade: true,
            started_epoch_ms: now_ms.saturating_sub(5_000),
            start_bri: Some(200),
        };
        let store = AutomationStore::default();
        let mut rt = AutomationRuntime::default();
        let _ = rt.tick(30_000, &mut cfg, &store, 12, 0);
        assert!(
            rt.nightlight_elapsed_ms < 20_000,
            "expected epoch-synced elapsed ~5000ms without +30000ms dt, got {}",
            rt.nightlight_elapsed_ms
        );
    }
}
