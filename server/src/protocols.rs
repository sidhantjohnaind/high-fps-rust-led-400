use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;

pub const DDP_PORT: u16 = 4048;
pub const E131_PORT: u16 = 5568;
pub const ARTNET_PORT: u16 = 6454;
pub const TPM2_NET_PORT: u16 = 65506;
pub const UDP_RGB_PORT: u16 = 21324;

pub const DDP_HEADER_LEN: usize = 10;
pub const DDP_MAX_DATA_LEN: usize = 1440;
const DDP_FLAG_VER1: u8 = 0x40;
const DDP_FLAG_PUSH: u8 = 0x01;
const DDP_TYPE_RGB: u8 = 0x01;

pub struct DdpSender {
    socket: UdpSocket,
    pkt_buf: [u8; DDP_HEADER_LEN + DDP_MAX_DATA_LEN],
    final_chunks: Vec<(usize, usize, usize)>,
    seq: u8,
}

impl DdpSender {
    pub fn new() -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            pkt_buf: [0u8; DDP_HEADER_LEN + DDP_MAX_DATA_LEN],
            final_chunks: Vec::with_capacity(8),
            seq: 0,
        })
    }

    /// Formats and sends an RGB frame in <=1440-byte MTU-safe DDP v1 chunks,
    /// setting `DDP_FLAG_PUSH` (`0x01`) ONLY on the final packet.
    pub fn send_frame(&mut self, target: SocketAddr, rgb: &[u8]) -> std::io::Result<()> {
        let total = rgb.len();
        let mut offset = 0usize;
        // One 4-bit frame sequence (1..=15) shared across all chunks of this frame
        self.seq = (self.seq % 15) + 1;
        let frame_seq = self.seq;

        while offset < total {
            let chunk_len = (total - offset).min(DDP_MAX_DATA_LEN);
            let is_last = offset + chunk_len >= total;

            let flags = DDP_FLAG_VER1 | if is_last { DDP_FLAG_PUSH } else { 0 };

            self.pkt_buf[0] = flags;
            self.pkt_buf[1] = frame_seq;
            self.pkt_buf[2] = DDP_TYPE_RGB;
            self.pkt_buf[3] = 0x01;

            let off_u32 = offset as u32;
            self.pkt_buf[4..8].copy_from_slice(&off_u32.to_be_bytes());
            self.pkt_buf[8..10].copy_from_slice(&(chunk_len as u16).to_be_bytes());

            self.pkt_buf[DDP_HEADER_LEN..DDP_HEADER_LEN + chunk_len]
                .copy_from_slice(&rgb[offset..offset + chunk_len]);

            let _ = self
                .socket
                .send_to(&self.pkt_buf[..DDP_HEADER_LEN + chunk_len], target);

            offset += chunk_len;
        }

        Ok(())
    }

    /// Interleaves non-PUSH chunks across multiple Picos first, then fires all
    /// final `PUSH=1` packets back-to-back so multi-Pico latches stay within ~50 us.
    pub fn send_frames_interleaved(&mut self, targets: &[(SocketAddr, &[u8])]) -> std::io::Result<()> {
        if targets.is_empty() {
            return Ok(());
        }
        // One 4-bit frame sequence (1..=15) shared across all chunks & Picos of this frame
        self.seq = (self.seq % 15) + 1;
        let frame_seq = self.seq;

        // Phase 1: send all non-final chunks; store (target_idx, offset, chunk_len)
        // in a reusable Vec so empty slices can never desync Phase 2 target pairing.
        self.final_chunks.clear();
        for (t_idx, &(addr, rgb)) in targets.iter().enumerate() {
            let total = rgb.len();
            let mut offset = 0usize;
            while offset < total {
                let chunk_len = (total - offset).min(DDP_MAX_DATA_LEN);
                if offset + chunk_len >= total {
                    self.final_chunks.push((t_idx, offset, chunk_len));
                    break;
                }
                self.pkt_buf[0] = DDP_FLAG_VER1;
                self.pkt_buf[1] = frame_seq;
                self.pkt_buf[2] = DDP_TYPE_RGB;
                self.pkt_buf[3] = 0x01;
                self.pkt_buf[4..8].copy_from_slice(&(offset as u32).to_be_bytes());
                self.pkt_buf[8..10].copy_from_slice(&(chunk_len as u16).to_be_bytes());
                self.pkt_buf[DDP_HEADER_LEN..DDP_HEADER_LEN + chunk_len]
                    .copy_from_slice(&rgb[offset..offset + chunk_len]);
                let _ = self.socket.send_to(&self.pkt_buf[..DDP_HEADER_LEN + chunk_len], addr);
                offset += chunk_len;
            }
        }
        // Phase 2: fire all PUSH=1 packets back-to-back using exact target_idx
        for &(t_idx, offset, chunk_len) in &self.final_chunks {
            let (addr, rgb) = targets[t_idx];
            self.pkt_buf[0] = DDP_FLAG_VER1 | DDP_FLAG_PUSH;
            self.pkt_buf[1] = frame_seq;
            self.pkt_buf[2] = DDP_TYPE_RGB;
            self.pkt_buf[3] = 0x01;
            self.pkt_buf[4..8].copy_from_slice(&(offset as u32).to_be_bytes());
            self.pkt_buf[8..10].copy_from_slice(&(chunk_len as u16).to_be_bytes());
            self.pkt_buf[DDP_HEADER_LEN..DDP_HEADER_LEN + chunk_len]
                .copy_from_slice(&rgb[offset..offset + chunk_len]);
            let _ = self.socket.send_to(&self.pkt_buf[..DDP_HEADER_LEN + chunk_len], addr);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct RealtimeSnapshot {
    pub rgb: Vec<u8>,
    pub last_packet: Option<Instant>,
    pub timeout: Duration,
    pub active_protocol: Option<&'static str>,
    pub tpm2_offset: usize,
}

impl RealtimeSnapshot {
    pub fn new(total_leds: usize) -> Self {
        Self {
            rgb: vec![0u8; total_leds * 3],
            last_packet: None,
            timeout: Duration::from_secs(2),
            active_protocol: None,
            tpm2_offset: 0,
        }
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.last_packet
            .map(|t| t.elapsed() < self.timeout)
            .unwrap_or(false)
    }
}

/// Lock-free reader / mutex-serialized writer for realtime UDP protocols.
pub struct RealtimeChannel {
    pub latest: ArcSwap<RealtimeSnapshot>,
    staging: Mutex<(RealtimeSnapshot, Option<Instant>)>,
}

impl RealtimeChannel {
    pub fn new(total_leds: usize) -> Self {
        let snap = RealtimeSnapshot::new(total_leds);
        Self {
            latest: ArcSwap::from_pointee(snap.clone()),
            staging: Mutex::new((snap, None)),
        }
    }

    pub fn ingest(&self, pkt: &[u8], proto: &'static str) {
        if let Ok(mut guard) = self.staging.lock() {
            let (st, last_pub) = &mut *guard;
            let was_active = st.is_active();
            if parse_realtime_packet(pkt, st, proto) {
                // Only clone & publish the 48 KB snapshot on PUSH/final chunks, initial takeover,
                // or at most every 4 ms for chunked multi-universe protocols (Art-Net/E1.31).
                let is_immediate = match proto {
                    "DDP" => pkt.first().map(|&f| (f & DDP_FLAG_PUSH) != 0).unwrap_or(false),
                    "TPM2.net" => pkt.len() > 6 && (pkt[5] <= 1 || pkt[4] >= pkt[5]),
                    "UDP-RGB" => true,
                    _ => false,
                };
                let elapsed_ok = last_pub
                    .map(|t| t.elapsed() >= Duration::from_millis(4))
                    .unwrap_or(true);
                if is_immediate || !was_active || elapsed_ok {
                    self.latest.store(Arc::new(st.clone()));
                    *last_pub = Some(Instant::now());
                }
            }
        }
    }
}

/// Parse incoming DDP / Art-Net / E1.31 / TPM2.net / UDP RGB packet into `RealtimeSnapshot`.
pub fn parse_realtime_packet(
    pkt: &[u8],
    rt: &mut RealtimeSnapshot,
    proto: &'static str,
) -> bool {
    if pkt.is_empty() {
        return false;
    }
    match proto {
        "DDP" if pkt.len() >= DDP_HEADER_LEN => {
            let offset = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]) as usize;
            let len = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
            if offset < rt.rgb.len() && DDP_HEADER_LEN + len <= pkt.len() {
                let copy = len.min(rt.rgb.len() - offset);
                rt.rgb[offset..offset + copy]
                    .copy_from_slice(&pkt[DDP_HEADER_LEN..DDP_HEADER_LEN + copy]);
                rt.last_packet = Some(Instant::now());
                rt.active_protocol = Some("DDP");
                return true;
            }
        }
        "Art-Net" if pkt.len() > 18 && &pkt[0..8] == b"Art-Net\0" && pkt[8] == 0x00 && pkt[9] == 0x50 => {
            let universe = u16::from_le_bytes([pkt[14], pkt[15]]) as usize;
            let len = (u16::from_be_bytes([pkt[16], pkt[17]]) as usize).min(510);
            let offset = universe * 510;
            if offset < rt.rgb.len() && 18 + len <= pkt.len() {
                let copy = len.min(rt.rgb.len() - offset);
                rt.rgb[offset..offset + copy].copy_from_slice(&pkt[18..18 + copy]);
                rt.last_packet = Some(Instant::now());
                rt.active_protocol = Some("Art-Net");
                return true;
            }
        }
        "E1.31" if pkt.len() > 126 && &pkt[4..16] == b"ASC-E1.17\0\0\0" && pkt[125] == 0x00 => {
            let raw_u = u16::from_be_bytes([pkt[113], pkt[114]]);
            if raw_u == 0 {
                return false;
            }
            let universe = (raw_u - 1) as usize;
            let dmx_len = ((u16::from_be_bytes([pkt[123], pkt[124]]) & 0x0FFF)
                .saturating_sub(1) as usize)
                .min(510);
            let offset = universe * 510;
            if offset < rt.rgb.len() && 126 + dmx_len <= pkt.len() {
                let copy = dmx_len.min(rt.rgb.len() - offset);
                rt.rgb[offset..offset + copy].copy_from_slice(&pkt[126..126 + copy]);
                rt.last_packet = Some(Instant::now());
                rt.active_protocol = Some("E1.31");
                return true;
            }
        }
        "TPM2.net" if pkt.len() > 6 && pkt[0] == 0x9C && pkt[1] == 0xDA => {
            let len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
            let pkt_num = pkt[4];
            let pkt_total = pkt[5];
            if 6 + len <= pkt.len() {
                let start = if pkt_total <= 1 || pkt_num <= 1 {
                    0
                } else {
                    rt.tpm2_offset
                };
                if start < rt.rgb.len() {
                    let copy = len.min(rt.rgb.len() - start);
                    rt.rgb[start..start + copy].copy_from_slice(&pkt[6..6 + copy]);
                    rt.tpm2_offset = if pkt_total <= 1 || pkt_num >= pkt_total {
                        0
                    } else {
                        start + copy
                    };
                    rt.last_packet = Some(Instant::now());
                    rt.active_protocol = Some("TPM2.net");
                    return true;
                }
            }
        }
        "UDP-RGB" if pkt.len() >= 2 => match pkt[0] {
            0 => {
                // Multi-Node Sync notifier packet (multiplexed on port 21324)
            }
            2 => {
                let copy = (pkt.len() - 2).min(rt.rgb.len());
                rt.rgb[..copy].copy_from_slice(&pkt[2..2 + copy]);
                rt.last_packet = Some(Instant::now());
                rt.active_protocol = Some("UDP-DRGB");
                return true;
            }
            4 if pkt.len() >= 4 => {
                let start = u16::from_be_bytes([pkt[2], pkt[3]]) as usize * 3;
                if start < rt.rgb.len() {
                    let copy = (pkt.len() - 4).min(rt.rgb.len() - start);
                    rt.rgb[start..start + copy].copy_from_slice(&pkt[4..4 + copy]);
                    rt.last_packet = Some(Instant::now());
                    rt.active_protocol = Some("UDP-DNRGB");
                    return true;
                }
            }
            _ => {}
        },
        _ => {}
    }
    false
}

pub fn spawn_realtime_listeners(rt_chan: Arc<RealtimeChannel>) {
    let ports: &[(&'static str, u16)] = &[
        ("UDP-RGB", UDP_RGB_PORT),
        ("Art-Net", ARTNET_PORT),
        ("E1.31", E131_PORT),
        ("TPM2.net", TPM2_NET_PORT),
    ];

    for &(proto, port) in ports {
        let rt_clone = Arc::clone(&rt_chan);
        std::thread::Builder::new()
            .name(format!("rt-{}", proto))
            .spawn(move || {
                let Ok(sock) = UdpSocket::bind(("0.0.0.0", port)) else {
                    return;
                };
                let mut buf = [0u8; 2048];
                while let Ok((len, _)) = sock.recv_from(&mut buf) {
                    rt_clone.ingest(&buf[..len], proto);
                }
            })
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddp_mtu_chunking_3300_bytes_sets_push_only_on_last() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let addr = rx.local_addr().unwrap();

        let mut sender = DdpSender::new().unwrap();
        let frame = vec![0x7Fu8; 3300];
        sender.send_frame(addr, &frame).unwrap();

        let mut pkts = Vec::new();
        let mut buf = [0u8; 1600];
        for _ in 0..3 {
            let (n, _) = rx.recv_from(&mut buf).unwrap();
            pkts.push(buf[..n].to_vec());
        }

        assert_eq!(pkts.len(), 3);

        // Packet 1: offset=0, len=1440, PUSH=0
        assert_eq!(pkts[0][0] & DDP_FLAG_PUSH, 0);
        assert_eq!(u32::from_be_bytes([pkts[0][4], pkts[0][5], pkts[0][6], pkts[0][7]]), 0);
        assert_eq!(u16::from_be_bytes([pkts[0][8], pkts[0][9]]), 1440);
        assert_eq!(pkts[0].len(), DDP_HEADER_LEN + 1440);

        // Packet 2: offset=1440, len=1440, PUSH=0
        assert_eq!(pkts[1][0] & DDP_FLAG_PUSH, 0);
        assert_eq!(u32::from_be_bytes([pkts[1][4], pkts[1][5], pkts[1][6], pkts[1][7]]), 1440);
        assert_eq!(u16::from_be_bytes([pkts[1][8], pkts[1][9]]), 1440);
        assert_eq!(pkts[1].len(), DDP_HEADER_LEN + 1440);

        // Packet 3: offset=2880, len=420, PUSH=1
        assert_eq!(pkts[2][0] & DDP_FLAG_PUSH, DDP_FLAG_PUSH);
        assert_eq!(u32::from_be_bytes([pkts[2][4], pkts[2][5], pkts[2][6], pkts[2][7]]), 2880);
        assert_eq!(u16::from_be_bytes([pkts[2][8], pkts[2][9]]), 420);
        assert_eq!(pkts[2].len(), DDP_HEADER_LEN + 420);
    }

    #[test]
    fn realtime_channel_lockfree_read() {
        let ch = RealtimeChannel::new(10);
        assert!(!ch.latest.load().is_active());
        let pkt = [2u8, 0, 255, 128, 64]; // DRGB
        ch.ingest(&pkt, "UDP-RGB");
        let snap = ch.latest.load();
        assert!(snap.is_active());
        assert_eq!(snap.active_protocol, Some("UDP-DRGB"));
        assert_eq!(&snap.rgb[0..3], &[255, 128, 64]);
    }
}
