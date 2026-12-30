use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path as AxumPath, Query, State,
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
use crate::discovery::{
    extract_ip, probe_outputs, scan_subnet, store_status_snapshot, PicoStatusSnapshot,
};
use crate::effects::EFFECT_NAMES;
use crate::engine::{LagLog, Telemetry, TestOverride, TOTAL_LEDS};
use crate::integrations::{broadcast_udp_sync, sanitize_mqtt_topic};
use crate::mapping::LedMap;
use crate::ota::{
    pico_udp_lock, push_ota_image, push_pico_config, push_pico_hold_state, push_pico_pin_lengths,
};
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

const MAX_WS_CONNS: usize = 16;
const MAX_BACKUPS: usize = 50;
static ACTIVE_WS_CONNS: AtomicUsize = AtomicUsize::new(0);
static BACKUP_SEQ: AtomicU64 = AtomicU64::new(0);

struct WsConnGuard;

impl Drop for WsConnGuard {
    fn drop(&mut self) {
        ACTIVE_WS_CONNS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_ws_slot() -> Option<WsConnGuard> {
    ACTIVE_WS_CONNS
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_WS_CONNS).then_some(n + 1)
        })
        .ok()
        .map(|_| WsConnGuard)
}

async fn run_blocking<F, T>(f: F) -> Result<T, (StatusCode, Json<Value>)>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Blocking task failed: {}", e) })),
        )
    })
}

fn chain_groups_eq(
    a: &[crate::automation::ChainGroupDef],
    b: &[crate::automation::ChainGroupDef],
) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.name == y.name
                && x.mode == y.mode
                && x.shift == y.shift
                && x.serpentine == y.serpentine
        })
}

fn chains_eq_except_locked(a: &[ChainDef], b: &[ChainDef]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.name == y.name
                && x.group == y.group
                && x.mode == y.mode
                && x.shift == y.shift
                && x.pins.len() == y.pins.len()
                && x.pins.iter().zip(y.pins.iter()).all(|(px, py)| {
                    px.ch == py.ch
                        && px.cnt == py.cnt
                        && px.skip == py.skip
                        && px.rev == py.rev
                        && px.label == py.label
                })
        })
}

fn output_board_base(outputs: &[crate::automation::OutputConfig], idx: usize) -> usize {
    outputs
        .iter()
        .take(idx)
        .fold(0usize, |acc, o| acc.saturating_add(o.led_count))
}

#[derive(Clone)]
struct PicoHwSnapshot {
    ip: String,
    pins: usize,
    leds_per_pin: usize,
    pin_lengths: Vec<u16>,
}

impl PicoHwSnapshot {
    fn from_output(ip: String, out: &crate::automation::OutputConfig) -> Self {
        Self {
            ip,
            pins: out.pins,
            leds_per_pin: out.leds_per_pin,
            pin_lengths: out.pin_lengths.clone(),
        }
    }
}

async fn rollback_picos(prev: &[PicoHwSnapshot]) {
    for snap in prev.iter().rev() {
        if snap.ip.is_empty() {
            continue;
        }
        let res = if !snap.pin_lengths.is_empty() && snap.pin_lengths.iter().any(|&l| l > 0) {
            push_pico_pin_lengths(&snap.ip, &snap.pin_lengths)
                .await
                .map(|_| ())
        } else if snap.pins > 0
            && snap.pins <= 22
            && snap.leds_per_pin > 0
            && snap.leds_per_pin <= 400
        {
            push_pico_config(&snap.ip, snap.pins as u8, snap.leds_per_pin as u16).await
        } else {
            // Firmware rejects total==0 hardware configs; unconfigured Picos cannot be reset over UDP 4050.
            continue;
        };
        if let Err(e) = res {
            eprintln!("[ROLLBACK ERROR] Failed to restore Pico {}: {}", snap.ip, e);
        }
    }
}

async fn lock_picos_sorted(ips: &[String]) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    let mut uniq: Vec<String> = ips.iter().filter(|s| !s.is_empty()).cloned().collect();
    uniq.sort();
    uniq.dedup();
    let mut guards = Vec::with_capacity(uniq.len());
    for ip in uniq {
        let m = pico_udp_lock(&ip);
        guards.push(m.lock_owned().await);
    }
    guards
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

fn origin_matches_host(origin: &str, host: &str) -> bool {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or(origin);
    let origin_host = rest.split('/').next().unwrap_or("");
    !origin_host.is_empty() && origin_host.eq_ignore_ascii_case(host.trim())
}

fn validate_raw_post_headers(
    headers: &axum::http::HeaderMap,
    allowed_types: &[&str],
) -> Result<(), (StatusCode, Json<Value>)> {
    if let Some(origin_val) = headers.get(axum::http::header::ORIGIN) {
        let origin = origin_val.to_str().unwrap_or("");
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if host.is_empty() || !origin_matches_host(origin, host) {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": "Cross-origin raw upload rejected" })),
            ));
        }
    }
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();
    if !allowed_types.iter().any(|t| *t == content_type) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({
                "ok": false,
                "error": format!("Unsupported Content-Type {:?}; expected one of {:?}", content_type, allowed_types)
            })),
        ));
    }
    Ok(())
}

fn percent_decode_simple(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn auth_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let token = match std::env::var("WS2811_AUTH_TOKEN") {
        Ok(t) if !t.is_empty() => t,
        _ => return next.run(req).await,
    };
    let method = req.method();
    let path = req.uri().path();
    let is_sensitive_get = matches!(
        path,
        "/api/settings/export"
            | "/api/cfg"
            | "/json"
            | "/json/state"
            | "/json/info"
            | "/json/pal"
            | "/api/palettes/full"
            | "/api/chains"
            | "/api/ledmap"
            | "/api/presets"
            | "/api/presets/random"
            | "/api/playlists"
            | "/api/playlists/active"
            | "/api/backups"
            | "/api/schedules"
            | "/api/audio"
            | "/api/media"
            | "/api/lag-log"
            | "/api/standby"
            | "/api/test"
            | "/api/picos/status"
            | "/api/mapping/health"
            | "/api/hue"
            | "/api/ha-discovery"
    );
    let needs_auth = matches!(
        *method,
        axum::http::Method::POST
            | axum::http::Method::DELETE
            | axum::http::Method::PUT
            | axum::http::Method::PATCH
    ) || path == "/ws"
        || is_sensitive_get;
    if !needs_auth {
        return next.run(req).await;
    }
    let bearer_ok = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|provided| ct_eq(provided.as_bytes(), token.as_bytes()))
        .unwrap_or(false);
    let allow_query_token = path == "/ws" || path == "/api/settings/export";
    let query_ok = if allow_query_token {
        req.uri()
            .query()
            .map(|q| {
                q.split('&').any(|pair| {
                    pair.strip_prefix("token=")
                        .map(|raw| {
                            let decoded = percent_decode_simple(raw);
                            ct_eq(raw.as_bytes(), token.as_bytes())
                                || ct_eq(decoded.as_bytes(), token.as_bytes())
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    } else {
        false
    };
    if bearer_ok || query_ok {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "Unauthorized" })),
        )
            .into_response()
    }
}

fn validate_geo_and_tz(lat: f32, lon: f32, tz_offset_mins: i16) -> Result<(), String> {
    if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
        return Err(format!("Invalid latitude {} (must be -90..=90)", lat));
    }
    if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
        return Err(format!("Invalid longitude {} (must be -180..=180)", lon));
    }
    if !(-720..=840).contains(&tz_offset_mins) {
        return Err(format!(
            "Invalid tz_offset_mins {} (must be -720..=840)",
            tz_offset_mins
        ));
    }
    Ok(())
}

fn effective_output_pin_lengths(out: &crate::automation::OutputConfig) -> Vec<u16> {
    if !out.pin_lengths.is_empty() {
        let mut v = vec![0u16; 22];
        for (i, &l) in out.pin_lengths.iter().take(22).enumerate() {
            v[i] = l;
        }
        v
    } else {
        let n_pins = out.pins.min(22);
        let lpp = if out.leds_per_pin > 0 {
            out.leds_per_pin
        } else if out.pins > 0 {
            out.led_count / out.pins
        } else {
            0
        };
        let mut v = vec![0u16; 22];
        for p in 0..n_pins {
            v[p] = lpp.min(u16::MAX as usize) as u16;
        }
        v
    }
}

fn validate_outputs(outputs: &[crate::automation::OutputConfig]) -> Result<(), String> {
    let mut total_leds: usize = 0;
    let mut seen_ips: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (i, o) in outputs.iter().enumerate() {
        if o.led_count > 8800 {
            return Err(format!("Output {} led_count {} exceeds 8800", i + 1, o.led_count));
        }
        if o.pins > 22 {
            return Err(format!("Output {} pins {} exceeds 22", i + 1, o.pins));
        }
        if o.leds_per_pin > 400 {
            return Err(format!("Output {} leds_per_pin {} exceeds 400", i + 1, o.leds_per_pin));
        }
        if o.pin_lengths.len() > 22 {
            return Err(format!("Output {} pin_lengths len {} exceeds 22", i + 1, o.pin_lengths.len()));
        }
        if let Some(&bad) = o.pin_lengths.iter().find(|&&l| l > 400) {
            return Err(format!("Output {} pin length {} exceeds 400", i + 1, bad));
        }
        if !o.pin_lengths.is_empty() {
            let sum: usize = o.pin_lengths.iter().map(|&l| l as usize).sum();
            if sum != o.led_count {
                return Err(format!(
                    "Output {} led_count ({}) does not match sum of pin_lengths ({})",
                    i + 1,
                    o.led_count,
                    sum
                ));
            }
        } else if o.pins > 0 && o.leds_per_pin > 0 {
            let prod = o.pins.saturating_mul(o.leds_per_pin);
            if prod != o.led_count {
                return Err(format!(
                    "Output {} led_count ({}) does not match pins * leds_per_pin ({})",
                    i + 1,
                    o.led_count,
                    prod
                ));
            }
        }
        let addr = o.addr.trim();
        if addr.is_empty() || addr.starts_with('-') || addr.parse::<std::net::SocketAddr>().is_err() {
            return Err(format!("Output {} has invalid addr {:?}", i + 1, o.addr));
        }
        let ip = extract_ip(addr);
        if !ip.is_empty() && !seen_ips.insert(ip.clone()) {
            return Err(format!(
                "Duplicate output IP {} detected at output {}",
                ip,
                i + 1
            ));
        }
        total_leds = total_leds
            .checked_add(o.led_count)
            .ok_or_else(|| "Total led_count overflow".to_string())?;
        if total_leds > TOTAL_LEDS {
            return Err(format!(
                "Total led_count {} exceeds TOTAL_LEDS ({})",
                total_leds, TOTAL_LEDS
            ));
        }
    }
    Ok(())
}

fn validate_config_limits(cfg: &EngineConfig) -> Result<(), String> {
    if cfg.segments.len() > 256 {
        return Err(format!("segments count {} exceeds limit 256", cfg.segments.len()));
    }
    if cfg.custom_palettes.len() > 64 {
        return Err(format!(
            "custom_palettes count {} exceeds limit 64",
            cfg.custom_palettes.len()
        ));
    }
    for pal in &cfg.custom_palettes {
        if pal.stops.len() > 32 {
            return Err(format!(
                "custom palette {} stops count {} exceeds limit 32",
                pal.id,
                pal.stops.len()
            ));
        }
    }
    Ok(())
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
        .route("/api/picos/hold-state", post(post_picos_hold_state))
        .route(
            "/api/picos/:idx/ota",
            post(post_pico_ota).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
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
        .layer(axum::middleware::from_fn(auth_middleware))
}

async fn get_state(State(st): State<AppState>) -> Json<EngineConfig> {
    Json((**st.config.load()).clone())
}

async fn post_state(
    State(st): State<AppState>,
    Json(mut new_cfg): Json<EngineConfig>,
) -> (StatusCode, Json<Value>) {
    if let Err(err) = validate_config_limits(&new_cfg) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": err })),
        );
    }
    if let Err(err) = validate_outputs(&new_cfg.outputs) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": err })),
        );
    }
    if let Err(err) = validate_geo_and_tz(new_cfg.latitude, new_cfg.longitude, new_cfg.tz_offset_mins) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": err })),
        );
    }
    let mut seen_seg_ids = std::collections::HashSet::new();
    for seg in &new_cfg.segments {
        if !seen_seg_ids.insert(seg.id) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Duplicate segment id {} in payload", seg.id)
                })),
            );
        }
    }
    new_cfg.max_fps = new_cfg.max_fps.clamp(10, 1000);
    if !new_cfg.apply_auto_fps() {
        new_cfg.target_fps = new_cfg.target_fps.clamp(10, new_cfg.max_fps);
    }
    let st_cfg = Arc::clone(&st.config);
    let st_map = Arc::clone(&st.ledmap);
    let cfg_to_commit = new_cfg.clone();
    let res = match run_blocking(move || -> (StatusCode, Json<Value>) {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let old_cfg = st_cfg.load();
        let ledmap = st_map.load();

        // Guard direct hold_last_state and non-lock chains mutations from bypassing hardware sync.
        if cfg_to_commit.hold_last_state != old_cfg.hold_last_state {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": "Use POST /api/picos/hold-state to change hold_last_state so Picos stay in sync"
                })),
            );
        }
        if !chain_groups_eq(&cfg_to_commit.chain_groups, &old_cfg.chain_groups)
            || !chains_eq_except_locked(&cfg_to_commit.chains, &old_cfg.chains)
        {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": "Use POST /api/chains to modify chains or chain_groups so hardware and ledmap stay in sync"
                })),
            );
        }

        // Enforce locked-segment geometry with unique index matching (no dual id/name bypass).
        let mut effective_old = (**old_cfg).clone();
        let mut matched_new_indices = std::collections::HashSet::new();
        for (old_pos, old_seg) in old_cfg.segments.iter().enumerate() {
            if !old_seg.locked {
                continue;
            }
            let matched_idx = cfg_to_commit
                .segments
                .iter()
                .enumerate()
                .position(|(i, s)| {
                    !matched_new_indices.contains(&i)
                        && s.id == old_seg.id
                        && s.name == old_seg.name
                })
                .or_else(|| {
                    cfg_to_commit
                        .segments
                        .iter()
                        .enumerate()
                        .position(|(i, s)| !matched_new_indices.contains(&i) && s.id == old_seg.id)
                })
                .or_else(|| {
                    (!old_seg.name.is_empty())
                        .then(|| {
                            cfg_to_commit.segments.iter().enumerate().position(|(i, s)| {
                                !matched_new_indices.contains(&i) && s.name == old_seg.name
                            })
                        })
                        .flatten()
                });
            let Some(mi) = matched_idx else {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot delete locked segment {:?} (id {}) — unlock it first", old_seg.name, old_seg.id)
                    })),
                );
            };
            matched_new_indices.insert(mi);
            let new_seg = &cfg_to_commit.segments[mi];
            // Never allow geometry/name edits on a locked segment, even in the same request as unlocking.
            if new_seg.start != old_seg.start
                || new_seg.len != old_seg.len
                || new_seg.name != old_seg.name
            {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot modify geometry of locked segment {:?} (id {}) — unlock it first", old_seg.name, old_seg.id)
                    })),
                );
            }
            if !new_seg.locked {
                effective_old.segments[old_pos].locked = false;
            }
        }

        // Enforce locked-pin and board_base stability checks on outputs (against segments that remain locked).
        for (cur_idx, cur_out) in effective_old.outputs.iter().enumerate() {
            let (locked_pins, cur_lens) = locked_pins_for_pico(&effective_old, &ledmap, cur_idx);
            if locked_pins.is_empty() {
                continue;
            }
            let cur_ip = extract_ip(&cur_out.addr);
            let Some((new_idx, new_out)) = cfg_to_commit
                .outputs
                .iter()
                .enumerate()
                .find(|(_, o)| extract_ip(&o.addr) == cur_ip)
            else {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot remove Pico {} ({}) while pin(s) {:?} are locked — unlock first", cur_idx + 1, cur_ip, locked_pins)
                    })),
                );
            };
            let old_base = output_board_base(&effective_old.outputs, cur_idx);
            let new_base = output_board_base(&cfg_to_commit.outputs, new_idx);
            if old_base != new_base {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot reorder outputs or shift base offset for Pico {} ({} → {}) while pin(s) {:?} are locked — unlock first", cur_idx + 1, old_base, new_base, locked_pins)
                    })),
                );
            }
            let new_lens = effective_output_pin_lengths(new_out);
            for lp in locked_pins {
                let old_l = cur_lens.get(lp).copied().unwrap_or(0);
                let new_l = new_lens.get(lp).copied().unwrap_or(0);
                if old_l != new_l {
                    return (
                        StatusCode::LOCKED,
                        Json(json!({
                            "ok": false,
                            "locked": true,
                            "error": format!("Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first", lp, cur_idx + 1, old_l, new_l)
                        })),
                    );
                }
            }
        }

        if let Err(err) = validate_ledmap(&ledmap, &cfg_to_commit.outputs) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": err })),
            );
        }

        if let Err(e) = save_atomic(Path::new("data/cfg.json"), &cfg_to_commit) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
            );
        }
        let body = serde_json::to_value(&cfg_to_commit).unwrap_or_else(|_| json!({ "ok": true }));
        st_cfg.store(Arc::new(cfg_to_commit));
        (StatusCode::OK, Json(body))
    })
    .await
    {
        Ok(r) => r,
        Err(e) => return e,
    };
    if res.0 == StatusCode::OK {
        broadcast_udp_sync(&st.config);
    }
    res
}

async fn get_info(State(st): State<AppState>) -> Json<Value> {
    let t = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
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
    let mut pals = builtin_palettes();
    for p in &st.config.load().custom_palettes {
        pals.retain(|x| x.id != p.id);
        pals.push(p.clone());
    }
    Json(pals.into_iter().map(|p| p.name).collect())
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
    let t = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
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

async fn set_ledmap(
    State(st): State<AppState>,
    Json(map): Json<LedMap>,
) -> (StatusCode, Json<Value>) {
    let st_cfg = Arc::clone(&st.config);
    let st_map = Arc::clone(&st.ledmap);
    match run_blocking(move || {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cfg = st_cfg.load();
        if let Err(err) = validate_ledmap(&map, &cfg.outputs) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": err })),
            );
        }
        if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &map) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save ledmap.json: {}", e) })),
            );
        }
        let body = serde_json::to_value(&map).unwrap_or_else(|_| json!({ "ok": true }));
        st_map.store(Arc::new(map));
        (StatusCode::OK, Json(body))
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

async fn get_presets(State(st): State<AppState>) -> Json<Vec<Preset>> {
    let auto = st.automation.lock().unwrap_or_else(|e| e.into_inner());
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
    let st_auto = Arc::clone(&st.automation);
    match run_blocking(move || {
        let mut auto = st_auto.lock().unwrap_or_else(|e| e.into_inner());
        let prev = auto.presets.insert(p.id, p.clone());
        if let Err(e) = save_atomic(Path::new("data/presets.json"), &*auto) {
            if let Some(old) = prev {
                auto.presets.insert(p.id, old);
            } else {
                auto.presets.remove(&p.id);
            }
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save presets.json: {}", e) })),
            );
        }
        (
            StatusCode::OK,
            Json(serde_json::to_value(p).unwrap_or_else(|_| json!({ "ok": true }))),
        )
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct RandomCycleReq {
    secs: u16,
}

async fn get_random_cycle(State(st): State<AppState>) -> Json<RandomCycleReq> {
    let auto = st.automation.lock().unwrap_or_else(|e| e.into_inner());
    Json(RandomCycleReq { secs: auto.random_cycle_secs })
}

async fn set_random_cycle(
    State(st): State<AppState>,
    Json(req): Json<RandomCycleReq>,
) -> (StatusCode, Json<Value>) {
    let st_auto = Arc::clone(&st.automation);
    match run_blocking(move || {
        let mut auto = st_auto.lock().unwrap_or_else(|e| e.into_inner());
        let prev = auto.random_cycle_secs;
        auto.random_cycle_secs = req.secs;
        if let Err(e) = save_atomic(Path::new("data/presets.json"), &*auto) {
            auto.random_cycle_secs = prev;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save presets.json: {}", e) })),
            );
        }
        (StatusCode::OK, Json(json!({ "secs": auto.random_cycle_secs })))
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

async fn get_playlists(State(st): State<AppState>) -> Json<Vec<Playlist>> {
    let auto = st.automation.lock().unwrap_or_else(|e| e.into_inner());
    Json(auto.playlists.values().cloned().collect())
}

async fn save_playlist(
    State(st): State<AppState>,
    Json(pl): Json<Playlist>,
) -> (StatusCode, Json<Value>) {
    if !(1..=50).contains(&pl.id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "Playlist ID must be between 1 and 50 (0 is reserved for Stop)"
            })),
        );
    }
    let st_auto = Arc::clone(&st.automation);
    match run_blocking(move || {
        let mut auto = st_auto.lock().unwrap_or_else(|e| e.into_inner());
        let prev = auto.playlists.insert(pl.id, pl.clone());
        if let Err(e) = save_atomic(Path::new("data/presets.json"), &*auto) {
            if let Some(old) = prev {
                auto.playlists.insert(pl.id, old);
            } else {
                auto.playlists.remove(&pl.id);
            }
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save presets.json: {}", e) })),
            );
        }
        crate::automation::bump_playlist_revision(pl.id);
        (
            StatusCode::OK,
            Json(serde_json::to_value(pl).unwrap_or_else(|_| json!({ "ok": true }))),
        )
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

fn deserialize_opt_opt<'de, D>(de: D) -> Result<Option<Option<u8>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(serde::Deserialize::deserialize(de)?))
}

#[derive(serde::Deserialize)]
struct ActivePlaylistReq {
    #[serde(default, deserialize_with = "deserialize_opt_opt")]
    id: Option<Option<u8>>,
    #[serde(default)]
    seg: Option<usize>,
    #[serde(default)]
    global_overrides_segments: Option<bool>,
}

async fn get_active_playlists(State(st): State<AppState>) -> Json<Value> {
    let auto = st.automation.lock().unwrap_or_else(|e| e.into_inner());
    Json(json!({
        "active_playlist": auto.active_playlist,
        "segment_playlists": auto.segment_playlists,
        "global_overrides_segments": auto.global_overrides_segments,
    }))
}

async fn set_active_playlist(
    State(st): State<AppState>,
    Json(req): Json<ActivePlaylistReq>,
) -> (StatusCode, Json<Value>) {
    let seg_count = st.config.load().segments.len();
    let st_auto = Arc::clone(&st.automation);
    let st_cfg = Arc::clone(&st.config);
    match run_blocking(move || -> (StatusCode, Json<Value>) {
        let mut clear_transition_override = false;
        let mut bump_id: Option<u8> = None;
        let resp = {
            let mut auto = st_auto.lock().unwrap_or_else(|e| e.into_inner());
            let prev_active = auto.active_playlist;
            let prev_segs = auto.segment_playlists.clone();
            let prev_ov = auto.global_overrides_segments;
            let had_any = prev_active.is_some() || !prev_segs.is_empty();

            if let Some(ov) = req.global_overrides_segments {
                auto.global_overrides_segments = ov;
            }
            if let Some(seg_idx) = req.seg {
                if seg_idx >= seg_count {
                    auto.global_overrides_segments = prev_ov;
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "ok": false,
                            "error": format!("Segment index {} out of bounds (segments={})", seg_idx, seg_count)
                        })),
                    );
                }
                if let Some(id_opt) = req.id {
                    match id_opt {
                        Some(pid) => {
                            if !auto.playlists.contains_key(&pid) {
                                auto.global_overrides_segments = prev_ov;
                                return (
                                    StatusCode::BAD_REQUEST,
                                    Json(json!({
                                        "ok": false,
                                        "error": format!("Playlist {} does not exist", pid)
                                    })),
                                );
                            }
                            auto.segment_playlists.insert(seg_idx, pid);
                            bump_id = Some(pid);
                        }
                        None => {
                            if let Some(old_pid) = auto.segment_playlists.remove(&seg_idx) {
                                bump_id = Some(old_pid);
                            }
                        }
                    }
                }
            } else if let Some(id_opt) = req.id {
                match id_opt {
                    Some(pid) => {
                        if !auto.playlists.contains_key(&pid) {
                            auto.global_overrides_segments = prev_ov;
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({
                                    "ok": false,
                                    "error": format!("Playlist {} does not exist", pid)
                                })),
                            );
                        }
                        auto.active_playlist = Some(pid);
                        bump_id = Some(pid);
                    }
                    None => {
                        if let Some(old_pid) = auto.active_playlist.take() {
                            bump_id = Some(old_pid);
                        }
                    }
                }
            }

            if let Err(e) = save_atomic(Path::new("data/presets.json"), &*auto) {
                auto.active_playlist = prev_active;
                auto.segment_playlists = prev_segs;
                auto.global_overrides_segments = prev_ov;
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "ok": false, "error": format!("Failed to save presets.json: {}", e) })),
                );
            }

            let has_any = auto.active_playlist.is_some() || !auto.segment_playlists.is_empty();
            if had_any && !has_any {
                clear_transition_override = true;
            }
            json!({
                "active_playlist": auto.active_playlist,
                "segment_playlists": auto.segment_playlists,
                "global_overrides_segments": auto.global_overrides_segments,
            })
        };

        if let Some(pid) = bump_id {
            crate::automation::bump_playlist_revision(pid);
        }
        if clear_transition_override {
            let _guard = crate::automation::cfg_write_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if st_cfg.load().transition_override_ms.is_some() {
                let mut cfg = (**st_cfg.load()).clone();
                cfg.transition_override_ms = None;
                st_cfg.store(Arc::new(cfg));
            }
        }
        (StatusCode::OK, Json(resp))
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

async fn set_nightlight(
    State(st): State<AppState>,
    Json(mut nl): Json<NightlightConfig>,
) -> (StatusCode, Json<Value>) {
    let st_cfg = Arc::clone(&st.config);
    match run_blocking(move || {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = (**st_cfg.load()).clone();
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
        if let Err(e) = save_atomic(Path::new("data/cfg.json"), &cfg) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
            );
        }
        st_cfg.store(Arc::new(cfg));
        (
            StatusCode::OK,
            Json(serde_json::to_value(nl).unwrap_or_else(|_| json!({ "ok": true }))),
        )
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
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
    let schedules = st.automation.lock().unwrap_or_else(|e| e.into_inner()).schedules.clone();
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
) -> (StatusCode, Json<Value>) {
    for (idx, r) in req.schedules.iter().enumerate() {
        if !(-180..=180).contains(&r.offset_mins) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Schedule rule {} offset_mins {} must be -180..=180", idx, r.offset_mins)
                })),
            );
        }
        if r.trigger == crate::automation::ScheduleTrigger::Clock && (r.hour >= 24 || r.minute >= 60) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Schedule rule {} invalid time {:02}:{:02}", idx, r.hour, r.minute)
                })),
            );
        }
    }

    let st_cfg = Arc::clone(&st.config);
    let st_auto = Arc::clone(&st.automation);
    match run_blocking(move || -> (StatusCode, Json<Value>) {
        // Hold cfg_write_lock consistently across read, cfg.json save, presets.json save, rollback, and store
        // (same lock order as main.rs automation tick: cfg_write_lock -> automation).
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let old_cfg = (**st_cfg.load()).clone();
        let mut cfg = old_cfg.clone();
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
        if let Err(err) = validate_geo_and_tz(cfg.latitude, cfg.longitude, cfg.tz_offset_mins) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": err })),
            );
        }
        if let Err(e) = save_atomic(Path::new("data/cfg.json"), &cfg) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
            );
        }
        let saved = {
            let mut store = st_auto.lock().unwrap_or_else(|e| e.into_inner());
            let prev_schedules = std::mem::replace(&mut store.schedules, req.schedules);
            if let Err(e) = save_atomic(Path::new("data/presets.json"), &*store) {
                store.schedules = prev_schedules;
                if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                    eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
                }
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "ok": false, "error": format!("Failed to save presets.json: {}", e) })),
                );
            }
            store.schedules.clone()
        };
        let lat = cfg.latitude;
        let lon = cfg.longitude;
        let tz = cfg.tz_offset_mins;
        let solar_auto_daily = cfg.solar_auto_daily;
        st_cfg.store(Arc::new(cfg));
        let doy = if solar_auto_daily {
            current_day_of_year(tz)
        } else {
            172
        };
        let (sr, ss) = solar_times_mins(doy, lat, lon, tz);
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "schedules": saved,
                "latitude": lat,
                "longitude": lon,
                "tz_offset_mins": tz,
                "solar_auto_daily": solar_auto_daily,
                "day_of_year": doy,
                "sunrise": format!("{:02}:{:02}", sr / 60, sr % 60),
                "sunset": format!("{:02}:{:02}", ss / 60, ss % 60),
            })),
        )
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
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
) -> Result<Json<TextMediaState>, (StatusCode, Json<Value>)> {
    let gw = new_media.gif.width;
    let gh = new_media.gif.height;
    let frame_pixels = gw.saturating_mul(gh);
    if new_media.text.len() > 4096
        || new_media.custom_font.len() > 256
        || gw > 512
        || gh > 512
        || frame_pixels > 4096
        || new_media.gif.frames.len() > 64
        || new_media.gif.frames.iter().any(|f| f.len() > 4096)
    {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "ok": false, "error": "Media payload exceeds size limits (max 4096 px/frame, 64 frames)" })),
        ));
    }
    if new_media.gif.frames.iter().any(|f| f.len() != frame_pixels) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": format!("Each GIF frame must contain exactly width * height ({}) pixels", frame_pixels)
            })),
        ));
    }
    let st_media = Arc::clone(&st.media);
    run_blocking(move || {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(e) = save_atomic(Path::new("data/media.json"), &new_media) {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save media.json: {}", e) })),
            ));
        }
        st_media.store(Arc::new(new_media.clone()));
        Ok(Json(new_media))
    })
    .await?
}

async fn upload_gif(
    State(st): State<AppState>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Result<Json<TextMediaState>, (StatusCode, Json<Value>)> {
    validate_raw_post_headers(&headers, &["application/octet-stream", "image/gif"])?;
    let st_media = Arc::clone(&st.media);
    run_blocking(move || {
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        if let Some(limit) = std::num::NonZeroU64::new(2 * 1024 * 1024) {
            opts.set_memory_limit(gif::MemoryLimit::Bytes(limit));
        }
        let mut decoder = opts
            .read_info(&body[..])
            .map_err(|_| (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": "Invalid GIF header" }))))?;
        let w = decoder.width() as usize;
        let h = decoder.height() as usize;
        if w == 0 || h == 0 || w > 512 || h > 512 || w.saturating_mul(h) > 4096 {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "ok": false, "error": "GIF dimensions exceed limits (max 4096 pixels)" })),
            ));
        }
        let mut canvas = vec![[0u8; 3]; w * h];
        let mut prev_canvas: Option<Vec<[u8; 3]>> = None;
        let mut prev_disposal = gif::DisposalMethod::Keep;
        let mut prev_rect = (0usize, 0usize, 0usize, 0usize);
        let mut frames = Vec::new();
        let mut delay_ms = 100u32;

        while let Some(frame) = decoder
            .read_next_frame()
            .map_err(|_| (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": "Corrupt GIF frame" }))))?
        {
            if frames.len() >= 64 {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({ "ok": false, "error": "GIF exceeds max 64 frames" })),
                ));
            }
            // Apply previous frame's disposal before compositing the next frame.
            match prev_disposal {
                gif::DisposalMethod::Background => {
                    let (px, py, pw, ph) = prev_rect;
                    for row in 0..ph {
                        let dy = py + row;
                        if dy >= h {
                            break;
                        }
                        for col in 0..pw {
                            let dx = px + col;
                            if dx >= w {
                                break;
                            }
                            canvas[dy * w + dx] = [0, 0, 0];
                        }
                    }
                }
                gif::DisposalMethod::Previous => {
                    if let Some(snap) = prev_canvas.take() {
                        canvas = snap;
                    }
                }
                _ => {}
            }

            if frame.dispose == gif::DisposalMethod::Previous {
                prev_canvas = Some(canvas.clone());
            } else {
                prev_canvas = None;
            }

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
            prev_disposal = frame.dispose;
            prev_rect = (fx, fy, fw, fh);
        }
        if frames.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "GIF contains no frames" })),
            ));
        }

        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut media = (**st_media.load()).clone();
        media.gif = GifAnimation {
            width: w,
            height: h,
            frame_delay_ms: delay_ms,
            frames,
        };
        if let Err(e) = save_atomic(Path::new("data/media.json"), &media) {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save media.json: {}", e) })),
            ));
        }
        st_media.store(Arc::new(media.clone()));
        Ok(Json(media))
    })
    .await?
}

async fn add_custom_palette(
    State(st): State<AppState>,
    Json(pal): Json<Palette>,
) -> (StatusCode, Json<Value>) {
    if pal.stops.len() > 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Palette stops exceed limit 32" })),
        );
    }
    let st_cfg = Arc::clone(&st.config);
    match run_blocking(move || {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = (**st_cfg.load()).clone();
        let replacing = cfg.custom_palettes.iter().any(|p| p.id == pal.id);
        if !replacing && cfg.custom_palettes.len() >= 64 {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "ok": false, "error": "Custom palette limit (64) reached" })),
            );
        }
        cfg.custom_palettes.retain(|p| p.id != pal.id);
        cfg.custom_palettes.push(pal);
        if let Err(e) = save_atomic(Path::new("data/cfg.json"), &cfg) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
            );
        }
        let out = cfg.custom_palettes.clone();
        st_cfg.store(Arc::new(cfg));
        (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!([]))),
        )
    })
    .await
    {
        Ok(r) => r,
        Err(e) => e,
    }
}

async fn get_pins() -> Json<Value> {
    Json(json!({
        "pico_led_gpios": [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,20,21,22,26,27,28],
        "w5500_spi0": { "miso": 16, "cs": 17, "sck": 18, "mosi": 19, "rst": "RUN" },
        "reserved_internal": [23, 24, 25]
    }))
}

async fn get_lag_log(State(st): State<AppState>) -> Json<LagLog> {
    let t = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
    Json(t.lag_log.clone())
}

async fn clear_lag_log(State(st): State<AppState>) -> Json<LagLog> {
    let mut t = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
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
            let cur_lens = effective_output_pin_lengths(out);
            let mut blocked = Vec::new();
            let mut rel = 0usize;
            for (p, &len) in cur_lens.iter().enumerate() {
                let l = len as usize;
                let s = board_base.saturating_add(rel).min(mask.len());
                let e = board_base.saturating_add(rel).saturating_add(l).min(mask.len());
                if l > 0 && s < e && mask[s..e].iter().any(|&b| b) {
                    blocked.push(p);
                }
                rel = rel.saturating_add(l);
            }
            return (blocked, cur_lens);
        }
        board_base = board_base.saturating_add(out.led_count);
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
        TestOverride::Off => {}
        TestOverride::SolidAll { pico_idx, .. } => {
            // SolidAll masks active-effect and locked pins per-pin in render_frame().
            if let Some(idx) = pico_idx {
                if *idx >= cfg.outputs.len() {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "ok": false,
                            "error": format!(
                                "Invalid test target: pico_idx={} (outputs={})",
                                idx,
                                cfg.outputs.len()
                            )
                        })),
                    );
                }
            }
        }
        TestOverride::PicoBlink { pico_idx, .. } => {
            // PicoBlink is an exception: it blinks ALL pins on the target Pico, including assigned/locked chains.
            if *pico_idx >= cfg.outputs.len() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": format!(
                            "Invalid test target: pico_idx={} (outputs={})",
                            pico_idx,
                            cfg.outputs.len()
                        )
                    })),
                );
            }
        }
        TestOverride::Pin {
            pico_idx, pin_idx, ..
        } => {
            if *pico_idx >= cfg.outputs.len() || *pin_idx >= 22 {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": format!(
                            "Invalid test target: pico_idx={} (outputs={}), pin_idx={} (must be 0..21)",
                            pico_idx,
                            cfg.outputs.len(),
                            pin_idx
                        )
                    })),
                );
            }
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
        store_status_snapshot(&st.pico_status, snap.clone());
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
    if req.pins == 0
        || req.pins > 22
        || req.leds_per_pin == 0
        || req.leds_per_pin > 400
        || (req.pins as usize * req.leds_per_pin as usize) > 8800
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "Invalid config (pins 1..22, leds_per_pin 1..400, total <= 8800)"
            })),
        );
    }

    let ip = {
        let cfg = st.config.load();
        let Some(out) = cfg.outputs.get(idx) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
            );
        };
        extract_ip(&out.addr)
    };
    let pico_lock = pico_udp_lock(&ip);
    let _pico_guard = pico_lock.lock().await;

    let total = (req.pins as usize).saturating_mul(req.leds_per_pin as usize);
    let prev_hw = {
        let cfg = st.config.load();
        let ledmap = st.ledmap.load();
        let Some(cur_idx) = cfg.outputs.iter().position(|o| extract_ip(&o.addr) == ip) else {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "ok": false, "error": "Pico output list changed before update" })),
            );
        };
        let mut seen_ips = std::collections::HashSet::new();
        for (i, o) in cfg.outputs.iter().enumerate() {
            let oip = extract_ip(&o.addr);
            if !oip.is_empty() && !seen_ips.insert(oip.clone()) {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "ok": false,
                        "error": format!("Duplicate Pico IP {} detected at output {}", oip, i + 1)
                    })),
                );
            }
        }
        let next_total: usize = cfg
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| if i == cur_idx { total } else { o.led_count })
            .fold(0usize, |a, b| a.saturating_add(b));
        if next_total > TOTAL_LEDS {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Total led_count {} exceeds TOTAL_LEDS ({})", next_total, TOTAL_LEDS)
                })),
            );
        }
        let (locked_pins, _) = locked_pins_for_pico(&cfg, &ledmap, cur_idx);
        if !locked_pins.is_empty() {
            return (
                StatusCode::LOCKED,
                Json(json!({ "ok": false, "locked": true, "error": format!("Pico {} has locked pin(s) {:?} — use per-pin lengths or unlock first", cur_idx + 1, locked_pins) })),
            );
        }
        PicoHwSnapshot::from_output(ip.clone(), &cfg.outputs[cur_idx])
    };

    match push_pico_config(&ip, req.pins, req.leds_per_pin).await {
        Ok(()) => {
            let commit_res = (|| -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
                let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                let old_cfg = (**st.config.load()).clone();
                let mut fresh = old_cfg.clone();
                let mut new_ledmap = (**st.ledmap.load()).clone();
                let Some(t_idx) = fresh.outputs.iter().position(|o| extract_ip(&o.addr) == ip) else {
                    return Err((StatusCode::CONFLICT, "Pico output list changed during update".into()));
                };
                let mut seen_ips = std::collections::HashSet::new();
                for (i, o) in fresh.outputs.iter().enumerate() {
                    let oip = extract_ip(&o.addr);
                    if !oip.is_empty() && !seen_ips.insert(oip.clone()) {
                        return Err((
                            StatusCode::CONFLICT,
                            format!("Duplicate Pico IP {} detected at output {}", oip, i + 1),
                        ));
                    }
                }
                let next_total: usize = fresh
                    .outputs
                    .iter()
                    .enumerate()
                    .map(|(i, o)| if i == t_idx { total } else { o.led_count })
                    .fold(0usize, |a, b| a.saturating_add(b));
                if next_total > TOTAL_LEDS {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("Total led_count {} exceeds TOTAL_LEDS ({})", next_total, TOTAL_LEDS),
                    ));
                }
                let (fresh_locked, _) = locked_pins_for_pico(&fresh, &new_ledmap, t_idx);
                if !fresh_locked.is_empty() {
                    return Err((
                        StatusCode::LOCKED,
                        format!("Pico {} has locked pin(s) {:?}", t_idx + 1, fresh_locked),
                    ));
                }
                let board_base: usize = fresh.outputs.iter().take(t_idx).map(|o| o.led_count).sum();
                let old_lens = effective_output_pin_lengths(&fresh.outputs[t_idx]);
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
                if let Err(e) = save_atomic(Path::new("data/cfg.json"), &fresh) {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to save cfg.json: {}", e),
                    ));
                }
                if map_changed {
                    if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &new_ledmap) {
                        if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                            eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
                        }
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("Failed to save ledmap.json: {}", e),
                        ));
                    }
                    st.ledmap.store(Arc::new(new_ledmap));
                }
                st.config.store(Arc::new(fresh.clone()));
                Ok((
                    StatusCode::OK,
                    Json(json!({ "ok": true, "ip": ip, "pins": req.pins, "leds_per_pin": req.leds_per_pin, "led_count": total, "target_fps": fresh.target_fps, "auto_fps": fresh.auto_fps })),
                ))
            })();
            match commit_res {
                Ok(resp) => resp,
                Err((status, error)) => {
                    rollback_picos(&[prev_hw]).await;
                    (
                        status,
                        Json(json!({
                            "ok": false,
                            "locked": status == StatusCode::LOCKED,
                            "error": error
                        })),
                    )
                }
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
    if req.lengths.len() > 22 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "lengths must contain at most 22 entries" })),
        );
    }
    let mut req_total: usize = 0;
    for &l in &req.lengths {
        if l > 400 {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": format!("pin length {} exceeds max 400", l) })),
            );
        }
        req_total = req_total.saturating_add(l as usize);
    }
    if req_total > 8800 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": format!("total LEDs {} exceeds max 8800", req_total) })),
        );
    }

    let ip = {
        let cfg = st.config.load();
        let Some(out) = cfg.outputs.get(idx) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
            );
        };
        extract_ip(&out.addr)
    };
    let pico_lock = pico_udp_lock(&ip);
    let _pico_guard = pico_lock.lock().await;

    // Allow all-zero lengths (including empty) ONLY when the Pico has no locked pins:
    // reset locally without pushing total==0 over UDP 4050.
    if req_total == 0 {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let old_cfg = (**st.config.load()).clone();
        let mut fresh = old_cfg.clone();
        let mut new_ledmap = (**st.ledmap.load()).clone();
        let Some(t_idx) = fresh.outputs.iter().position(|o| extract_ip(&o.addr) == ip) else {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "ok": false, "error": "Pico output list changed before reset" })),
            );
        };
        let (locked_pins, cur_lens) = locked_pins_for_pico(&fresh, &new_ledmap, t_idx);
        if !locked_pins.is_empty() {
            return (
                StatusCode::LOCKED,
                Json(json!({
                    "ok": false,
                    "locked": true,
                    "error": format!("Cannot reset Pico {} to 0 LEDs while pin(s) {:?} are locked — unlock first", t_idx + 1, locked_pins)
                })),
            );
        }
        let board_base: usize = fresh.outputs.iter().take(t_idx).map(|o| o.led_count).sum();
        {
            let o = &mut fresh.outputs[t_idx];
            o.pins = 0;
            o.leds_per_pin = 0;
            o.pin_lengths.clear();
            o.led_count = 0;
        }
        let zero_lens = vec![0u16; 22];
        let map_changed = !req.skip_remap
            && remap_ledmap_for_pin_lengths(&mut new_ledmap, board_base, &cur_lens, &zero_lens);
        fresh.apply_auto_fps();
        if let Err(e) = save_atomic(Path::new("data/cfg.json"), &fresh) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", e) })),
            );
        }
        if map_changed {
            if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &new_ledmap) {
                if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                    eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
                }
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "ok": false, "error": format!("Failed to save ledmap.json: {}", e) })),
                );
            }
            st.ledmap.store(Arc::new(new_ledmap));
        }
        st.config.store(Arc::new(fresh.clone()));
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "ip": ip,
                "pins": 0,
                "max_leds_per_pin": 0,
                "led_count": 0,
                "pin_lengths": Vec::<u16>::new(),
                "target_fps": fresh.target_fps,
                "auto_fps": fresh.auto_fps
            })),
        );
    }

    let prev_hw = {
        let cfg = st.config.load();
        let ledmap_snap = st.ledmap.load();
        let Some(cur_idx) = cfg.outputs.iter().position(|o| extract_ip(&o.addr) == ip) else {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "ok": false, "error": "Pico output list changed before update" })),
            );
        };
        let mut seen_ips = std::collections::HashSet::new();
        for (i, o) in cfg.outputs.iter().enumerate() {
            let oip = extract_ip(&o.addr);
            if !oip.is_empty() && !seen_ips.insert(oip.clone()) {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "ok": false,
                        "error": format!("Duplicate Pico IP {} detected at output {}", oip, i + 1)
                    })),
                );
            }
        }
        let next_total: usize = cfg
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| if i == cur_idx { req_total } else { o.led_count })
            .fold(0usize, |a, b| a.saturating_add(b));
        if next_total > TOTAL_LEDS {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Total led_count {} exceeds TOTAL_LEDS ({})", next_total, TOTAL_LEDS)
                })),
            );
        }
        let (locked_pins, cur_lens) = locked_pins_for_pico(&cfg, &ledmap_snap, cur_idx);
        if req.skip_remap && !locked_pins.is_empty() {
            return (
                StatusCode::LOCKED,
                Json(json!({
                    "ok": false,
                    "locked": true,
                    "error": format!("Cannot use skip_remap=true while Pico {} has locked pin(s) {:?}", cur_idx + 1, locked_pins)
                })),
            );
        }
        for p in locked_pins {
            let old_len = cur_lens.get(p).copied().unwrap_or(0);
            let new_len = req.lengths.get(p).copied().unwrap_or(0);
            if old_len != new_len {
                return (
                    StatusCode::LOCKED,
                    Json(json!({
                        "ok": false,
                        "locked": true,
                        "error": format!("Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first", p, cur_idx + 1, old_len, new_len)
                    })),
                );
            }
        }
        PicoHwSnapshot::from_output(ip.clone(), &cfg.outputs[cur_idx])
    };

    match push_pico_pin_lengths(&ip, &req.lengths).await {
        Ok((max_l, total)) => {
            let active_pins = req.lengths.iter().filter(|&&l| l > 0).count();
            let commit_res = (|| -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
                let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                let old_cfg = (**st.config.load()).clone();
                let mut fresh = old_cfg.clone();
                let mut new_ledmap = (**st.ledmap.load()).clone();
                let Some(t_idx) = fresh.outputs.iter().position(|o| extract_ip(&o.addr) == ip) else {
                    return Err((StatusCode::CONFLICT, "Pico output list changed during update".into()));
                };
                let mut seen_ips = std::collections::HashSet::new();
                for (i, o) in fresh.outputs.iter().enumerate() {
                    let oip = extract_ip(&o.addr);
                    if !oip.is_empty() && !seen_ips.insert(oip.clone()) {
                        return Err((
                            StatusCode::CONFLICT,
                            format!("Duplicate Pico IP {} detected at output {}", oip, i + 1),
                        ));
                    }
                }
                let next_total: usize = fresh
                    .outputs
                    .iter()
                    .enumerate()
                    .map(|(i, o)| if i == t_idx { total as usize } else { o.led_count })
                    .fold(0usize, |a, b| a.saturating_add(b));
                if next_total > TOTAL_LEDS {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("Total led_count {} exceeds TOTAL_LEDS ({})", next_total, TOTAL_LEDS),
                    ));
                }
                let (fresh_locked, fresh_cur_lens) = locked_pins_for_pico(&fresh, &new_ledmap, t_idx);
                if req.skip_remap && !fresh_locked.is_empty() {
                    return Err((
                        StatusCode::LOCKED,
                        format!("Cannot use skip_remap=true while Pico {} has locked pin(s) {:?}", t_idx + 1, fresh_locked),
                    ));
                }
                for p in fresh_locked {
                    let old_len = fresh_cur_lens.get(p).copied().unwrap_or(0);
                    let new_len = req.lengths.get(p).copied().unwrap_or(0);
                    if old_len != new_len {
                        return Err((
                            StatusCode::LOCKED,
                            format!("Cannot change locked pin ch {} on Pico {} ({} → {})", p, t_idx + 1, old_len, new_len),
                        ));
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
                if let Err(e) = save_atomic(Path::new("data/cfg.json"), &fresh) {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to save cfg.json: {}", e),
                    ));
                }
                if map_changed {
                    if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &new_ledmap) {
                        if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                            eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
                        }
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("Failed to save ledmap.json: {}", e),
                        ));
                    }
                    st.ledmap.store(Arc::new(new_ledmap));
                }
                st.config.store(Arc::new(fresh.clone()));
                Ok((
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
                ))
            })();
            match commit_res {
                Ok(resp) => resp,
                Err((status, error)) => {
                    rollback_picos(&[prev_hw]).await;
                    (
                        status,
                        Json(json!({
                            "ok": false,
                            "locked": status == StatusCode::LOCKED,
                            "error": error
                        })),
                    )
                }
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
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    if let Err(err_resp) = validate_raw_post_headers(
        &headers,
        &["application/octet-stream", "application/x-binary", "application/x-uf2"],
    ) {
        return err_resp;
    }
    let ip = {
        let cfg = st.config.load();
        let Some(out) = cfg.outputs.get(idx) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": format!("Pico index {} not found", idx) })),
            );
        };
        extract_ip(&out.addr)
    };
    let pico_lock = pico_udp_lock(&ip);
    let _pico_guard = pico_lock.lock().await;
    // Note: pausing DDP strictly to `ip` during OTA requires a shared paused-IP hook in engine.rs
    // (run_render_loop is untouched here to preserve the Slice A/B contract).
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
    let topic = sanitize_mqtt_topic(&cfg.mqtt_topic);
    Json(json!({
        "name": "HFRL400 - High FPS Rust LED 400",
        "schema": "json",
        "state_topic": format!("{}/state", topic),
        "command_topic": format!("{}/set", topic),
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
                let skip = p.skip.min(50);
                let cnt = p.cnt.clamp(1, 400 - skip);
                let needed = (cnt + skip) as u16;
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
        for (pin_idx, &exp_l) in expected_lens[b_idx].iter().enumerate() {
            let act_l = if !out.pin_lengths.is_empty() {
                out.pin_lengths.get(pin_idx).copied().unwrap_or(0)
            } else if pin_idx < out.pins {
                out.leds_per_pin as u16
            } else {
                0
            };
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

    let mut checked_groups: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for c in &cfg.chains {
        let grp = c.group.trim();
        let seg_name = if !grp.is_empty() && cfg.chain_groups.iter().any(|g| g.name.trim() == grp) {
            if checked_groups.contains(grp) {
                continue;
            }
            grp
        } else {
            c.name.as_str()
        };
        let Some(first_pin) = c.pins.first() else {
            continue;
        };
        if !grp.is_empty() && seg_name == grp {
            checked_groups.insert(grp);
        }
        if let Some(seg) = cfg.segments.iter().find(|s| s.name == seg_name) {
            if seg.len == 0 {
                continue;
            }
            match ledmap.map.get(seg.start) {
                Some(&actual_phys) => {
                    let skip = first_pin.skip.min(50);
                    let cnt = first_pin.cnt.clamp(1, 400 - skip);
                    let base = calc_start(first_pin.ch) + skip;
                    let expected_phys = if first_pin.rev {
                        base + cnt.saturating_sub(1)
                    } else {
                        base
                    };
                    if actual_phys != expected_phys {
                        return (
                            false,
                            Some(format!(
                                "{} ledmap offset mismatch (got physical {}, expected {}) — click Save & Apply",
                                seg_name, actual_phys, expected_phys
                            )),
                        );
                    }
                }
                None => {
                    return (
                        false,
                        Some(format!(
                            "{} segment start {} is outside ledmap (len {}) — click Save & Apply",
                            seg_name, seg.start, ledmap.map.len()
                        )),
                    );
                }
            }
        }
    }

    (true, None)
}

#[derive(serde::Deserialize)]
struct HoldLastStateReq {
    enabled: bool,
}

async fn post_picos_hold_state(
    State(st): State<AppState>,
    Json(req): Json<HoldLastStateReq>,
) -> (StatusCode, Json<Value>) {
    let ips: Vec<String> = {
        let cfg = st.config.load();
        cfg.outputs.iter().map(|o| extract_ip(&o.addr)).collect()
    };
    let _pico_guards = lock_picos_sorted(&ips).await;

    let mut warnings: Vec<String> = Vec::new();
    let mut failed_count = 0usize;
    for (i, ip) in ips.iter().enumerate() {
        if ip.is_empty() {
            warnings.push(format!("Pico {} has no IP configured", i + 1));
            failed_count += 1;
            continue;
        }
        if let Err(err) = push_pico_hold_state(ip, req.enabled).await {
            warnings.push(format!("Pico {} ({}): {}", i + 1, ip, err));
            failed_count += 1;
        }
    }

    if !ips.is_empty() && failed_count == ips.len() {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "enabled": req.enabled,
                "error": "All Picos failed to update hold_last_state — setting not persisted",
                "warnings": warnings,
            })),
        );
    }

    let _guard = crate::automation::cfg_write_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut fresh = (**st.config.load()).clone();
    fresh.hold_last_state = req.enabled;
    if let Err(err) = save_atomic(Path::new("data/cfg.json"), &fresh) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Failed to save cfg.json: {}", err) })),
        );
    }
    st.config.store(Arc::new(fresh));

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "enabled": req.enabled,
            "warnings": warnings,
        })),
    )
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
    matches!(
        v.map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(q): Query<WsQuery>,
    State(st): State<AppState>,
) -> impl IntoResponse {
    let Some(ws_guard) = try_acquire_ws_slot() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "ok": false, "error": "Too many WebSocket connections" })),
        )
            .into_response();
    };
    let low_bw = parse_low_bw_flag(q.low_bw.as_deref());
    ws.on_upgrade(move |socket| handle_ws(socket, st, low_bw, ws_guard))
        .into_response()
}

async fn handle_ws(mut socket: WebSocket, st: AppState, mut low_bw: bool, _ws_guard: WsConnGuard) {
    let mut interval = tokio::time::interval(Duration::from_millis(33)); // ~30 FPS preview + telemetry
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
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
                    if !rgb.is_empty()
                        && !matches!(
                            tokio::time::timeout(
                                Duration::from_secs(3),
                                socket.send(Message::Binary((**rgb).clone()))
                            )
                            .await,
                            Ok(Ok(()))
                        )
                    {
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
                        let t = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
                        json!({
                            "on": cfg_snap.on,
                            "bri": cfg_snap.bri,
                            "nightlight_on": cfg_snap.nightlight.on,
                            "nightlight_started_epoch_ms": cfg_snap.nightlight.started_epoch_ms,
                            "nightlight_dur_mins": cfg_snap.nightlight.dur_mins,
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
                    if !matches!(
                        tokio::time::timeout(
                            Duration::from_secs(3),
                            socket.send(Message::Text(payload))
                        )
                        .await,
                        Ok(Ok(()))
                    ) {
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
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(raw.to_string())
}

fn validate_ledmap(ledmap: &LedMap, outputs: &[crate::automation::OutputConfig]) -> Result<(), String> {
    if ledmap.map.len() > TOTAL_LEDS {
        return Err(format!("ledmap.map length {} exceeds TOTAL_LEDS ({})", ledmap.map.len(), TOTAL_LEDS));
    }
    if ledmap.clones.len() > TOTAL_LEDS {
        return Err(format!("ledmap.clones length {} exceeds TOTAL_LEDS ({})", ledmap.clones.len(), TOTAL_LEDS));
    }
    let total_out_leds: usize = outputs.iter().map(|o| o.led_count).sum();
    for (i, &p) in ledmap.map.iter().enumerate() {
        if p != TOTAL_LEDS && (p >= TOTAL_LEDS || (total_out_leds > 0 && p >= total_out_leds)) {
            return Err(format!(
                "ledmap.map[{}] index {} out of bounds (outputs total={})",
                i, p, total_out_leds
            ));
        }
    }
    for (i, row) in ledmap.clones.iter().enumerate() {
        for &p in row {
            if p != TOTAL_LEDS && (p >= TOTAL_LEDS || (total_out_leds > 0 && p >= total_out_leds)) {
                return Err(format!(
                    "ledmap.clones[{}] index {} out of bounds (outputs total={})",
                    i, p, total_out_leds
                ));
            }
        }
    }
    Ok(())
}

fn prune_old_backups(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(u64, std::path::PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let ts = std::fs::read_to_string(&p)
            .ok()
            .and_then(|txt| serde_json::from_str::<SettingsBundle>(&txt).ok())
            .map(|b| b.created_epoch_ms)
            .or_else(|| {
                entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
            })
            .unwrap_or(0);
        entries.push((ts, p));
    }
    if entries.len() <= MAX_BACKUPS {
        return;
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let remove_count = entries.len() - MAX_BACKUPS;
    for (_, path) in entries.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

async fn apply_bundle(st: &AppState, bundle: &SettingsBundle) -> Result<Vec<String>, (StatusCode, String)> {
    if bundle.version != 1 {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Unsupported settings bundle version {} (expected 1)", bundle.version),
        ));
    }
    validate_config_limits(&bundle.cfg).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    validate_outputs(&bundle.cfg.outputs).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    validate_geo_and_tz(
        bundle.cfg.latitude,
        bundle.cfg.longitude,
        bundle.cfg.tz_offset_mins,
    )
    .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    validate_ledmap(&bundle.ledmap, &bundle.cfg.outputs).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let mut lock_ips: Vec<String> = bundle.cfg.outputs.iter().map(|o| extract_ip(&o.addr)).collect();
    {
        let cur = st.config.load();
        for o in &cur.outputs {
            lock_ips.push(extract_ip(&o.addr));
        }
    }
    let _pico_guards = lock_picos_sorted(&lock_ips).await;

    {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let old_cfg = (**st.config.load()).clone();
        let old_ledmap = st.ledmap.load();

        for (cur_idx, cur_out) in old_cfg.outputs.iter().enumerate() {
            let (locked_pins, cur_lens) = locked_pins_for_pico(&old_cfg, &old_ledmap, cur_idx);
            if locked_pins.is_empty() {
                continue;
            }
            let cur_ip = extract_ip(&cur_out.addr);
            let Some(new_out) = bundle
                .cfg
                .outputs
                .iter()
                .find(|o| extract_ip(&o.addr) == cur_ip)
            else {
                return Err((
                    StatusCode::LOCKED,
                    format!(
                        "Cannot apply bundle: Pico {} ({}) has locked pin(s) {:?} and would be removed",
                        cur_idx + 1,
                        cur_ip,
                        locked_pins
                    ),
                ));
            };
            let new_lens: Vec<u16> = if !new_out.pin_lengths.is_empty() {
                new_out.pin_lengths.clone()
            } else {
                let mut v = vec![0u16; 22];
                for p in 0..new_out.pins.min(22) {
                    v[p] = new_out.leds_per_pin as u16;
                }
                v
            };
            for lp in locked_pins {
                let old_l = cur_lens.get(lp).copied().unwrap_or(0);
                let new_l = new_lens.get(lp).copied().unwrap_or(0);
                if old_l != new_l {
                    return Err((
                        StatusCode::LOCKED,
                        format!(
                            "Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first",
                            lp,
                            cur_idx + 1,
                            old_l,
                            new_l
                        ),
                    ));
                }
            }
        }

        let mut cfg = bundle.cfg.clone();
        cfg.max_fps = cfg.max_fps.clamp(10, 1000);
        if !cfg.apply_auto_fps() {
            cfg.target_fps = cfg.target_fps.clamp(10, cfg.max_fps);
        }
        save_atomic(Path::new("data/cfg.json"), &cfg)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to save cfg.json: {}", e)))?;
        if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &bundle.ledmap) {
            if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
            }
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to save ledmap.json: {}", e),
            ));
        }
        st.ledmap.store(Arc::new(bundle.ledmap.clone()));
        st.config.store(Arc::new(cfg));
    }

    // Best-effort sync pin lengths to configured Picos (report errors in warnings)
    let mut warnings: Vec<String> = Vec::new();
    for (idx, out) in bundle.cfg.outputs.iter().enumerate() {
        let ip = extract_ip(&out.addr);
        if ip.is_empty() {
            continue;
        }
        if !out.pin_lengths.is_empty() {
            let lens: Vec<u16> = out.pin_lengths.iter().copied().collect();
            if let Err(e) = push_pico_pin_lengths(&ip, &lens).await {
                warnings.push(format!("Pico {} ({}) pin-lengths push failed: {}", idx + 1, ip, e));
            }
        } else if out.pins > 0 && out.pins <= 22 && out.leds_per_pin > 0 && out.leds_per_pin <= 400 {
            if let Err(e) = push_pico_config(&ip, out.pins as u8, out.leds_per_pin as u16).await {
                warnings.push(format!("Pico {} ({}) config push failed: {}", idx + 1, ip, e));
            }
        }
    }
    Ok(warnings)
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
    let seq = BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
    let id = format!("bkp_{}_{}", ts, seq);
    let name = {
        let t = req.name.trim();
        if t.is_empty() {
            format!("Backup {}", ts / 1000)
        } else {
            t.chars().take(64).collect()
        }
    };
    let (cfg_snap, map_snap) = {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        ((**st.config.load()).clone(), (**st.ledmap.load()).clone())
    };
    let bundle = SettingsBundle {
        version: 1,
        id: id.clone(),
        name: name.clone(),
        created_epoch_ms: ts,
        cfg: cfg_snap,
        ledmap: map_snap,
    };
    let dir = Path::new("data/backups");
    if let Err(e) = std::fs::create_dir_all(dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": format!("Failed to create backups directory: {}", e) })),
        );
    }
    let path = dir.join(format!("{}.json", id));
    match save_atomic(&path, &bundle) {
        Ok(()) => {
            prune_old_backups(dir);
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "id": id, "name": name, "created_epoch_ms": ts })),
            )
        }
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
    match apply_bundle(&st, &bundle).await {
        Ok(warnings) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "id": safe, "name": bundle.name, "warnings": warnings })),
        ),
        Err((status, error)) => (status, Json(json!({ "ok": false, "error": error }))),
    }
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
    let (cfg_snap, map_snap) = {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        ((**st.config.load()).clone(), (**st.ledmap.load()).clone())
    };
    let bundle = SettingsBundle {
        version: 1,
        id: format!("export_{}", ts),
        name: "HFRL400 Export".into(),
        created_epoch_ms: ts,
        cfg: cfg_snap,
        ledmap: map_snap,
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
    match apply_bundle(&st, &bundle).await {
        Ok(warnings) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "segments": bundle.cfg.segments.len(),
                "outputs": bundle.cfg.outputs.len(),
                "mapped": bundle.ledmap.map.len(),
                "warnings": warnings
            })),
        ),
        Err((status, error)) => (status, Json(json!({ "ok": false, "error": error }))),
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

struct BuiltChainsLayout {
    map_arr: Vec<usize>,
    clones_arr: Vec<Vec<usize>>,
    any_clones: bool,
    new_segs: Vec<SegmentConfig>,
    matrix_2d: Option<crate::mapping::Matrix2DConfig>,
}

fn build_chains_layout(
    chains: &[ChainDef],
    chain_groups: &[crate::automation::ChainGroupDef],
    outputs: &[crate::automation::OutputConfig],
    existing_segments: &[SegmentConfig],
    req_matrix_2d: Option<crate::mapping::Matrix2DConfig>,
) -> BuiltChainsLayout {
    let per_board = 22usize;
    let calc_start = |ch: usize| -> usize {
        let b_idx = ch / per_board;
        let pin_idx = ch % per_board;
        let mut board_base = 0usize;
        for b in 0..b_idx.min(outputs.len()) {
            board_base = board_base.saturating_add(outputs[b].led_count);
        }
        if let Some(out) = outputs.get(b_idx) {
            if !out.pin_lengths.is_empty() {
                let rel: usize = out.pin_lengths.iter().take(pin_idx).map(|&l| l as usize).sum();
                return board_base.saturating_add(rel);
            }
            return board_base.saturating_add(pin_idx.saturating_mul(out.leds_per_pin));
        }
        board_base.saturating_add(pin_idx.saturating_mul(50))
    };

    let flatten_chain = |c: &ChainDef| -> Vec<usize> {
        let mut seq = Vec::new();
        for p in &c.pins {
            let skip = p.skip.min(50);
            let cnt = p.cnt.clamp(1, 400 - skip);
            let base = calc_start(p.ch).saturating_add(skip);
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

    let mut map_arr: Vec<usize> = Vec::new();
    let mut clones_arr: Vec<Vec<usize>> = Vec::new();
    let mut any_clones = false;
    let mut new_segs: Vec<SegmentConfig> = Vec::new();
    let mut cursor = 0usize;
    let mut group_matrix_override: Option<crate::mapping::Matrix2DConfig> = None;
    let mut processed_groups: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (ci, c) in chains.iter().enumerate() {
        if c.pins.is_empty() {
            continue;
        }
        let grp_name = c.group.trim();
        let grp_def = if !grp_name.is_empty() {
            chain_groups.iter().find(|g| g.name.trim() == grp_name)
        } else {
            None
        };

        if let Some(gd) = grp_def {
            if !processed_groups.insert(grp_name.to_string()) {
                continue;
            }
            let members: Vec<&ChainDef> = chains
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
                        }
                    }
                    for off in 0..g_len {
                        let idx = start + off;
                        if map_arr[idx] == TOTAL_LEDS && !clones_arr[idx].is_empty() {
                            map_arr[idx] = clones_arr[idx].remove(0);
                        }
                        if !clones_arr[idx].is_empty() {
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
                    if width > 0 && height > 0 && width.saturating_mul(height) <= TOTAL_LEDS {
                        if group_matrix_override.is_none() {
                            group_matrix_override = Some(crate::mapping::Matrix2DConfig {
                                enabled: true,
                                width,
                                height,
                                serpentine: false,
                            });
                        } else {
                            // Global Matrix2DConfig only holds one grid; keep the first valid 2D group.
                            eprintln!(
                                "[CHAINS] Multiple 2D chain groups defined; keeping first valid group and ignoring {:?}",
                                gd.name
                            );
                        }
                    }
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
            let ex = existing_segments
                .iter()
                .find(|s| s.name == gd.name)
                .or_else(|| existing_segments.get(seg_idx))
                .or_else(|| existing_segments.first())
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
                    let base = calc_start(p.ch).saturating_add(skip);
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
                }
            }
            for off in 0..c_len {
                let idx = start + off;
                if map_arr[idx] == TOTAL_LEDS && !clones_arr[idx].is_empty() {
                    map_arr[idx] = clones_arr[idx].remove(0);
                }
                if !clones_arr[idx].is_empty() {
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
        let ex = existing_segments
            .iter()
            .find(|s| s.name == c.name)
            .or_else(|| existing_segments.get(ci))
            .or_else(|| existing_segments.first())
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

    BuiltChainsLayout {
        map_arr,
        clones_arr,
        any_clones,
        new_segs,
        matrix_2d: group_matrix_override.or(req_matrix_2d),
    }
}

/// Single atomic source of truth for virtual strips: validates locked pins,
/// computes tightly-packed per-Pico `pin_lengths`, pushes to Picos, and derives
/// `ledmap.json` + `segments` + `cfg.chains` together in one transaction.
async fn post_chains(
    State(st): State<AppState>,
    Json(req): Json<PostChainsReq>,
) -> (StatusCode, Json<Value>) {
    let lock_ips: Vec<String> = {
        let snap = st.config.load();
        snap.outputs.iter().map(|o| extract_ip(&o.addr)).collect()
    };
    let _pico_guards = lock_picos_sorted(&lock_ips).await;

    let mut cfg = (**st.config.load()).clone();
    let old_ledmap = st.ledmap.load();
    let per_board = 22usize;

    // Ensure no new output IP appeared after acquiring sorted per-Pico locks
    let locked_set: std::collections::HashSet<&str> = lock_ips
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .collect();
    if cfg.outputs.iter().any(|o| {
        let ip = extract_ip(&o.addr);
        !ip.is_empty() && !locked_set.contains(ip.as_str())
    }) {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "ok": false, "error": "Pico output list changed during update — please retry" })),
        );
    }

    // Reject duplicate non-empty IPs to avoid corrupting hardware/output merging
    let mut seen_ips: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (b_idx, out) in cfg.outputs.iter().enumerate() {
        let ip = extract_ip(&out.addr);
        if !ip.is_empty() && !seen_ips.insert(ip.clone()) {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": format!("Duplicate Pico IP {} detected at output {} — resolve IP conflict first", ip, b_idx + 1)
                })),
            );
        }
    }

    if req.chains.len() > 256 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Too many chains (max 256)" })),
        );
    }

    // Validate unique chain names and valid channel indices before touching hardware
    let max_channels = cfg.outputs.len().saturating_mul(per_board);
    let mut seen_chain_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (ci, c) in req.chains.iter().enumerate() {
        let cname = c.name.trim();
        if !cname.is_empty() && !seen_chain_names.insert(cname.to_string()) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Duplicate chain name {:?} at index {}", cname, ci)
                })),
            );
        }
        for p in &c.pins {
            if p.ch >= max_channels {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": format!("Chain {:?} pin ch {} out of range (max {})", c.name, p.ch, max_channels)
                    })),
                );
            }
        }
    }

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

    let planned_total: usize = new_lens_per_board
        .iter()
        .map(|lens| lens.iter().map(|&l| l as usize).sum::<usize>())
        .fold(0usize, |a, b| a.saturating_add(b));
    if planned_total > TOTAL_LEDS {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": format!("Total chain LEDs {} exceeds TOTAL_LEDS ({})", planned_total, TOTAL_LEDS)
            })),
        );
    }

    // 2. Validate locked pins BEFORE touching any hardware or files (even when total == 0!)
    let chains_empty = req.chains.iter().all(|c| c.pins.is_empty());
    if chains_empty && cfg.segments.iter().any(|s| s.locked) {
        return (
            StatusCode::LOCKED,
            Json(json!({
                "ok": false,
                "locked": true,
                "error": "Cannot clear all chains while locked segment(s) exist — unlock them first"
            })),
        );
    }
    for b_idx in 0..cfg.outputs.len() {
        let (locked_pins, cur_lens) = locked_pins_for_pico(&cfg, &old_ledmap, b_idx);
        let new_lens = &new_lens_per_board[b_idx];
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

    // 3. Push pin_lengths to Picos that have pins assigned; roll back already-updated Picos on any failure
    let mut pushed_by_ip: Vec<(String, usize, usize, Vec<u16>, usize)> = Vec::new();
    let mut prev_hw_list: Vec<PicoHwSnapshot> = Vec::new();
    for b_idx in 0..cfg.outputs.len() {
        let lengths = new_lens_per_board[b_idx].clone();
        let total: u16 = lengths.iter().sum();
        if total == 0 {
            continue;
        }
        let ip = extract_ip(&cfg.outputs[b_idx].addr);
        if ip.is_empty() {
            rollback_picos(&prev_hw_list).await;
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "ok": false,
                    "error": format!("Pico {} has no IP configured — aborted without modifying ledmap", b_idx + 1)
                })),
            );
        }
        let prev_hw = PicoHwSnapshot::from_output(ip.clone(), &cfg.outputs[b_idx]);
        match push_pico_pin_lengths(&ip, &lengths).await {
            Ok((max_l, tot)) => {
                prev_hw_list.push(prev_hw);
                let active_pins = lengths.iter().filter(|&&l| l > 0).count();
                let out = &mut cfg.outputs[b_idx];
                out.pins = active_pins;
                out.leds_per_pin = max_l as usize;
                out.pin_lengths = lengths.clone();
                out.led_count = tot as usize;
                pushed_by_ip.push((ip, active_pins, max_l as usize, lengths, tot as usize));
            }
            Err(err) => {
                rollback_picos(&prev_hw_list).await;
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "ok": false,
                        "ip": ip,
                        "error": format!(
                            "Pico {} ({}) offline/rejected pin-lengths — rolled back prior Picos and aborted without modifying ledmap: {}",
                            b_idx + 1,
                            ip,
                            err
                        )
                    })),
                );
            }
        }
    }

    // 4-5. Commit atomically under cfg_write_lock, re-validating locks/TOTAL_LEDS/ledmap and rolling back Picos on failure
    let commit_res = (|| -> Result<(EngineConfig, LedMap, usize), (StatusCode, String)> {
        let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let old_cfg = (**st.config.load()).clone();
        let fresh_ledmap = st.ledmap.load();
        let mut fresh = old_cfg.clone();

        // Ensure no duplicate non-empty IPs appeared in fresh.outputs
        let mut fresh_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (b_idx, out) in fresh.outputs.iter().enumerate() {
            let ip = extract_ip(&out.addr);
            if !ip.is_empty() && !fresh_seen.insert(ip.clone()) {
                return Err((
                    StatusCode::CONFLICT,
                    format!("Duplicate Pico IP {} detected at output {} during commit", ip, b_idx + 1),
                ));
            }
        }

        // Merge only layout fields owned by post_chains (matched by IP) so concurrent edits survive
        for (uip, pins, lpp, lens, tot) in &pushed_by_ip {
            if let Some(target_out) = fresh.outputs.iter_mut().find(|o| extract_ip(&o.addr) == *uip) {
                target_out.pins = *pins;
                target_out.leds_per_pin = *lpp;
                target_out.pin_lengths = lens.clone();
                target_out.led_count = *tot;
            } else {
                return Err((
                    StatusCode::CONFLICT,
                    format!("Pico {} disappeared from output list during commit — please retry", uip),
                ));
            }
        }

        let fresh_total: usize = fresh.outputs.iter().fold(0usize, |a, o| a.saturating_add(o.led_count));
        if fresh_total > TOTAL_LEDS {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Total led_count {} exceeds TOTAL_LEDS ({})", fresh_total, TOTAL_LEDS),
            ));
        }

        // Re-validate locked pins against fresh.outputs and fresh_ledmap
        let mut fresh_lens_per_board: Vec<Vec<u16>> = (0..fresh.outputs.len())
            .map(|_| vec![0u16; per_board])
            .collect();
        for c in &req.chains {
            for p in &c.pins {
                let b_idx = p.ch / per_board;
                let pin_idx = p.ch % per_board;
                if let Some(lens) = fresh_lens_per_board.get_mut(b_idx) {
                    let skip = p.skip.min(50);
                    let cnt = p.cnt.clamp(1, 400 - skip);
                    let needed = (cnt + skip) as u16;
                    if needed > lens[pin_idx] {
                        lens[pin_idx] = needed;
                    }
                }
            }
        }
        if chains_empty && fresh.segments.iter().any(|s| s.locked) {
            return Err((
                StatusCode::LOCKED,
                "Cannot clear all chains while locked segment(s) exist — unlock them first".into(),
            ));
        }
        for b_idx in 0..fresh.outputs.len() {
            let f_ip = extract_ip(&fresh.outputs[b_idx].addr);
            let old_idx = old_cfg
                .outputs
                .iter()
                .position(|o| !f_ip.is_empty() && extract_ip(&o.addr) == f_ip)
                .unwrap_or(b_idx);
            let (locked_pins, cur_lens) = locked_pins_for_pico(&old_cfg, &fresh_ledmap, old_idx);
            let new_lens = &fresh_lens_per_board[b_idx];
            for lp in locked_pins {
                let old_l = cur_lens.get(lp).copied().unwrap_or(0);
                let new_l = new_lens.get(lp).copied().unwrap_or(0);
                if old_l != new_l {
                    return Err((
                        StatusCode::LOCKED,
                        format!("Cannot change locked pin ch {} on Pico {} ({} → {}) — unlock its chain first", lp, b_idx + 1, old_l, new_l),
                    ));
                }
            }
        }

        // Recompute layout directly from fresh.outputs so reordering/changes never corrupt ledmap
        let built = build_chains_layout(
            &req.chains,
            &req.chain_groups,
            &fresh.outputs,
            &fresh.segments,
            req.matrix_2d,
        );

        let mut new_ledmap = (**fresh_ledmap).clone();
        let mapped_len = built.map_arr.len();
        new_ledmap.map = built.map_arr;
        new_ledmap.clones = if built.any_clones { built.clones_arr } else { Vec::new() };
        new_ledmap.channel_lengths.clear();
        if let Some(m2d) = built.matrix_2d {
            new_ledmap.matrix_2d = m2d;
        }
        validate_ledmap(&new_ledmap, &fresh.outputs)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

        fresh.chains = req.chains.clone();
        fresh.chain_groups = req.chain_groups.clone();
        if built.new_segs.is_empty() {
            fresh.segments.clear();
        } else {
            let old_fresh_segs = fresh.segments.clone();
            fresh.segments = built
                .new_segs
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
        fresh.apply_auto_fps();

        save_atomic(Path::new("data/cfg.json"), &fresh)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to save cfg.json: {}", e)))?;
        if let Err(e) = save_atomic(Path::new("data/ledmap.json"), &new_ledmap) {
            if let Err(rb_err) = save_atomic(Path::new("data/cfg.json"), &old_cfg) {
                eprintln!("[ROLLBACK ERROR] Failed to restore data/cfg.json: {}", rb_err);
            }
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to save ledmap.json: {}", e),
            ));
        }

        st.ledmap.store(Arc::new(new_ledmap.clone()));
        st.config.store(Arc::new(fresh.clone()));
        Ok((fresh, new_ledmap, mapped_len))
    })();

    match commit_res {
        Ok((cfg, new_ledmap, mapped_len)) => (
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
                "mapped": mapped_len,
                "warnings": Vec::<String>::new()
            })),
        ),
        Err((status, error)) => {
            rollback_picos(&prev_hw_list).await;
            (
                status,
                Json(json!({
                    "ok": false,
                    "locked": status == StatusCode::LOCKED,
                    "error": error
                })),
            )
        }
    }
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
