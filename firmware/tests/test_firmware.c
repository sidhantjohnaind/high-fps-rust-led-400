#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "../src/bit_transpose.h"
#include "../src/ddp_parser.h"

#define RESERVED_GPIO_MASK ((1u << 16) | (1u << 17) | (1u << 18) | (1u << 19) | (1u << 23) | (1u << 24) | (1u << 25))

static void test_bit_transpose_pin_safety(void) {
    static uint8_t rgb[MAX_FRAME_BYTES];
    static uint32_t planes[MAX_BITPLANES];

    g_use_pin_lengths = 0;

    // Fill all channels with 0xFF and verify reserved GPIOs 16..19 and 23..25 remain 0
    memset(rgb, 0xFF, sizeof(rgb));
    transpose_bitplanes_rgb(rgb, planes, MAX_LED_CHANNELS, MAX_LEDS_PER_CH);

    for (int i = 0; i < MAX_BITPLANES; i++) {
        assert((planes[i] & RESERVED_GPIO_MASK) == 0);
        for (int ch = 0; ch < MAX_LED_CHANNELS; ch++) {
            assert((planes[i] & (1u << LED_PINS[ch])) != 0);
        }
    }

    // Channel 16 (GP20) LED 0 R=0x80 (MSB=1), all others 0
    memset(rgb, 0x00, sizeof(rgb));
    rgb[16 * MAX_LEDS_PER_CH * 3] = 0x80;
    transpose_bitplanes_rgb(rgb, planes, MAX_LED_CHANNELS, MAX_LEDS_PER_CH);
    assert(planes[0] == (1u << 20));
    for (int i = 1; i < MAX_BITPLANES; i++) {
        assert(planes[i] == 0);
    }

    printf("[PASS] test_bit_transpose_pin_safety\n");
}

static void test_bit_transpose_pin_lengths(void) {
    static uint8_t rgb[MAX_FRAME_BYTES];
    static uint32_t planes[MAX_BITPLANES];

    memset(rgb, 0x00, sizeof(rgb));
    memset(planes, 0x00, sizeof(planes));
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        g_pin_lengths[i] = 0;
    }

    // Variable lengths: ch0 (GP0)=2, ch1 (GP1)=0, ch2 (GP2)=3, ch16 (GP20)=1 -> max_l=3, total=6 LEDs
    g_pin_lengths[0]  = 2;
    g_pin_lengths[2]  = 3;
    g_pin_lengths[16] = 1;
    g_use_pin_lengths = 1;

    // Packed RGB order follows active channels: ch0 (LED 0..1), ch2 (LED 2..4), ch16 (LED 5)
    rgb[0 * 3 + 0] = 0x80; // ch0 LED 0 R MSB -> planes[0] bit GP0
    rgb[1 * 3 + 1] = 0x40; // ch0 LED 1 G bit6 -> planes[24 + 9] bit GP0
    rgb[2 * 3 + 2] = 0x01; // ch2 LED 0 B LSB -> planes[23] bit GP2
    rgb[4 * 3 + 0] = 0x80; // ch2 LED 2 R MSB -> planes[48] bit GP2
    rgb[5 * 3 + 0] = 0xFF; // ch16 LED 0 R=0xFF
    rgb[5 * 3 + 1] = 0xFF; // ch16 LED 0 G=0xFF
    rgb[5 * 3 + 2] = 0xFF; // ch16 LED 0 B=0xFF

    transpose_bitplanes_rgb(rgb, planes, MAX_LED_CHANNELS, 3);

    const size_t bp_count = 3u * 24u;
    for (size_t i = 0; i < bp_count; i++) {
        assert((planes[i] & RESERVED_GPIO_MASK) == 0);
        assert((planes[i] & (1u << LED_PINS[1])) == 0); // ch1 length 0 stays dark
    }
    assert(planes[0] == ((1u << 0) | (1u << 20)));
    assert(planes[23] == ((1u << 2) | (1u << 20)));
    assert(planes[24 + 9] == (1u << 0)); // ch16 has only 1 LED
    assert(planes[48] == (1u << 2));     // ch2 LED 2 only

    // Restore uniform mode for subsequent tests
    g_use_pin_lengths = 0;
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        g_pin_lengths[i] = 0;
    }

    printf("[PASS] test_bit_transpose_pin_lengths\n");
}

static void test_ddp_bounds_and_fuzzing(void) {
    static uint8_t rgb[MAX_FRAME_BYTES];
    memset(rgb, 0x11, sizeof(rgb));
    ddp_rx_state_t st = {0};

    // 1. Truncated packet (< 10 bytes)
    uint8_t short_pkt[5] = {0x41, 0, DDP_TYPE_RGB, DDP_ID_DEFAULT, 0};
    assert(!ddp_ingest_packet(short_pkt, sizeof(short_pkt), rgb, MAX_FRAME_BYTES, &st));

    // 2. Non-DDP garbage
    uint8_t garbage[32];
    memset(garbage, 0x00, sizeof(garbage));
    assert(!ddp_ingest_packet(garbage, sizeof(garbage), rgb, MAX_FRAME_BYTES, &st));

    // 3. Offset out-of-bounds
    uint8_t oob[20] = {0x41, 0, DDP_TYPE_RGB, DDP_ID_DEFAULT, 0x00, 0x00, 0x80, 0x00, 0x00, 0x0A};
    assert(!ddp_ingest_packet(oob, sizeof(oob), rgb, MAX_FRAME_BYTES, &st));

    // 3b. Empty payload (data_len == 0) with PUSH must be ignored
    uint8_t empty_push[DDP_HEADER_LEN] = {0x41, 1, DDP_TYPE_RGB, DDP_ID_DEFAULT, 0, 0, 0, 0, 0, 0};
    assert(!ddp_ingest_packet(empty_push, sizeof(empty_push), rgb, MAX_FRAME_BYTES, &st));

    // 3c. Invalid data type must be rejected
    uint8_t bad_type[DDP_HEADER_LEN + 3] = {0x41, 1, 0xAA, DDP_ID_DEFAULT, 0, 0, 0, 0, 0, 3, 1, 2, 3};
    assert(!ddp_ingest_packet(bad_type, sizeof(bad_type), rgb, MAX_FRAME_BYTES, &st));

    // 4. Valid 3-chunk frame sharing seq=1: PUSH only on chunk 3
    uint8_t chunk1[DDP_HEADER_LEN + 1440];
    memset(chunk1, 0xAA, sizeof(chunk1));
    chunk1[0] = 0x40; chunk1[1] = 1; chunk1[2] = DDP_TYPE_RGB; chunk1[3] = DDP_ID_DEFAULT;
    chunk1[4] = 0; chunk1[5] = 0; chunk1[6] = 0; chunk1[7] = 0;
    chunk1[8] = (1440 >> 8); chunk1[9] = (1440 & 0xFF);
    assert(!ddp_ingest_packet(chunk1, sizeof(chunk1), rgb, MAX_FRAME_BYTES, &st));

    uint8_t chunk2[DDP_HEADER_LEN + 1440];
    memset(chunk2, 0xBB, sizeof(chunk2));
    chunk2[0] = 0x40; chunk2[1] = 1; chunk2[2] = DDP_TYPE_RGB; chunk2[3] = DDP_ID_DEFAULT;
    chunk2[4] = 0; chunk2[5] = 0; chunk2[6] = (1440 >> 8); chunk2[7] = (1440 & 0xFF);
    chunk2[8] = (1440 >> 8); chunk2[9] = (1440 & 0xFF);
    assert(!ddp_ingest_packet(chunk2, sizeof(chunk2), rgb, MAX_FRAME_BYTES, &st));

    uint8_t chunk3[DDP_HEADER_LEN + 420];
    memset(chunk3, 0xCC, sizeof(chunk3));
    chunk3[0] = 0x41; chunk3[1] = 1; chunk3[2] = DDP_TYPE_RGB; chunk3[3] = DDP_ID_DEFAULT;
    chunk3[4] = 0; chunk3[5] = 0; chunk3[6] = (2880 >> 8); chunk3[7] = (2880 & 0xFF);
    chunk3[8] = (420 >> 8); chunk3[9] = (420 & 0xFF);
    assert(ddp_ingest_packet(chunk3, sizeof(chunk3), rgb, MAX_FRAME_BYTES, &st));

    assert(rgb[0] == 0xAA && rgb[1439] == 0xAA);
    assert(rgb[1440] == 0xBB && rgb[2879] == 0xBB);
    assert(rgb[2880] == 0xCC && rgb[3299] == 0xCC);

    // 5. Dropped chunk 1 on new frame seq=2 + PUSH on chunk 3 must NOT latch a torn half-frame
    chunk2[1] = 2;
    assert(!ddp_ingest_packet(chunk2, sizeof(chunk2), rgb, MAX_FRAME_BYTES, &st));
    chunk3[1] = 2;
    assert(!ddp_ingest_packet(chunk3, sizeof(chunk3), rgb, MAX_FRAME_BYTES, &st));
    assert(st.chunk_mask == 0);

    // 6. seq=0 means "sequence unused" and still latches on PUSH
    uint8_t seq0_pkt[DDP_HEADER_LEN + 6] = {
        0x41, 0, DDP_TYPE_RGB, DDP_ID_DEFAULT, 0, 0, 0, 0, 0, 6, 1, 2, 3, 4, 5, 6
    };
    assert(ddp_ingest_packet(seq0_pkt, sizeof(seq0_pkt), rgb, MAX_FRAME_BYTES, &st));
    assert(st.chunk_mask == 0);

    // 7. 10-chunk frame (>8 chunks) exercises widened uint32_t chunk_mask
    uint8_t big_pkt[DDP_HEADER_LEN + 1440];
    memset(big_pkt, 0x55, sizeof(big_pkt));
    for (uint32_t c = 0; c < 10; c++) {
        uint32_t off = c * 1440u;
        big_pkt[0] = (c == 9) ? 0x41 : 0x40;
        big_pkt[1] = 3;
        big_pkt[2] = DDP_TYPE_RGB;
        big_pkt[3] = DDP_ID_DEFAULT;
        big_pkt[4] = (uint8_t)(off >> 24);
        big_pkt[5] = (uint8_t)(off >> 16);
        big_pkt[6] = (uint8_t)(off >> 8);
        big_pkt[7] = (uint8_t)(off & 0xFF);
        big_pkt[8] = (1440 >> 8);
        big_pkt[9] = (1440 & 0xFF);
        bool pushed = ddp_ingest_packet(big_pkt, sizeof(big_pkt), rgb, MAX_FRAME_BYTES, &st);
        assert(pushed == (c == 9));
    }
    assert(st.chunk_mask == 0);

    printf("[PASS] test_ddp_bounds_and_fuzzing\n");
}

static void test_w5500_16kb_ring_wraparound(void) {
    uint8_t ring[16384];
    uint16_t wr = 0xFFF0; // Start near 16-bit 0xFFFF -> 0x0000 wrap boundary
    uint16_t rd = wr;

    for (int f = 0; f < 10000; f++) {
        uint8_t pattern = (uint8_t)(f & 0xFF);
        uint16_t pkt_len = 1450;
        uint8_t hdr[8] = {192, 168, 1, 10, 0x0F, 0xD0, (uint8_t)(pkt_len >> 8), (uint8_t)(pkt_len & 0xFF)};

        for (int i = 0; i < 8; i++) {
            ring[(uint16_t)(wr + i) & 0x3FFF] = hdr[i];
        }
        for (int i = 0; i < pkt_len; i++) {
            ring[(uint16_t)(wr + 8 + i) & 0x3FFF] = pattern;
        }
        wr = (uint16_t)(wr + 8 + pkt_len);

        uint8_t rx_hdr[8];
        for (int i = 0; i < 8; i++) {
            rx_hdr[i] = ring[(uint16_t)(rd + i) & 0x3FFF];
        }
        uint16_t rx_len = ((uint16_t)rx_hdr[6] << 8) | rx_hdr[7];
        assert(rx_len == pkt_len);
        for (int i = 0; i < rx_len; i++) {
            assert(ring[(uint16_t)(rd + 8 + i) & 0x3FFF] == pattern);
        }
        rd = (uint16_t)(rd + 8 + rx_len);
        assert(rd == wr);
    }

    printf("[PASS] test_w5500_16kb_ring_wraparound (10,000 frames across 0xFFFF->0x0000)\n");
}

int main(void) {
    test_bit_transpose_pin_safety();
    test_bit_transpose_pin_lengths();
    test_ddp_bounds_and_fuzzing();
    test_w5500_16kb_ring_wraparound();
    printf("All host C firmware tests passed!\n");
    return 0;
}
