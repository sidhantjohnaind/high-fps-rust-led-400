# AGENTS.md — 400 FPS Outdoor WS2811 LED Engine & Hardware Spec

This document captures the finalized system architecture, hardware constraints, electrical/wiring rules, and software design for the custom 400 FPS outdoor WS2811 LED installation.

## 1. Project Goals & Scope
- **Scale:** 2,000–2,200 outdoor WS2811 LEDs.
- **Target Frame Rate:** Locked 400 FPS (`2.5 ms` frame budget).
- **Lighting Engine (v1):** Custom, open-source Rust engine featuring pixel segments, color palettes, and ambient effects (**no audio reactivity in v1**).
- **Control Plane:** Web/API control plane (`axum`) decoupled from the real-time render thread.

## 2. Host & Microcontroller Architecture

### Host Computer
- **Hardware:** Dell Wyse 3040 (Intel Atom x5-Z8350, 4 cores) running Debian Linux.
- **Protocol:** DDP v1 over wired Ethernet to microcontrollers.

### Microcontrollers (Final Choice: RP2040 Pico + W5500)
- **Count:** 2× RP2040 Pico (USB-C clones with onboard flash, typically 2 MB+, are compatible) paired with W5500 SPI Ethernet modules (4-wire SPI).
- **Pin Budget:** 22 usable parallel LED GPIOs per Pico (44 total across 2 Picos).
- **Density:** 50 LEDs per pin → `1,100 LEDs per Pico` → `2,200 LEDs` total.
- **Why RP2040 over ESP32:**
  - Classic ESP32 firmware caps at 16–17 simultaneous outputs (`8 RMT + 8 parallel I2S + 1 single I2S`) even if custom-compiled for 22 buses.
  - Without W5500 Ethernet, 2.4 GHz Wi-Fi jitter and USB-UART bandwidth limits cannot reliably hold a `2.5 ms` (400 FPS) cadence.
  - **Clone Hardware Notes:** Power the W5500 from an external 3.3V supply (do not overload a clone's onboard 3.3V LDO), follow the PCB silkscreen labels rather than assuming standard Pico pinout, and keep SPI ground returns short and solid.

## 3. Physical Wiring, Level Shifting & Distance Rules

### Power Rail
- **Logic / Strip Reference Rail:** `5.2V`.
  - Safe for WS2811 strips, Pico `VSYS`, W5500 `5V`, and `74HCT244` / `SN75174` logic.
  - Never send `5.7V` to WS2811 `DIN` pins (exceeds `VDD + 0.5V ≈ 5.5V` limit and damages the first pixel).

### Stage 1: Pico (`3.3V`) → Single-Ended Booster (`74HC244`)
- Because a standard `74HC244` has a CMOS input threshold of `0.7×VCC`, a `3.3V` Pico GPIO requires dropping the chip's `VCC` below `4.7V` to stay in spec.
- **Diode Drop (Using 0.3V Schottky diodes on a 5.2V rail):**
  - Use 2× `0.3V` Schottky diodes in series (`-0.6V` total) to power Booster 1 at `~4.6V`.
  - At `VCC = 4.6V`: input high threshold = `3.22V` (reliably triggered by `3.3V` Pico), output = `~4.6V`.
  - **Alternative:** Use `74HCT244` / `74AHCT244` (`2.0V` TTL threshold) directly at `5.2V` with `0` diodes.
- **Required Bias & Decoupling on Booster 1 VCC (Pin 20):**

```text
5.2V ──▶|──▶|──┬──▶ 74HC244 VCC (Pin 20)  [~4.6V]
     (2x 0.3V) ├──[ 1 kΩ ]──▶ GND         (constant ~4.6 mA preload so diodes hold full drop)
               ├──|| 10 µF ──▶ GND        (absorbs 400 FPS multi-channel switching spikes)
               └──|| 100 nF ─▶ GND        (high-frequency decoupling right at Pin 20)
```

- **Output Series Resistor:** `100 Ω` (`82 Ω – 100 Ω`, 1/4W) soldered right at every `74HC244` output pin for runs up to 10 m.
  - Do NOT use `200 Ω` on 10 m outputs (at 500–800 pF cable capacitance, `200 Ω` rounds off the narrow `~250–300 ns` `0`-bit pulse at 800 kHz).
  - **Workaround if only `200 Ω` resistors are on hand:** Wire two `200 Ω` resistors in parallel per channel (`= 100 Ω`).

### Distance Limits & Long Runs (`10 m` and `20 m`)
- **Single-Ended 74HC244 Limits @ 800 kHz:**
  - `0 – 3 m`: Any wire (`33 Ω – 68 Ω` series output resistor).
  - `3 – 5 m`: Parallel/twisted pair (`68 Ω – 100 Ω`).
  - `5 – 10 m`: CAT5/CAT6 twisted pair required (Data + dedicated signal `GND`, `100 Ω` output resistor).
  - `> 10 m`: Do not rely on a single `74HC244` hop.
- **Chaining Two Boosters (`10 m + 10 m = 20 m`):**

```text
Pico (3.3V) ──▶ [Booster 1] ──[ 100 Ω ]══(10m twisted pair)══▶ [ 200–330 Ω ] ──▶ [Booster 2] ──[ 100 Ω ]══(10m twisted pair)══▶ WS2811 LEDs
                  (4.6V)                                                          (4.9V–5.2V)
```

  - Booster 2 receives `4.6V` (not `3.3V`), so it can run on `5.2V` (0 diodes) or `4.9V` (1 Schottky diode) for a stronger final leg.
  - Put a `200 Ω – 330 Ω` protection resistor right at Booster 2's input pin.
  - Keep a `100 nF` ceramic capacitor across Booster 2's `VCC`/`GND`.
- **Preferred Solution for `10 m – 100+ m` Runs:**
  - RS-422 Differential (`SN75174` transmitter → CAT5/6 twisted pair → `SN75175` / `MAX485` receiver) with a `120 Ω` termination resistor across A/B at the receiver and `33 Ω – 68 Ω` series resistor to the first WS2811 `DIN`.
  - **Alternative (low-cost 20 m fix):** Single heatshrink-sealed null pixel repeater spliced at the 10 m mark (`offset: 1` in segment config).
- **Critical Ground Rule:** Always pair each data wire with a dedicated signal `GND` twisted with it. Never route heavy LED strip `V-` return current through the thin CAT5/6 signal ground.

## 4. Custom Rust Lighting Engine Design
- **Threading Model (2-Thread Split):**
  - **Control Plane Thread:** `axum` HTTP/WebSocket API for segment, palette, effect, and telemetry management.
  - **Render Thread:** Dedicated OS thread pinned to a locked `400 Hz` (`2.5 ms`) cadence.
- **State Synchronization:** Lock-free config swaps via `arc-swap`.
- **Hot-Path Constraints:**
  - Zero heap allocations inside the 400 Hz render loop.
  - 4,096-entry gamma LUT with temporal dithering.
  - Runtime SIMD dispatch via `multiversion` (supports AVX2/FMA down to SSE4.2 for Dell Wyse 3040 Atom x5-Z8350).
- **Output:** DDP v1 UDP packetizer targeting the 2× RP2040 Pico + W5500 receivers.
- **Next Implementation Step:** Implement Milestone 1 per `SPEC.md` (zero-alloc buffers, segments, effects, DDP v1 packet formatting, and telemetry) alongside lightweight RP2040 C/C++ W5500 + PIO receiver firmware.
