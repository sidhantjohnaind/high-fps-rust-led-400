# Feature Parity Goal — `ws2811` 400 FPS Engine

**Goal:** Implement full v16.0.x visual, automation, and integration support in the 400 FPS Rust engine (`ws2811/server`) and RP2040 + W5500 receivers (`ws2811/firmware`) while keeping the 400 Hz hot loop zero-allocation (`p99 < 1.2 ms` on Dell Wyse 3040).

---

## Milestone 1 — Core 400 FPS Pipeline & Hardware (Done)
- [x] Dual-core RP2040 + W5500 DDP receiver (`12.5 MHz` PIO, 22 header GPIOs, 16 KB Socket 0 RX, hardware watchdog, W5500 link/socket recovery, host C unit tests + ARM `.uf2`)
- [x] Rust 2-thread split (`axum` control plane + locked 400 Hz OS render thread via `arc-swap`)
- [x] 4,096-entry gamma 2.8 LUT + 16-frame ordered Bayer temporal dithering
- [x] Interleaved dual-Pico DDP v1 UDP chunking (`1440 + 1440 + 420`, `PUSH=1` on final chunk)
- [x] Per-channel `skip_first` (`ledmap.json`), `ColorOrder`, and `apply_abl`
- [x] Live Web UI `<canvas>` preview (`44×50` / `2D` toggle) over `/ws`
- [x] Atomic JSON persistence (`cfg.json`, `presets.json`, `ledmap.json`, `media.json`) + `systemd` Wyse 3040 service

## Milestone 2 — Full 200+ Effects & 800+ Palettes (Done)
- [x] 205 built-in effects (`0..=204`: 1D, `ParticlePool`, 2D matrix, AudioReactive, Text, and GIF/PixelForge)
- [x] 72 built-in named palettes + 800+ selectable palettes (`selectable_palette`) + custom user palettes (`/api/palettes/custom`)
- [x] `TransitionStyle` (`Crossfade`, `Shift`, `Push` up to 65s) in `engine.rs`
- [x] Scrolling text with built-in 5×7 bitmap font + custom font glyph overrides (`text_gif.rs` + `/api/media`)
- [x] Animated GIF / PixelForge frame playback (`text_gif.rs` + `/api/media`)

## Milestone 3 — Automation, Power & Smart Home Integrations (Done)
- [x] Data models & runtime state machines for `Preset`, `Playlist` cycling, `Nightlight` dimming curve, and `ScheduleRule` triggers (`AutomationRuntime`)
- [x] Per-PSU group `psu_limits_ma` aggregation in `engine.rs`
- [x] Live MQTT Home Assistant auto-discovery client, Hyperion UDP listener (`19444`), Alexa/Hue/UPnP (`/api/hue`, `/description.xml`), and Multi-Node UDP Sync (`21324`)
- [x] Pin Info endpoint (`/api/pins`) & JSON API (`/json`, `/json/state`, `/api/cfg`, `/api/ledmap`)
