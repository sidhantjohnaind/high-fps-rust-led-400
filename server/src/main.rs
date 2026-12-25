use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;

use ws2811_server::api::{build_router, AppState};
use ws2811_server::audio::{spawn_audio_listener, AudioChannel};
use ws2811_server::automation::{
    apply_global_preset, load_or_default, AutomationRuntime, AutomationStore, EngineConfig,
};
use ws2811_server::discovery::{spawn_pico_monitor, PicoStatusSnapshot};
use ws2811_server::engine::{run_render_loop, Telemetry, TestOverride, TOTAL_LEDS};
use ws2811_server::integrations::{publish_ha_discovery_mqtt, spawn_hyperion_listener};
use ws2811_server::mapping::LedMap;
use ws2811_server::protocols::{spawn_realtime_listeners, RealtimeChannel};
use ws2811_server::text_gif::TextMediaState;

#[tokio::main]
async fn main() {
    let mut initial_cfg = load_or_default::<EngineConfig>(Path::new("data/cfg.json"));
    let initial_auto = load_or_default::<AutomationStore>(Path::new("data/presets.json"));
    if (1..=250).contains(&initial_cfg.boot_preset) {
        if let Some(preset) = initial_auto.presets.get(&initial_cfg.boot_preset) {
            initial_cfg.on = true;
            apply_global_preset(&mut initial_cfg, &initial_auto, preset);
            initial_cfg.apply_auto_fps();
        }
    }
    let config_store = Arc::new(ArcSwap::from_pointee(initial_cfg));
    let ledmap_store = Arc::new(ArcSwap::from_pointee(load_or_default::<LedMap>(
        Path::new("data/ledmap.json"),
    )));
    let automation_store = Arc::new(Mutex::new(initial_auto));
    let rt_chan = Arc::new(RealtimeChannel::new(TOTAL_LEDS));
    let audio_chan = Arc::new(AudioChannel::new());
    let telemetry = Arc::new(Mutex::new(Telemetry::default()));
    let preview_rgb = Arc::new(ArcSwap::from_pointee(vec![0u8; TOTAL_LEDS * 3]));
    let ddp_enabled = Arc::new(std::sync::atomic::AtomicBool::new(
        std::env::var("WS2811_STANDBY").ok().as_deref() != Some("1"),
    ));
    let media_store = Arc::new(ArcSwap::from_pointee(load_or_default::<TextMediaState>(
        Path::new("data/media.json"),
    )));
    let pico_status = Arc::new(ArcSwap::from_pointee(PicoStatusSnapshot::default()));
    let test_override = Arc::new(ArcSwap::from_pointee(None::<TestOverride>));

    spawn_realtime_listeners(Arc::clone(&rt_chan));
    spawn_hyperion_listener(Arc::clone(&rt_chan));
    spawn_audio_listener(Arc::clone(&audio_chan));
    spawn_pico_monitor(Arc::clone(&config_store), Arc::clone(&pico_status));

    {
        let cfg = config_store.load();
        if let Some(ref broker) = cfg.mqtt_broker {
            let _ = publish_ha_discovery_mqtt(broker, &cfg.mqtt_topic);
        }
    }

    {
        let auto_cfg = Arc::clone(&config_store);
        let auto_store = Arc::clone(&automation_store);
        tokio::spawn(async move {
            let mut rt = AutomationRuntime::default();
            let mut interval = tokio::time::interval(Duration::from_millis(100));
            loop {
                interval.tick().await;
                let secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let hour = ((secs / 3600) % 24) as u8;
                let minute = ((secs / 60) % 60) as u8;
                {
                    let _guard = ws2811_server::automation::cfg_write_lock()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut cfg = (**auto_cfg.load()).clone();
                    let changed = if let Ok(st) = auto_store.lock() {
                        rt.tick(100, &mut cfg, &st, hour, minute)
                    } else {
                        false
                    };
                    if changed {
                        cfg.apply_auto_fps();
                        auto_cfg.store(Arc::new(cfg));
                    }
                }
            }
        });
    }

    let render_cfg = Arc::clone(&config_store);
    let render_map = Arc::clone(&ledmap_store);
    let render_rt = Arc::clone(&rt_chan);
    let render_aud = Arc::clone(&audio_chan);
    let render_med = Arc::clone(&media_store);
    let render_tel = Arc::clone(&telemetry);
    let render_prev = Arc::clone(&preview_rgb);
    let render_ddp = Arc::clone(&ddp_enabled);
    let render_test = Arc::clone(&test_override);
    let render_ps = Arc::clone(&pico_status);

    std::thread::Builder::new()
        .name("ws2811-render-400hz".to_string())
        .spawn(move || {
            run_render_loop(
                render_cfg,
                render_map,
                render_rt,
                render_aud,
                render_med,
                render_tel,
                render_prev,
                render_ddp,
                render_test,
                render_ps,
            )
        })
        .expect("Failed to spawn 400 Hz render thread");

    let app = build_router(AppState {
        config: config_store,
        ledmap: ledmap_store,
        automation: automation_store,
        telemetry,
        audio: audio_chan,
        preview_rgb,
        media: media_store,
        ddp_enabled,
        pico_status,
        test_override,
    });

    let port: u16 = std::env::var("WS2811_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let bind_addr = format!("0.0.0.0:{}", port);

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Failed to bind control plane");

    println!("HFRL400 (High FPS Rust LED 400) listening on http://{}", bind_addr);
    axum::serve(listener, app).await.unwrap();
}
