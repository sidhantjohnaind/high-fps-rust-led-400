use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path as AxumPath, Query, State,
    },
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{delete, get, post},
    Json, Router,
};
use serde_json::{json, Value};

use crate::audio::{AudioChannel, AudioFrame};
use crate::automation::{
    current_day_of_year, save_atomic, solar_times_mins, AutomationStore, ChainDef, EngineConfig,
    NightlightConfig, Playlist, Preset, ScheduleRule, SegmentConfig,
};
use crate::color::{builtin_palettes, Palette};
use crate::discovery::{extract_ip, probe_outputs, scan_subnet, PicoStatusSnapshot};
use crate::effects::EFFECT_NAMES;
use crate::engine::{LagLog, Telemetry, TestOverride, TOTAL_LEDS};
use crate::integrations::broadcast_udp_sync;
use crate::mapping::LedMap;
use crate::ota::{push_ota_image, push_pico_config, push_pico_pin_lengths};
use crate::text_gif::{GifAnimation, TextMediaState};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ArcSwap<EngineConfig>>,
    pub ledmap: Arc<ArcSwap<LedMap>>,
    pub automation: Arc<Mutex<AutomationStore>>,
    pub telemetry: Arc<Mutex<Telemetry>>,
    pub audio: Arc<AudioChannel>,
    pub preview_rgb: Arc<ArcSwap<Vec<u8>>>,
    pub media: Arc<ArcSwap<TextMediaState>>,
    pub ddp_enabled: Arc<AtomicBool>,
    pub pico_status: Arc<ArcSwap<PicoStatusSnapshot>>,
    pub test_override: Arc<ArcSwap<Option<TestOverride>>>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(web_ui))
        .route("/health", get(|| async { "ok" }))
        .route("/json", get(get_json_all))
        .route("/json/state", get(get_state).post(post_state))
        .route("/json/info", get(get_info))
        .route("/json/eff", get(get_effects))
        .route("/json/pal", get(get_palettes))
        .route("/api/palettes/full", get(get_palettes_full))
        .route("/api/cfg", get(get_state).post(post_state))
        .route("/api/chains", get(get_chains).post(post_chains))
        .route("/api/ledmap", get(get_ledmap).post(set_ledmap))
        .route("/api/presets", get(get_presets).post(save_preset))
        .route("/api/presets/random", get(get_random_cycle).post(set_random_cycle))
        .route("/api/playlists", get(get_playlists).post(save_playlist))
        .route("/api/playlists/active", get(get_active_playlists).post(set_active_playlist))
        .route("/api/nightlight", post(set_nightlight))
        .route("/api/schedules", get(get_schedules).post(save_schedules))
        .route("/api/audio", get(get_audio).post(post_audio))
        .route("/api/media", get(get_media).post(set_media))
        .route("/api/gif", post(upload_gif))
        .route("/api/palettes/custom", post(add_custom_palette))
        .route("/api/pins", get(get_pins))
        .route("/api/lag-log", get(get_lag_log))
        .route("/api/lag-log/clear", post(clear_lag_log))
        .route("/api/standby", get(get_standby).post(set_standby))
        .route("/api/test", get(get_test_override).post(set_test_override))
        .route("/api/picos/status", get(get_picos_status))
        .route("/api/picos/scan", post(post_picos_scan))
        .route("/api/picos/:idx/ota", post(post_pico_ota))
        .route("/api/picos/:idx/config", post(post_pico_config))
        .route("/api/picos/:idx/pin-lengths", post(post_pico_pin_lengths))
        .route("/api/mapping/health", get(get_mapping_health))
        .route("/api/backups", get(list_backups).post(create_backup))
        .route("/api/backups/:id/restore", post(restore_backup))
        .route("/api/backups/:id", delete(delete_backup))
        .route("/api/settings/export", get(export_settings))
        .route("/api/settings/import", post(import_settings))
        .route("/api/hue", get(get_hue))
        .route("/description.xml", get(upnp_description))
        .route("/api/ha-discovery", get(ha_discovery))
        .route("/ws", get(ws_handler))
        .with_state(state)
}

async fn get_state(State(st): State<AppState>) -> Json<EngineConfig> {
    Json((**st.config.load()).clone())
}

async fn post_state(
    State(st): State<AppState>,
    Json(mut new_cfg): Json<EngineConfig>,
) -> Json<EngineConfig> {
    new_cfg.max_fps = new_cfg.max_fps.clamp(10, 1000);
    if !new_cfg.apply_auto_fps() {
        new_cfg.target_fps = new_cfg.target_fps.clamp(10, new_cfg.max_fps);
    }
    {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.config.store(Arc::new(new_cfg.clone()));
        save_atomic_logged(Path::new("data/cfg.json"), &new_cfg);
    }
    broadcast_udp_sync(&st.config);
    Json(new_cfg)
}

async fn get_info(State(st): State<AppState>) -> Json<Value> {
    let t = st.telemetry.lock().unwrap();
    let cfg = st.config.load();
    let real_total: usize = cfg.outputs.iter().map(|o| o.led_count).sum();
    Json(json!({
        "ver": "1.0.0-hfrl400",
        "name": "HFRL400",
        "leds": {
            "count": real_total,
            "buffer_cap": TOTAL_LEDS,
            "fps": t.fps,
            "frame_us": t.last_frame_us,
            "p99_us": t.p99_us,
            "max_frame_us": t.max_frame_us,
            "sched_overshoot_us": t.last_sched_overshoot_us,
            "frames": t.frame_count,
        },
        "lag": {
            "total_events": t.lag_log.total_events,
            "fps_drops": t.lag_log.fps_drops,
            "work_overruns": t.lag_log.work_overruns,
            "sched_overshoots": t.lag_log.sched_overshoots,
            "min_fps": t.lag_log.min_fps,
            "worst_work_us": t.lag_log.worst_work_us,
            "worst_sched_overshoot_us": t.lag_log.worst_sched_overshoot_us,
            "buffered": t.lag_log.events.len(),
        },
        "live": t.realtime_active,
        "lip": t.realtime_proto,
        "power": {
            "ma": t.power.estimated_ma,
            "raw_ma": t.power.raw_ma,
            "limit_ma": t.power.limit_ma,
            "watts_5v": ((t.power.estimated_ma as f64) * 5.0 / 1000.0 * 100.0).round() / 100.0,
            "watts_12v": ((t.power.estimated_ma as f64) * 12.0 / 1000.0 * 100.0).round() / 100.0,
            "abl_active": t.power.abl_active,
            "abl_scale_pct": t.power.abl_scale_pct,
            "outputs": t.power.outputs.iter().map(|o| json!({
                "name": o.name,
                "ma": o.ma,
                "limit_ma": o.limit_ma,
                "psu_group": o.psu_group,
            })).collect::<Vec<_>>(),
        },
        "arch": "rust-axum-ddp-rp2040",
        "outputs": cfg.outputs.len()
    }))
}

async fn get_effects() -> Json<&'static [&'static str]> {
    Json(EFFECT_NAMES)
}

async fn get_palettes(State(st): State<AppState>) -> Json<Vec<String>> {
    let mut names: Vec<String> = builtin_palettes().into_iter().map(|p| p.name).collect();
    for p in &st.config.load().custom_palettes {
        names.push(p.name.clone());
    }
    Json(names)
}

async fn get_palettes_full(State(st): State<AppState>) -> Json<Vec<Palette>> {
    let mut pals = builtin_palettes();
    for p in &st.config.load().custom_palettes {
        pals.retain(|x| x.id != p.id);
        pals.push(p.clone());
    }
    Json(pals)
}

async fn get_json_all(State(st): State<AppState>) -> Json<Value> {
    let state = (**st.config.load()).clone();
    let real_total: usize = state.outputs.iter().map(|o| o.led_count).sum();
    let t = st.telemetry.lock().unwrap();
    Json(json!({
        "state": state,
        "info": {
            "ver": "1.0.0-hfrl400",
            "leds": { "count": real_total, "buffer_cap": TOTAL_LEDS, "fps": t.fps, "frame_us": t.last_frame_us },
            "live": t.realtime_active,
            "lip": t.realtime_proto
        },
        "effects": EFFECT_NAMES,
    }))
}

async fn get_ledmap(State(st): State<AppState>) -> Json<LedMap> {
    Json((**st.ledmap.load()).clone())
}

async fn set_ledmap(State(st): State<AppState>, Json(map): Json<LedMap>) -> Json<LedMap> {
    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    save_atomic_logged(Path::new("data/ledmap.json"), &map);
    st.ledmap.store(Arc::new(map.clone()));
    Json(map)
}

async fn get_presets(State(st): State<AppState>) -> Json<Vec<Preset>> {
    let auto = st.automation.lock().unwrap();
    Json(auto.presets.values().cloned().collect())
}

async fn save_preset(
    State(st): State<AppState>,
    Json(mut p): Json<Preset>,
) -> (StatusCode, Json<Value>) {
    if !(1..=250).contains(&p.id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "Preset ID must be between 1 and 250 (0 and 255 are reserved for schedules)"
            })),
        );
    }
    let trimmed = p.name.trim();
    p.name = if trimmed.is_empty() {
        format!("Preset #{}", p.id)
    } else {
        trimmed.to_string()
    };
    let mut auto = st.automation.lock().unwrap();
    auto.presets.insert(p.id, p.clone());
    save_atomic_logged(Path::new("data/presets.json"), &*auto);
    (StatusCode::OK, Json(serde_json::to_value(p).unwrap_or_else(|_| json!({"ok": true}))))
}

#[derive(serde::Deserialize, serde::Serialize)]
struct RandomCycleReq {
    secs: u16,
}

async fn get_random_cycle(State(st): State<AppState>) -> Json<RandomCycleReq> {
    let auto = st.automation.lock().unwrap();
    Json(RandomCycleReq { secs: auto.random_cycle_secs })
}

async fn set_random_cycle(
    State(st): State<AppState>,
    Json(req): Json<RandomCycleReq>,
) -> Json<RandomCycleReq> {
    let mut auto = st.automation.lock().unwrap();
    auto.random_cycle_secs = req.secs;
    save_atomic_logged(Path::new("data/presets.json"), &*auto);
    Json(RandomCycleReq { secs: auto.random_cycle_secs })
}

async fn get_playlists(State(st): State<AppState>) -> Json<Vec<Playlist>> {
    let auto = st.automation.lock().unwrap();
    Json(auto.playlists.values().cloned().collect())
}

async fn save_playlist(State(st): State<AppState>, Json(pl): Json<Playlist>) -> Json<Playlist> {
    let mut auto = st.automation.lock().unwrap();
    auto.playlists.insert(pl.id, pl.clone());
    save_atomic_logged(Path::new("data/presets.json"), &*auto);
    Json(pl)
}

#[derive(serde::Deserialize)]
struct ActivePlaylistReq {
    #[serde(default)]
    id: Option<u8>,
    #[serde(default)]
    seg: Option<usize>,
    #[serde(default)]
    global_overrides_segments: Option<bool>,
}

async fn get_active_playlists(State(st): State<AppState>) -> Json<Value> {
    let auto = st.automation.lock().unwrap();
    Json(json!({
        "active_playlist": auto.active_playlist,
        "segment_playlists": auto.segment_playlists,
        "global_overrides_segments": auto.global_overrides_segments,
    }))
}

async fn set_active_playlist(
    State(st): State<AppState>,
    Json(req): Json<ActivePlaylistReq>,
) -> Json<Value> {
    let mut auto = st.automation.lock().unwrap();
    if let Some(ov) = req.global_overrides_segments {
        auto.global_overrides_segments = ov;
    } else if let Some(seg_idx) = req.seg {
        match req.id {
            Some(pid) => {
                auto.segment_playlists.insert(seg_idx, pid);
            }
            None => {
                auto.segment_playlists.remove(&seg_idx);
            }
        }
    } else {
        auto.active_playlist = req.id;
    }
    save_atomic_logged(Path::new("data/presets.json"), &*auto);
    Json(json!({
        "active_playlist": auto.active_playlist,
        "segment_playlists": auto.segment_playlists,
        "global_overrides_segments": auto.global_overrides_segments,
    }))
}

async fn set_nightlight(
    State(st): State<AppState>,
    Json(mut nl): Json<NightlightConfig>,
) -> Json<NightlightConfig> {
    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = (**st.config.load()).clone();
    if nl.on {
        cfg.on = true;
        if nl.started_epoch_ms == 0 {
            nl.started_epoch_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
        }
    }
    cfg.nightlight = nl.clone();
    st.config.store(Arc::new(cfg.clone()));
    save_atomic_logged(Path::new("data/cfg.json"), &cfg);
    Json(nl)
}

#[derive(serde::Deserialize)]
struct SchedulesPayload {
    schedules: Vec<ScheduleRule>,
    #[serde(default)]
    latitude: Option<f32>,
    #[serde(default)]
    longitude: Option<f32>,
    #[serde(default)]
    tz_offset_mins: Option<i16>,
    #[serde(default)]
    solar_auto_daily: Option<bool>,
}

async fn get_schedules(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.config.load();
    let schedules = st.automation.lock().unwrap().schedules.clone();
    let doy = if cfg.solar_auto_daily {
        current_day_of_year(cfg.tz_offset_mins)
    } else {
        172
    };
    let (sr, ss) = solar_times_mins(doy, cfg.latitude, cfg.longitude, cfg.tz_offset_mins);
    Json(json!({
        "schedules": schedules,
        "latitude": cfg.latitude,
        "longitude": cfg.longitude,
        "tz_offset_mins": cfg.tz_offset_mins,
        "solar_auto_daily": cfg.solar_auto_daily,
        "day_of_year": doy,
        "sunrise": format!("{:02}:{:02}", sr / 60, sr % 60),
        "sunset": format!("{:02}:{:02}", ss / 60, ss % 60),
    }))
}

async fn save_schedules(
    State(st): State<AppState>,
    Json(req): Json<SchedulesPayload>,
) -> Json<Value> {
    let cfg = {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = (**st.config.load()).clone();
        if let Some(lat) = req.latitude {
            cfg.latitude = lat;
        }
        if let Some(lon) = req.longitude {
            cfg.longitude = lon;
        }
        if let Some(tz) = req.tz_offset_mins {
            cfg.tz_offset_mins = tz;
        }
        if let Some(auto_d) = req.solar_auto_daily {
            cfg.solar_auto_daily = auto_d;
        }
        st.config.store(Arc::new(cfg.clone()));
        save_atomic_logged(Path::new("data/cfg.json"), &cfg);
        cfg
    };

    let saved = {
        let mut store = st.automation.lock().unwrap();
        store.schedules = req.schedules;
        save_atomic_logged(Path::new("data/presets.json"), &*store);
        store.schedules.clone()
    };
    let doy = if cfg.solar_auto_daily {
        current_day_of_year(cfg.tz_offset_mins)
    } else {
        172
    };
    let (sr, ss) = solar_times_mins(doy, cfg.latitude, cfg.longitude, cfg.tz_offset_mins);
    Json(json!({
        "ok": true,
        "schedules": saved,
        "latitude": cfg.latitude,
        "longitude": cfg.longitude,
        "tz_offset_mins": cfg.tz_offset_mins,
        "solar_auto_daily": cfg.solar_auto_daily,
        "day_of_year": doy,
        "sunrise": format!("{:02}:{:02}", sr / 60, sr % 60),
        "sunset": format!("{:02}:{:02}", ss / 60, ss % 60),
    }))
}

async fn get_audio(State(st): State<AppState>) -> Json<AudioFrame> {
    Json((*st.audio.latest.load()).as_ref().clone())
}

async fn post_audio(State(st): State<AppState>, Json(frame): Json<AudioFrame>) -> Json<AudioFrame> {
    st.audio.update(frame);
    Json((*st.audio.latest.load()).as_ref().clone())
}

async fn get_media(State(st): State<AppState>) -> Json<TextMediaState> {
    Json((**st.media.load()).clone())
}

async fn set_media(
    State(st): State<AppState>,
    Json(new_media): Json<TextMediaState>,
) -> Json<TextMediaState> {
    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    save_atomic_logged(Path::new("data/media.json"), &new_media);
    st.media.store(Arc::new(new_media.clone()));
    Json(new_media)
}

async fn upload_gif(
    State(st): State<AppState>,
    body: Bytes,
) -> Result<Json<TextMediaState>, StatusCode> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = opts.read_info(&body[..]).map_err(|_| StatusCode::BAD_REQUEST)?;
    let w = decoder.width() as usize;
    let h = decoder.height() as usize;
    if w == 0 || h == 0 || w > 512 || h > 512 || w.saturating_mul(h) > 16_384 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut canvas = vec![[0u8; 3]; w * h];
    let mut frames = Vec::new();
    let mut delay_ms = 100u32;

    while let Some(frame) = decoder.read_next_frame().map_err(|_| StatusCode::BAD_REQUEST)? {
        if frame.delay > 0 {
            delay_ms = (frame.delay as u32) * 10;
        }
        let fx = frame.left as usize;
        let fy = frame.top as usize;
        let fw = frame.width as usize;
        let fh = frame.height as usize;
        for row in 0..fh {
            let dy = fy + row;
            if dy >= h {
                break;
            }
            for col in 0..fw {
                let dx = fx + col;
                if dx >= w {
                    break;
                }
                let src_off = (row * fw + col) * 4;
                if src_off + 3 >= frame.buffer.len() {
                    break;
                }
                let a = frame.buffer[src_off + 3];
                if a > 0 {
                    canvas[dy * w + dx] = [
                        frame.buffer[src_off],
                        frame.buffer[src_off + 1],
                        frame.buffer[src_off + 2],
                    ];
                }
            }
        }
        frames.push(canvas.clone());
        if frames.len() >= 120 {
            break;
        }
    }
    if frames.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }

    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut media = (**st.media.load()).clone();
    media.gif = GifAnimation {
        width: w,
        height: h,
        frame_delay_ms: delay_ms,
        frames,
    };
    save_atomic_logged(Path::new("data/media.json"), &media);
    st.media.store(Arc::new(media.clone()));
    Ok(Json(media))
}

async fn add_custom_palette(State(st): State<AppState>, Json(pal): Json<Palette>) -> Json<Vec<Palette>> {
    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = (**st.config.load()).clone();
    cfg.custom_palettes.retain(|p| p.id != pal.id);
    cfg.custom_palettes.push(pal);
    let out = cfg.custom_palettes.clone();
    st.config.store(Arc::new(cfg.clone()));
    save_atomic_logged(Path::new("data/cfg.json"), &cfg);
    Json(out)
}

async fn get_pins() -> Json<Value> {
    Json(json!({
        "pico_led_gpios": [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,20,21,22,26,27,28],
        "w5500_spi0": { "miso": 16, "cs": 17, "sck": 18, "mosi": 19, "rst": "RUN" },
        "reserved_internal": [23, 24, 25]
    }))
}

async fn get_lag_log(State(st): State<AppState>) -> Json<LagLog> {
    let t = st.telemetry.lock().unwrap();
    Json(t.lag_log.clone())
}

async fn clear_lag_log(State(st): State<AppState>) -> Json<LagLog> {
    let mut t = st.telemetry.lock().unwrap();
    t.lag_log.clear();
    Json(t.lag_log.clone())
}

#[derive(serde::Deserialize)]
struct StandbyReq {
    ddp_enabled: bool,
}

async fn get_standby(State(st): State<AppState>) -> Json<Value> {
    Json(json!({ "ddp_enabled": st.ddp_enabled.load(Ordering::Relaxed) }))
}

async fn set_standby(
    State(st): State<AppState>,
    Json(req): Json<StandbyReq>,
) -> Json<Value> {
    st.ddp_enabled.store(req.ddp_enabled, Ordering::Relaxed);
    Json(json!({ "ddp_enabled": st.ddp_enabled.load(Ordering::Relaxed) }))
}

async fn get_test_override(State(st): State<AppState>) -> Json<Option<TestOverride>> {
    Json((**st.test_override.load()).clone())
}

fn masked_pins_for_pico(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    pico_idx: usize,
    include_active_effects: bool,
) -> (Vec<usize>, Vec<u16>) {
    let mut board_base = 0usize;
    for (i, out) in cfg.outputs.iter().enumerate() {
        if i == pico_idx {
            let mask = if include_active_effects {
                crate::engine::active_or_locked_physical_mask(cfg, ledmap)
            } else {
                crate::engine::locked_physical_mask(cfg, ledmap)
            };
            let cur_lens: Vec<u16> = if !out.pin_lengths.is_empty() {
                out.pin_lengths.clone()
            } else {
                let n_pins = out.pins.min(22);
                let mut v = vec![0u16; 22];
                for p in 0..n_pins {
                    v[p] = out.leds_per_pin as u16;
                }
                v
            };
            let mut blocked = Vec::new();
            let mut rel = 0usize;
            for (p, &len) in cur_lens.iter().enumerate() {
                let l = len as usize;
                let s = (board_base + rel).min(mask.len());
                let e = (board_base + rel + l).min(mask.len());
                if l > 0 && mask[s..e].iter().any(|&b| b) {
                    blocked.push(p);
                }
                rel += l;
            }
            return (blocked, cur_lens);
        }
        board_base += out.led_count;
    }
    (Vec::new(), Vec::new())
}

fn locked_pins_for_pico(
    cfg: &EngineConfig,
    ledmap: &LedMap,
    pico_idx: usize,
) -> (Vec<usize>, Vec<u16>) {
    masked_pins_for_pico(cfg, ledmap, pico_idx, false)
}

async fn set_test_override(
    State(st): State<AppState>,
    Json(req): Json<TestOverride>,
) -> (StatusCode, Json<Value>) {
    let cfg = st.config.load();
    let ledmap = st.ledmap.load();
    match &req {
        TestOverride::Off | TestOverride::SolidAll { .. } | TestOverride::PicoBlink { .. } => {
            // Allowed: all active-effect and locked pins are masked out per-pin in render_frame()
        }
        TestOverride::Pin {
            pico_idx, pin_idx, ..
        } => {
            let (in_use_pins, _) = masked_pins_for_pico(&cfg, &ledmap, *pico_idx, true);
            if in_use_pins.contains(pin_idx) {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Pin ch {} on Pico {} is in use by an active effect/chain — only unused pins can be tested", pin_idx, pico_idx + 1)
                    })),
                );
            }
        }
    }
    let val = match req {
        TestOverride::Off => None,
        other => Some(other),
    };
    st.test_override.store(Arc::new(val.clone()));
    (
        StatusCode::OK,
        Json(serde_json::to_value(val).unwrap_or(Value::Null)),
    )
}

async fn get_picos_status(State(st): State<AppState>) -> Json<PicoStatusSnapshot> {
    let cur = st.pico_status.load();
    if cur.checked_epoch_ms == 0 {
        let cfg_snap = st.config.load();
        let snap = probe_outputs(&cfg_snap.outputs, &cur, cfg_snap.auto_discover).await;
        st.pico_status.store(Arc::new(snap.clone()));
        return Json(snap);
    }
    Json((**cur).clone())
}

async fn post_picos_scan(State(st): State<AppState>) -> Json<PicoStatusSnapshot> {
    let snap = scan_subnet(&st.config, &st.pico_status).await;
    Json(snap)
}

#[derive(serde::Deserialize)]
struct PicoRuntimeCfgReq {
    pins: u8,
    leds_per_pin: u16,
}

async fn post_pico_config(
    State(st): State<AppState>,
    AxumPath(idx): AxumPath<usize>,
    Json(req): Json<PicoRuntimeCfgReq>,
) -> (StatusCode, Json<Value>) {
    let mut cfg = (**st.config.load()).clone();
    let ledmap = st.ledmap.load();
    let (locked_pins, _) = locked_pins_for_pico(&cfg, &ledmap, idx);
    if !locked_pins.is_empty() {
        return (
            StatusCode::LOCKED,
            Json(json!({ "ok": false, "locked": true, "error": format!("Pico {} has locked pin(s) {:?} — use per-pin lengths or unlock first", idx + 1, locked_pins) })),
        );
    }
    let Some(out) = cfg.outputs.get_mut(idx) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
        );
    };
    let ip = extract_ip(&out.addr);
    match push_pico_config(&ip, req.pins, req.leds_per_pin).await {
        Ok(()) => {
            let total = req.pins as usize * req.leds_per_pin as usize;
            {
                let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                let mut fresh = (**st.config.load()).clone();
                let mut new_ledmap = (**st.ledmap.load()).clone();
                let target_idx = fresh
                    .outputs
                    .iter()
                    .position(|o| extract_ip(&o.addr) == ip)
                    .or_else(|| (idx < fresh.outputs.len()).then_some(idx));
                let Some(t_idx) = target_idx else {
                    return (
                        StatusCode::CONFLICT,
                        Json(json!({ "ok": false, "error": "Pico output list changed during update" })),
                    );
                };
                let (fresh_locked, _) = locked_pins_for_pico(&fresh, &new_ledmap, t_idx);
                if !fresh_locked.is_empty() {
                    return (
                        StatusCode::LOCKED,
                        Json(json!({ "ok": false, "locked": true, "error": format!("Pico {} has locked pin(s) {:?}", t_idx + 1, fresh_locked) })),
                    );
                }
                let board_base: usize = fresh.outputs.iter().take(t_idx).map(|o| o.led_count).sum();
                let old_lens = if !fresh.outputs[t_idx].pin_lengths.is_empty() {
                    fresh.outputs[t_idx].pin_lengths.clone()
                } else {
                    let mut v = vec![0u16; 22];
                    for p in 0..fresh.outputs[t_idx].pins.min(22) {
                        v[p] = fresh.outputs[t_idx].leds_per_pin as u16;
                    }
                    v
                };
                let mut new_lens = vec![0u16; 22];
                for p in 0..(req.pins as usize).min(22) {
                    new_lens[p] = req.leds_per_pin;
                }
                {
                    let o = &mut fresh.outputs[t_idx];
                    o.pins = req.pins as usize;
                    o.leds_per_pin = req.leds_per_pin as usize;
                    o.pin_lengths.clear();
                    o.led_count = total;
                }
                fresh.apply_auto_fps();
                let map_changed = remap_ledmap_for_pin_lengths(&mut new_ledmap, board_base, &old_lens, &new_lens);
                save_atomic_logged(Path::new("data/cfg.json"), &fresh);
                if map_changed {
                    save_atomic_logged(Path::new("data/ledmap.json"), &new_ledmap);
                    st.ledmap.store(Arc::new(new_ledmap));
                }
                st.config.store(Arc::new(fresh.clone()));
                (
                    StatusCode::OK,
                    Json(json!({ "ok": true, "ip": ip, "pins": req.pins, "leds_per_pin": req.leds_per_pin, "led_count": total, "target_fps": fresh.target_fps, "auto_fps": fresh.auto_fps })),
                )
            }
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "ip": ip, "error": err })),
        ),
    }
}

#[derive(serde::Deserialize)]
struct PicoPinLengthsReq {
    lengths: Vec<u16>,
    #[serde(default)]
    skip_remap: bool,
}

/// Remap every physical LED index in `ledmap.map` and `ledmap.clones` when a
/// Pico's tightly-packed `pin_lengths` changes from `old_lens` to `new_lens`.
/// Keeps every locked and active chain pinned to its exact physical wire even
/// while other pins on the same Pico temporarily grow (e.g. during Test All
/// Solid or Pin Finder) or shrink back to 0.
fn remap_ledmap_for_pin_lengths(
    ledmap: &mut LedMap,
    board_base: usize,
    old_lens: &[u16],
    new_lens: &[u16],
) -> bool {
    if old_lens == new_lens {
        return false;
    }
    let old_total: usize = old_lens.iter().map(|&l| l as usize).sum();
    let new_total: usize = new_lens.iter().map(|&l| l as usize).sum();
    let old_end = board_base + old_total;
    let delta = new_total as isize - old_total as isize;
    let n_pins = old_lens.len().max(new_lens.len());

    let mut old_starts = Vec::with_capacity(n_pins);
    let mut new_starts = Vec::with_capacity(n_pins);
    let mut o_acc = 0usize;
    let mut n_acc = 0usize;
    for p in 0..n_pins {
        old_starts.push(o_acc);
        new_starts.push(n_acc);
        o_acc += old_lens.get(p).copied().unwrap_or(0) as usize;
        n_acc += new_lens.get(p).copied().unwrap_or(0) as usize;
    }

    let remap_one = |phys: usize| -> usize {
        if phys < board_base || phys >= TOTAL_LEDS {
            return phys;
        }
        if phys >= old_end {
            let shifted = phys as isize + delta;
            if shifted < 0 || (shifted as usize) >= TOTAL_LEDS {
                return TOTAL_LEDS;
            }
            return shifted as usize;
        }
        let rel = phys - board_base;
        for p in 0..n_pins {
            let l = old_lens.get(p).copied().unwrap_or(0) as usize;
            if l > 0 && rel >= old_starts[p] && rel < old_starts[p] + l {
                let in_pin = rel - old_starts[p];
                let new_l = new_lens.get(p).copied().unwrap_or(0) as usize;
                if in_pin < new_l {
                    return board_base + new_starts[p] + in_pin;
                }
                return TOTAL_LEDS;
            }
        }
        phys
    };

    let mut changed = false;
    for p in ledmap.map.iter_mut() {
        let np = remap_one(*p);
        if np != *p {
            *p = np;
            changed = true;
        }
    }
    for row in ledmap.clones.iter_mut() {
        for p in row.iter_mut() {
            let np = remap_one(*p);
            if np != *p {
                *p = np;
                changed = true;
            }
        }
    }
    changed
}

async fn post_pico_pin_lengths(
    State(st): State<AppState>,
    AxumPath(idx): AxumPath<usize>,
    Json(req): Json<PicoPinLengthsReq>,
) -> (StatusCode, Json<Value>) {
    let mut cfg = (**st.config.load()).clone();
    let ledmap_snap = st.ledmap.load();
    let (locked_pins, cur_lens) = locked_pins_for_pico(&cfg, &ledmap_snap, idx);
    for p in locked_pins {
        let old_len = cur_lens.get(p).copied().unwrap_or(0);
        let new_len = req.lengths.get(p).copied().unwrap_or(0);
        if old_len != new_len {
            return (
                StatusCode::LOCKED,
                Json(json!({
                    "ok": false,
                    "locked": true,
                    "error": format!("Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first", p, idx + 1, old_len, new_len)
                })),
            );
        }
    }
    let Some(out) = cfg.outputs.get_mut(idx) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
        );
    };
    let ip = extract_ip(&out.addr);
    match push_pico_pin_lengths(&ip, &req.lengths).await {
        Ok((max_l, total)) => {
            let active_pins = req.lengths.iter().filter(|&&l| l > 0).count();
            {
                let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                let mut fresh = (**st.config.load()).clone();
                let mut new_ledmap = (**st.ledmap.load()).clone();
                let target_idx = fresh
                    .outputs
                    .iter()
                    .position(|o| extract_ip(&o.addr) == ip)
                    .or_else(|| (idx < fresh.outputs.len()).then_some(idx));
                let Some(t_idx) = target_idx else {
                    return (
                        StatusCode::CONFLICT,
                        Json(json!({ "ok": false, "error": "Pico output list changed during update" })),
                    );
                };
                let (fresh_locked, fresh_cur_lens) = locked_pins_for_pico(&fresh, &new_ledmap, t_idx);
                for p in fresh_locked {
                    let old_len = fresh_cur_lens.get(p).copied().unwrap_or(0);
                    let new_len = req.lengths.get(p).copied().unwrap_or(0);
                    if old_len != new_len {
                        return (
                            StatusCode::LOCKED,
                            Json(json!({ "ok": false, "locked": true, "error": format!("Cannot change locked pin ch {} on Pico {} ({} → {})", p, t_idx + 1, old_len, new_len) })),
                        );
                    }
                }
                let fresh_board_base: usize = fresh.outputs.iter().take(t_idx).map(|o| o.led_count).sum();
                {
                    let o = &mut fresh.outputs[t_idx];
                    o.pins = active_pins;
                    o.leds_per_pin = max_l as usize;
                    o.pin_lengths = req.lengths.clone();
                    o.led_count = total as usize;
                }
                let map_changed = !req.skip_remap
                    && remap_ledmap_for_pin_lengths(&mut new_ledmap, fresh_board_base, &fresh_cur_lens, &req.lengths);
                fresh.apply_auto_fps();
                if map_changed {
                    save_atomic_logged(Path::new("data/ledmap.json"), &new_ledmap);
                }
                save_atomic_logged(Path::new("data/cfg.json"), &fresh);
                if map_changed {
                    st.ledmap.store(Arc::new(new_ledmap));
                }
                st.config.store(Arc::new(fresh.clone()));
                (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "ip": ip,
                        "pins": active_pins,
                        "max_leds_per_pin": max_l,
                        "led_count": total,
                        "pin_lengths": req.lengths,
                        "target_fps": fresh.target_fps,
                        "auto_fps": fresh.auto_fps
                    })),
                )
            }
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "ip": ip, "error": err })),
        ),
    }
}

async fn post_pico_ota(
    State(st): State<AppState>,
    AxumPath(idx): AxumPath<usize>,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    let cfg = st.config.load();
    let Some(out) = cfg.outputs.get(idx) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
        );
    };
    let ip = extract_ip(&out.addr);
    match push_ota_image(&ip, &body).await {
        Ok(res) => (StatusCode::OK, Json(json!(res))),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "ip": ip, "error": err })),
        ),
    }
}

async fn get_hue(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.config.load();
    Json(json!({
        "1": {
            "state": { "on": cfg.on, "bri": cfg.bri },
            "name": "HFRL400",
            "type": "Extended color light"
        }
    }))
}

async fn upnp_description() -> &'static str {
    r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType><friendlyName>HFRL400</friendlyName></device></root>"#
}

async fn ha_discovery(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.config.load();
    Json(json!({
        "name": "HFRL400 - High FPS Rust LED 400",
        "schema": "json",
        "state_topic": format!("{}/state", cfg.mqtt_topic),
        "command_topic": format!("{}/set", cfg.mqtt_topic),
        "brightness": true,
        "rgb": true,
        "effect": true,
        "effect_list": EFFECT_NAMES
    }))
}

/// Checks whether `cfg.outputs`, `cfg.chains`, and `ledmap.map` agree.
/// Returns `(true, None)` when healthy, or `(false, Some(reason))` when a
/// **Save & Apply** rebuild is needed (e.g. a Pico stayed expanded after a test
/// or `ledmap` points at stale physical offsets).
pub fn compute_mapping_health(cfg: &EngineConfig, ledmap: &LedMap) -> (bool, Option<String>) {
    let total_out_leds: usize = cfg.outputs.iter().map(|o| o.led_count).sum();
    if let Some((log_idx, &phys_idx)) = ledmap
        .map
        .iter()
        .enumerate()
        .find(|&(_, &p)| p != TOTAL_LEDS && p >= total_out_leds)
    {
        return (
            false,
            Some(format!(
                "ledmap[{}] points to physical index {} (>= {} output LEDs) — click Save & Apply",
                log_idx, phys_idx, total_out_leds
            )),
        );
    }
    for (log_idx, extra) in ledmap.clones.iter().enumerate() {
        if let Some(&phys_idx) = extra
            .iter()
            .find(|&&p| p != TOTAL_LEDS && p >= total_out_leds)
        {
            return (
                false,
                Some(format!(
                    "ledmap.clones[{}] points to physical index {} (>= {} output LEDs) — click Save & Apply",
                    log_idx, phys_idx, total_out_leds
                )),
            );
        }
    }

    if cfg.chains.is_empty() {
        return (true, None);
    }

    let per_board = 22usize;
    let mut expected_lens: Vec<Vec<u16>> = (0..cfg.outputs.len())
        .map(|_| vec![0u16; per_board])
        .collect();
    for c in &cfg.chains {
        for p in &c.pins {
            let b_idx = p.ch / per_board;
            let pin_idx = p.ch % per_board;
            if let Some(lens) = expected_lens.get_mut(b_idx) {
                let needed = (p.cnt.min(400) + p.skip.min(50)).min(400) as u16;
                if needed > lens[pin_idx] {
                    lens[pin_idx] = needed;
                }
            }
        }
    }

    for (b_idx, out) in cfg.outputs.iter().enumerate() {
        let exp_total: usize = expected_lens[b_idx].iter().map(|&l| l as usize).sum();
        if exp_total == 0 {
            continue;
        }
        if out.led_count != exp_total {
            return (
                false,
                Some(format!(
                    "{} has {} LEDs configured (chains expect {}) — click Save & Apply",
                    out.name, out.led_count, exp_total
                )),
            );
        }
        if !out.pin_lengths.is_empty() {
            for (pin_idx, &exp_l) in expected_lens[b_idx].iter().enumerate() {
                let act_l = out.pin_lengths.get(pin_idx).copied().unwrap_or(0);
                if act_l != exp_l {
                    return (
                        false,
                        Some(format!(
                            "{} pin ch {} length mismatch ({} vs expected {}) — click Save & Apply",
                            out.name, pin_idx, act_l, exp_l
                        )),
                    );
                }
            }
        }
    }

    // Verify each segment's first mapped pixel lands on its chain's expected Pico/pin offset.
    let calc_start = |ch: usize| -> usize {
        let b_idx = ch / per_board;
        let pin_idx = ch % per_board;
        let mut board_base = 0usize;
        for b in 0..b_idx.min(cfg.outputs.len()) {
            board_base += cfg.outputs[b].led_count;
        }
        if let Some(out) = cfg.outputs.get(b_idx) {
            if !out.pin_lengths.is_empty() {
                let rel: usize = out.pin_lengths.iter().take(pin_idx).map(|&l| l as usize).sum();
                return board_base + rel;
            }
            return board_base + pin_idx * out.leds_per_pin;
        }
        board_base + pin_idx * 50
    };

    for c in &cfg.chains {
        if let (Some(first_pin), Some(seg)) = (
            c.pins.first(),
            cfg.segments.iter().find(|s| s.name == c.name),
        ) {
            if let Some(&actual_phys) = ledmap.map.get(seg.start) {
                let base = calc_start(first_pin.ch) + first_pin.skip.min(50);
                let expected_phys = if first_pin.rev {
                    base + first_pin
                        .cnt
                        .clamp(1, 400 - first_pin.skip.min(50))
                        .saturating_sub(1)
                } else {
                    base
                };
                if actual_phys != expected_phys {
                    return (
                        false,
                        Some(format!(
                            "{} ledmap offset mismatch (got physical {}, expected {}) — click Save & Apply",
                            c.name, actual_phys, expected_phys
                        )),
                    );
                }
            }
        }
    }

    (true, None)
}

async fn get_mapping_health(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.config.load();
    let ledmap = st.ledmap.load();
    let (ok, issue) = compute_mapping_health(&cfg, &ledmap);
    Json(json!({ "ok": ok, "issue": issue }))
}

#[derive(serde::Deserialize, Default)]
struct WsQuery {
    #[serde(default)]
    low_bw: Option<String>,
}

fn parse_low_bw_flag(v: Option<&str>) -> bool {
    matches!(v, Some("1") | Some("true") | Some("yes") | Some("on"))
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(q): Query<WsQuery>,
    State(st): State<AppState>,
) -> impl IntoResponse {
    let low_bw = parse_low_bw_flag(q.low_bw.as_deref());
    ws.on_upgrade(move |socket| handle_ws(socket, st, low_bw))
}

async fn handle_ws(mut socket: WebSocket, st: AppState, mut low_bw: bool) {
    let mut interval = tokio::time::interval(Duration::from_millis(33)); // ~30 FPS preview + telemetry
    let mut tick = 0u64;
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                            if let Some(b) = v.get("low_bw").and_then(|x| x.as_bool()) {
                                low_bw = b;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            _ = interval.tick() => {
                tick += 1;
                if !low_bw {
                    let rgb = st.preview_rgb.load();
                    if !rgb.is_empty() && socket.send(Message::Binary((**rgb).clone())).await.is_err() {
                        break;
                    }
                }
                let telemetry_every = if low_bw { 60 } else { 10 }; // ~2s in low-bandwidth mode, ~330ms on LAN
                if tick % telemetry_every == 0 {
                    let ps = st.pico_status.load();
                    let cfg_snap = st.config.load();
                    let map_snap = st.ledmap.load();
                    let (mapping_ok, mapping_issue) = compute_mapping_health(&cfg_snap, &map_snap);
                    let payload = {
                        let t = st.telemetry.lock().unwrap();
                        json!({
                            "fps": t.fps,
                            "frame_us": t.last_frame_us,
                            "p99_us": t.p99_us,
                            "max_frame_us": t.max_frame_us,
                            "sched_us": t.last_sched_overshoot_us,
                            "frames": t.frame_count,
                            "lag_total": t.lag_log.total_events,
                            "fps_drops": t.lag_log.fps_drops,
                            "live": t.realtime_active,
                            "proto": t.realtime_proto,
                            "low_bw": low_bw,
                            "mapping_ok": mapping_ok,
                            "mapping_issue": mapping_issue,
                            "picos_online": ps.online_count,
                            "picos_conflict": ps.conflict_count,
                            "picos_total": ps.total_configured,
                            "power": {
                                "ma": t.power.estimated_ma,
                                "raw_ma": t.power.raw_ma,
                                "limit_ma": t.power.limit_ma,
                                "abl_active": t.power.abl_active,
                                "abl_scale_pct": t.power.abl_scale_pct,
                                "outputs": t.power.outputs.iter().map(|o| json!({
                                    "name": o.name,
                                    "ma": o.ma,
                                    "limit_ma": o.limit_ma,
                                    "psu_group": o.psu_group,
                                })).collect::<Vec<_>>(),
                            },
                        })
                        .to_string()
                    };
                    if socket.send(Message::Text(payload)).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SettingsBundle {
    #[serde(default = "default_bundle_ver")]
    version: u32,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    created_epoch_ms: u64,
    cfg: EngineConfig,
    ledmap: LedMap,
}

fn default_bundle_ver() -> u32 {
    1
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn safe_backup_id(raw: &str) -> Option<String> {
    let s: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

async fn apply_bundle(st: &AppState, bundle: &SettingsBundle) {
    {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = bundle.cfg.clone();
        cfg.max_fps = cfg.max_fps.clamp(10, 1000);
        if !cfg.apply_auto_fps() {
            cfg.target_fps = cfg.target_fps.clamp(10, cfg.max_fps);
        }
        st.config.store(Arc::new(cfg.clone()));
        st.ledmap.store(Arc::new(bundle.ledmap.clone()));
        save_atomic_logged(Path::new("data/cfg.json"), &cfg);
        save_atomic_logged(Path::new("data/ledmap.json"), &bundle.ledmap);
    }
    // Best-effort sync pin lengths to configured Picos
    for out in &bundle.cfg.outputs {
        let ip = extract_ip(&out.addr);
        if ip.is_empty() {
            continue;
        }
        if !out.pin_lengths.is_empty() {
            let lens: Vec<u16> = out.pin_lengths.iter().copied().collect();
            let _ = push_pico_pin_lengths(&ip, &lens).await;
        } else if out.pins > 0 && out.pins <= 22 && out.leds_per_pin > 0 && out.leds_per_pin <= 400 {
            let _ = push_pico_config(&ip, out.pins as u8, out.leds_per_pin as u16).await;
        }
    }
}

async fn list_backups() -> Json<Vec<Value>> {
    let dir = Path::new("data/backups");
    let mut items: Vec<(u64, Value)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(txt) = std::fs::read_to_string(&p) {
                if let Ok(b) = serde_json::from_str::<SettingsBundle>(&txt) {
                    let id = if !b.id.is_empty() {
                        b.id.clone()
                    } else {
                        p.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string()
                    };
                    let leds: usize = b.cfg.outputs.iter().map(|o| o.led_count).sum();
                    items.push((
                        b.created_epoch_ms,
                        json!({
                            "id": id,
                            "name": if b.name.is_empty() { id.clone() } else { b.name },
                            "created_epoch_ms": b.created_epoch_ms,
                            "segments": b.cfg.segments.len(),
                            "outputs": b.cfg.outputs.len(),
                            "leds": leds,
                            "mapped": b.ledmap.map.len()
                        }),
                    ));
                }
            }
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    Json(items.into_iter().map(|(_, v)| v).collect())
}

#[derive(serde::Deserialize)]
struct CreateBackupReq {
    #[serde(default)]
    name: String,
}

async fn create_backup(
    State(st): State<AppState>,
    Json(req): Json<CreateBackupReq>,
) -> (StatusCode, Json<Value>) {
    let ts = now_epoch_ms();
    let id = format!("bkp_{}", ts);
    let name = {
        let t = req.name.trim();
        if t.is_empty() {
            format!("Backup {}", ts / 1000)
        } else {
            t.chars().take(64).collect()
        }
    };
    let bundle = SettingsBundle {
        version: 1,
        id: id.clone(),
        name: name.clone(),
        created_epoch_ms: ts,
        cfg: (**st.config.load()).clone(),
        ledmap: (**st.ledmap.load()).clone(),
    };
    let dir = Path::new("data/backups");
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(format!("{}.json", id));
    match save_atomic(&path, &bundle) {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "id": id, "name": name, "created_epoch_ms": ts })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn restore_backup(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    let Some(safe) = safe_backup_id(&id) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Invalid backup id" })),
        );
    };
    let path = Path::new("data/backups").join(format!("{}.json", safe));
    let Ok(txt) = std::fs::read_to_string(&path) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Backup not found" })),
        );
    };
    let Ok(bundle) = serde_json::from_str::<SettingsBundle>(&txt) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Backup file is corrupted" })),
        );
    };
    apply_bundle(&st, &bundle).await;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "id": safe, "name": bundle.name })),
    )
}

async fn delete_backup(AxumPath(id): AxumPath<String>) -> (StatusCode, Json<Value>) {
    let Some(safe) = safe_backup_id(&id) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Invalid backup id" })),
        );
    };
    let path = Path::new("data/backups").join(format!("{}.json", safe));
    match std::fs::remove_file(&path) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true, "id": safe }))),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn export_settings(State(st): State<AppState>) -> impl IntoResponse {
    let ts = now_epoch_ms();
    let bundle = SettingsBundle {
        version: 1,
        id: format!("export_{}", ts),
        name: "HFRL400 Export".into(),
        created_epoch_ms: ts,
        cfg: (**st.config.load()).clone(),
        ledmap: (**st.ledmap.load()).clone(),
    };
    let body = serde_json::to_string_pretty(&bundle).unwrap_or_else(|_| "{}".into());
    (
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"hfrl400-settings.json\"",
            ),
        ],
        body,
    )
}

async fn import_settings(
    State(st): State<AppState>,
    Json(bundle): Json<SettingsBundle>,
) -> (StatusCode, Json<Value>) {
    apply_bundle(&st, &bundle).await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "segments": bundle.cfg.segments.len(),
            "outputs": bundle.cfg.outputs.len(),
            "mapped": bundle.ledmap.map.len()
        })),
    )
}

fn save_atomic_logged<T: serde::Serialize>(path: &Path, val: &T) {
    if let Err(e) = save_atomic(path, val) {
        eprintln!("[SAVE ERROR] Failed to write {}: {}", path.display(), e);
    }
}

async fn get_chains(State(st): State<AppState>) -> Json<Vec<ChainDef>> {
    Json(st.config.load().chains.clone())
}

#[derive(serde::Deserialize)]
struct PostChainsReq {
    chains: Vec<ChainDef>,
    #[serde(default)]
    chain_groups: Vec<crate::automation::ChainGroupDef>,
    #[serde(default)]
    matrix_2d: Option<crate::mapping::Matrix2DConfig>,
}

/// Single atomic source of truth for virtual strips: validates locked pins,
/// computes tightly-packed per-Pico `pin_lengths`, pushes to Picos, and derives
/// `ledmap.json` + `segments` + `cfg.chains` together in one transaction.
async fn post_chains(
    State(st): State<AppState>,
    Json(req): Json<PostChainsReq>,
) -> (StatusCode, Json<Value>) {
    let mut cfg = (**st.config.load()).clone();
    let old_ledmap = st.ledmap.load();
    let per_board = 22usize;

    // 1. Compute new per-Pico pin_lengths using MAX (never += so duplicate refs cannot double)
    let mut new_lens_per_board: Vec<Vec<u16>> = (0..cfg.outputs.len())
        .map(|_| vec![0u16; per_board])
        .collect();
    for c in &req.chains {
        for p in &c.pins {
            let b_idx = p.ch / per_board;
            let pin_idx = p.ch % per_board;
            if let Some(lens) = new_lens_per_board.get_mut(b_idx) {
                let skip = p.skip.min(50);
                let cnt = p.cnt.clamp(1, 400 - skip);
                let needed = (cnt + skip) as u16;
                if needed > lens[pin_idx] {
                    lens[pin_idx] = needed;
                }
            }
        }
    }

    // 2. Validate locked pins BEFORE touching any hardware or files
    for b_idx in 0..cfg.outputs.len() {
        let (locked_pins, cur_lens) = locked_pins_for_pico(&cfg, &old_ledmap, b_idx);
        let new_lens = &new_lens_per_board[b_idx];
        let total: u16 = new_lens.iter().sum();
        if total == 0 {
            continue;
        }
        for lp in locked_pins {
            let old_l = cur_lens.get(lp).copied().unwrap_or(0);
            let new_l = new_lens.get(lp).copied().unwrap_or(0);
            if old_l != new_l {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first", lp, b_idx + 1, old_l, new_l)
                    })),
                );
            }
        }
    }

    // 3. Push pin_lengths to Picos that have pins assigned; record any offline/failed pushes
    let mut warnings: Vec<String> = Vec::new();
    for b_idx in 0..cfg.outputs.len() {
        let lengths = new_lens_per_board[b_idx].clone();
        let total: u16 = lengths.iter().sum();
        if total == 0 {
            continue;
        }
        let ip = extract_ip(&cfg.outputs[b_idx].addr);
        if ip.is_empty() {
            warnings.push(format!("Pico {} has no IP configured", b_idx + 1));
            continue;
        }
        match push_pico_pin_lengths(&ip, &lengths).await {
            Ok((max_l, tot)) => {
                let out = &mut cfg.outputs[b_idx];
                out.pins = lengths.iter().filter(|&&l| l > 0).count();
                out.leds_per_pin = max_l as usize;
                out.pin_lengths = lengths;
                out.led_count = tot as usize;
            }
            Err(err) => {
                warnings.push(format!(
                    "Pico {} ({}) offline/rejected pin-lengths — kept previous Pico config: {}",
                    b_idx + 1,
                    ip,
                    err
                ));
            }
        }
    }

    // 4. Derive tightly-packed physical base offsets from the final outputs
    let calc_start = |ch: usize| -> usize {
        let b_idx = ch / per_board;
        let pin_idx = ch % per_board;
        let mut board_base = 0usize;
        for b in 0..b_idx.min(cfg.outputs.len()) {
            board_base += cfg.outputs[b].led_count;
        }
        if let Some(out) = cfg.outputs.get(b_idx) {
            if !out.pin_lengths.is_empty() {
                let rel: usize = out.pin_lengths.iter().take(pin_idx).map(|&l| l as usize).sum();
                return board_base + rel;
            }
            return board_base + pin_idx * out.leds_per_pin;
        }
        board_base + pin_idx * 50
    };

    // 5. Build ledmap.map, ledmap.clones, matrix_2d, and segments together atomically
    let mut map_arr: Vec<usize> = Vec::new();
    let mut clones_arr: Vec<Vec<usize>> = Vec::new();
    let mut any_clones = false;
    let mut new_segs: Vec<SegmentConfig> = Vec::new();
    let mut cursor = 0usize;
    let mut group_matrix_override: Option<crate::mapping::Matrix2DConfig> = None;
    let mut processed_groups: std::collections::HashSet<String> = std::collections::HashSet::new();

    let flatten_chain = |c: &ChainDef| -> Vec<usize> {
        let mut seq = Vec::new();
        for p in &c.pins {
            let skip = p.skip.min(50);
            let cnt = p.cnt.clamp(1, 400 - skip);
            let base = calc_start(p.ch) + skip;
            if p.rev {
                for i in (0..cnt).rev() {
                    seq.push(base + i);
                }
            } else {
                for i in 0..cnt {
                    seq.push(base + i);
                }
            }
        }
        seq
    };

    for (ci, c) in req.chains.iter().enumerate() {
        if c.pins.is_empty() {
            continue;
        }
        let grp_name = c.group.trim();
        let grp_def = if !grp_name.is_empty() {
            req.chain_groups.iter().find(|g| g.name.trim() == grp_name)
        } else {
            None
        };

        if let Some(gd) = grp_def {
            if !processed_groups.insert(grp_name.to_string()) {
                continue;
            }
            let members: Vec<&ChainDef> = req
                .chains
                .iter()
                .filter(|mc| !mc.pins.is_empty() && mc.group.trim() == grp_name)
                .collect();
            let member_seqs: Vec<Vec<usize>> = members.iter().map(|mc| flatten_chain(mc)).collect();
            let start = cursor;
            match gd.mode.as_str() {
                "parallel" => {
                    let g_len = member_seqs.iter().map(|s| s.len()).max().unwrap_or(0);
                    if g_len == 0 {
                        continue;
                    }
                    for off in 0..g_len {
                        let first_phys = member_seqs[0].get(off).copied().unwrap_or(TOTAL_LEDS);
                        map_arr.push(first_phys);
                        clones_arr.push(Vec::new());
                    }
                    for (m_idx, seq) in member_seqs.iter().enumerate().skip(1) {
                        let p_shift = m_idx.saturating_mul(gd.shift) % g_len.max(1);
                        for (off, &phys) in seq.iter().enumerate() {
                            let target = start + ((off + p_shift) % g_len);
                            clones_arr[target].push(phys);
                            any_clones = true;
                        }
                    }
                    cursor += g_len;
                }
                "2d" => {
                    let width = member_seqs.iter().map(|s| s.len()).max().unwrap_or(0);
                    let height = member_seqs.len();
                    if width == 0 || height == 0 {
                        continue;
                    }
                    for (row, seq) in member_seqs.iter().enumerate() {
                        let rev_row = gd.serpentine && (row % 2 == 1);
                        for col in 0..width {
                            let src_col = if rev_row { width - 1 - col } else { col };
                            let phys = seq.get(src_col).copied().unwrap_or(TOTAL_LEDS);
                            map_arr.push(phys);
                            clones_arr.push(Vec::new());
                        }
                    }
                    cursor += width * height;
                    group_matrix_override = Some(crate::mapping::Matrix2DConfig {
                        enabled: true,
                        width,
                        height,
                        serpentine: false,
                    });
                }
                _ => {
                    // "series"
                    for seq in &member_seqs {
                        for &phys in seq {
                            map_arr.push(phys);
                            clones_arr.push(Vec::new());
                        }
                        cursor += seq.len();
                    }
                }
            }
            let seg_idx = new_segs.len();
            let ex = cfg
                .segments
                .iter()
                .find(|s| s.name == gd.name)
                .or_else(|| cfg.segments.get(seg_idx))
                .or_else(|| cfg.segments.first())
                .cloned()
                .unwrap_or_default();
            let mut seg = ex;
            seg.id = seg_idx;
            seg.name = gd.name.clone();
            seg.start = start;
            seg.len = cursor - start;
            seg.on = true;
            seg.locked = members.iter().any(|mc| mc.locked);
            new_segs.push(seg);
            continue;
        }

        let start = cursor;
        if c.mode == "parallel" {
            let c_len = c
                .pins
                .iter()
                .map(|p| p.cnt.clamp(1, 400 - p.skip.min(50)))
                .max()
                .unwrap_or(0);
            if c_len == 0 {
                continue;
            }
            let pin_seqs: Vec<Vec<usize>> = c
                .pins
                .iter()
                .map(|p| {
                    let skip = p.skip.min(50);
                    let cnt = p.cnt.clamp(1, 400 - skip);
                    let base = calc_start(p.ch) + skip;
                    if p.rev {
                        (0..cnt).rev().map(|i| base + i).collect()
                    } else {
                        (0..cnt).map(|i| base + i).collect()
                    }
                })
                .collect();
            for off in 0..c_len {
                map_arr.push(pin_seqs[0].get(off).copied().unwrap_or(TOTAL_LEDS));
                clones_arr.push(Vec::new());
            }
            for (p_idx, seq) in pin_seqs.iter().enumerate().skip(1) {
                let p_shift = p_idx.saturating_mul(c.shift) % c_len.max(1);
                for (off, &phys) in seq.iter().enumerate() {
                    let target = start + ((off + p_shift) % c_len);
                    clones_arr[target].push(phys);
                    any_clones = true;
                }
            }
            cursor += c_len;
        } else {
            for phys in flatten_chain(c) {
                map_arr.push(phys);
                clones_arr.push(Vec::new());
                cursor += 1;
            }
        }
        let seg_idx = new_segs.len();
        let ex = cfg
            .segments
            .iter()
            .find(|s| s.name == c.name)
            .or_else(|| cfg.segments.get(ci))
            .or_else(|| cfg.segments.first())
            .cloned()
            .unwrap_or_default();
        let mut seg = ex;
        seg.id = seg_idx;
        seg.name = c.name.clone();
        seg.start = start;
        seg.len = cursor - start;
        seg.on = true;
        seg.locked = c.locked;
        new_segs.push(seg);
    }

    let mut new_ledmap = (**old_ledmap).clone();
    new_ledmap.map = map_arr.clone();
    new_ledmap.clones = if any_clones { clones_arr } else { Vec::new() };
    if let Some(m2d) = group_matrix_override.or(req.matrix_2d) {
        new_ledmap.matrix_2d = m2d;
    }

    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut fresh = (**st.config.load()).clone();
    // Merge only layout fields owned by post_chains (matched by IP) so concurrent edits survive
    for updated_out in &cfg.outputs {
        let uip = extract_ip(&updated_out.addr);
        if let Some(target_out) = fresh.outputs.iter_mut().find(|o| extract_ip(&o.addr) == uip) {
            target_out.pins = updated_out.pins;
            target_out.leds_per_pin = updated_out.leds_per_pin;
            target_out.pin_lengths = updated_out.pin_lengths.clone();
            target_out.led_count = updated_out.led_count;
        }
    }
    fresh.chains = req.chains.clone();
    fresh.chain_groups = req.chain_groups.clone();
    if !new_segs.is_empty() {
        let old_fresh_segs = fresh.segments.clone();
        fresh.segments = new_segs
            .into_iter()
            .map(|mut ns| {
                if let Some(cur) = old_fresh_segs.iter().find(|s| s.name == ns.name) {
                    ns.on = cur.on;
                    ns.bri = cur.bri;
                    ns.fx = cur.fx;
                    ns.pal = cur.pal;
                    ns.sx = cur.sx;
                    ns.ix = cur.ix;
                    ns.col = cur.col;
                    ns.blend = cur.blend;
                    ns.reverse = cur.reverse;
                    ns.mirror = cur.mirror;
                    ns.grouping = cur.grouping;
                    ns.spacing = cur.spacing;
                    ns.offset = cur.offset;
                }
                ns
            })
            .collect();
    }
    if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &new_ledmap) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Failed to save ledmap.json: {}", e) })),
        );
    }
    fresh.apply_auto_fps();
    if let Err(e) = save_atomic(Path::new("data/cfg.json"), &fresh) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
        );
    }

    st.ledmap.store(Arc::new(new_ledmap.clone()));
    st.config.store(Arc::new(fresh.clone()));
    let cfg = fresh;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "chains": cfg.chains,
            "chain_groups": cfg.chain_groups,
            "segments": cfg.segments,
            "outputs": cfg.outputs,
            "target_fps": cfg.target_fps,
            "auto_fps": cfg.auto_fps,
            "ledmap": new_ledmap,
            "mapped": map_arr.len(),
            "warnings": warnings
        })),
    )
}

async fn web_ui() -> impl IntoResponse {
    let ui_path = std::env::var("WS2811_WEBUI_PATH").unwrap_or_else(|_| "webui.html".into());
    let html = std::fs::read_to_string(&ui_path)
        .unwrap_or_else(|_| include_str!("webui.html").to_string());
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Html(html),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remap_ledmap_roundtrip_preserves_locked_pins() {
        // Pico 2 at board_base=3960: GP5(ch5)=200, GP20(ch16)=100
        let mut old_lens = vec![0u16; 22];
        old_lens[5] = 200;
        old_lens[16] = 100;
        let mut ledmap = LedMap::default();
        ledmap.map = vec![3960, 4159, 4160, 4259]; // GP5[0,199], GP20[0,99]
        ledmap.clones = vec![vec![4160], vec![], vec![], vec![]];

        // Expand GP0..GP4 to 50 each (+250 before GP5), GP6..GP15 to 50 each (+500 before GP20)
        let mut expanded = vec![50u16; 22];
        expanded[5] = 200;
        expanded[16] = 100;
        assert!(remap_ledmap_for_pin_lengths(&mut ledmap, 3960, &old_lens, &expanded));
        assert_eq!(ledmap.map, vec![3960 + 250, 3960 + 250 + 199, 3960 + 250 + 200 + 500, 3960 + 250 + 200 + 500 + 99]);
        assert_eq!(ledmap.clones[0], vec![3960 + 250 + 200 + 500]);

        // Shrink back to old_lens -> exact round-trip!
        assert!(remap_ledmap_for_pin_lengths(&mut ledmap, 3960, &expanded, &old_lens));
        assert_eq!(ledmap.map, vec![3960, 4159, 4160, 4259]);
        assert_eq!(ledmap.clones[0], vec![4160]);
    }

    #[test]
    fn mapping_health_detects_expanded_pico_and_stale_ledmap() {
        use crate::automation::{ChainPinDef, OutputConfig};
        use crate::color::ColorOrder;
        let mut cfg = EngineConfig::default();
        cfg.outputs = vec![
            OutputConfig {
                name: "Pico 1".into(),
                addr: "192.0.2.10:4048".into(),
                led_count: 3300,
                pins: 22,
                leds_per_pin: 150,
                pin_lengths: vec![],
                color_order: ColorOrder::Rgb,
                abl_max_ma: 15000,
                ma_per_channel: 20,
                psu_group: 0,
            },
            OutputConfig {
                name: "Pico 2".into(),
                addr: "192.0.2.20:4048".into(),
                led_count: 600,
                pins: 5,
                leds_per_pin: 200,
                pin_lengths: vec![0, 0, 0, 0, 0, 200, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 0, 100, 100, 100, 0],
                color_order: ColorOrder::Rgb,
                abl_max_ma: 15000,
                ma_per_channel: 20,
                psu_group: 1,
            },
        ];
        cfg.chains = vec![ChainDef {
            name: "Chain 3".into(),
            group: String::new(),
            mode: "series".into(),
            shift: 0,
            locked: false,
            pins: vec![ChainPinDef {
                ch: 19,
                cnt: 150,
                skip: 0,
                rev: false,
                label: "Pico 1 GP26 (ch 19)".into(),
            }],
        }];
        let mut ledmap = LedMap::default();
        ledmap.map = (0..150).collect();

        let (ok, issue) = compute_mapping_health(&cfg, &ledmap);
        assert!(!ok);
        assert!(issue.unwrap().contains("Save & Apply"));

        // Healthy packed state
        let mut p1_lens = vec![0u16; 22];
        p1_lens[19] = 150;
        cfg.outputs[0].led_count = 150;
        cfg.outputs[0].pins = 1;
        cfg.outputs[0].pin_lengths = p1_lens;
        cfg.segments = vec![SegmentConfig {
            id: 0,
            name: "Chain 3".into(),
            start: 0,
            len: 150,
            ..SegmentConfig::default()
        }];
        let (ok2, issue2) = compute_mapping_health(&cfg, &ledmap);
        assert!(ok2, "unexpected issue: {:?}", issue2);
        assert!(issue2.is_none());
    }
}
