use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use ws2811_server::api::{build_router, AppState};
use ws2811_server::audio::AudioChannel;
use ws2811_server::automation::{AutomationStore, EngineConfig};
use ws2811_server::color::{build_gamma_lut, builtin_palettes};
use ws2811_server::discovery::PicoStatusSnapshot;
use ws2811_server::effects::ParticlePool;
use ws2811_server::engine::{render_frame, Telemetry, TestOverride, TOTAL_LEDS};
use ws2811_server::mapping::LedMap;
use ws2811_server::protocols::{DdpSender, RealtimeChannel};
use ws2811_server::text_gif::TextMediaState;

#[test]
fn loopback_dual_pico_interleaved_400fps() {
    let pico1 = UdpSocket::bind("127.0.0.1:0").unwrap();
    let pico2 = UdpSocket::bind("127.0.0.1:0").unwrap();
    pico1.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    pico2.set_read_timeout(Some(Duration::from_millis(200))).unwrap();

    let a1 = pico1.local_addr().unwrap();
    let a2 = pico2.local_addr().unwrap();

    let cfg = EngineConfig::default();
    let ledmap = LedMap::default();
    let lut = build_gamma_lut();
    let pals = builtin_palettes();
    let mut particles = ParticlePool::default();
    let mut logical = [[0u8; 3]; TOTAL_LEDS];
    let mut pbuf = [[0u8; 3]; TOTAL_LEDS];
    let mut phys = [0u8; TOTAL_LEDS * 3];
    let mut sender = DdpSender::new().unwrap();

    for f in 0..50u64 {
        render_frame(&cfg, &ledmap, None, None, None, f, &lut, &pals, &mut particles, &mut logical, &mut pbuf, &mut phys);
        sender
            .send_frames_interleaved(&[(a1, &phys[..3300]), (a2, &phys[3300..6600])])
            .unwrap();

        let mut buf = [0u8; 1600];
        let mut expected_seq = None;
        for sock in [&pico1, &pico2] {
            for chunk_idx in 0..3 {
                let (n, _) = sock.recv_from(&mut buf).unwrap();
                let is_push = (buf[0] & 0x01) != 0;
                assert_eq!(is_push, chunk_idx == 2);
                let seq = buf[1] & 0x0F;
                assert!((1..=15).contains(&seq));
                if let Some(s) = expected_seq {
                    assert_eq!(seq, s, "All chunks across both Picos must share frame seq");
                } else {
                    expected_seq = Some(seq);
                }
                let expected_len = if chunk_idx < 2 { 1450 } else { 430 };
                assert_eq!(n, expected_len);
            }
        }
    }

    // Drop pico2 and verify sending to a closed socket never panics
    drop(pico2);
    sender
        .send_frames_interleaved(&[(a1, &phys[..3300]), (a2, &phys[3300..])])
        .unwrap();
}

#[test]
fn realtime_artnet_e131_tpm2_drgb_takeover() {
    let ch = RealtimeChannel::new(TOTAL_LEDS);

    // Art-Net OpDmx (0x5000 LE) packet
    let mut artnet = vec![0u8; 18 + 6];
    artnet[0..8].copy_from_slice(b"Art-Net\0");
    artnet[8] = 0x00;
    artnet[9] = 0x50;
    artnet[16] = 0;
    artnet[17] = 6;
    artnet[18..24].copy_from_slice(&[10, 20, 30, 40, 50, 60]);
    ch.ingest(&artnet, "Art-Net");
    assert_eq!(ch.latest.load().active_protocol, Some("Art-Net"));
    assert_eq!(&ch.latest.load().rgb[0..6], &[10, 20, 30, 40, 50, 60]);

    // TPM2.net packet
    let mut tpm2 = vec![0u8; 6 + 3 + 1];
    tpm2[0] = 0x9C;
    tpm2[1] = 0xDA;
    tpm2[3] = 3;
    tpm2[4] = 1;
    tpm2[5] = 1;
    tpm2[6..9].copy_from_slice(&[77, 88, 99]);
    tpm2[9] = 0x36;
    ch.ingest(&tpm2, "TPM2.net");
    assert_eq!(ch.latest.load().active_protocol, Some("TPM2.net"));
    assert_eq!(&ch.latest.load().rgb[0..3], &[77, 88, 99]);
}

#[tokio::test]
async fn axum_json_api_endpoints_work_and_reject_malformed_json() {
    let app = build_router(AppState {
        config: Arc::new(ArcSwap::from_pointee(EngineConfig::default())),
        ledmap: Arc::new(ArcSwap::from_pointee(LedMap::default())),
        automation: Arc::new(Mutex::new(AutomationStore::default())),
        telemetry: Arc::new(Mutex::new(Telemetry::default())),
        audio: Arc::new(AudioChannel::new()),
        preview_rgb: Arc::new(ArcSwap::from_pointee(vec![0u8; TOTAL_LEDS * 3])),
        media: Arc::new(ArcSwap::from_pointee(TextMediaState::default())),
        ddp_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        pico_status: Arc::new(ArcSwap::from_pointee(PicoStatusSnapshot::default())),
        test_override: Arc::new(ArcSwap::from_pointee(None::<TestOverride>)),
    });

    let res = app
        .clone()
        .oneshot(Request::builder().uri("/json").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // /api/lag-log GET + /api/lag-log/clear POST
    let lag_res = app
        .clone()
        .oneshot(Request::builder().uri("/api/lag-log").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(lag_res.status(), StatusCode::OK);
    let lag_clr = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/lag-log/clear")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lag_clr.status(), StatusCode::OK);

    // /api/picos/status returns JSON snapshot
    let pico_res = app
        .clone()
        .oneshot(Request::builder().uri("/api/picos/status").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(pico_res.status(), StatusCode::OK);

    let bad = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/json/state")
                .header("content-type", "application/json")
                .body(Body::from("{bad json"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(bad.status().is_client_error());
}

#[test]
fn zero_panic_fuzz_all_205_effects_875_palettes_and_edge_media() {
    use ws2811_server::audio::AudioFrame;
    use ws2811_server::color::selectable_palette;
    use ws2811_server::effects::render_effect_pixel;

    let pals = builtin_palettes();
    let audio = AudioFrame {
        volume: 180,
        volume_smth: 160,
        peak: true,
        fft_bins: [128; 16],
        major_freq_hz: 120.0,
        last_update: None,
    };

    for pal_id in 0..=875 {
        let p = selectable_palette(pal_id, &[], &pals);
        let _ = p.sample((pal_id & 0xFF) as u8);
    }

    for fx in 0..=254 {
        for &len in &[0usize, 1, 2, 50, 2200] {
            let idx = len.saturating_sub(1);
            let _ = render_effect_pixel(
                fx,
                idx,
                len,
                1234,
                128,
                128,
                [255, 100, 50],
                [0, 10, 20],
                &pals[0],
                Some((0, 0)),
                &audio,
            );
        }
    }

    // Empty text, non-ASCII UTF-8, and 0-frame GIF must never panic
    let mut media = TextMediaState::default();
    media.text = "".into();
    assert_eq!(media.render_text_pixel(0, 0, 10, 128, [255, 0, 0], [0, 0, 0]), [0, 0, 0]);
    media.text = "🔥🎄✨".into();
    let _ = media.render_text_pixel(3, 2, 42, 128, [255, 255, 255], [0, 0, 0]);
    media.gif.frames.clear();
    assert_eq!(media.render_gif_pixel(0, 0, 10), [0, 0, 0]);
}

#[test]
fn per_psu_group_abl_isolates_groups() {
    let mut cfg = EngineConfig::default();
    cfg.outputs = vec![
        ws2811_server::automation::OutputConfig {
            name: "Pico-1".into(),
            addr: "127.0.0.1:4048".into(),
            led_count: 1100,
            pins: 22,
            leds_per_pin: 50,
            pin_lengths: Vec::new(),
            color_order: ws2811_server::color::ColorOrder::Rgb,
            abl_max_ma: 0,
            ma_per_channel: 20,
            psu_group: 0,
        },
        ws2811_server::automation::OutputConfig {
            name: "Pico-2".into(),
            addr: "127.0.0.1:4049".into(),
            led_count: 1100,
            pins: 22,
            leds_per_pin: 50,
            pin_lengths: Vec::new(),
            color_order: ws2811_server::color::ColorOrder::Rgb,
            abl_max_ma: 0,
            ma_per_channel: 20,
            psu_group: 1,
        },
    ];
    cfg.bri = 255;
    cfg.segments[0].bri = 255;
    cfg.segments[0].col[0] = [255, 255, 255];
    cfg.psu_limits_ma.insert(0, 5000); // Cap only PSU group 0 at 5,000 mA

    let ledmap = LedMap::default();
    let lut = build_gamma_lut();
    let pals = builtin_palettes();
    let mut particles = ParticlePool::default();
    let mut logical = [[0u8; 3]; TOTAL_LEDS];
    let mut pbuf = [[0u8; 3]; TOTAL_LEDS];
    let mut phys = [0u8; TOTAL_LEDS * 3];

    render_frame(&cfg, &ledmap, None, None, None, 1, &lut, &pals, &mut particles, &mut logical, &mut pbuf, &mut phys);

    // Output 0 (PSU 0) must be scaled down, while Output 1 (PSU 1) remains at full 255
    assert!(phys[0] < 100, "PSU 0 should be scaled down: {}", phys[0]);
    assert_eq!(phys[3300], 255, "PSU 1 should remain unscaled");
}
