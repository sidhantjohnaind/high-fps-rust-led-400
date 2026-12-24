# RP2040 Pico + W5500 WS2811 Firmware

Lightweight C/C++ firmware for Raspberry Pi Pico (RP2040) paired with a W5500 SPI Ethernet module, driving **22 parallel WS2811 channels** (50 LEDs/channel = 1,100 LEDs per Pico) at **400 FPS** via PIO + DMA.

## Build
1. Install the [Raspberry Pi Pico SDK](https://github.com/raspberrypi/pico-sdk) and set `PICO_SDK_PATH`.
2. Copy `pico_sdk_import.cmake` from `$PICO_SDK_PATH/external/pico_sdk_import.cmake` into this directory.
3. Build:
```bash
mkdir build && cd build
cmake ..
make -j4
```
4. Flash `ws2811_pico_ddp.uf2` to each Pico (update IP `.101` / `.102` and MAC in `src/main.c` for Pico #1 and Pico #2).

## Hardware Notes
- **Power:** Power the W5500 from an external 3.3V supply (do not overload a clone Pico's onboard 3.3V LDO).
- **Level Shifting:** Use `74HC244` at `~4.6V` (2× 0.3V Schottky diodes + 1 kΩ preload + 10 µF + 100 nF decoupling) or `74HCT244` at `5.2V`, with `100 Ω` series resistors on outputs.
