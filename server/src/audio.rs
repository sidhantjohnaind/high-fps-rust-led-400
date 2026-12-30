use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};

pub const AUDIO_SYNC_PORT: u16 = 11988;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioFrame {
    pub volume: u8,
    pub volume_smth: u8,
    pub peak: bool,
    pub fft_bins: [u8; 16],
    pub major_freq_hz: f32,
    #[serde(skip)]
    pub last_update: Option<Instant>,
}

impl Default for AudioFrame {
    fn default() -> Self {
        Self {
            volume: 0,
            volume_smth: 0,
            peak: false,
            fft_bins: [0; 16],
            major_freq_hz: 0.0,
            last_update: None,
        }
    }
}

impl AudioFrame {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.last_update
            .map(|t| t.elapsed() < Duration::from_secs(2))
            .unwrap_or(false)
    }
}

/// Lock-free reader / mutex-serialized writer for live audio reactive data.
pub struct AudioChannel {
    pub latest: ArcSwap<AudioFrame>,
    staging: Mutex<AudioFrame>,
}

impl AudioChannel {
    pub fn new() -> Self {
        let frame = AudioFrame::default();
        Self {
            latest: ArcSwap::from_pointee(frame.clone()),
            staging: Mutex::new(frame),
        }
    }

    fn store_frame(&self, mut frame: AudioFrame) {
        if let Ok(mut st) = self.staging.lock() {
            frame.last_update = Some(Instant::now());
            *st = frame.clone();
            self.latest.store(Arc::new(frame));
        }
    }

    pub fn update(&self, mut frame: AudioFrame) {
        if let Ok(mut st) = self.staging.lock() {
            // Reset smoothing after inactivity (>2s) so stale volume never bleeds in.
            let prev_smth = if st.is_active() { st.volume_smth } else { 0 };
            // Smooth volume envelope (EMA: 75% old + 25% new) with convergence to 0 and 255.
            let bias = if frame.volume > prev_smth { 3u16 } else { 0u16 };
            let smth = ((prev_smth as u16 * 3 + frame.volume as u16 + bias) / 4) as u8;
            frame.volume_smth = smth;
            frame.last_update = Some(Instant::now());
            *st = frame.clone();
            self.latest.store(Arc::new(frame));
        }
    }

    /// Parses AudioSync v1/v2 UDP packets (real 44-byte v2 struct + compact 26-byte v1/legacy format).
    pub fn ingest_udp(&self, pkt: &[u8]) {
        if pkt.len() >= 6 && &pkt[0..6] == b"00002\0" {
            if pkt.len() < 34 {
                return;
            }
            // Standard 44-byte AudioSync v2: [6..8] pressure, [8..12] f32 sampleRaw,
            // [12..16] f32 sampleSmth, [16] peak, [17] frameCounter, [18..34] fftResult[16],
            // [40..44] f32 FFT_MajorPeak
            let raw = f32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
            let smth = f32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
            let vol = if raw.is_finite() { raw.clamp(0.0, 255.0) as u8 } else { 0 };
            let smth_valid = smth.is_finite();
            let vol_smth = if smth_valid { smth.clamp(0.0, 255.0) as u8 } else { vol };
            let peak = pkt[16] > 0;
            let mut bins = [0u8; 16];
            bins.copy_from_slice(&pkt[18..34]);
            let major_freq_hz = if pkt.len() >= 44 {
                let f = f32::from_le_bytes([pkt[40], pkt[41], pkt[42], pkt[43]]);
                if f.is_finite() && f >= 0.0 { f } else { 0.0 }
            } else {
                0.0
            };
            let frame = AudioFrame {
                volume: vol,
                volume_smth: vol_smth,
                peak,
                fft_bins: bins,
                major_freq_hz,
                last_update: Some(Instant::now()),
            };
            if smth_valid {
                self.store_frame(frame);
            } else {
                self.update(frame);
            }
            return;
        }
        if pkt.len() < 26 {
            return;
        }
        // Compact/legacy v1 packet layout
        if &pkt[0..5] == b"00002" || &pkt[0..5] == b"00001" {
            let vol = pkt[8];
            let peak = pkt[9] > 0;
            let mut bins = [0u8; 16];
            bins.copy_from_slice(&pkt[10..26]);
            self.update(AudioFrame {
                volume: vol,
                volume_smth: vol,
                peak,
                fft_bins: bins,
                major_freq_hz: 0.0,
                last_update: Some(Instant::now()),
            });
        }
    }
}

pub fn spawn_audio_listener(audio_chan: Arc<AudioChannel>) {
    std::thread::Builder::new()
        .name("audio-sync-udp".to_string())
        .spawn(move || {
            let Ok(sock) = UdpSocket::bind(("0.0.0.0", AUDIO_SYNC_PORT)) else {
                return;
            };
            let _ = sock.join_multicast_v4(
                &std::net::Ipv4Addr::new(239, 0, 0, 1),
                &std::net::Ipv4Addr::UNSPECIFIED,
            );
            let mut buf = [0u8; 512];
            while let Ok((len, _)) = sock.recv_from(&mut buf) {
                audio_chan.ingest_udp(&buf[..len]);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_channel_updates_lockfree_and_smooths() {
        let ch = AudioChannel::new();
        assert!(!ch.latest.load().is_active());
        ch.update(AudioFrame {
            volume: 200,
            peak: true,
            fft_bins: [255; 16],
            ..Default::default()
        });
        let snap = ch.latest.load();
        assert!(snap.is_active());
        assert_eq!(snap.volume, 200);
        assert_eq!(snap.volume_smth, 50); // (0*3 + 200)/4
        assert!(snap.peak);
    }

    #[test]
    fn audio_udp_sync_packet_parses() {
        let ch = AudioChannel::new();
        let mut pkt = [0u8; 44];
        pkt[0..6].copy_from_slice(b"00002\0");
        pkt[8..12].copy_from_slice(&180.0f32.to_le_bytes());
        pkt[12..16].copy_from_slice(&150.0f32.to_le_bytes());
        pkt[16] = 1;
        pkt[18..34].fill(120);
        pkt[40..44].copy_from_slice(&440.0f32.to_le_bytes());
        ch.ingest_udp(&pkt);
        let snap = ch.latest.load();
        assert!(snap.is_active());
        assert_eq!(snap.volume, 180);
        assert_eq!(snap.volume_smth, 150);
        assert!(snap.peak);
        assert_eq!(snap.fft_bins[0], 120);
        assert!((snap.major_freq_hz - 440.0).abs() < 0.01);
    }

    #[test]
    fn audio_udp_sync_v2_truncated_packet_dropped() {
        for len in 26..=33 {
            let ch = AudioChannel::new();
            let mut pkt = vec![0u8; len];
            pkt[0..6].copy_from_slice(b"00002\0");
            pkt[8] = 180;
            pkt[9] = 1;
            pkt[10..26].fill(120);
            ch.ingest_udp(&pkt);
            let snap = ch.latest.load();
            assert!(!snap.is_active(), "truncated v2 len={len} should be dropped");
            assert_eq!(snap.volume, 0);
            assert_eq!(snap.fft_bins[0], 0);
        }
    }
}
