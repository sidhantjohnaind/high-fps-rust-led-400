use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;

use crate::audio::{AudioChannel, AudioFrame};
use crate::automation::EngineConfig;
use crate::color::{
    apply_abl, build_gamma_lut, builtin_palettes, estimate_ma, scale_rgb,
    selectable_palette_cached, Palette, TransitionStyle,
};
use crate::discovery::PicoStatusSnapshot;
use crate::effects::{render_effect_pixel_dims, ParticlePool};
use crate::fx_modes::{fx_non_ps_defaults, fx_non_ps_is_2d, run_fx_non_ps_mode};
use crate::fx_particle_modes::{fx_ps_defaults, fx_ps_is_2d, run_fx_ps_mode};
use crate::fx_runtime::{
    color_to_rgb, rgb_to_color, FxDefaults, SegFxCtx, SegFxPool, FRAMETIME_FIXED, WHITE,
};
use crate::mapping::LedMap;
use crate::protocols::{DdpSender, RealtimeChannel};
use crate::text_gif::TextMediaState;

pub const LEDS_PER_PICO: usize = 4000;
pub const TOTAL_LEDS: usize = LEDS_PER_PICO * 4;
pub const TARGET_FPS: u64 = 400;
pub const FRAME_BUDGET: Duration = Duration::from_micros(1_000_000 / TARGET_FPS);

/// Non-destructive hardware LED test override. Lives strictly in RAM and never
/// mutates `cfg.segments`, `cfg.on`, `cfg.bri`, `cfg.json`, or `ledmap.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TestOverride {
    Off,
    SolidAll {
        #[serde(default)]
        pico_idx: Option<usize>,
        col: [u8; 3],
    },
    PicoBlink {
        pico_idx: usize,
        col: [u8; 3],
    },
    Pin {
        pico_idx: usize,
        pin_idx: usize,
        len: usize,
        col: [u8; 3],
    },
}

#[inline]
fn total_physical_leds(cfg: &EngineConfig) -> usize {
    if cfg.outputs.is_empty() {
        TOTAL_LEDS
    } else {
        cfg.outputs
            .iter()
            .fold(0usize, |a, o| a.saturating_add(o.led_count))
            .min(TOTAL_LEDS)
    }
}

/// Fills a caller-provided physical-LED boolean mask marking every LED belonging
fn fill_segment_physical_mask(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    mask: &mut Vec<bool>,
    include_active_effects: bool,
) {
    if mask.len() != TOTAL_LEDS {
        mask.resize(TOTAL_LEDS, false);
    }
    mask.fill(false);
    let total_physical = total_physical_leds(cfg);
    for seg in &cfg.segments {
        let keep = seg.locked || (include_active_effects && seg.on && seg.len > 0);
        if !keep {
            continue;
        }
        let s = seg.start.min(TOTAL_LEDS);
        let e = seg.start.saturating_add(seg.len).min(TOTAL_LEDS);
        for k in s..e {
            if let Some(p) = ledmap.resolve(k, total_physical) {
                if p < TOTAL_LEDS {
                    mask[p] = true;
                }
            }
            if let Some(cl) = ledmap.clones.get(k) {
                for &cp in cl {
                    if cp < TOTAL_LEDS {
                        mask[cp] = true;
                    }
                }
            }
        }
    }
}

/// Fills a caller-provided physical-LED boolean mask marking every LED belonging
/// to a segment with `locked == true` (including parallel `clones`).
pub fn fill_locked_physical_mask(cfg: &EngineConfig, ledmap: &LedMap, mask: &mut Vec<bool>) {
    fill_segment_physical_mask(cfg, ledmap, mask, false);
}

/// Returns a physical-LED boolean mask marking every LED belonging to a
/// segment that is either `locked == true` or currently running an active effect
/// (`on == true && len > 0`), including parallel `clones`.
pub fn active_or_locked_physical_mask(cfg: &EngineConfig, ledmap: &LedMap) -> Vec<bool> {
    let mut mask = Vec::with_capacity(TOTAL_LEDS);
    fill_segment_physical_mask(cfg, ledmap, &mut mask, true);
    mask
}

/// Returns a physical-LED boolean mask marking every LED belonging to a
/// segment with `locked == true` (including parallel `clones`).
pub fn locked_physical_mask(cfg: &EngineConfig, ledmap: &LedMap) -> Vec<bool> {
    let mut mask = Vec::with_capacity(TOTAL_LEDS);
    fill_locked_physical_mask(cfg, ledmap, &mut mask);
    mask
}

/// Writes a non-destructive hardware test pattern directly into `logical_buf` and
/// `physical_buf`, bypassing segments, effects, `ledmap.json`, gamma, and ABL while
/// still respecting each Pico's configured `color_order`.
pub fn apply_test_override(
    cfg: &EngineConfig,
    ov: &TestOverride,
    elapsed_ms: u64,
    logical_buf: &mut [[u8; 3]; TOTAL_LEDS],
    physical_buf: &mut [u8; TOTAL_LEDS * 3],
) {
    logical_buf.fill([0, 0, 0]);
    physical_buf.fill(0);

    let fill_range = |logical_buf: &mut [[u8; 3]; TOTAL_LEDS],
                      physical_buf: &mut [u8; TOTAL_LEDS * 3],
                      start: usize,
                      end: usize,
                      col: [u8; 3]| {
        let s = start.min(TOTAL_LEDS);
        let e = end.min(TOTAL_LEDS);
        for i in s..e {
            logical_buf[i] = col;
            let b = i * 3;
            physical_buf[b] = col[0];
            physical_buf[b + 1] = col[1];
            physical_buf[b + 2] = col[2];
        }
    };

    match *ov {
        TestOverride::Off => {}
        TestOverride::SolidAll { pico_idx, col } => {
            if let Some(target_idx) = pico_idx {
                let mut offset = 0usize;
                for (i, out) in cfg.outputs.iter().enumerate() {
                    let end = offset.saturating_add(out.led_count).min(TOTAL_LEDS);
                    if i == target_idx {
                        fill_range(logical_buf, physical_buf, offset, end, col);
                        break;
                    }
                    offset = end;
                }
            } else {
                let total = cfg
                    .outputs
                    .iter()
                    .fold(0usize, |a, o| a.saturating_add(o.led_count))
                    .min(TOTAL_LEDS);
                fill_range(logical_buf, physical_buf, 0, total, col);
            }
        }
        TestOverride::PicoBlink { pico_idx, col } => {
            let blink_on = (elapsed_ms / 250) % 2 == 0;
            if blink_on {
                let mut offset = 0usize;
                for (i, out) in cfg.outputs.iter().enumerate() {
                    let end = offset.saturating_add(out.led_count).min(TOTAL_LEDS);
                    if i == pico_idx {
                        fill_range(logical_buf, physical_buf, offset, end, col);
                        break;
                    }
                    offset = end;
                }
            }
        }
        TestOverride::Pin {
            pico_idx,
            pin_idx,
            len,
            col,
        } => {
            let mut offset = 0usize;
            for (i, out) in cfg.outputs.iter().enumerate() {
                let end = offset.saturating_add(out.led_count).min(TOTAL_LEDS);
                if i == pico_idx {
                    if !out.pin_lengths.is_empty() {
                        let rel: usize = out
                            .pin_lengths
                            .iter()
                            .take(pin_idx)
                            .fold(0usize, |acc, &l| acc.saturating_add(l as usize));
                        let pin_len = out.pin_lengths.get(pin_idx).copied().unwrap_or(0) as usize;
                        if pin_len > 0 {
                            let p_start = offset.saturating_add(rel).min(end);
                            let p_end = p_start.saturating_add(len.max(1).min(pin_len)).min(end);
                            fill_range(logical_buf, physical_buf, p_start, p_end, col);
                        }
                    } else {
                        let lpp = if out.leds_per_pin > 0 {
                            out.leds_per_pin as usize
                        } else if out.pins > 0 {
                            out.led_count / (out.pins as usize)
                        } else {
                            out.led_count
                        };
                        if lpp == 0 {
                            break;
                        }
                        if let Some(rel) = pin_idx.checked_mul(lpp) {
                            if let Some(raw_start) = offset.checked_add(rel) {
                                let p_start = raw_start.min(end);
                                let p_end = p_start.saturating_add(len.max(1).min(lpp)).min(end);
                                fill_range(logical_buf, physical_buf, p_start, p_end, col);
                            }
                        }
                    }
                    break;
                }
                offset = end;
            }
        }
    }

    let mut offset_leds = 0usize;
    for out in &cfg.outputs {
        let end_leds = offset_leds.saturating_add(out.led_count).min(TOTAL_LEDS);
        if end_leds > offset_leds {
            out.color_order
                .apply_slice(&mut physical_buf[offset_leds * 3..end_leds * 3]);
        }
        offset_leds = end_leds;
    }
}

/// 16-frame ordered Bayer/bit-reversed temporal dither table for 4-bit sub-LSB dithering at 400 Hz
const DITHER_BAYER16: [u16; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

pub const LAG_LOG_CAPACITY: usize = 256;
const LAG_COOLDOWN_MS: u64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LagKind {
    WorkOverrun,
    SchedOvershoot,
    FpsDrop,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LagEvent {
    pub seq: u64,
    pub uptime_ms: u64,
    pub epoch_ms: u64,
    pub frame_idx: u64,
    pub kind: LagKind,
    pub cause: &'static str,
    pub target_fps: u32,
    pub actual_fps: f32,
    pub budget_us: u64,
    pub frame_delta_us: u64,
    pub work_us: u64,
    pub render_us: u64,
    pub udp_us: u64,
    pub preview_us: u64,
    pub sched_overshoot_us: u64,
    pub fx: usize,
    pub segments: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LagLog {
    pub capacity: usize,
    pub total_events: u64,
    pub work_overruns: u64,
    pub sched_overshoots: u64,
    pub fps_drops: u64,
    pub worst_work_us: u64,
    pub worst_render_us: u64,
    pub worst_udp_us: u64,
    pub worst_sched_overshoot_us: u64,
    pub worst_frame_delta_us: u64,
    pub min_fps: Option<f32>,
    pub events: VecDeque<LagEvent>,
}

impl Default for LagLog {
    fn default() -> Self {
        Self {
            capacity: LAG_LOG_CAPACITY,
            total_events: 0,
            work_overruns: 0,
            sched_overshoots: 0,
            fps_drops: 0,
            worst_work_us: 0,
            worst_render_us: 0,
            worst_udp_us: 0,
            worst_sched_overshoot_us: 0,
            worst_frame_delta_us: 0,
            min_fps: None,
            events: VecDeque::with_capacity(LAG_LOG_CAPACITY),
        }
    }
}

impl LagLog {
    pub fn record(&mut self, mut ev: LagEvent, push_to_ring: bool) {
        self.worst_work_us = self.worst_work_us.max(ev.work_us);
        self.worst_render_us = self.worst_render_us.max(ev.render_us);
        self.worst_udp_us = self.worst_udp_us.max(ev.udp_us);
        self.worst_sched_overshoot_us = self.worst_sched_overshoot_us.max(ev.sched_overshoot_us);
        self.worst_frame_delta_us = self.worst_frame_delta_us.max(ev.frame_delta_us);
        match ev.kind {
            LagKind::WorkOverrun => self.work_overruns += 1,
            LagKind::SchedOvershoot => self.sched_overshoots += 1,
            LagKind::FpsDrop => {
                self.fps_drops += 1;
                self.min_fps = Some(self.min_fps.map_or(ev.actual_fps, |m| m.min(ev.actual_fps)));
            }
        }
        if push_to_ring {
            self.total_events += 1;
            ev.seq = self.total_events;
            if self.events.len() == self.capacity {
                self.events.pop_front();
            }
            self.events.push_back(ev);
        }
    }

    pub fn clear(&mut self) {
        self.total_events = 0;
        self.work_overruns = 0;
        self.sched_overshoots = 0;
        self.fps_drops = 0;
        self.worst_work_us = 0;
        self.worst_render_us = 0;
        self.worst_udp_us = 0;
        self.worst_sched_overshoot_us = 0;
        self.worst_frame_delta_us = 0;
        self.min_fps = None;
        self.events.clear();
    }
}

#[derive(Clone, Debug, Default)]
pub struct PowerOutputStat {
    pub name: String,
    pub ma: u64,
    pub limit_ma: u32,
    pub psu_group: u8,
}

#[derive(Clone, Debug, Default)]
pub struct PowerTelemetry {
    pub estimated_ma: u64,
    pub raw_ma: u64,
    pub limit_ma: u64,
    pub abl_active: bool,
    pub abl_scale_pct: u8,
    pub outputs: Vec<PowerOutputStat>,
}

#[derive(Default)]
pub struct Telemetry {
    pub fps: f32,
    pub frame_count: u64,
    pub last_frame_us: u64,
    pub p99_us: u64,
    pub max_frame_us: u64,
    pub last_sched_overshoot_us: u64,
    pub realtime_active: bool,
    pub realtime_proto: Option<&'static str>,
    pub power: PowerTelemetry,
    pub lag_log: LagLog,
}

#[derive(Clone, Copy, Debug)]
pub struct FrameTiming {
    pub uptime_ms: u64,
    pub frame_idx: u64,
    pub target_fps: u32,
    pub budget_us: u64,
    pub frame_delta_us: u64,
    pub work_us: u64,
    pub render_us: u64,
    pub udp_us: u64,
    pub preview_us: u64,
    pub sched_overshoot_us: u64,
    pub cfg_transition: bool,
    pub fx: usize,
    pub segments: usize,
}

pub struct LagMonitor {
    window_samples: Vec<u64>,
    win_max_work_us: u64,
    win_max_render_us: u64,
    win_max_udp_us: u64,
    win_max_preview_us: u64,
    win_max_sched_us: u64,
    win_max_delta_us: u64,
    win_had_cfg_trans: bool,
    last_overrun_ms: Option<u64>,
    last_sched_ms: Option<u64>,
    pending: VecDeque<(LagEvent, bool)>,
}

impl Default for LagMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl LagMonitor {
    pub fn new() -> Self {
        Self {
            window_samples: Vec::with_capacity(1024),
            win_max_work_us: 0,
            win_max_render_us: 0,
            win_max_udp_us: 0,
            win_max_preview_us: 0,
            win_max_sched_us: 0,
            win_max_delta_us: 0,
            win_had_cfg_trans: false,
            last_overrun_ms: None,
            last_sched_ms: None,
            pending: VecDeque::with_capacity(64),
        }
    }

    pub fn reset_window(&mut self) {
        self.window_samples.clear();
        self.win_max_work_us = 0;
        self.win_max_render_us = 0;
        self.win_max_udp_us = 0;
        self.win_max_preview_us = 0;
        self.win_max_sched_us = 0;
        self.win_max_delta_us = 0;
        self.win_had_cfg_trans = false;
    }

    pub fn classify_cause(
        budget_us: u64,
        work_us: u64,
        render_us: u64,
        udp_us: u64,
        preview_us: u64,
        sched_overshoot_us: u64,
        frame_delta_us: u64,
        cfg_transition: bool,
    ) -> &'static str {
        if cfg_transition && render_us > (budget_us / 2) {
            "cfg_transition"
        } else if udp_us >= render_us && udp_us >= preview_us && udp_us > 200 {
            "udp_send_stall"
        } else if preview_us >= render_us && preview_us > 200 {
            "preview_snapshot_alloc"
        } else if render_us > (budget_us * 6) / 10 {
            "render_slow"
        } else if frame_delta_us > budget_us * 2 && work_us <= budget_us {
            "os_scheduler_stall"
        } else if sched_overshoot_us > 0 && work_us <= budget_us {
            "os_scheduler_sleep"
        } else {
            "timer_drift_or_preempt"
        }
    }

    #[inline]
    fn enqueue_pending(&mut self, ev: LagEvent, push_to_ring: bool) {
        if self.pending.len() >= 64 {
            // Keep ring capacity bounded if lock holder is delayed
            if let Some(idx) = self.pending.iter().position(|(_, p)| !*p) {
                self.pending.remove(idx);
            } else {
                self.pending.pop_front();
            }
        }
        self.pending.push_back((ev, push_to_ring));
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn on_frame(&mut self, s: FrameTiming, epoch_ms_fn: fn() -> u64) {
        if self.window_samples.len() < 1024 {
            self.window_samples.push(s.work_us);
        }
        self.win_max_work_us = self.win_max_work_us.max(s.work_us);
        self.win_max_render_us = self.win_max_render_us.max(s.render_us);
        self.win_max_udp_us = self.win_max_udp_us.max(s.udp_us);
        self.win_max_preview_us = self.win_max_preview_us.max(s.preview_us);
        self.win_max_sched_us = self.win_max_sched_us.max(s.sched_overshoot_us);
        self.win_max_delta_us = self.win_max_delta_us.max(s.frame_delta_us);
        if s.cfg_transition {
            self.win_had_cfg_trans = true;
        }

        let sched_thresh_us = (s.budget_us / 10).max(200);
        let overrun = s.work_us > s.budget_us;
        let sched_late = !overrun
            && (s.sched_overshoot_us > sched_thresh_us
                || (s.frame_idx > 0 && s.frame_delta_us > s.budget_us + sched_thresh_us));

        if !overrun && !sched_late {
            return;
        }

        let kind = if overrun {
            LagKind::WorkOverrun
        } else {
            LagKind::SchedOvershoot
        };
        let last_slot = if overrun {
            &mut self.last_overrun_ms
        } else {
            &mut self.last_sched_ms
        };
        let push_to_ring = match *last_slot {
            Some(prev_ms) => s.uptime_ms.saturating_sub(prev_ms) >= LAG_COOLDOWN_MS,
            None => true,
        };
        if push_to_ring {
            *last_slot = Some(s.uptime_ms);
        }

        let inst_fps = if s.frame_delta_us > 0 {
            1_000_000.0 / s.frame_delta_us as f32
        } else if s.work_us > 0 {
            1_000_000.0 / s.work_us.max(s.budget_us) as f32
        } else {
            s.target_fps as f32
        };

        let cause = Self::classify_cause(
            s.budget_us,
            s.work_us,
            s.render_us,
            s.udp_us,
            s.preview_us,
            s.sched_overshoot_us,
            s.frame_delta_us,
            s.cfg_transition,
        );

        let epoch_ms = if push_to_ring { epoch_ms_fn() } else { 0 };
        self.enqueue_pending(
            LagEvent {
                seq: 0,
                uptime_ms: s.uptime_ms,
                epoch_ms,
                frame_idx: s.frame_idx,
                kind,
                cause,
                target_fps: s.target_fps,
                actual_fps: inst_fps,
                budget_us: s.budget_us,
                frame_delta_us: s.frame_delta_us,
                work_us: s.work_us,
                render_us: s.render_us,
                udp_us: s.udp_us,
                preview_us: s.preview_us,
                sched_overshoot_us: s.sched_overshoot_us,
                fx: s.fx,
                segments: s.segments,
            },
            push_to_ring,
        );
    }

    pub fn on_second_tick(
        &mut self,
        uptime_ms: u64,
        frame_idx: u64,
        target_fps: u32,
        actual_fps: f32,
        fx: usize,
        segments: usize,
        epoch_ms_fn: fn() -> u64,
    ) -> (u64, u64, u64) {
        let p99_us = if self.window_samples.is_empty() {
            0
        } else {
            let idx = (self.window_samples.len() * 99) / 100;
            let (_, nth, _) = self.window_samples.select_nth_unstable(idx);
            *nth
        };
        let max_work = self.win_max_work_us;
        let max_sched = self.win_max_sched_us;
        let budget_us = 1_000_000 / target_fps.max(1) as u64;

        if actual_fps < (target_fps as f32) - 0.3 {
            let cause = Self::classify_cause(
                budget_us,
                self.win_max_work_us,
                self.win_max_render_us,
                self.win_max_udp_us,
                self.win_max_preview_us,
                self.win_max_sched_us,
                self.win_max_delta_us,
                self.win_had_cfg_trans,
            );
            self.enqueue_pending(
                LagEvent {
                    seq: 0,
                    uptime_ms,
                    epoch_ms: epoch_ms_fn(),
                    frame_idx,
                    kind: LagKind::FpsDrop,
                    cause,
                    target_fps,
                    actual_fps,
                    budget_us,
                    frame_delta_us: self.win_max_delta_us,
                    work_us: self.win_max_work_us,
                    render_us: self.win_max_render_us,
                    udp_us: self.win_max_udp_us,
                    preview_us: self.win_max_preview_us,
                    sched_overshoot_us: self.win_max_sched_us,
                    fx,
                    segments,
                },
                true,
            );
        }

        self.reset_window();
        (p99_us, max_work, max_sched)
    }

    pub fn flush_into(&mut self, log: &mut LagLog) {
        while let Some((ev, push)) = self.pending.pop_front() {
            log.record(ev, push);
        }
    }
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Zero-alloc transition blender supporting Crossfade, Shift, and Push (up to 65s).
/// Bounded to `active_len` LEDs so transitions never waste CPU or stall on unused buffer slots.
pub fn apply_transition_len(
    prev: &[[u8; 3]; TOTAL_LEDS],
    curr: &mut [[u8; 3]; TOTAL_LEDS],
    active_len: usize,
    progress_256: u16,
    style: TransitionStyle,
) {
    let len = active_len.min(TOTAL_LEDS);
    if progress_256 >= 256 || len == 0 {
        return;
    }
    let p = progress_256;
    let inv = 256 - p;
    match style {
        TransitionStyle::Crossfade => {
            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("sse4.1") {
                unsafe { crossfade_sse41(prev, curr, len, p as i16) };
                return;
            }
            for i in 0..len {
                curr[i] = [
                    ((prev[i][0] as u16 * inv + curr[i][0] as u16 * p) >> 8) as u8,
                    ((prev[i][1] as u16 * inv + curr[i][1] as u16 * p) >> 8) as u8,
                    ((prev[i][2] as u16 * inv + curr[i][2] as u16 * p) >> 8) as u8,
                ];
            }
        }
        TransitionStyle::Shift => {
            let split = (len * p as usize) >> 8;
            for i in split..len {
                curr[i] = prev[i];
            }
        }
        TransitionStyle::Push => {
            let split = (len * p as usize) >> 8;
            for i in (split..len).rev() {
                curr[i] = prev[i - split];
            }
        }
    }
}

pub fn apply_transition(
    prev: &[[u8; 3]; TOTAL_LEDS],
    curr: &mut [[u8; 3]; TOTAL_LEDS],
    progress_256: u16,
    style: TransitionStyle,
) {
    apply_transition_len(prev, curr, TOTAL_LEDS, progress_256, style);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn crossfade_sse41(
    prev: &[[u8; 3]; TOTAL_LEDS],
    curr: &mut [[u8; 3]; TOTAL_LEDS],
    len: usize,
    p: i16,
) {
    use std::arch::x86_64::*;
    let p_vec = _mm_set1_epi16(p);
    let inv_vec = _mm_set1_epi16(256 - p);
    let nbytes = len.min(TOTAL_LEDS) * 3;
    let prev_bytes = std::slice::from_raw_parts(prev.as_ptr() as *const u8, nbytes);
    let curr_bytes = std::slice::from_raw_parts_mut(curr.as_mut_ptr() as *mut u8, nbytes);

    let chunks = prev_bytes.len() / 8;
    for i in 0..chunks {
        let off = i * 8;
        let pv = _mm_cvtepu8_epi16(_mm_loadl_epi64(prev_bytes.as_ptr().add(off) as *const __m128i));
        let cv = _mm_cvtepu8_epi16(_mm_loadl_epi64(curr_bytes.as_ptr().add(off) as *const __m128i));
        let sum = _mm_add_epi16(_mm_mullo_epi16(pv, inv_vec), _mm_mullo_epi16(cv, p_vec));
        let shifted = _mm_srli_epi16(sum, 8);
        let packed = _mm_packus_epi16(shifted, shifted);
        _mm_storel_epi64(curr_bytes.as_mut_ptr().add(off) as *mut __m128i, packed);
    }
    for i in (chunks * 8)..prev_bytes.len() {
        let pv = prev_bytes[i] as u16;
        let cv = curr_bytes[i] as u16;
        curr_bytes[i] = ((pv * (256 - p as u16) + cv * p as u16) >> 8) as u8;
    }
}

fn auto_2d_dims(virt_len: usize) -> (usize, usize) {
    if virt_len <= 1 {
        return (1, 1);
    }
    let target = virt_len.min(TOTAL_LEDS);
    let s = (target as f64).sqrt() as usize;
    let mut d = s.max(1);
    while d >= 2 {
        if target % d == 0 && (target / d) <= d * 4 {
            return (target / d, d);
        }
        d -= 1;
    }
    for cols in (1..=s.max(1)).rev() {
        let rows = target.div_ceil(cols).max(1);
        if cols.saturating_mul(rows) <= TOTAL_LEDS {
            return (cols.max(rows), cols.min(rows));
        }
    }
    (target, 1)
}

/// Renders one complete frame into `physical_buf` with zero per-frame heap allocations.
#[allow(clippy::too_many_arguments)]
pub fn render_frame(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    rt_chan: Option<&RealtimeChannel>,
    audio_chan: Option<&AudioChannel>,
    media: Option<&TextMediaState>,
    frame_idx: u64,
    gamma_lut: &[u16; 4096],
    default_palettes: &[Palette],
    particles: &mut ParticlePool,
    logical_buf: &mut [[u8; 3]; TOTAL_LEDS],
    particle_buf: &mut [[u8; 3]; TOTAL_LEDS],
    physical_buf: &mut [u8; TOTAL_LEDS * 3],
) -> (bool, Option<&'static str>) {
    render_frame_with_fx(
        cfg,
        ledmap,
        rt_chan,
        audio_chan,
        media,
        frame_idx,
        gamma_lut,
        default_palettes,
        particles,
        None,
        None,
        logical_buf,
        particle_buf,
        physical_buf,
    )
}

/// Renders one complete frame including stateful FX-engine modes (`fx >= 255`).
#[allow(clippy::too_many_arguments)]
pub fn render_frame_with_fx(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    rt_chan: Option<&RealtimeChannel>,
    audio_chan: Option<&AudioChannel>,
    media: Option<&TextMediaState>,
    frame_idx: u64,
    gamma_lut: &[u16; 4096],
    default_palettes: &[Palette],
    particles: &mut ParticlePool,
    fx_pool: Option<&mut SegFxPool>,
    prev_frame: Option<&[[u8; 3]; TOTAL_LEDS]>,
    logical_buf: &mut [[u8; 3]; TOTAL_LEDS],
    particle_buf: &mut [[u8; 3]; TOTAL_LEDS],
    physical_buf: &mut [u8; TOTAL_LEDS * 3],
) -> (bool, Option<&'static str>) {
    let mut scratch_pal = Palette {
        id: usize::MAX,
        name: String::new(),
        stops: Vec::with_capacity(3),
    };
    let mut seg_meta = Vec::new();
    let mut active_fx_ids = Vec::new();
    let mut active_particle_ids = Vec::new();
    let mut text_chars_cache = (String::new(), Vec::new());
    render_frame_with_fx_inner(
        cfg,
        ledmap,
        rt_chan,
        audio_chan,
        media,
        frame_idx,
        frame_idx,
        false,
        gamma_lut,
        default_palettes,
        &mut scratch_pal,
        &mut seg_meta,
        &mut active_fx_ids,
        &mut active_particle_ids,
        &mut text_chars_cache,
        particles,
        fx_pool,
        prev_frame,
        logical_buf,
        particle_buf,
        physical_buf,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_frame_with_fx_inner(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    rt_chan: Option<&RealtimeChannel>,
    audio_chan: Option<&AudioChannel>,
    media: Option<&TextMediaState>,
    frame_idx: u64,
    dither_frame_idx: u64,
    skip_physical_flush: bool,
    gamma_lut: &[u16; 4096],
    default_palettes: &[Palette],
    scratch_pal: &mut Palette,
    seg_meta: &mut Vec<(u8, usize, usize)>,
    active_fx_ids: &mut Vec<u8>,
    active_particle_ids: &mut Vec<u8>,
    text_chars_cache: &mut (String, Vec<char>),
    particles: &mut ParticlePool,
    mut fx_pool: Option<&mut SegFxPool>,
    prev_frame: Option<&[[u8; 3]; TOTAL_LEDS]>,
    logical_buf: &mut [[u8; 3]; TOTAL_LEDS],
    particle_buf: &mut [[u8; 3]; TOTAL_LEDS],
    physical_buf: &mut [u8; TOTAL_LEDS * 3],
) -> (bool, Option<&'static str>) {
    logical_buf.fill([0, 0, 0]);
    physical_buf.fill(0);

    let mut rt_active = false;
    let mut rt_proto = None;

    if let Some(chan) = rt_chan {
        let rt = chan.latest.load();
        if rt.is_active() {
            rt_active = true;
            rt_proto = rt.active_protocol;
            for (i, px) in logical_buf.iter_mut().enumerate() {
                let b = i * 3;
                *px = [rt.rgb[b], rt.rgb[b + 1], rt.rgb[b + 2]];
            }
        }
    }

    let audio_guard = audio_chan.map(|a| a.latest.load());
    let mut demo_audio = AudioFrame::default();
    let audio: &AudioFrame = match audio_guard.as_ref().filter(|a| a.is_active()) {
        Some(live) => live,
        None => {
            // Gentle synthetic beat/spectrum fallback so AudioReactive & LedFx effects
            // visibly animate in the Web UI when no live mic/AudioSync stream is active.
            let beat_phase = (frame_idx / 8) as u8;
            let vol = (((frame_idx * 7) & 0x7F) as u8).saturating_add(90);
            demo_audio.volume = vol;
            demo_audio.volume_smth = vol;
            demo_audio.peak = (frame_idx % 120) < 8;
            for (b, bin) in demo_audio.fft_bins.iter_mut().enumerate() {
                *bin = ((beat_phase.wrapping_add((b as u8).wrapping_mul(23))) & 0x7F).saturating_add(80);
            }
            &demo_audio
        }
    };

    let mut used_text_cache = false;
    if !rt_active && cfg.on {
        let mut seen_ids = [false; 256];
        for s in &cfg.segments {
            seen_ids[s.id.min(255)] = true;
        }
        let mut used_ids = [false; 256];
        let mut next_free = 0usize;
        seg_meta.clear();
        active_fx_ids.clear();
        active_particle_ids.clear();
        for s in &cfg.segments {
            let raw = s.id.min(255) as u8;
            let pool_id = if !used_ids[raw as usize] {
                used_ids[raw as usize] = true;
                raw
            } else {
                while next_free < 256 && seen_ids[next_free] {
                    next_free += 1;
                }
                if next_free < 256 {
                    let id = next_free as u8;
                    seen_ids[next_free] = true;
                    used_ids[next_free] = true;
                    next_free += 1;
                    id
                } else {
                    raw
                }
            };
            let s_start = s.start.min(TOTAL_LEDS);
            let s_end = s.start.saturating_add(s.len).min(TOTAL_LEDS);
            seg_meta.push((pool_id, s_start, s_end.saturating_sub(s_start)));
            if s.fx >= 255 {
                active_fx_ids.push(pool_id);
            } else if (39..=41).contains(&s.fx) {
                active_particle_ids.push(pool_id);
            }
        }
        if let Some(pool) = fx_pool.as_deref_mut() {
            pool.retain_active_split(active_fx_ids, active_particle_ids);
        }
        let now_ms = (frame_idx.saturating_mul(1000) / TARGET_FPS) as u32;
        let copy_src: &[[u8; 3]] = prev_frame
            .map(|b| &b[..])
            .unwrap_or(&[][..]);

        for (seg_idx, seg) in cfg.segments.iter().enumerate() {
            let pool_id = seg_meta[seg_idx].0;
            if !seg.on || seg.len == 0 {
                continue;
            }
            let palette = selectable_palette_cached(
                seg.pal,
                &cfg.custom_palettes,
                default_palettes,
                scratch_pal,
            );

            let seg_start = seg.start.min(TOTAL_LEDS);
            let seg_end = seg.start.saturating_add(seg.len).min(TOTAL_LEDS);
            let actual_len = seg_end.saturating_sub(seg_start);

            let group = seg.grouping.clamp(1, TOTAL_LEDS);
            let spacing = seg.spacing.min(TOTAL_LEDS);
            let stride = group.saturating_add(spacing).max(1);
            let eff_len = (actual_len.saturating_add(stride - 1) / stride)
                .saturating_mul(group)
                .max(1);
            // Number of logical effect steps (1 per group)
            let virt_len = (actual_len.saturating_add(stride - 1) / stride).max(1);
            let _ = eff_len;

            if seg.fx >= 255 {
                if let Some(pool) = fx_pool.as_deref_mut() {
                    let defaults: FxDefaults = fx_non_ps_defaults(seg.fx)
                        .or_else(|| fx_ps_defaults(seg.fx))
                        .unwrap_or_default();
                    let is_2d_mode = fx_non_ps_is_2d(seg.fx) || fx_ps_is_2d(seg.fx);
                    let (seg_is_2d, seg_w, seg_h, pix_len) = if is_2d_mode && ledmap.matrix_2d.enabled {
                        let w = ledmap.matrix_2d.width.clamp(1, TOTAL_LEDS);
                        let h = ledmap.matrix_2d.height.clamp(1, (TOTAL_LEDS / w).max(1));
                        let pl = (w * h).max(1);
                        (true, w, h, pl)
                    } else if is_2d_mode {
                        let (w, h) = auto_2d_dims(virt_len);
                        (true, w, h, w.saturating_mul(h).min(TOTAL_LEDS).max(1))
                    } else {
                        (false, virt_len, 1, virt_len)
                    };

                    let state = pool.get_mut(pool_id);
                    state.prepare(seg.fx, pix_len, seg_w, seg_h);
                    let elapsed = now_ms.wrapping_sub(state.last_run_ms);
                    let is_init = state.call == 0 || elapsed > 250;
                    let steps = if is_init {
                        state.last_run_ms = now_ms;
                        1u32
                    } else {
                        (elapsed / FRAMETIME_FIXED).min(6)
                    };
                    for _ in 0..steps {
                        if !is_init {
                            state.last_run_ms = state.last_run_ms.wrapping_add(FRAMETIME_FIXED);
                        }
                        let step_now_ms = state.last_run_ms;
                        let mut ctx = SegFxCtx {
                            state,
                            seg_id: pool_id,
                            len: pix_len,
                            width: seg_w,
                            height: seg_h,
                            is_2d: seg_is_2d,
                            speed: seg.sx,
                            intensity: seg.ix,
                            palette_id: seg.pal,
                            palette,
                            // Kept as WHITE because `mode_tricolor_chase` / `mode_tri_fade` expect a visible
                            // 3rd color while `SegmentConfig::col` only stores 2 colors.
                            colors: [
                                rgb_to_color(seg.col[0]),
                                rgb_to_color(seg.col[1]),
                                WHITE,
                            ],
                            c1: defaults.c1,
                            c2: defaults.c2,
                            c3: defaults.c3,
                            o1: defaults.o1,
                            o2: defaults.o2,
                            o3: defaults.o3,
                            cct: 128,
                            offset: seg.offset,
                            // Post-loop reverses `eff_idx`, so pass `false` here to avoid double-reversing.
                            reverse: false,
                            now_ms: step_now_ms,
                            frametime_ms: FRAMETIME_FIXED,
                            audio,
                            tz_offset_mins: cfg.tz_offset_mins,
                            media,
                            all_logical_prev: copy_src,
                            all_segments_meta: &seg_meta[..],
                            palette_blend: 0,
                        };
                        let handled = run_fx_non_ps_mode(seg.fx, &mut ctx)
                            || run_fx_ps_mode(seg.fx, &mut ctx);
                        if handled {
                            ctx.state.call = ctx.state.call.wrapping_add(1);
                        } else {
                            break;
                        }
                    }

                    let use_mat_map = seg_is_2d && ledmap.matrix_2d.enabled;
                    for i in 0..actual_len {
                        if stride > 1 && (i % stride) >= group {
                            continue;
                        }
                        let mut eff_idx = ((i / stride).saturating_add(seg.offset)) % virt_len;
                        if seg.reverse {
                            eff_idx = virt_len - 1 - eff_idx;
                        }
                        if seg.mirror && eff_idx >= virt_len / 2 {
                            eff_idx = virt_len - 1 - eff_idx;
                        }
                        let pidx = if use_mat_map {
                            let (mx, my) = ledmap.matrix_2d.index_to_xy(eff_idx);
                            let idx_2d = my.saturating_mul(seg_w).saturating_add(mx);
                            if mx < seg_w && my < seg_h && idx_2d < state.pixels.len() {
                                idx_2d
                            } else {
                                continue;
                            }
                        } else if eff_idx < state.pixels.len() {
                            eff_idx
                        } else {
                            continue;
                        };
                        let px = color_to_rgb(state.pixels[pidx]);
                        let target = seg_start.saturating_add(i);
                        logical_buf[target] = seg.blend.blend(logical_buf[target], px, seg.bri);
                    }
                }
                continue;
            }

            if (39..=41).contains(&seg.fx) {
                particle_buf[..virt_len].fill([0, 0, 0]);
                let p_pool = if let Some(pool) = fx_pool.as_deref_mut() {
                    pool.legacy_particles_mut(pool_id, seg.fx as u8, virt_len)
                } else {
                    &mut *particles
                };
                p_pool.step_at_ms(
                    now_ms,
                    virt_len,
                    seg.fx as u8,
                    seg.sx,
                    palette,
                    &mut particle_buf[..virt_len],
                );
                for i in 0..actual_len {
                    if stride > 1 && (i % stride) >= group {
                        continue;
                    }
                    let mut eff_idx = ((i / stride).saturating_add(seg.offset)) % virt_len;
                    if seg.reverse {
                        eff_idx = virt_len - 1 - eff_idx;
                    }
                    if seg.mirror && eff_idx >= virt_len / 2 {
                        eff_idx = virt_len - 1 - eff_idx;
                    }
                    let target = seg_start.saturating_add(i);
                    logical_buf[target] =
                        seg.blend.blend(logical_buf[target], particle_buf[eff_idx], seg.bri);
                }
                continue;
            }

            let use_matrix = ledmap.matrix_2d.enabled;
            let matrix_dims = if use_matrix {
                let w = ledmap.matrix_2d.width.clamp(1, TOTAL_LEDS);
                let h = ledmap.matrix_2d.height.clamp(1, (TOTAL_LEDS / w).max(1));
                (w, h)
            } else {
                (50, 44)
            };
            let text_use_cache = if seg.fx == 200 {
                if let Some(m) = media {
                    if !m.text.is_ascii() {
                        used_text_cache = true;
                        if text_chars_cache.0 != m.text {
                            text_chars_cache.0.clear();
                            text_chars_cache.0.push_str(&m.text);
                            text_chars_cache.1.clear();
                            text_chars_cache.1.extend(m.text.chars());
                            if text_chars_cache.0.capacity()
                                > text_chars_cache.0.len().saturating_mul(4).max(4096)
                            {
                                text_chars_cache
                                    .0
                                    .shrink_to(text_chars_cache.0.len().max(256));
                            }
                            if text_chars_cache.1.capacity()
                                > text_chars_cache.1.len().saturating_mul(4).max(4096)
                            {
                                text_chars_cache
                                    .1
                                    .shrink_to(text_chars_cache.1.len().max(256));
                            }
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            for i in 0..actual_len {
                if stride > 1 && (i % stride) >= group {
                    continue;
                }
                let mut eff_idx = ((i / stride).saturating_add(seg.offset)) % virt_len;
                if seg.reverse {
                    eff_idx = virt_len - 1 - eff_idx;
                }
                if seg.mirror && eff_idx >= virt_len / 2 {
                    eff_idx = virt_len - 1 - eff_idx;
                }

                let matrix_xy = if use_matrix {
                    let (x, y) = ledmap.matrix_2d.index_to_xy(eff_idx);
                    // Validate mapped coordinate via xy_to_index
                    ledmap.matrix_2d.xy_to_index(x, y).map(|_| (x, y))
                } else {
                    None
                };

                let px = if seg.fx == 200 {
                    let (mx, my) = matrix_xy.unwrap_or((eff_idx, 0));
                    media.map_or(seg.col[0], |m| {
                        if text_use_cache {
                            m.render_text_pixel_cached(
                                &text_chars_cache.1,
                                mx,
                                my,
                                frame_idx,
                                seg.sx,
                                seg.col[0],
                                seg.col[1],
                            )
                        } else {
                            m.render_text_pixel(mx, my, frame_idx, seg.sx, seg.col[0], seg.col[1])
                        }
                    })
                } else if seg.fx == 201 {
                    let gw = media.map(|m| m.gif.width).unwrap_or(8).max(1);
                    let (mx, my) = matrix_xy.unwrap_or((eff_idx % gw, eff_idx / gw));
                    media.map_or(seg.col[0], |m| m.render_gif_pixel(mx, my, frame_idx))
                } else {
                    render_effect_pixel_dims(
                        seg.fx,
                        eff_idx,
                        virt_len,
                        frame_idx,
                        seg.sx,
                        seg.ix,
                        seg.col[0],
                        seg.col[1],
                        palette,
                        matrix_xy,
                        matrix_dims,
                        audio,
                    )
                };

                let target = seg_start.saturating_add(i);
                logical_buf[target] = seg.blend.blend(logical_buf[target], px, seg.bri);
            }
        }
    }
    if !used_text_cache
        && (text_chars_cache.0.capacity() > 4096 || text_chars_cache.1.capacity() > 4096)
    {
        text_chars_cache.0.clear();
        text_chars_cache.0.shrink_to_fit();
        text_chars_cache.1.clear();
        text_chars_cache.1.shrink_to_fit();
    }

    if skip_physical_flush {
        return (rt_active, rt_proto);
    }

    let bright_scale = if cfg.on { (cfg.bri as u32 * 4095) / 255 } else { 0 };
    // Use 16-frame temporal dithering only at high FPS (>= 200 Hz) where the cycle is invisible;
    // at lower FPS use static round-to-nearest (+8) so dimmed colors never shimmer/flicker.
    let eff_fps = cfg.target_fps.clamp(10, cfg.max_fps.clamp(10, 1000));
    let dither = if eff_fps >= 200 {
        DITHER_BAYER16[(dither_frame_idx & 0x0F) as usize]
    } else {
        8
    };
    let total_physical = total_physical_leds(cfg);

    for (logical_idx, rgb) in logical_buf.iter().enumerate() {
        let primary = ledmap.resolve(logical_idx, total_physical);
        let extra = ledmap.clones.get(logical_idx).filter(|c| !c.is_empty());
        if primary.is_none() && extra.is_none() {
            continue;
        }
        let mut out_rgb = [0u8; 3];
        for c in 0..3 {
            let lut_idx = ((rgb[c] as u32 * bright_scale) / 255).min(4095) as usize;
            let fixed = gamma_lut[lut_idx];
            out_rgb[c] = ((fixed + dither) >> 4).min(255) as u8;
        }
        if let Some(phys_idx) = primary {
            let base = phys_idx * 3;
            physical_buf[base] = out_rgb[0];
            physical_buf[base + 1] = out_rgb[1];
            physical_buf[base + 2] = out_rgb[2];
        }
        if let Some(clones) = extra {
            for &c_phys in clones {
                if c_phys < TOTAL_LEDS {
                    let cb = c_phys * 3;
                    physical_buf[cb] = out_rgb[0];
                    physical_buf[cb + 1] = out_rgb[1];
                    physical_buf[cb + 2] = out_rgb[2];
                }
            }
        }
    }

    flush_physical_post_process(cfg, physical_buf);

    (rt_active, rt_proto)
}

/// Apply per-output ABL, shared PSU-group ABL, and wire color-order swizzle consistently
/// across both steady-state and transition frames.
fn flush_physical_post_process(cfg: &EngineConfig, physical_buf: &mut [u8; TOTAL_LEDS * 3]) {
    let mut offset_leds = 0usize;
    for out in &cfg.outputs {
        let end_leds = offset_leds.saturating_add(out.led_count).min(TOTAL_LEDS);
        if end_leds > offset_leds {
            let slice = &mut physical_buf[offset_leds * 3..end_leds * 3];
            apply_abl(slice, out.abl_max_ma, out.ma_per_channel);
        }
        offset_leds = end_leds;
    }

    // Per-PSU group ABL aggregation (prevents overloading shared 5V power supplies)
    if !cfg.psu_limits_ma.is_empty() {
        let mut group_ma = [0u64; 256];
        let mut off = 0usize;
        for out in &cfg.outputs {
            let end = off.saturating_add(out.led_count).min(TOTAL_LEDS);
            if end > off {
                let ma = estimate_ma(&physical_buf[off * 3..end * 3], out.ma_per_channel);
                group_ma[out.psu_group as usize] =
                    group_ma[out.psu_group as usize].saturating_add(ma);
            }
            off = end;
        }
        let mut off = 0usize;
        for out in &cfg.outputs {
            let end = off.saturating_add(out.led_count).min(TOTAL_LEDS);
            if end > off {
                if let Some(&limit) = cfg.psu_limits_ma.get(&out.psu_group) {
                    let total = group_ma[out.psu_group as usize];
                    if limit > 0 && total > limit as u64 {
                        let scale = (limit as u64 * 256) / total;
                        scale_rgb(&mut physical_buf[off * 3..end * 3], scale);
                    }
                }
            }
            off = end;
        }
    }

    let mut offset_leds = 0usize;
    for out in &cfg.outputs {
        let end_leds = offset_leds.saturating_add(out.led_count).min(TOTAL_LEDS);
        if end_leds > offset_leds {
            out.color_order
                .apply_slice(&mut physical_buf[offset_leds * 3..end_leds * 3]);
        }
        offset_leds = end_leds;
    }
}

#[cfg(target_os = "linux")]
fn configure_realtime_thread() {
    #[repr(C)]
    struct SchedParam {
        sched_priority: i32,
    }
    const SCHED_FIFO: i32 = 1;
    const PR_SET_TIMERSLACK: i32 = 29;
    extern "C" {
        fn pthread_self() -> usize;
        fn pthread_setschedparam(thread: usize, policy: i32, param: *const SchedParam) -> i32;
        fn sched_setaffinity(pid: i32, cpusetsize: usize, mask: *const [usize; 16]) -> i32;
        fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
    }
    unsafe {
        let param = SchedParam { sched_priority: 80 };
        let _ = pthread_setschedparam(pthread_self(), SCHED_FIFO, &param);
        let _ = prctl(PR_SET_TIMERSLACK, 1, 0, 0, 0);
        if let Ok(n) = std::thread::available_parallelism() {
            let cores = n.get();
            if cores >= 2 {
                let target_core = (cores - 1).min(usize::BITS as usize - 1);
                let mut set = [0usize; 16];
                set[0] = 1usize << target_core;
                let _ = sched_setaffinity(0, std::mem::size_of::<[usize; 16]>(), &set);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_realtime_thread() {}

fn only_bri_changed(prev: &EngineConfig, curr: &EngineConfig) -> bool {
    prev.on == curr.on
        && prev.bri != curr.bri
        && prev.target_fps == curr.target_fps
        && prev.transition_style == curr.transition_style
        && prev.psu_limits_ma == curr.psu_limits_ma
        && prev.outputs.len() == curr.outputs.len()
        && prev.outputs.iter().zip(curr.outputs.iter()).all(|(a, b)| {
            a.name == b.name
                && a.addr == b.addr
                && a.led_count == b.led_count
                && a.pins == b.pins
                && a.leds_per_pin == b.leds_per_pin
                && a.pin_lengths == b.pin_lengths
                && a.color_order == b.color_order
                && a.abl_max_ma == b.abl_max_ma
                && a.ma_per_channel == b.ma_per_channel
                && a.psu_group == b.psu_group
        })
        && prev.custom_palettes.len() == curr.custom_palettes.len()
        && prev
            .custom_palettes
            .iter()
            .zip(curr.custom_palettes.iter())
            .all(|(a, b)| a.id == b.id && a.name == b.name && a.stops == b.stops)
        && prev.segments.len() == curr.segments.len()
        && prev
            .segments
            .iter()
            .zip(curr.segments.iter())
            .all(|(a, b)| {
                a.id == b.id
                    && a.start == b.start
                    && a.len == b.len
                    && a.offset == b.offset
                    && a.grouping == b.grouping
                    && a.spacing == b.spacing
                    && a.reverse == b.reverse
                    && a.mirror == b.mirror
                    && a.on == b.on
                    && a.bri == b.bri
                    && a.col == b.col
                    && a.fx == b.fx
                    && a.sx == b.sx
                    && a.ix == b.ix
                    && a.pal == b.pal
                    && a.blend == b.blend
            })
}

pub fn run_render_loop(
    config_store: Arc<ArcSwap<EngineConfig>>,
    ledmap_store: Arc<ArcSwap<LedMap>>,
    rt_chan: Arc<RealtimeChannel>,
    audio_chan: Arc<AudioChannel>,
    media_store: Arc<ArcSwap<TextMediaState>>,
    telemetry: Arc<Mutex<Telemetry>>,
    preview_rgb: Arc<ArcSwap<Vec<u8>>>,
    ddp_enabled: Arc<AtomicBool>,
    test_override: Arc<ArcSwap<Option<TestOverride>>>,
    pico_status: Arc<ArcSwap<PicoStatusSnapshot>>,
) {
    configure_realtime_thread();
    let mut sender = DdpSender::new().expect("Failed to bind DDP UDP socket");
    let gamma_lut = build_gamma_lut();
    let default_palettes = builtin_palettes();
    let mut scratch_pal = Palette {
        id: usize::MAX,
        name: String::new(),
        stops: Vec::with_capacity(3),
    };

    let mut prev_logical_buf: Box<[[u8; 3]; TOTAL_LEDS]> =
        vec![[0u8; 3]; TOTAL_LEDS].into_boxed_slice().try_into().unwrap();
    let mut logical_buf: Box<[[u8; 3]; TOTAL_LEDS]> =
        vec![[0u8; 3]; TOTAL_LEDS].into_boxed_slice().try_into().unwrap();
    let mut particle_buf: Box<[[u8; 3]; TOTAL_LEDS]> =
        vec![[0u8; 3]; TOTAL_LEDS].into_boxed_slice().try_into().unwrap();
    let mut physical_buf: Box<[u8; TOTAL_LEDS * 3]> =
        vec![0u8; TOTAL_LEDS * 3].into_boxed_slice().try_into().unwrap();
    let mut prev_cfg = config_store.load_full();
    let mut cached_out_addrs: Vec<Option<SocketAddr>> = prev_cfg
        .outputs
        .iter()
        .map(|o| o.addr.parse::<SocketAddr>().ok())
        .collect();
    let mut prev_active_len: usize = 0;
    let mut prev_eff_bri: u8 = if prev_cfg.on { prev_cfg.bri } else { 0 };
    let mut last_eff_bri: u8 = prev_eff_bri;
    let mut particles = ParticlePool::default();
    let mut fx_pool = SegFxPool::default();
    let mut seg_meta: Vec<(u8, usize, usize)> = Vec::new();
    let mut active_fx_ids: Vec<u8> = Vec::new();
    let mut active_particle_ids: Vec<u8> = Vec::new();
    let mut text_chars_cache: (String, Vec<char>) = (String::new(), Vec::new());
    let mut heap_targets: Vec<(SocketAddr, &'static [u8])> = Vec::new();
    let mut preview_pool: Vec<Arc<Vec<u8>>> = Vec::with_capacity(3);
    let mut raw_sum_per_out: Vec<u64> = Vec::new();
    let mut out_ranges: Vec<(usize, usize)> = Vec::new();
    let mut prev_power_outputs: Vec<PowerOutputStat> = Vec::new();
    let mut copy_snapshot: Box<[[u8; 3]; TOTAL_LEDS]> =
        vec![[0u8; 3]; TOTAL_LEDS].into_boxed_slice().try_into().unwrap();
    let mut locked_mask: Vec<bool> = Vec::new();
    let mut saved_locked: Vec<(usize, [u8; 3])> = Vec::new();
    let mut saved_logical: Vec<(usize, [u8; 3])> = Vec::new();
    let mut power_counted: Vec<bool> = vec![false; TOTAL_LEDS];

    let loop_start = Instant::now();
    let mut frame_idx: u64 = 0;
    let mut next_tick = Instant::now();
    let mut fps_timer = Instant::now();
    let mut preview_timer = Instant::now();
    let mut fps_frames = 0u64;
    let mut prev_frame_start: Option<Instant> = None;
    let mut last_cfg_ptr = Arc::as_ptr(&prev_cfg);
    let mut last_target_fps: u32 = prev_cfg.target_fps.clamp(10, prev_cfg.max_fps.clamp(10, 1000));
    let mut trans_start: Option<Instant> = None;
    let mut trans_duration_ms: u64 = 0;
    let mut trans_power_toggle = false;
    let mut was_test_active = false;
    let mut off_flush_frames: u8 = 5;
    let mut lag_mon = LagMonitor::new();

    loop {
        let frame_start = Instant::now();
        let frame_delta_us = prev_frame_start
            .map(|p| frame_start.duration_since(p).as_micros() as u64)
            .unwrap_or(0);
        prev_frame_start = Some(frame_start);

        let cfg = config_store.load();
        let ledmap = ledmap_store.load();
        let media = media_store.load();
        let active_test = test_override.load();
        let is_test_now = active_test.is_some();

        let max_fps = cfg.max_fps.clamp(10, 1000);
        let target_fps = cfg.target_fps.clamp(10, max_fps);
        if target_fps != last_target_fps {
            last_target_fps = target_fps;
            fps_frames = 0;
            fps_timer = Instant::now();
            next_tick = Instant::now();
            prev_frame_start = None;
            lag_mon.reset_window();
        }
        let fps = target_fps as u64;
        let budget_us = 1_000_000 / fps;
        let frame_budget = Duration::from_micros(budget_us);

        let curr_ptr = Arc::as_ptr(&cfg);
        let cfg_changed = curr_ptr != last_cfg_ptr;
        if cfg_changed {
            last_cfg_ptr = curr_ptr;
            cached_out_addrs.clear();
            cached_out_addrs.extend(cfg.outputs.iter().map(|o| o.addr.parse::<SocketAddr>().ok()));

            if is_test_now || was_test_active {
                // Never snapshot raw un-gamma'd test colors into prev_logical_buf.
                trans_start = None;
                trans_duration_ms = 0;
                trans_power_toggle = false;
            } else {
                let nl_bri_only = (cfg.nightlight.on || prev_cfg.nightlight.on)
                    && only_bri_changed(&prev_cfg, &cfg);
                if !nl_bri_only {
                    let t_ms = cfg.transition_override_ms.unwrap_or(cfg.transition_ms) as u64;
                    if t_ms == 0 {
                        trans_start = None;
                        trans_duration_ms = 0;
                        trans_power_toggle = false;
                    } else {
                        prev_active_len = prev_logical_buf
                            .iter()
                            .rposition(|px| *px != [0, 0, 0])
                            .map(|i| i + 1)
                            .unwrap_or(0)
                            .max(
                                logical_buf
                                    .iter()
                                    .rposition(|px| *px != [0, 0, 0])
                                    .map(|i| i + 1)
                                    .unwrap_or(0),
                            );
                        *prev_logical_buf = *logical_buf;
                        prev_eff_bri = last_eff_bri;
                        trans_power_toggle =
                            (prev_cfg.on != cfg.on) || (!cfg.on && trans_power_toggle);
                        trans_start = Some(frame_start);
                        trans_duration_ms = t_ms;
                    }
                }
            }
            prev_cfg = Arc::clone(&cfg);
        } else if was_test_active && !is_test_now {
            trans_start = None;
            trans_duration_ms = 0;
            trans_power_toggle = false;
        }

        let total_physical = total_physical_leds(&cfg);
        let t_render = Instant::now();
        let (rt_active, rt_proto, in_transition, test_active) =
            if let Some(ref ov) = **active_test {
                // Exception: Pico Fleet `Blink` intentionally blinks ALL pins on the target Pico
                // (including assigned/locked chains) to identify the physical controller.
                // `Solid` and `Pin Finder` (`Pin`) remain strictly unused-pins-only.
                let is_pico_blink = matches!(ov, TestOverride::PicoBlink { .. });
                let protect_active = !is_pico_blink
                    && matches!(ov, TestOverride::SolidAll { .. } | TestOverride::Pin { .. });
                let has_protected = !is_pico_blink
                    && cfg
                        .segments
                        .iter()
                        .any(|s| s.locked || (protect_active && s.on && s.len > 0));
                saved_locked.clear();
                saved_logical.clear();
                if has_protected {
                    let anim_frame =
                        (loop_start.elapsed().as_micros() * TARGET_FPS as u128 / 1_000_000) as u64;
                    let has_copy = cfg.segments.iter().any(|s| s.on && s.fx == 287);
                    // Skip overwriting copy_snapshot with raw un-gamma'd test colors.
                    if has_copy && !was_test_active {
                        *copy_snapshot = *logical_buf;
                    }
                    render_frame_with_fx_inner(
                        &cfg,
                        &ledmap,
                        Some(&rt_chan),
                        Some(&audio_chan),
                        Some(&media),
                        anim_frame,
                        frame_idx,
                        false,
                        &gamma_lut,
                        &default_palettes,
                        &mut scratch_pal,
                        &mut seg_meta,
                        &mut active_fx_ids,
                        &mut active_particle_ids,
                        &mut text_chars_cache,
                        &mut particles,
                        Some(&mut fx_pool),
                        if has_copy { Some(&*copy_snapshot) } else { None },
                        &mut logical_buf,
                        &mut particle_buf,
                        &mut physical_buf,
                    );
                    fill_segment_physical_mask(&cfg, &ledmap, &mut locked_mask, protect_active);
                    for (i, &is_protected) in locked_mask.iter().enumerate() {
                        if is_protected {
                            let b = i * 3;
                            saved_locked.push((
                                i,
                                [physical_buf[b], physical_buf[b + 1], physical_buf[b + 2]],
                            ));
                        }
                    }
                    for seg in &cfg.segments {
                        if !(seg.locked || (protect_active && seg.on && seg.len > 0)) {
                            continue;
                        }
                        let s = seg.start.min(TOTAL_LEDS);
                        let e = seg.start.saturating_add(seg.len).min(TOTAL_LEDS);
                        for k in s..e {
                            saved_logical.push((k, logical_buf[k]));
                        }
                    }
                }
                apply_test_override(
                    &cfg,
                    ov,
                    loop_start.elapsed().as_millis() as u64,
                    &mut logical_buf,
                    &mut physical_buf,
                );
                if has_protected {
                    for &(i, rgb) in &saved_locked {
                        let b = i * 3;
                        physical_buf[b] = rgb[0];
                        physical_buf[b + 1] = rgb[1];
                        physical_buf[b + 2] = rgb[2];
                    }
                    for &(k, rgb) in &saved_logical {
                        logical_buf[k] = rgb;
                    }
                }
                (true, Some("TEST"), false, true)
            } else {
                let anim_frame =
                    (loop_start.elapsed().as_micros() * TARGET_FPS as u128 / 1_000_000) as u64;
                let has_copy = cfg.segments.iter().any(|s| s.on && s.fx == 287);
                if has_copy && !was_test_active {
                    *copy_snapshot = *logical_buf;
                }
                let trans_prog: Option<u16> = if let Some(t0) = trans_start {
                    if trans_duration_ms == 0 {
                        trans_start = None;
                        trans_power_toggle = false;
                        None
                    } else {
                        let elapsed_ms =
                            frame_start.saturating_duration_since(t0).as_millis() as u64;
                        if elapsed_ms >= trans_duration_ms {
                            trans_start = None;
                            trans_power_toggle = false;
                            None
                        } else {
                            Some(((elapsed_ms.saturating_mul(256)) / trans_duration_ms) as u16)
                        }
                    }
                } else {
                    None
                };
                let (rta, rtp) = render_frame_with_fx_inner(
                    &cfg,
                    &ledmap,
                    Some(&rt_chan),
                    Some(&audio_chan),
                    Some(&media),
                    anim_frame,
                    frame_idx,
                    trans_prog.is_some(),
                    &gamma_lut,
                    &default_palettes,
                    &mut scratch_pal,
                    &mut seg_meta,
                    &mut active_fx_ids,
                    &mut active_particle_ids,
                    &mut text_chars_cache,
                    &mut particles,
                    Some(&mut fx_pool),
                    if has_copy { Some(&*copy_snapshot) } else { None },
                    &mut logical_buf,
                    &mut particle_buf,
                    &mut physical_buf,
                );

                let curr_eff_bri = if cfg.on { cfg.bri } else { 0 };
                if let Some(prog) = trans_prog {
                    let active_len = cfg
                        .segments
                        .iter()
                        .map(|s| s.start.saturating_add(s.len))
                        .max()
                        .unwrap_or(0)
                        .max(prev_active_len)
                        .min(TOTAL_LEDS);
                    if trans_power_toggle {
                        // Power toggle fade: preserve RGB and ramp `eff_bri` linearly (no double-fade).
                        if !cfg.on {
                            let n = prev_active_len.min(TOTAL_LEDS);
                            logical_buf[..n].copy_from_slice(&prev_logical_buf[..n]);
                        }
                    } else {
                        apply_transition_len(
                            &prev_logical_buf,
                            &mut logical_buf,
                            active_len,
                            prog,
                            cfg.transition_style,
                        );
                    }
                    let eff_bri = ((prev_eff_bri as u32 * (256 - prog as u32))
                        + (curr_eff_bri as u32 * prog as u32))
                        >> 8;
                    let bright_scale = (eff_bri * 4095) / 255;
                    let dither = if target_fps >= 200 {
                        DITHER_BAYER16[(frame_idx & 0x0F) as usize]
                    } else {
                        8
                    };
                    let flush_len = if rta { TOTAL_LEDS } else { active_len };
                    for logical_idx in 0..flush_len {
                        let primary = ledmap.resolve(logical_idx, total_physical);
                        let extra = ledmap.clones.get(logical_idx).filter(|c| !c.is_empty());
                        if primary.is_none() && extra.is_none() {
                            continue;
                        }
                        let rgb = logical_buf[logical_idx];
                        let mut out_rgb = [0u8; 3];
                        for c in 0..3 {
                            let lut_idx = ((rgb[c] as u32 * bright_scale) / 255).min(4095) as usize;
                            out_rgb[c] = ((gamma_lut[lut_idx] + dither) >> 4).min(255) as u8;
                        }
                        if let Some(phys_idx) = primary {
                            let base = phys_idx * 3;
                            physical_buf[base] = out_rgb[0];
                            physical_buf[base + 1] = out_rgb[1];
                            physical_buf[base + 2] = out_rgb[2];
                        }
                        if let Some(clones) = extra {
                            for &c_phys in clones {
                                if c_phys < TOTAL_LEDS {
                                    let cb = c_phys * 3;
                                    physical_buf[cb] = out_rgb[0];
                                    physical_buf[cb + 1] = out_rgb[1];
                                    physical_buf[cb + 2] = out_rgb[2];
                                }
                            }
                        }
                    }
                    flush_physical_post_process(&cfg, &mut physical_buf);
                    last_eff_bri = eff_bri as u8;
                    (rta, rtp, true, false)
                } else {
                    last_eff_bri = curr_eff_bri;
                    (rta, rtp, false, false)
                }
            };
        was_test_active = test_active;
        let render_us = t_render.elapsed().as_micros() as u64;

        // Interleaved dual-Pico DDP dispatch; supports standby mode (ddp_enabled=false) & power-off pause
        let t_udp = Instant::now();
        let should_send = if !ddp_enabled.load(Ordering::Relaxed) {
            false
        } else if test_active || !cfg.stop_udp_when_off || cfg.on || rt_active || in_transition {
            off_flush_frames = 5;
            true
        } else if off_flush_frames > 0 {
            off_flush_frames -= 1;
            true
        } else {
            false
        };
        if should_send {
            let ps = pico_status.load();
            let dummy_addr = SocketAddr::from(([0, 0, 0, 0], 0));
            let mut stack_targets: [(SocketAddr, &[u8]); 16] = [(dummy_addr, &[]); 16];
            let mut stack_len = 0usize;
            heap_targets.clear();
            let use_heap = cfg.outputs.len() > stack_targets.len();
            if use_heap && heap_targets.capacity() < cfg.outputs.len() {
                heap_targets.reserve(cfg.outputs.len());
            }
            let mut offset_leds = 0usize;
            for (idx, out) in cfg.outputs.iter().enumerate() {
                let end_leds = offset_leds.saturating_add(out.led_count).min(TOTAL_LEDS);
                let skip_offline = ps.checked_epoch_ms > 0
                    && ps
                        .nodes
                        .iter()
                        .find(|n| n.idx == idx)
                        .map(|n| !n.online || n.ip_conflict)
                        .unwrap_or(false);
                if end_leds > offset_leds && !skip_offline {
                    if let Some(addr) = cached_out_addrs.get(idx).copied().flatten() {
                        let slice = &physical_buf[offset_leds * 3..end_leds * 3];
                        if use_heap {
                            // SAFETY: `physical_buf` is not mutated during this block, and
                            // `heap_targets` is cleared immediately after `send_frames_interleaved`.
                            let static_slice: &'static [u8] =
                                unsafe { std::slice::from_raw_parts(slice.as_ptr(), slice.len()) };
                            heap_targets.push((addr, static_slice));
                        } else {
                            stack_targets[stack_len] = (addr, slice);
                            stack_len += 1;
                        }
                    }
                }
                offset_leds = end_leds;
            }
            if use_heap {
                let _ = sender.send_frames_interleaved(&heap_targets);
                heap_targets.clear();
            } else {
                let _ = sender.send_frames_interleaved(&stack_targets[..stack_len]);
            }
        }
        let udp_us = t_udp.elapsed().as_micros() as u64;

        // Publish ~30 FPS pre-gamma preview snapshot for Web UI sRGB <canvas>
        // (wall-clock gated so preview stays smooth at 60 FPS and doesn't spin faster at 400+ FPS)
        let preview_us = if preview_timer.elapsed() >= Duration::from_millis(33) {
            preview_timer = Instant::now();
            let t_prev = Instant::now();
            let preview_leds = cfg
                .outputs
                .iter()
                .fold(0usize, |a, o| a.saturating_add(o.led_count))
                .max(
                    cfg.segments
                        .iter()
                        .map(|s| s.start.saturating_add(s.len))
                        .max()
                        .unwrap_or(0),
                )
                .min(TOTAL_LEDS);
            let mut next_arc = preview_pool
                .iter()
                .position(|a| Arc::strong_count(a) == 1 && Arc::weak_count(a) == 0)
                .map(|i| preview_pool.swap_remove(i))
                .unwrap_or_else(|| Arc::new(Vec::with_capacity(preview_leds * 3)));
            if let Some(flat) = Arc::get_mut(&mut next_arc) {
                flat.clear();
                let needed = preview_leds * 3;
                if flat.capacity() < needed {
                    flat.reserve(needed);
                }
                for px in &logical_buf[..preview_leds] {
                    flat.extend_from_slice(px);
                }
            }
            let prev_arc = preview_rgb.swap(next_arc);
            if preview_pool.len() < 3 {
                preview_pool.push(prev_arc);
            }
            t_prev.elapsed().as_micros() as u64
        } else {
            0
        };

        let work_us = frame_start.elapsed().as_micros() as u64;

        next_tick += frame_budget;
        let before_pace = Instant::now();
        let sched_overshoot_us = if next_tick > before_pace {
            let rem = next_tick - before_pace;
            let spin_margin = (frame_budget / 2).min(Duration::from_micros(1_200));
            if rem > spin_margin {
                std::thread::sleep(rem - spin_margin);
            }
            while Instant::now() < next_tick {
                std::hint::spin_loop();
            }
            Instant::now().saturating_duration_since(next_tick).as_micros() as u64
        } else {
            let miss = before_pace.saturating_duration_since(next_tick);
            if miss > frame_budget {
                next_tick = before_pace;
            }
            0
        };

        frame_idx = frame_idx.wrapping_add(1);
        fps_frames += 1;
        let uptime_ms = loop_start.elapsed().as_millis() as u64;
        let fx0 = cfg.segments.first().map(|s| s.fx).unwrap_or(0);
        let seg_count = cfg.segments.len();

        lag_mon.on_frame(
            FrameTiming {
                uptime_ms,
                frame_idx,
                target_fps,
                budget_us,
                frame_delta_us,
                work_us,
                render_us,
                udp_us,
                preview_us,
                sched_overshoot_us,
                cfg_transition: cfg_changed || in_transition,
                fx: fx0,
                segments: seg_count,
            },
            current_epoch_ms,
        );

        let dt_fps = fps_timer.elapsed();
        if dt_fps >= Duration::from_secs(1) {
            let actual_fps = fps_frames as f32 / dt_fps.as_secs_f32();
            let (p99_us, max_frame_us, max_sched_us) = lag_mon.on_second_tick(
                uptime_ms,
                frame_idx,
                target_fps,
                actual_fps,
                fx0,
                seg_count,
                current_epoch_ms,
            );
            // Compute live current estimator telemetry once per second (negligible overhead)
            let mut power_tel = PowerTelemetry {
                abl_scale_pct: 100,
                ..Default::default()
            };
            let bright_scale = if cfg.on || in_transition {
                (last_eff_bri as u32 * 4095) / 255
            } else {
                0
            };
            raw_sum_per_out.clear();
            raw_sum_per_out.resize(cfg.outputs.len(), 0);
            // Build output boundary ranges [start, end)
            out_ranges.clear();
            if out_ranges.capacity() < cfg.outputs.len() {
                out_ranges.reserve(cfg.outputs.len());
            }
            let mut off_leds = 0usize;
            for out in &cfg.outputs {
                let end_leds = off_leds.saturating_add(out.led_count).min(TOTAL_LEDS);
                out_ranges.push((off_leds, end_leds));
                off_leds = end_leds;
            }
            let find_out_idx = |phys: usize| -> Option<usize> {
                out_ranges.iter().position(|&(s, e)| phys >= s && phys < e)
            };
            if !test_active && last_eff_bri > 0 && (cfg.on || in_transition) {
                power_counted.fill(false);
                for (li, rgb) in logical_buf.iter().enumerate() {
                    if *rgb == [0, 0, 0] {
                        continue;
                    }
                    let mut px_sum = 0u64;
                    for &ch in rgb {
                        let lut_idx = ((ch as u32 * bright_scale) / 255).min(4095) as usize;
                        px_sum += ((gamma_lut[lut_idx] + 8) >> 4).min(255) as u64;
                    }
                    if let Some(phys) = ledmap.resolve(li, total_physical) {
                        if phys < TOTAL_LEDS && !power_counted[phys] {
                            power_counted[phys] = true;
                            if let Some(oi) = find_out_idx(phys) {
                                raw_sum_per_out[oi] += px_sum;
                            }
                        }
                    }
                    if let Some(extra) = ledmap.clones.get(li) {
                        for &c_phys in extra {
                            if c_phys < TOTAL_LEDS && !power_counted[c_phys] {
                                power_counted[c_phys] = true;
                                if let Some(oi) = find_out_idx(c_phys) {
                                    raw_sum_per_out[oi] += px_sum;
                                }
                            }
                        }
                    }
                }
            }
            let mut outputs_buf = std::mem::take(&mut prev_power_outputs);
            outputs_buf.truncate(cfg.outputs.len());
            let mut group_seen = [false; 256];
            let mut group_out_limit = [0u64; 256];
            let mut group_has_unlimited = [false; 256];
            for (oi, out) in cfg.outputs.iter().enumerate() {
                let (s, e) = out_ranges[oi];
                let post_ma = if e > s {
                    estimate_ma(&physical_buf[s * 3..e * 3], out.ma_per_channel)
                } else {
                    0
                };
                let raw_ma = (raw_sum_per_out[oi] * out.ma_per_channel as u64) / 255;
                power_tel.raw_ma += raw_ma;
                power_tel.estimated_ma += post_ma;
                let g = out.psu_group as usize;
                group_seen[g] = true;
                if out.abl_max_ma > 0 {
                    group_out_limit[g] = group_out_limit[g].saturating_add(out.abl_max_ma as u64);
                } else {
                    group_has_unlimited[g] = true;
                }
                if let Some(slot) = outputs_buf.get_mut(oi) {
                    if slot.name != out.name {
                        slot.name.clear();
                        slot.name.push_str(&out.name);
                    }
                    slot.ma = post_ma;
                    slot.limit_ma = out.abl_max_ma;
                    slot.psu_group = out.psu_group;
                } else {
                    outputs_buf.push(PowerOutputStat {
                        name: out.name.clone(),
                        ma: post_ma,
                        limit_ma: out.abl_max_ma,
                        psu_group: out.psu_group,
                    });
                }
            }
            power_tel.outputs = outputs_buf;
            let mut total_limit = 0u64;
            for g in 0..256 {
                if !group_seen[g] {
                    continue;
                }
                let psu_cap = cfg.psu_limits_ma.get(&(g as u8)).copied().unwrap_or(0) as u64;
                let out_cap = group_out_limit[g];
                let g_cap = if psu_cap > 0 {
                    if !group_has_unlimited[g] && out_cap > 0 {
                        psu_cap.min(out_cap)
                    } else {
                        psu_cap
                    }
                } else {
                    out_cap
                };
                total_limit = total_limit.saturating_add(g_cap);
            }
            power_tel.limit_ma = total_limit;
            if !test_active && power_tel.raw_ma > 0 && power_tel.estimated_ma + 50 < power_tel.raw_ma {
                let any_limit = cfg.outputs.iter().any(|o| o.abl_max_ma > 0)
                    || cfg.psu_limits_ma.values().any(|&v| v > 0);
                if any_limit {
                    power_tel.abl_active = true;
                    power_tel.abl_scale_pct =
                        ((power_tel.estimated_ma * 100) / power_tel.raw_ma).min(100) as u8;
                }
            }

            if let Ok(mut t) = telemetry.try_lock() {
                t.fps = actual_fps;
                t.frame_count = frame_idx;
                t.last_frame_us = work_us;
                t.p99_us = p99_us;
                t.max_frame_us = max_frame_us;
                t.last_sched_overshoot_us = max_sched_us;
                t.realtime_active = rt_active;
                t.realtime_proto = rt_proto;
                prev_power_outputs = std::mem::replace(&mut t.power, power_tel).outputs;
                lag_mon.flush_into(&mut t.lag_log);
            } else {
                prev_power_outputs = power_tel.outputs;
            }
            fps_frames = 0;
            fps_timer = Instant::now();
        } else if lag_mon.has_pending() {
            if let Ok(mut t) = telemetry.try_lock() {
                t.last_frame_us = work_us;
                lag_mon.flush_into(&mut t.lag_log);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::SegmentConfig;
    use crate::color::BlendMode;

    #[test]
    fn gamma_lut_monotonic_and_bounded() {
        let lut = build_gamma_lut();
        assert_eq!(lut[0], 0);
        assert!(lut[4095] <= 4080);
        assert!(lut[2048] > lut[0] && lut[2048] < lut[4095]);
    }

    #[test]
    fn synthetic_400fps_frame_budget_benchmark() {
        let mut cfg = EngineConfig::default();
        cfg.segments = vec![
            SegmentConfig { id: 0, start: 0, len: 2200, fx: 9, blend: BlendMode::Replace, ..Default::default() },
            SegmentConfig { id: 1, start: 0, len: 1100, fx: 32, blend: BlendMode::Add, bri: 180, ..Default::default() },
            SegmentConfig { id: 2, start: 500, len: 1200, fx: 36, blend: BlendMode::Screen, bri: 160, ..Default::default() },
            SegmentConfig { id: 3, start: 0, len: 2200, fx: 39, blend: BlendMode::Add, bri: 200, ..Default::default() },
            SegmentConfig { id: 4, start: 1100, len: 1100, fx: 43, blend: BlendMode::Overlay, bri: 140, ..Default::default() },
            SegmentConfig { id: 5, start: 0, len: 2200, fx: 20, blend: BlendMode::Alpha, bri: 90, ..Default::default() },
        ];
        let mut ledmap = LedMap::default();
        ledmap.matrix_2d.enabled = true;
        ledmap.per_channel_skip = vec![0, 1, 0, 0, 1];

        let gamma_lut = build_gamma_lut();
        let default_palettes = builtin_palettes();
        let mut logical_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut particle_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut physical_buf = [0u8; TOTAL_LEDS * 3];
        let mut particles = ParticlePool::default();

        let frames = 1000usize;
        let mut times_us = Vec::with_capacity(frames);
        for f in 0..frames {
            let t0 = Instant::now();
            render_frame(
                &cfg,
                &ledmap,
                None,
                None,
                None,
                f as u64,
                &gamma_lut,
                &default_palettes,
                &mut particles,
                &mut logical_buf,
                &mut particle_buf,
                &mut physical_buf,
            );
            times_us.push(t0.elapsed().as_micros() as u64);
        }
        times_us.sort_unstable();
        let avg: u64 = times_us.iter().sum::<u64>() / frames as u64;
        let p99 = times_us[(frames * 99) / 100];
        println!("Synthetic 2200-LED 6-segment+particles frame time: avg={} us, p99={} us (budget=2500 us)", avg, p99);
        assert!(p99 < 10_000, "Frame time unexpectedly huge: {} us", p99);
    }

    #[test]
    fn sweep_all_effects_worst_case_timing() {
        let mut cfg = EngineConfig::default();
        let ledmap = LedMap::default();
        let gamma_lut = build_gamma_lut();
        let default_palettes = builtin_palettes();
        let mut logical_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut particle_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut physical_buf = [0u8; TOTAL_LEDS * 3];
        let mut particles = ParticlePool::default();
        let mut fx_pool = SegFxPool::default();

        let mut worst: Vec<(u64, usize)> = Vec::new();
        for fx in 0..crate::effects::EFFECT_NAMES.len() {
            cfg.segments[0].fx = fx;
            cfg.segments[0].len = 400;
            let t0 = Instant::now();
            for f in 0..10u64 {
                render_frame_with_fx(
                    &cfg,
                    &ledmap,
                    None,
                    None,
                    None,
                    f * 10,
                    &gamma_lut,
                    &default_palettes,
                    &mut particles,
                    Some(&mut fx_pool),
                    None,
                    &mut logical_buf,
                    &mut particle_buf,
                    &mut physical_buf,
                );
            }
            let avg_us = t0.elapsed().as_micros() as u64 / 10;
            worst.push((avg_us, fx));
        }
        worst.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        println!("Top 5 slowest effects (400 LEDs): {:?}", &worst[..5]);
    }

    #[test]
    fn bench_44_segments_profiles() {
        let ledmap = LedMap::default();
        let gamma_lut = build_gamma_lut();
        let default_palettes = builtin_palettes();
        let mut prev_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut logical_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut particle_buf = [[0u8; 3]; TOTAL_LEDS];
        let mut physical_buf = [0u8; TOTAL_LEDS * 3];
        let mut particles = ParticlePool::default();

        let run_profile = |name: &str, cfg: &EngineConfig, with_crossfade: bool, particles: &mut ParticlePool, prev_buf: &[[u8; 3]; TOTAL_LEDS], logical_buf: &mut [[u8; 3]; TOTAL_LEDS], particle_buf: &mut [[u8; 3]; TOTAL_LEDS], physical_buf: &mut [u8; TOTAL_LEDS * 3]| {
            let frames = 500usize;
            let mut times = Vec::with_capacity(frames);
            for f in 0..frames {
                let t0 = Instant::now();
                render_frame(cfg, &ledmap, None, None, None, f as u64, &gamma_lut, &default_palettes, particles, logical_buf, particle_buf, physical_buf);
                if with_crossfade {
                    apply_transition(prev_buf, logical_buf, (f & 0xFF) as u16, TransitionStyle::Crossfade);
                }
                times.push(t0.elapsed().as_micros() as u64);
            }
            times.sort_unstable();
            let avg: u64 = times.iter().sum::<u64>() / frames as u64;
            let p99 = times[(frames * 99) / 100];
            println!("44-seg [{}]: avg={} us, p99={} us", name, avg, p99);
        };

        // Case 1: 44x50 all on fx=252
        let mut c1 = EngineConfig::default();
        c1.segments = (0..44).map(|ch| SegmentConfig { id: ch, start: ch * 50, len: 50, fx: 252, ..Default::default() }).collect();
        run_profile("Case1 44x50 fx=252", &c1, false, &mut particles, &prev_buf, &mut logical_buf, &mut particle_buf, &mut physical_buf);

        // Case 2: 44x50 mixed top-5 slowest (252, 235, 243, 237, 241) + particles + Crossfade
        let slow = [252, 235, 243, 237, 241];
        let mut c2 = EngineConfig::default();
        c2.segments = (0..44).map(|ch| SegmentConfig {
            id: ch,
            start: ch * 50,
            len: 50,
            fx: if ch % 11 == 0 { 39 } else { slow[ch % slow.len()] },
            pal: ch % 72,
            ..Default::default()
        }).collect();
        prev_buf = logical_buf;
        run_profile("Case2 44x50 mixed+particles+crossfade", &c2, true, &mut particles, &prev_buf, &mut logical_buf, &mut particle_buf, &mut physical_buf);

        // Case 3: 44x50 base + 2 full-length (2200) Alpha/Overlay layers (46 segments)
        let mut c3 = c2.clone();
        c3.segments.push(SegmentConfig { id: 44, start: 0, len: 2200, fx: 20, blend: BlendMode::Alpha, bri: 90, ..Default::default() });
        c3.segments.push(SegmentConfig { id: 45, start: 0, len: 2200, fx: 37, blend: BlendMode::Overlay, bri: 120, ..Default::default() });
        run_profile("Case3 44x50 + 2x2200 Alpha/Overlay", &c3, false, &mut particles, &prev_buf, &mut logical_buf, &mut particle_buf, &mut physical_buf);
    }

    #[test]
    fn segmentation_mirror_reverse_grouping_spacing_and_blend() {
        let mut cfg = EngineConfig::default();
        cfg.bri = 255;
        cfg.outputs = vec![
            crate::automation::OutputConfig {
                name: "Test-1".into(),
                addr: "127.0.0.1:4048".into(),
                led_count: 1100,
                pins: 22,
                leds_per_pin: 50,
                pin_lengths: Vec::new(),
                color_order: crate::color::ColorOrder::Rgb,
                abl_max_ma: 0,
                ma_per_channel: 20,
                psu_group: 0,
            },
            crate::automation::OutputConfig {
                name: "Test-2".into(),
                addr: "127.0.0.1:4049".into(),
                led_count: 1100,
                pins: 22,
                leds_per_pin: 50,
                pin_lengths: Vec::new(),
                color_order: crate::color::ColorOrder::Rgb,
                abl_max_ma: 0,
                ma_per_channel: 20,
                psu_group: 1,
            },
        ];

        // Mirrored rainbow segment of 20 LEDs: pixel 0 must equal pixel 19, pixel 5 == pixel 14
        cfg.segments = vec![SegmentConfig {
            id: 0,
            start: 0,
            len: 20,
            fx: 9, // Rainbow
            mirror: true,
            ..Default::default()
        }];

        let ledmap = LedMap::default();
        let lut = build_gamma_lut();
        let pals = builtin_palettes();
        let mut particles = ParticlePool::default();
        let mut logical = [[0u8; 3]; TOTAL_LEDS];
        let mut pbuf = [[0u8; 3]; TOTAL_LEDS];
        let mut phys = [0u8; TOTAL_LEDS * 3];

        render_frame(&cfg, &ledmap, None, None, None, 10, &lut, &pals, &mut particles, &mut logical, &mut pbuf, &mut phys);
        assert_eq!(logical[0], logical[19], "mirror failed at endpoints");
        assert_eq!(logical[5], logical[14], "mirror failed at inner pixels");

        // Grouping=2, spacing=1: pixels 0,1 lit, pixel 2 dark (gap), pixels 3,4 lit, pixel 5 dark
        cfg.segments[0] = SegmentConfig {
            id: 0,
            start: 0,
            len: 12,
            fx: 0, // Solid
            bri: 255,
            col: [[200, 100, 50], [0, 0, 0]],
            grouping: 2,
            spacing: 1,
            ..Default::default()
        };
        render_frame(&cfg, &ledmap, None, None, None, 10, &lut, &pals, &mut particles, &mut logical, &mut pbuf, &mut phys);
        assert_eq!(logical[0], [200, 100, 50]);
        assert_eq!(logical[1], [200, 100, 50]);
        assert_eq!(logical[2], [0, 0, 0]);
        assert_eq!(logical[3], [200, 100, 50]);
        assert_eq!(logical[4], [200, 100, 50]);
        assert_eq!(logical[5], [0, 0, 0]);
    }

    #[test]
    fn all_89_fx_modes_render_and_default_cleanly() {
        assert_eq!(crate::effects::EFFECT_NAMES.len(), 344);
        let mut cfg = EngineConfig::default();
        cfg.bri = 255;
        let ledmap = LedMap::default();
        let lut = build_gamma_lut();
        let pals = builtin_palettes();
        let mut particles = ParticlePool::default();
        let mut fx_pool = SegFxPool::default();
        let mut logical = [[0u8; 3]; TOTAL_LEDS];
        let mut pbuf = [[0u8; 3]; TOTAL_LEDS];
        let mut phys = [0u8; TOTAL_LEDS * 3];

        for fx in 255..crate::effects::EFFECT_NAMES.len() {
            assert!(
                fx_non_ps_defaults(fx).is_some() || fx_ps_defaults(fx).is_some(),
                "missing defaults for fx {}",
                fx
            );
            cfg.segments[0].fx = fx;
            cfg.segments[0].len = 256;
            cfg.segments[0].bri = 255;
            cfg.segments[0].pal = 1;
            for step in 0..5u64 {
                render_frame_with_fx(
                    &cfg,
                    &ledmap,
                    None,
                    None,
                    None,
                    step * 10,
                    &lut,
                    &pals,
                    &mut particles,
                    Some(&mut fx_pool),
                    None,
                    &mut logical,
                    &mut pbuf,
                    &mut phys,
                );
            }
        }
    }

    #[test]
    fn lag_log_ring_buffer_caps_and_resets() {
        let mut log = LagLog::default();
        assert_eq!(log.capacity, LAG_LOG_CAPACITY);
        assert_eq!(log.events.len(), 0);

        for i in 0..300u64 {
            log.record(
                LagEvent {
                    seq: 0,
                    uptime_ms: i * 100,
                    epoch_ms: 1_700_000_000_000 + i * 100,
                    frame_idx: i * 40,
                    kind: if i % 2 == 0 {
                        LagKind::WorkOverrun
                    } else {
                        LagKind::SchedOvershoot
                    },
                    cause: "render_slow",
                    target_fps: 400,
                    actual_fps: 392.5,
                    budget_us: 2500,
                    frame_delta_us: 2800 + i,
                    work_us: 2600 + i,
                    render_us: 2400 + i,
                    udp_us: 100,
                    preview_us: 0,
                    sched_overshoot_us: 50,
                    fx: 9,
                    segments: 6,
                },
                true,
            );
        }

        assert_eq!(log.total_events, 300);
        assert_eq!(log.work_overruns, 150);
        assert_eq!(log.sched_overshoots, 150);
        assert_eq!(log.events.len(), LAG_LOG_CAPACITY);
        assert_eq!(log.events.front().unwrap().seq, 300 - LAG_LOG_CAPACITY as u64 + 1);
        assert_eq!(log.events.back().unwrap().seq, 300);
        assert_eq!(log.worst_work_us, 2600 + 299);

        log.clear();
        assert_eq!(log.total_events, 0);
        assert_eq!(log.events.len(), 0);
        assert_eq!(log.worst_work_us, 0);
    }

    #[test]
    fn lag_monitor_detects_overrun_sched_overshoot_and_fps_drop() {
        let mut mon = LagMonitor::new();
        let mut log = LagLog::default();
        let fixed_epoch = || 1_766_000_000_000u64;

        // 1. Clean 400 FPS frame -> zero lag events
        mon.on_frame(
            FrameTiming {
                uptime_ms: 10,
                frame_idx: 1,
                target_fps: 400,
                budget_us: 2500,
                frame_delta_us: 2500,
                work_us: 450,
                render_us: 390,
                udp_us: 45,
                preview_us: 0,
                sched_overshoot_us: 8,
                cfg_transition: false,
                fx: 9,
                segments: 1,
            },
            fixed_epoch,
        );
        assert!(!mon.has_pending());

        // 2. Render overrun + burst frame within 50 ms cooldown
        mon.on_frame(
            FrameTiming {
                uptime_ms: 100,
                frame_idx: 40,
                target_fps: 400,
                budget_us: 2500,
                frame_delta_us: 2900,
                work_us: 2850,
                render_us: 2780,
                udp_us: 50,
                preview_us: 0,
                sched_overshoot_us: 0,
                cfg_transition: false,
                fx: 252,
                segments: 6,
            },
            fixed_epoch,
        );
        mon.on_frame(
            FrameTiming {
                uptime_ms: 105, // inside 50ms cooldown: counted, not pushed to ring
                frame_idx: 42,
                target_fps: 400,
                budget_us: 2500,
                frame_delta_us: 3100,
                work_us: 3050,
                render_us: 2950,
                udp_us: 50,
                preview_us: 0,
                sched_overshoot_us: 0,
                cfg_transition: false,
                fx: 252,
                segments: 6,
            },
            fixed_epoch,
        );

        // 3. Scheduler sleep overshoot (work fast, OS woke late > 250 us)
        mon.on_frame(
            FrameTiming {
                uptime_ms: 200,
                frame_idx: 80,
                target_fps: 400,
                budget_us: 2500,
                frame_delta_us: 3200,
                work_us: 400,
                render_us: 350,
                udp_us: 40,
                preview_us: 0,
                sched_overshoot_us: 700,
                cfg_transition: false,
                fx: 9,
                segments: 1,
            },
            fixed_epoch,
        );

        // 4. UDP stall
        mon.on_frame(
            FrameTiming {
                uptime_ms: 300,
                frame_idx: 120,
                target_fps: 400,
                budget_us: 2500,
                frame_delta_us: 2900,
                work_us: 2700,
                render_us: 300,
                udp_us: 2350,
                preview_us: 0,
                sched_overshoot_us: 0,
                cfg_transition: false,
                fx: 9,
                segments: 1,
            },
            fixed_epoch,
        );

        // 5. 1-second tick below 399.7 FPS triggers FpsDrop
        let (p99, max_w, max_s) = mon.on_second_tick(1000, 398, 400, 398.4, 252, 6, fixed_epoch);
        assert!(p99 >= 2850);
        assert_eq!(max_w, 3050);
        assert_eq!(max_s, 700);

        mon.flush_into(&mut log);
        assert_eq!(log.work_overruns, 3); // 2 pushed + 1 burst counter-only
        assert_eq!(log.sched_overshoots, 1);
        assert_eq!(log.fps_drops, 1);
        assert_eq!(log.events.len(), 4); // overrun#1, sched, udp overrun, fps_drop
        assert_eq!(log.events[0].cause, "render_slow");
        assert_eq!(log.events[1].kind, LagKind::SchedOvershoot);
        assert_eq!(log.events[1].cause, "os_scheduler_sleep");
        assert_eq!(log.events[2].cause, "udp_send_stall");
        assert_eq!(log.events[3].kind, LagKind::FpsDrop);
        assert_eq!(log.min_fps, Some(398.4));
    }

    #[test]
    fn parallel_clones_mirror_pixels_in_same_frame() {
        let mut cfg = EngineConfig::default();
        cfg.on = true;
        cfg.bri = 255;
        cfg.segments = vec![SegmentConfig {
            id: 0,
            name: "Par".into(),
            start: 0,
            len: 3,
            fx: 0,
            col: [[255, 80, 10], [0, 0, 0]],
            bri: 255,
            on: true,
            ..Default::default()
        }];
        let mut ledmap = LedMap::default();
        ledmap.map = vec![10, 11, 12];
        ledmap.clones = vec![vec![20, 30], vec![21, 31], vec![22]];
        let lut = build_gamma_lut();
        let pals = builtin_palettes();
        let mut particles = ParticlePool::default();
        let mut logical = [[0u8; 3]; TOTAL_LEDS];
        let mut pbuf = [[0u8; 3]; TOTAL_LEDS];
        let mut phys = [0u8; TOTAL_LEDS * 3];
        render_frame(
            &cfg,
            &ledmap,
            None,
            None,
            None,
            1,
            &lut,
            &pals,
            &mut particles,
            &mut logical,
            &mut pbuf,
            &mut phys,
        );
        let p10 = &phys[10 * 3..10 * 3 + 3];
        assert_eq!(p10, &phys[20 * 3..20 * 3 + 3]);
        assert_eq!(p10, &phys[30 * 3..30 * 3 + 3]);
        let p11 = &phys[11 * 3..11 * 3 + 3];
        assert_eq!(p11, &phys[21 * 3..21 * 3 + 3]);
        assert_eq!(p11, &phys[31 * 3..31 * 3 + 3]);
        let p12 = &phys[12 * 3..12 * 3 + 3];
        assert_eq!(p12, &phys[22 * 3..22 * 3 + 3]);
        assert_eq!(&phys[32 * 3..32 * 3 + 3], &[0, 0, 0]);
        assert_ne!(p10, &[0, 0, 0]);
    }

    #[test]
    fn post_process_applies_color_order_and_psu_group_abl() {
        let mut cfg = EngineConfig::default();
        cfg.outputs = vec![crate::automation::OutputConfig {
            name: "GRB-Out".into(),
            addr: "192.0.2.10:4048".into(),
            led_count: 100,
            pins: 1,
            leds_per_pin: 100,
            pin_lengths: Vec::new(),
            color_order: crate::color::ColorOrder::Grb,
            abl_max_ma: 0,
            ma_per_channel: 20,
            psu_group: 0,
        }];
        cfg.psu_limits_ma.insert(0, 1000); // Forces scaling on 100 bright LEDs

        let mut phys = [0u8; TOTAL_LEDS * 3];
        for i in 0..100 {
            phys[i * 3] = 200; // R
            phys[i * 3 + 1] = 50; // G
            phys[i * 3 + 2] = 0; // B
        }
        flush_physical_post_process(&cfg, &mut phys);

        // Must be scaled down by PSU-group ABL AND swizzled RGB -> GRB (G first, R second)
        assert!(phys[1] < 200, "expected PSU-group scaling, got R={}", phys[1]);
        assert!(phys[0] < phys[1], "expected GRB swizzle (G={} < R={})", phys[0], phys[1]);
        assert_eq!(phys[2], 0);
    }

    #[test]
    fn legacy_particle_pool_is_isolated_per_segment_and_resets_on_mode_change() {
        let mut pool = SegFxPool::default();
        let pal = builtin_palettes();
        let mut out_a = [[0u8; 3]; 30];
        let mut out_b = [[0u8; 3]; 30];

        pool.legacy_particles_mut(0, 39, 30).step(30, 39, 128, &pal[0], &mut out_a);
        pool.legacy_particles_mut(1, 41, 30).step(30, 41, 128, &pal[0], &mut out_b);
        // Switching seg 0 to mode 40 resets seg 0 without disturbing seg 1
        let rng_b_before = pool.legacy_particles_mut(1, 41, 30).rng_state;
        pool.legacy_particles_mut(0, 40, 30).step(30, 40, 128, &pal[0], &mut out_a);
        let rng_b_after = pool.legacy_particles_mut(1, 41, 30).rng_state;
        assert_eq!(rng_b_before, rng_b_after);
    }

    #[test]
    fn effects_speed_is_identical_at_60_and_400_fps() {
        let gamma_lut = build_gamma_lut();
        let default_palettes = builtin_palettes();

        let simulate = |fx: usize, fps: u64, duration_s: u64| -> (Vec<[u8; 3]>, u32, u32) {
            let mut cfg = EngineConfig::default();
            cfg.target_fps = fps as u32;
            cfg.max_fps = fps.max(400) as u32;
            cfg.bri = 255;
            cfg.segments.truncate(1);
            cfg.segments[0].id = 0;
            cfg.segments[0].start = 0;
            cfg.segments[0].len = 60;
            cfg.segments[0].on = true;
            cfg.segments[0].bri = 255;
            cfg.segments[0].fx = fx;
            cfg.segments[0].sx = 128;
            cfg.segments[0].ix = 128;
            cfg.segments[0].pal = 1;
            let ledmap = LedMap::default();
            let mut logical = [[0u8; 3]; TOTAL_LEDS];
            let mut particle_buf = [[0u8; 3]; TOTAL_LEDS];
            let mut phys = [0u8; TOTAL_LEDS * 3];
            let mut particles = ParticlePool::default();
            let mut fx_pool = SegFxPool::default();

            let total_frames = fps * duration_s;
            for f in 0..=total_frames {
                let elapsed_us = (f as u128 * 1_000_000) / fps as u128;
                let anim_frame = (elapsed_us * TARGET_FPS as u128 / 1_000_000) as u64;
                render_frame_with_fx(
                    &cfg,
                    &ledmap,
                    None,
                    None,
                    None,
                    anim_frame,
                    &gamma_lut,
                    &default_palettes,
                    &mut particles,
                    Some(&mut fx_pool),
                    None,
                    &mut logical,
                    &mut particle_buf,
                    &mut phys,
                );
            }
            let calls = fx_pool.get_mut(0).call;
            let legacy_rng = if (39..=41).contains(&fx) {
                fx_pool.legacy_particles_mut(0, fx as u8, 60).rng_state
            } else {
                0
            };
            (logical[..60].to_vec(), calls, legacy_rng)
        };

        for fx in [2usize, 12, 39, 40, 41, 255, 256, 308, 310] {
            let (px_60, calls_60, rng_60) = simulate(fx, 60, 2);
            let (px_400, calls_400, rng_400) = simulate(fx, 400, 2);
            let (px_500, calls_500, rng_500) = simulate(fx, 500, 2);
            assert_eq!(calls_60, calls_400, "fx {fx}: call count diverged 60 vs 400");
            assert_eq!(calls_60, calls_500, "fx {fx}: call count diverged 60 vs 500");
            assert_eq!(rng_60, rng_400, "fx {fx}: legacy particle RNG diverged 60 vs 400");
            assert_eq!(rng_60, rng_500, "fx {fx}: legacy particle RNG diverged 60 vs 500");
            assert_eq!(px_60, px_400, "fx {fx}: pixel output diverged 60 vs 400");
            assert_eq!(px_60, px_500, "fx {fx}: pixel output diverged 60 vs 500");
        }
    }

    #[test]
    fn auto_2d_dims_covers_prime_and_high_ratio_lengths() {
        for len in [1usize, 5, 51, 53, 251, 2200, 15991, 15997, 15999, TOTAL_LEDS] {
            let (w, h) = auto_2d_dims(len);
            let prod = w.saturating_mul(h);
            assert!(prod <= TOTAL_LEDS, "len={len}: {w}x{h}={prod} exceeds TOTAL_LEDS");
            assert!(prod >= len, "len={len}: {w}x{h}={prod} < len");
        }
    }

    #[test]
    fn only_bri_changed_checks_outputs_palettes_and_psu_limits() {
        let base = EngineConfig {
            bri: 100,
            outputs: vec![crate::automation::OutputConfig {
                name: "P1".into(),
                addr: "192.0.2.10:4048".into(),
                led_count: 100,
                pins: 2,
                leds_per_pin: 50,
                pin_lengths: vec![50, 50],
                color_order: crate::color::ColorOrder::Rgb,
                abl_max_ma: 2000,
                ma_per_channel: 20,
                psu_group: 0,
            }],
            ..Default::default()
        };
        let mut bri_only = base.clone();
        bri_only.bri = 120;
        assert!(only_bri_changed(&base, &bri_only));

        let mut out_diff = bri_only.clone();
        out_diff.outputs[0].color_order = crate::color::ColorOrder::Grb;
        assert!(!only_bri_changed(&base, &out_diff));

        let mut pal_diff = bri_only.clone();
        pal_diff.custom_palettes.push(Palette {
            id: 100,
            name: "Custom".into(),
            stops: vec![(0, [255, 0, 0]), (255, [0, 0, 255])],
        });
        assert!(!only_bri_changed(&base, &pal_diff));

        let mut psu_diff = bri_only.clone();
        psu_diff.psu_limits_ma.insert(0, 1500);
        assert!(!only_bri_changed(&base, &psu_diff));
    }
}
