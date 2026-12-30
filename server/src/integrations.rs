use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;

use crate::automation::EngineConfig;
use crate::effects::EFFECT_NAMES;
use crate::protocols::RealtimeChannel;

/// Legacy Hyperion/raw-RGB UDP port kept at 19444 for backwards compatibility.
/// Note: Hyperion's native flatbuffers/protobuf TCP ports are 19444/19445 and raw UDP
/// streaming often uses 19446; update this only if your sender targets 19446.
pub const HYPERION_UDP_PORT: u16 = 19444;
pub const UDP_SYNC_PORT: u16 = 21324;

/// Publishes Home Assistant MQTT discovery config if `cfg.mqtt_broker` is configured.
/// Note: This is a minimal unauthenticated, plaintext MQTT 3.1.1 discovery publisher
/// (no username/password, no TLS, and no inbound `command_topic` subscriber yet).
pub fn publish_ha_discovery_mqtt(broker: &str, topic: &str) -> std::io::Result<()> {
    eprintln!(
        "[MQTT] Note: publish_ha_discovery_mqtt is discovery-only (no auth/TLS and no /set command subscriber)"
    );
    let addr = broker
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Empty broker address"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    // Minimal MQTT 3.1.1 CONNECT packet (ClientId = "hfrl400")
    let client_id = b"hfrl400";
    let mut connect = vec![
        0x10,
        (12 + client_id.len()) as u8,
        0x00,
        0x04,
        b'M',
        b'Q',
        b'T',
        b'T',
        0x04,
        0x02,
        0x00,
        0x3C,
        0x00,
        client_id.len() as u8,
    ];
    connect.extend_from_slice(client_id);
    stream.write_all(&connect)?;
    let mut connack = [0u8; 4];
    stream.read_exact(&mut connack)?;
    if connack[0] != 0x20 || connack[1] != 0x02 || connack[3] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "MQTT broker rejected CONNECT",
        ));
    }

    let clean_topic = sanitize_mqtt_topic(topic);
    if clean_topic.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "MQTT topic is empty after sanitization",
        ));
    }
    let disc_topic = format!("homeassistant/light/{}/config", clean_topic.replace('/', "_"));
    if disc_topic.len() > u16::MAX as usize {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "MQTT discovery topic exceeds maximum length (65535 bytes)",
        ));
    }
    let payload = serde_json::json!({
        "name": "HFRL400",
        "schema": "json",
        "state_topic": format!("{}/state", clean_topic),
        "command_topic": format!("{}/set", clean_topic),
        "brightness": true,
        "rgb": true,
        "effect": true,
        "effect_list": &EFFECT_NAMES,
    })
    .to_string();

    let rem_len = 2 + disc_topic.len() + payload.len();
    let mut pub_pkt = Vec::with_capacity(4 + rem_len);
    pub_pkt.push(0x31); // PUBLISH QoS 0, retain=1
    let mut x = rem_len;
    loop {
        let mut b = (x % 128) as u8;
        x /= 128;
        if x > 0 {
            b |= 0x80;
        }
        pub_pkt.push(b);
        if x == 0 {
            break;
        }
    }
    pub_pkt.extend_from_slice(&(disc_topic.len() as u16).to_be_bytes());
    pub_pkt.extend_from_slice(disc_topic.as_bytes());
    pub_pkt.extend_from_slice(payload.as_bytes());
    stream.write_all(&pub_pkt)?;
    let _ = stream.write_all(&[0xE0, 0x00]); // MQTT DISCONNECT
    Ok(())
}

/// Spawns Hyperion UDP realtime listener (port 19444) feeding `RealtimeChannel`.
pub fn spawn_hyperion_listener(rt_chan: Arc<RealtimeChannel>) {
    if let Err(e) = std::thread::Builder::new()
        .name("rt-hyperion".into())
        .spawn(move || {
            let sock = match UdpSocket::bind(("0.0.0.0", HYPERION_UDP_PORT)) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!(
                        "[HYPERION] Failed to bind UDP port {}: {}",
                        HYPERION_UDP_PORT, e
                    );
                    return;
                }
            };
            let max_rgb = crate::engine::TOTAL_LEDS * 3;
            let mut buf = vec![0u8; 65535];
            let mut pkt = vec![0u8; max_rgb + 2];
            pkt[0] = 2;
            pkt[1] = 1;
            while let Ok((len, _)) = sock.recv_from(&mut buf) {
                let usable = (len - (len % 3)).min(max_rgb);
                if usable >= 3 {
                    // Raw RGB stream mapped via DRGB framing (reused heap buffer)
                    pkt[2..2 + usable].copy_from_slice(&buf[..usable]);
                    rt_chan.ingest(&pkt[..2 + usable], "UDP-RGB");
                }
            }
        })
    {
        eprintln!("[HYPERION] Failed to spawn listener thread: {}", e);
    }
}

pub fn sanitize_mqtt_topic(topic: &str) -> String {
    topic
        .chars()
        .filter(|&c| c != '+' && c != '#' && c != '\0')
        .collect::<String>()
        .trim_matches('/')
        .to_string()
}

/// Broadcasts Multi-Node UDP sync packet when `cfg.sync_send` is enabled.
pub fn broadcast_udp_sync(cfg: &ArcSwap<EngineConfig>) {
    let c = cfg.load();
    if !c.sync_send {
        return;
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_broadcast(true);
        let mut pkt = [0u8; 32];
        pkt[0] = 0; // UDP sync v1
        pkt[1] = 1;
        pkt[2] = if c.on { c.bri } else { 0 };
        if let Some(seg) = c.segments.first() {
            pkt[3] = seg.col[0][0];
            pkt[4] = seg.col[0][1];
            pkt[5] = seg.col[0][2];
            pkt[8] = seg.fx.min(255) as u8;
            pkt[9] = seg.sx;
            pkt[10] = seg.ix;
            if seg.pal > 255 {
                eprintln!(
                    "[UDP SYNC] segment palette {} truncated to 255 in legacy byte 19; full 16-bit ID stored in bytes 26..28",
                    seg.pal
                );
            }
            pkt[19] = seg.pal.min(255) as u8;
            // Store extended 16-bit effect ID (>255) in reserved bytes 24..26
            let fx_ext = (seg.fx.min(u16::MAX as usize) as u16).to_le_bytes();
            pkt[24] = fx_ext[0];
            pkt[25] = fx_ext[1];
            // Store extended 16-bit palette ID (>255) in reserved bytes 26..28
            let pal_ext = (seg.pal.min(u16::MAX as usize) as u16).to_le_bytes();
            pkt[26] = pal_ext[0];
            pkt[27] = pal_ext[1];
        }
        let _ = sock.send_to(&pkt, ("255.255.255.255", UDP_SYNC_PORT));
    }
}
