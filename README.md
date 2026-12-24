# HFRL400 — High FPS Rust LED 400

A custom **400 FPS** Rust LED engine (`server/`) paired with **22-channel parallel RP2040 + W5500 Ethernet DDP** receiver firmware (`firmware/`), designed for large outdoor WS2811/WS2812 installations with zero-allocation rendering, real-time amp limiting, and a browser-based studio UI.

---

## Screenshots

### Show View — Live Stage, Color Wheel & 344 Effects
![HFRL400 Show View](docs/images/ui-show.jpg)

### Virtual Strip Builder & Pin Finder
![HFRL400 Virtual Strip Builder](docs/images/ui-strips.png)

---

## Key Features
- **High-FPS Rust Render Engine:** decoupled `axum` control plane + dedicated OS render thread using lock-free `arc-swap` config swaps and zero per-frame heap allocations (`4,096`-entry gamma 2.2 LUT, FPS-aware Bayer temporal dithering at ≥ 200 FPS).
- **344 Built-In Effects:** 1D, 2D matrix, audio-reactive, text/GIF scroller, and **34 physics-based particle effects** (marked with atom icon badges and a **Particles** filter chip).
- **72+ Built-In & Custom Palettes:** procedural palette catalog + Custom Gradient Forge.
- **22 Parallel Outputs per RP2040:** per-GPIO **variable strip lengths** (`0..400` LEDs/pin, up to `8,800` LEDs/Pico), persisted across reboots and pushed over Ethernet OTA.
- **Virtual Strip Builder & Pin Finder:** series/parallel chains, per-chain locking, live pin-finding override, and chain grouping.
- **Live Power Estimator & ABL Limiter:** real-time SSE4.1 current/watt estimation (5V / 12V / 24V), topbar live amp badge, per-controller `Max A` limits, `mA/ch`, and shared PSU group limits.
- **Real-Time & Smart-Home Protocols:** DDP (`4048`), Discovery/Beacon (`4049`), Art-Net, E1.31, TPM2.net, UDP RGB (`21324`), Hyperion (`19444`), AudioSync (`11988`), MQTT Home Assistant discovery, and UPnP/Hue.

---

## Supported LEDs & Limits

The RP2040 PIO driver (`firmware/src/ws2811.pio`) outputs **24-bit RGB single-wire** data at **781.25 kHz** (`1.28 µs/bit`, `T0H = 320 ns`, `T1H = 720 ns`, reset latch `320 µs`) with all 6 color orders (`RGB`, `GRB`, `BRG`, `RBG`, `BGR`, `GBR`):

| Supported (800 kHz, 24-bit RGB) | Typical Color Order |
|---|---|
| **WS2811** (5V / 12V / 24V, 800 kHz mode) | `RGB` / `BRG` |
| **WS2812 / WS2812B / WS2812B-V5** | `GRB` |
| **WS2813** (dual-data backup) | `GRB` |
| **WS2815** (12V single-wire) | `GRB` |
| **WS2818** (800 kHz backup-data) | `RGB` |
| **SK6812 (RGB only)** | `GRB` |
| **GS8208**, **UCS1903/B**, **SM16703**, **TM1804/1809/1812**, **GW6205** | `RGB` / `GRB` / `BRG` |

> **Not currently supported:** RGBW / 32-bit strips (SK6812 RGBW, WS2814, TM1814), 2-wire clocked strips (APA102/DotStar, SK9822, WS2801), and 400 kHz-only legacy chips.

- **Per Pico:** 22 GPIOs, max `400` LEDs/pin, max `8,800` LEDs/board (`MAX_FRAME_LEDS`)
- **Server Buffer:** `16,000` LEDs (`4 × 4,000`)

---

## Hardware Wiring Guide

### 1. System Architecture
```text
Dell Wyse 3040 / Linux Host (HFRL400 Server)
   │  Wired Ethernet — DDP v1 (UDP 4048) + Discovery/OTA (UDP 4049)
   ▼
RP2040 Pico + W5500 SPI Ethernet (1 or more controllers)
   │  22 parallel 3.3V GPIOs
   ▼
3.3V → 5V Level Shifter (74HCT244 / 74AHCT244 or diode-dropped 74HC244)
   │  Series resistor + twisted pair (Data + signal GND)
   ▼
WS2811 / WS2812 / WS2815 Addressable LED Strips
```

### 2. RP2040 Pico ↔ W5500 Ethernet Wiring (SPI0)

| W5500 Pin | RP2040 Pico GPIO | Notes |
|---|---|---|
| `MISO` | `GP16` | SPI0 RX |
| `CS / SCS` | `GP17` | SPI0 CSn |
| `SCK / SCLK` | `GP18` | SPI0 SCK |
| `MOSI` | `GP19` | SPI0 TX |
| `RST` | `RUN` | Frees `GP20` for LED output |
| `GND` | `GND` | Keep SPI ground returns short and solid |
| `3.3V / 5V` | External `3.3V` (or `5.2V` on 5V-regulator boards) | Do **not** overload a clone Pico's onboard 3.3V LDO |

### 3. RP2040 Pico 22 LED Output GPIOs
Leaves `GP16..19` free for SPI0 (W5500) and avoids internal `GP23`, `GP24`, `GP25`:

| Channel | GPIO | Channel | GPIO | Channel | GPIO |
|---|---|---|---|---|---|
| `ch 0` | `GP0` | `ch 8` | `GP8` | `ch 16` | `GP20` |
| `ch 1` | `GP1` | `ch 9` | `GP9` | `ch 17` | `GP21` |
| `ch 2` | `GP2` | `ch 10` | `GP10` | `ch 18` | `GP22` |
| `ch 3` | `GP3` | `ch 11` | `GP11` | `ch 19` | `GP26` |
| `ch 4` | `GP4` | `ch 12` | `GP12` | `ch 20` | `GP27` |
| `ch 5` | `GP5` | `ch 13` | `GP13` | `ch 21` | `GP28` |
| `ch 6` | `GP6` | `ch 14` | `GP14` | | |
| `ch 7` | `GP7` | `ch 15` | `GP15` | | |

### 4. Power Rail & Booster / Level-Shifter IC Guide (`3.3V` → `~5V`)
- **Logic / Strip Reference Rail:** `5.2V` (safe for WS2811, Pico `VSYS`, W5500 `5V`, and `74HCT244` / `SN75174`). Never send `> 5.5V` to WS2811 `DIN` (exceeds `VDD + 0.5V` and can destroy the first pixel).
- **12V / 24V LED strips:** still use `3.3V → 5V` level shifting on the **data** line only. Tie strip `GND` and controller signal `GND` together.
- **How many ICs for 22 channels?** Octal buffers (`244` / `245`) have **8 channels per IC** → **3× ICs** cover all 22 GPIOs (8 + 8 + 6; tie unused inputs to `GND`).

| Booster IC | Channels / IC | Supply (`VCC`) | `3.3V` Input Threshold | Best For |
|---|---|---|---|---|
| **`74HCT244` / `74AHCT244`** *(Recommended)* | 8 | `5.0V – 5.2V` (0 diodes) | `2.0V` (TTL — ideal for Pico) | Direct drop-in, clean `5.2V` drive up to `10 m` |
| **`74HCT245` / `74AHCT245`** | 8 | `5.0V – 5.2V` (0 diodes) | `2.0V` (TTL) | Same as `244`; tie `DIR` pin to `VCC` (A → B) |
| **`74HCT125` / `74AHCT125`** | 4 | `5.0V – 5.2V` (0 diodes) | `2.0V` (TTL) | Small builds / 6 ICs for 22 ch; tie `OE` to `GND` |
| **`74HC244`** *(CMOS fallback)* | 8 | **`~4.6V`** (2× `0.3V` Schottky diodes from `5.2V`) | `0.7 × VCC` (`3.22V` at `4.6V`) | Works only with diode drop + `1 kΩ` preload |
| **`SN75174` (TX) + `SN75175` / `MAX485` (RX)** | 4 diff pairs | `5.0V – 5.2V` | `2.0V` (TTL) | **`10 m – 100+ m`** RS-422 differential CAT5/6 runs |

> **Important IC Wiring Notes:**
> - **Tie Output Enable (`1OE` / `2OE`) to `GND`** on `74HCT244` / `74HC244` / `74HCT245` / `74HCT125` (active-LOW; floating `OE` causes dead or flickering outputs).
> - **Put a `100 nF` ceramic decoupling cap** directly across every IC's `VCC`–`GND` pins (plus `10 µF` bulk cap per board for 400 FPS multi-channel switching spikes).
> - **Avoid slow I2C bidirectional shifters** (`BSS138` MOSFET modules) — their pull-up rise time distorts `800 kHz` pulses over cables.

**`74HC244` Diode-Drop Schematic (only needed for `HC`, NOT `HCT`/`AHCT`):**
```text
5.2V ──▶|──▶|──┬──▶ 74HC244 VCC (Pin 20)  [~4.6V]
     (2x 0.3V) ├──[ 1 kΩ ]──▶ GND         (preload so diodes hold full drop)
               ├──|| 10 µF ──▶ GND        (bulk switching spike decoupling)
               └──|| 100 nF ─▶ GND        (HF decoupling right at Pin 20)
```

### 5. Cable Distance & Series Resistor Guidelines (@ 800 kHz)

| Run Length | Wiring | Output Series Resistor |
|---|---|---|
| `0 – 3 m` | Any wire | `33 Ω – 68 Ω` |
| `3 – 5 m` | Parallel / twisted pair | `68 Ω – 100 Ω` |
| `5 – 10 m` | **CAT5/CAT6 twisted pair** (Data + signal `GND`) | `100 Ω` (`82–100 Ω`, 1/4W; do **not** use `200 Ω` — two `200 Ω` in parallel = `100 Ω`) |
| `10 – 20 m` | Dual-booster hop (or null-pixel repeater at 10 m) | `100 Ω` out → 10 m twisted pair → `200–330 Ω` in → Booster 2 (`4.9–5.2V`, `100 nF` decoupling) → `100 Ω` out → 10 m twisted pair |
| `10 m – 100+ m` | **RS-422 differential** (`SN75174` TX → twisted pair → `SN75175`/`MAX485` RX) | `120 Ω` termination across A/B at receiver + `33–68 Ω` to first `DIN` |

> **Critical Ground Rule:** Always pair each data wire with a dedicated signal `GND` twisted with it. Never route heavy LED strip `V-` return current through thin CAT5/6 signal ground.

---

## LED Count vs. FPS (and How One Long Chain Affects Total FPS)

All 22 GPIOs on a Pico transmit **in parallel simultaneously** via PIO0 + DMA (`1.28 µs/bit` × `24 bits` = **`30.72 µs/LED`** + **`320 µs` reset latch**). Auto Max FPS in the Web UI (`calcAutoMaxFps`) is limited by the **slower** of two ceilings:

1. **Wire limit (longest single pin):** `floor(1,000,000 / (longest_pin_leds × 30.72 + 320))`
2. **W5500 SPI limit (total LEDs on that Pico):** `floor(1,800,000 / (pico_total_leds × 3))` *(~600k LED updates/sec per Pico at 25 MHz SPI)*
3. **Engine cap:** `400 FPS` max

| Longest Pin Length | Wire Time / Frame | Max Wire FPS | 22 Equal Pins (Total LEDs/Pico) | Real FPS *(incl. W5500 SPI cap)* |
|---|---|---|---|---|
| `50` LEDs/pin | `1,856 µs` | `538 FPS` → **`400`** | `1,100` LEDs | **`400 FPS`** |
| `60` LEDs/pin | `2,163 µs` | `462 FPS` → **`400`** | `1,320` LEDs | **`400 FPS`** |
| `100` LEDs/pin | `3,392 µs` | **`294 FPS`** | `2,200` LEDs | **`272 FPS`** *(SPI cap)* |
| `150` LEDs/pin | `4,928 µs` | **`202 FPS`** | `3,300` LEDs | **`181 FPS`** *(SPI cap)* |
| `200` LEDs/pin | `6,464 µs` | **`154 FPS`** | `4,400` LEDs | **`136 FPS`** *(SPI cap)* |
| `250` LEDs/pin | `8,000 µs` | **`125 FPS`** | `5,500` LEDs | **`109 FPS`** *(SPI cap)* |
| `300` LEDs/pin | `9,536 µs` | **`104 FPS`** | `6,600` LEDs | **`90 FPS`** *(SPI cap)* |
| `350` LEDs/pin | `11,072 µs` | **`90 FPS`** | `7,700` LEDs | **`77 FPS`** *(SPI cap)* |
| `400` LEDs/pin *(max)* | `12,608 µs` | **`79 FPS`** | `8,800` LEDs | **`68 FPS`** *(SPI cap)* |

### Why One Long Chain Slows Down the Whole Pico
Because every pin shares **one PIO0 state machine** clocking out 32-bit GPIO bit-planes together, every frame waits for the **single longest active pin** (`active_max_leds_per_ch()`):

- **Example A (balanced):** `21` pins × `50` LEDs + `1` pin × `50` LEDs = `1,100` LEDs → **`400 FPS`**.
- **Example B (one long pin):** `21` pins × `50` LEDs + **`1` pin × `300` LEDs** = `1,350` LEDs → **ALL 22 pins drop to `104 FPS`!**
- **Best practice:** split long runs across **multiple GPIOs** (and chain them end-to-end in software with the **Virtual Strip Builder**) or move the longest strip onto a **second Pico** so the whole installation stays fast.
- *(Using variable per-pin lengths saves **W5500 Ethernet/SPI bytes** because short pins don't send wasted padding pixels — only the PIO wire time waits on the longest pin.)*

### Why the 400 FPS Cap? (LED Driver IC Limit)
The `400 FPS` (`2.5 ms`) ceiling matches the **internal PWM refresh rate inside classic WS2811 LED driver ICs** (~`400 Hz`):
- Each WS2811 pixel completes one internal PWM cycle every `~2.5 ms`. Sending frames faster than `400 FPS` overwrites the pixel before a single PWM cycle finishes — giving **no extra smoothness** and risking uneven dimming or beat flicker.
- Classic WS2811 also requires a `≥ 280–300 µs` LOW reset latch between frames (`320 µs` in firmware).
- **Newer ICs** have faster internal PWM (e.g., WS2812B-V5 / SK6812 / WS2815 ~`1.2–2 kHz`, GS8208 ~`8 kHz`). On those chips, the practical ceiling becomes **wire time + W5500 SPI throughput + the software `TARGET_FPS = 400` cap** (`server/src/engine.rs`).

---

## Build & Run

### Server (Rust)
```bash
cd server
cargo test --lib
cargo build --release
./target/release/ws2811-server
```
Web UI listens on `http://<host>:3000/`. Or install as a `systemd` service on Linux:
```bash
./deploy/install_linux.sh
# Optional: INSTALL_DIR=/opt/hfrl400 TARGET_CPU=silvermont ./deploy/install_linux.sh
```

#### Instruction Sets & Compile Speedup Notes
The pre-built `x86_64-unknown-linux-gnu` release binary is **portable** (no non-baseline CPU instructions baked into normal codegen) and automatically enables **runtime-dispatched x86_64 SIMD** via `std::arch::is_x86_feature_detected!`:

| Hot Path | Instruction Set | Intrinsic / Throughput | Fallback |
|---|---|---|---|
| `ColorOrder::apply_slice` (`color.rs`) | **SSSE3** | `_mm_shuffle_epi8` (5 RGB pixels/iter) | Scalar |
| `estimate_ma` (`color.rs`) | **SSE4.1** | `_mm_sad_epu8` (16 bytes/iter) | Scalar |
| `scale_rgb` (`color.rs`) | **SSE4.1** | `_mm_mullo_epi16` (8 bytes/iter) | Scalar |
| `crossfade_sse41` (`engine.rs`) | **SSE4.1** | `_mm_mullo_epi16` (8 bytes/iter) | Scalar |

For maximum speed when compiling on your own host, pass `RUSTFLAGS`:
```bash
# Best tuning for the exact CPU you build on (enables AVX2/FMA/etc. for auto-vectorization)
RUSTFLAGS="-C target-cpu=native" cargo build --release

# Low-power Intel Atom x5-Z8350 (e.g. Dell Wyse 3040)
RUSTFLAGS="-C target-cpu=silvermont -C target-feature=+sse4.1,+sse4.2" cargo build --release

# Modern x86_64 CPUs (Haswell+ / Zen+, enables AVX2 + FMA + BMI2)
RUSTFLAGS="-C target-cpu=x86-64-v3" cargo build --release
```
*(No AVX2/AVX-512 intrinsics are currently hand-written; `x86-64-v3`/`native` only improves LLVM auto-vectorization and codegen. Pre-built Linux binaries require `glibc >= 2.39` — build from source or `musl` for older distros.)*

### Firmware (RP2040 Pico + W5500)
Set a unique `PICO_NODE_ID` per board (`1`, `2`, `3`, …) so Ethernet MAC addresses (`02:00:00:28:11:xx`) never collide. DHCP runs first (`hfrl-pico-<id>`); fallback static IP defaults to `192.168.1.(200+id)` / gw `192.168.1.1`:
```bash
cd firmware
cmake -B build -DPICO_NODE_ID=1
# Optional fallback static IPv4 override:
# cmake -B build -DPICO_NODE_ID=1 -DSTATIC_IP_A=192 -DSTATIC_IP_B=168 -DSTATIC_IP_C=1 -DSTATIC_GW_D=1
cmake --build build -j
```
Flash `build/ws2811_pico_ddp.uf2` over BOOTSEL USB the first time; subsequent updates (and per-GPIO strip lengths `0..400/pin`) can be pushed over Ethernet via the built-in OTA endpoint.
*(RP2040 firmware runs entirely from SRAM via `copy_to_ram` to eliminate XIP flash cache misses at 400 FPS and uses PIO0 + DMA for deterministic 22-channel parallel output.)*

---

## Inspirations & Acknowledgments

HFRL400 builds on ideas, algorithms, effect concepts, and open protocols pioneered by the LED and open-source lighting community:

- **Community Addressable LED Firmware & Effect Libraries:** Inspired by open-source microcontroller LED controllers for segment layouts, 1D/2D effect designs, Perlin-noise palettes, particle-physics systems, Morse/clock/matrix effects, AudioSync framing, and JSON API conventions (reimplemented in safe, zero-allocation Rust).
- **[FastLED](https://github.com/FastLED/FastLED):** Color math, rainbow/spectrum HSV conversions, `HeatColor`, easing/wave functions, beat generators, dithering concepts, and classic animations (`Fire 2012`, `Pride 2015`, `Pacifica`, `Twinklefox`, `Sinelon`, `Juggle`, `BPM`, `Colorwaves`).
- **[LedFx](https://github.com/LedFx/LedFx):** Audio-reactive effect concepts (`Wavelength`, `Energy`, `Scroll`, `Power`, `Blade Power`, `PitchSpec`, `Melt`, `Crawler`, `Block Reflections`, `2D Equalizer`, `2D Digital Rain`).
- **[OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB):** Effect inspirations (`Breathing`, `Color Wheel`, `Crossing Beacons`, `Double Rainbow`, `Hypnotoad`, `Marquee`, `Mosaic`, `Motion Point`, `Rain`, `Rotating Beam`, `Visor`, `Wavy`, `ZigZag`, `Starry Night`, `Sunrise`, `Swap`).
- **[Artemis RGB](https://github.com/Artemis-RGB/Artemis):** Radial, layered wave, and starlight effect concepts.
- **[Project Aurora](https://github.com/antonpup/Aurora):** Health-bar, flashbang, typing ripple, and ambient effect concepts.
- **[Keyboard Visualizer](https://gitlab.com/CalcProgrammer1/KeyboardVisualizer) (KVIZ):** Rainbow bars, bass pulse, mirror bars, and spectrum visualizer concepts.
- **[liquidctl](https://github.com/liquidctl/liquidctl) & Razer Chroma:** `Tai-Chi`, `Wave`, and `Starlight` effect concepts.
- **[Hyperion](https://github.com/hyperion-project/hyperion.ng):** UDP ambient-lighting listener protocol (`19444`).
- **Open Lighting & Networking Protocols:** **DDP v1** (Distributed Display Protocol, `4048`), **Art-Net**, **E1.31 (sACN)**, **TPM2.net**, **UDP RGB / Sync** (`21324`), **AudioSync** (`11988`), and **Home Assistant MQTT Discovery**.
- **Hardware & Runtime Ecosystem:** [Raspberry Pi Pico SDK](https://github.com/raspberrypi/pico-sdk), **WIZnet W5500**, [axum](https://github.com/tokio-rs/axum), [tokio](https://github.com/tokio-rs/tokio), [arc-swap](https://github.com/vorner/arc-swap), and [serde](https://github.com/serde-rs/serde).

