#ifndef BIT_TRANSPOSE_H
#define BIT_TRANSPOSE_H

#include <stdint.h>
#include <stddef.h>

#define MAX_LED_CHANNELS  22
#define MAX_LEDS_PER_CH   400
#define MAX_FRAME_LEDS    8800
#define MAX_FRAME_BYTES   (MAX_FRAME_LEDS * 3)
#define MAX_BITPLANES     (MAX_LEDS_PER_CH * 24)

#ifndef DEFAULT_NUM_CHANNELS
#define DEFAULT_NUM_CHANNELS 22
#endif

#ifndef DEFAULT_LEDS_PER_CH
#define DEFAULT_LEDS_PER_CH 100
#endif

extern const uint8_t LED_PINS[MAX_LED_CHANNELS];
extern volatile uint8_t  g_num_channels;
extern volatile uint16_t g_leds_per_ch;
extern volatile uint16_t g_pin_lengths[MAX_LED_CHANNELS];
extern volatile uint8_t  g_use_pin_lengths;

static inline uint16_t active_max_leds_per_ch(void) {
    if (!g_use_pin_lengths) {
        uint16_t l = g_leds_per_ch;
        return (l > MAX_LEDS_PER_CH) ? MAX_LEDS_PER_CH : l;
    }
    uint16_t max_l = 0;
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        uint16_t l = g_pin_lengths[i];
        if (l > MAX_LEDS_PER_CH) l = MAX_LEDS_PER_CH;
        if (l > max_l) max_l = l;
    }
    return max_l;
}

static inline size_t active_frame_bytes(void) {
    size_t n = 0;
    if (!g_use_pin_lengths) {
        n = (size_t)g_num_channels * (size_t)g_leds_per_ch;
    } else {
        for (int i = 0; i < MAX_LED_CHANNELS; i++) {
            uint16_t l = g_pin_lengths[i];
            if (l > MAX_LEDS_PER_CH) l = MAX_LEDS_PER_CH;
            n += (size_t)l;
        }
    }
    if (n > MAX_FRAME_LEDS) n = MAX_FRAME_LEDS;
    return n * 3u;
}

static inline size_t active_bitplanes(void) {
    return (size_t)active_max_leds_per_ch() * 24u;
}

// Transposes packed RGB pixels into `active_max_leds_per_ch() * 24` 32-bit GPIO bit-plane words.
void transpose_bitplanes_rgb(const uint8_t *rgb, uint32_t *dst_planes, uint8_t num_ch, uint16_t leds_per_ch);
// Same using a caller-owned snapshot so `bp_count` and pin lengths cannot diverge across Core 0 updates.
void transpose_bitplanes_rgb_snap(const uint8_t *rgb, uint32_t *dst_planes,
                                  uint8_t num_ch, uint16_t leds_per_ch,
                                  uint8_t use_pin_lengths, const uint16_t pin_lengths[MAX_LED_CHANNELS],
                                  uint16_t max_l);

#endif
