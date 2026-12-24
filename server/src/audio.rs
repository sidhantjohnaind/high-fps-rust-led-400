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

    pub fn update(&self, mut frame: AudioFrame) {
        if let Ok(mut st) = self.staging.lock() {
            // Smooth volume envelope (EMA: 75% old + 25% new)
            let smth = ((st.volume_smth as u16 * 3 + frame.volume as u16) / 4) as u8;
            frame.volume_smth = smth;
            frame.last_update = Some(Instant::now());
            *st = frame.clone();
            self.latest.store(Arc::new(frame));
        }
    }

    /// Parses AudioSync v1/v2 UDP packets (header `00001` / `00002` + volume + 16 FFT bins).
    pub fn ingest_udp(&self, pkt: &[u8]) {
        if pkt.len() < 26 {
            return;
        }
        // AudioSync v2 starts with "00002\0" (6 bytes)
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
        let mut pkt = [0u8; 32];
        pkt[0..6].copy_from_slice(b"00002\0");
        pkt[8] = 180;
        pkt[9] = 1;
        pkt[10..26].fill(120);
        ch.ingest_udp(&pkt);
        let snap = ch.latest.load();
        assert!(snap.is_active());
        assert_eq!(snap.volume, 180);
        assert!(snap.peak);
        assert_eq!(snap.fft_bins[0], 120);
    }
}
