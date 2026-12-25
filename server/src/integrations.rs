use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;

use crate::automation::EngineConfig;
use crate::effects::EFFECT_NAMES;
use crate::protocols::RealtimeChannel;

pub const HYPERION_UDP_PORT: u16 = 19444;
pub const UDP_SYNC_PORT: u16 = 21324;

/// Publishes Home Assistant MQTT discovery config if `cfg.mqtt_broker` is configured.
pub fn publish_ha_discovery_mqtt(broker: &str, topic: &str) -> std::io::Result<()> {
    let addr = broker
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Empty broker address"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    // Minimal MQTT 3.1.1 CONNECT packet (ClientId = "ws2811_400fps")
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
    let n = stream.read(&mut connack)?;
    if n < 4 || connack[0] != 0x20 || connack[3] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "MQTT broker rejected CONNECT",
        ));
    }

    let disc_topic = format!("homeassistant/light/{}/config", topic.replace('/', "_"));
    let payload = serde_json::json!({
        "name": "HFRL400",
        "schema": "json",
        "state_topic": format!("{}/state", topic),
        "command_topic": format!("{}/set", topic),
        "brightness": true,
        "rgb": true,
        "effect": true,
        "effect_list": &EFFECT_NAMES,
    })
    .to_string();

    let rem_len = 2 + disc_topic.len() + payload.len();
    let mut pub_pkt = Vec::with_capacity(4 + rem_len);
    pub_pkt.push(0x30);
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
    std::thread::Builder::new()
        .name("rt-hyperion".into())
        .spawn(move || {
            let Ok(sock) = UdpSocket::bind(("0.0.0.0", HYPERION_UDP_PORT)) else {
                return;
            };
            let mut buf = [0u8; 2048];
            let mut pkt = [0u8; 2050];
            pkt[0] = 2;
            pkt[1] = 1;
            while let Ok((len, _)) = sock.recv_from(&mut buf) {
                if len >= 3 {
                    // Raw RGB stream mapped via DRGB framing (reused stack buffer)
                    pkt[2..2 + len].copy_from_slice(&buf[..len]);
                    rt_chan.ingest(&pkt[..2 + len], "UDP-RGB");
                }
            }
        })
        .ok();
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
            pkt[19] = seg.pal.min(255) as u8;
            // Store extended 16-bit effect ID (>255) in reserved bytes 24..26
            let fx_ext = (seg.fx.min(u16::MAX as usize) as u16).to_le_bytes();
            pkt[24] = fx_ext[0];
            pkt[25] = fx_ext[1];
        }
        let _ = sock.send_to(&pkt, ("255.255.255.255", UDP_SYNC_PORT));
    }
}
