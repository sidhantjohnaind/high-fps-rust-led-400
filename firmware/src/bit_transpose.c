#include "bit_transpose.h"
#include <string.h>

// Exact 22 exposed header GPIOs on RP2040 Pico:
//   GP0..15 (16) + GP20..22 (3) + GP26..28 (3) = 22 pins
//   Leaves GP16..19 free for SPI0 (W5500) and avoids internal GP23, GP24, GP25.
const uint8_t LED_PINS[MAX_LED_CHANNELS] = {
    0,  1,  2,  3,  4,  5,  6,  7,
    8,  9, 10, 11, 12, 13, 14, 15,
    20, 21, 22,
    26, 27, 28
};

volatile uint8_t  g_num_channels = DEFAULT_NUM_CHANNELS;
volatile uint16_t g_leds_per_ch  = DEFAULT_LEDS_PER_CH;
volatile uint16_t g_pin_lengths[MAX_LED_CHANNELS] = {0};
volatile uint8_t  g_use_pin_lengths = 0;

void transpose_bitplanes_rgb_snap(const uint8_t *rgb, uint32_t *dst_planes,
                                  uint8_t num_ch, uint16_t leds_per_ch,
                                  uint8_t use_pin_lengths, const uint16_t pin_lengths[MAX_LED_CHANNELS],
                                  uint16_t max_l) {
    if (use_pin_lengths) {
        if (max_l > MAX_LEDS_PER_CH) max_l = MAX_LEDS_PER_CH;
        size_t bp_count = (size_t)max_l * 24u;
        memset(dst_planes, 0, bp_count * sizeof(uint32_t));

        size_t led_offset = 0;
        for (int ch = 0; ch < MAX_LED_CHANNELS; ch++) {
            uint16_t ch_leds = pin_lengths[ch];
            if (ch_leds == 0) continue;
            if (ch_leds > MAX_LEDS_PER_CH) ch_leds = MAX_LEDS_PER_CH;
            if (ch_leds > max_l) ch_leds = max_l;
            if (led_offset >= MAX_FRAME_LEDS) break;
            if (led_offset + ch_leds > MAX_FRAME_LEDS) {
                ch_leds = (uint16_t)(MAX_FRAME_LEDS - led_offset);
            }

            uint32_t pin_mask = (1u << LED_PINS[ch]);
            const uint8_t *ch_ptr = &rgb[led_offset * 3u];

            for (int led = 0; led < ch_leds; led++) {
                int base_bp = led * 24;
                for (int c = 0; c < 3; c++) {
                    uint8_t val = ch_ptr[led * 3 + c];
                    for (int bit = 7; bit >= 0; bit--) {
                        if (val & (1u << bit)) {
                            dst_planes[base_bp + c * 8 + (7 - bit)] |= pin_mask;
                        }
                    }
                }
            }
            led_offset += ch_leds;
        }
        return;
    }

    if (num_ch > MAX_LED_CHANNELS) num_ch = MAX_LED_CHANNELS;
    if (leds_per_ch > MAX_LEDS_PER_CH) leds_per_ch = MAX_LEDS_PER_CH;
    size_t bp_count = (size_t)leds_per_ch * 24u;
    memset(dst_planes, 0, bp_count * sizeof(uint32_t));

    for (int ch = 0; ch < num_ch; ch++) {
        size_t led_offset = (size_t)ch * (size_t)leds_per_ch;
        if (led_offset >= MAX_FRAME_LEDS) break;
        uint16_t ch_leds = leds_per_ch;
        if (led_offset + ch_leds > MAX_FRAME_LEDS) {
            ch_leds = (uint16_t)(MAX_FRAME_LEDS - led_offset);
        }

        uint32_t pin_mask = (1u << LED_PINS[ch]);
        const uint8_t *ch_ptr = &rgb[led_offset * 3u];

        for (int led = 0; led < ch_leds; led++) {
            int base_bp = led * 24;
            for (int c = 0; c < 3; c++) {
                uint8_t val = ch_ptr[led * 3 + c];
                for (int bit = 7; bit >= 0; bit--) {
                    if (val & (1u << bit)) {
                        dst_planes[base_bp + c * 8 + (7 - bit)] |= pin_mask;
                    }
                }
            }
        }
    }
}

void transpose_bitplanes_rgb(const uint8_t *rgb, uint32_t *dst_planes, uint8_t num_ch, uint16_t leds_per_ch) {
    uint16_t snap[MAX_LED_CHANNELS];
    uint8_t use_pl = g_use_pin_lengths;
    uint16_t max_l = leds_per_ch;
    if (use_pl) {
        max_l = 0;
        for (int i = 0; i < MAX_LED_CHANNELS; i++) {
            uint16_t l = g_pin_lengths[i];
            if (l > MAX_LEDS_PER_CH) l = MAX_LEDS_PER_CH;
            snap[i] = l;
            if (l > max_l) max_l = l;
        }
    } else {
        memset(snap, 0, sizeof(snap));
        if (max_l > MAX_LEDS_PER_CH) max_l = MAX_LEDS_PER_CH;
    }
    transpose_bitplanes_rgb_snap(rgb, dst_planes, num_ch, leds_per_ch, use_pl, snap, max_l);
}
