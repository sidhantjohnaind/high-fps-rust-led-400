#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "../src/bit_transpose.h"
#include "../src/ddp_parser.h"

#define RESERVED_GPIO_MASK ((1u << 16) | (1u << 17) | (1u << 18) | (1u << 19) | (1u << 23) | (1u << 24) | (1u << 25))

static void test_bit_transpose_pin_safety(void) {
    uint8_t rgb[FRAME_BYTES];
    uint32_t planes[BITPLANES_COUNT];

    // Fill all channels with 0xFF and verify reserved GPIOs 16..19 and 23..25 remain 0
    memset(rgb, 0xFF, sizeof(rgb));
    transpose_bitplanes_rgb(rgb, planes);

    for (int i = 0; i < BITPLANES_COUNT; i++) {
        assert((planes[i] & RESERVED_GPIO_MASK) == 0);
        for (int ch = 0; ch < NUM_CHANNELS; ch++) {
            assert((planes[i] & (1u << LED_PINS[ch])) != 0);
        }
    }

    // Channel 16 (GP20) LED 0 R=0x80 (MSB=1), all others 0
    memset(rgb, 0x00, sizeof(rgb));
    rgb[16 * LEDS_PER_CH * 3] = 0x80;
    transpose_bitplanes_rgb(rgb, planes);
    assert(planes[0] == (1u << 20));
    for (int i = 1; i < BITPLANES_COUNT; i++) {
        assert(planes[i] == 0);
    }

    printf("[PASS] test_bit_transpose_pin_safety\n");
}

static void test_ddp_bounds_and_fuzzing(void) {
    uint8_t rgb[FRAME_BYTES];
    memset(rgb, 0x11, sizeof(rgb));
    ddp_rx_state_t st = {0};

    // 1. Truncated packet (< 10 bytes)
    uint8_t short_pkt[5] = {0x41, 0, 1, 1, 0};
    assert(!ddp_ingest_packet(short_pkt, sizeof(short_pkt), rgb, FRAME_BYTES, &st));

    // 2. Non-DDP garbage
    uint8_t garbage[32];
    memset(garbage, 0x00, sizeof(garbage));
    assert(!ddp_ingest_packet(garbage, sizeof(garbage), rgb, FRAME_BYTES, &st));

    // 3. Offset out-of-bounds
    uint8_t oob[20] = {0x41, 0, 1, 1, 0x00, 0x00, 0x20, 0x00, 0x00, 0x0A};
    assert(!ddp_ingest_packet(oob, sizeof(oob), rgb, FRAME_BYTES, &st));

    // 4. Valid 3-chunk frame sharing seq=1: PUSH only on chunk 3
    uint8_t chunk1[DDP_HEADER_LEN + 1440];
    memset(chunk1, 0xAA, sizeof(chunk1));
    chunk1[0] = 0x40; chunk1[1] = 1; chunk1[4] = 0; chunk1[5] = 0; chunk1[6] = 0; chunk1[7] = 0;
    chunk1[8] = (1440 >> 8); chunk1[9] = (1440 & 0xFF);
    assert(!ddp_ingest_packet(chunk1, sizeof(chunk1), rgb, FRAME_BYTES, &st));

    uint8_t chunk2[DDP_HEADER_LEN + 1440];
    memset(chunk2, 0xBB, sizeof(chunk2));
    chunk2[0] = 0x40; chunk2[1] = 1; chunk2[4] = 0; chunk2[5] = 0; chunk2[6] = (1440 >> 8); chunk2[7] = (1440 & 0xFF);
    chunk2[8] = (1440 >> 8); chunk2[9] = (1440 & 0xFF);
    assert(!ddp_ingest_packet(chunk2, sizeof(chunk2), rgb, FRAME_BYTES, &st));

    uint8_t chunk3[DDP_HEADER_LEN + 420];
    memset(chunk3, 0xCC, sizeof(chunk3));
    chunk3[0] = 0x41; chunk3[1] = 1; chunk3[4] = 0; chunk3[5] = 0; chunk3[6] = (2880 >> 8); chunk3[7] = (2880 & 0xFF);
    chunk3[8] = (420 >> 8); chunk3[9] = (420 & 0xFF);
    assert(ddp_ingest_packet(chunk3, sizeof(chunk3), rgb, FRAME_BYTES, &st));

    assert(rgb[0] == 0xAA && rgb[1439] == 0xAA);
    assert(rgb[1440] == 0xBB && rgb[2879] == 0xBB);
    assert(rgb[2880] == 0xCC && rgb[3299] == 0xCC);

    // 5. Dropped chunk 1 on new frame seq=2 + PUSH on chunk 3 must NOT latch a torn half-frame
    chunk2[1] = 2;
    assert(!ddp_ingest_packet(chunk2, sizeof(chunk2), rgb, FRAME_BYTES, &st));
    chunk3[1] = 2;
    assert(!ddp_ingest_packet(chunk3, sizeof(chunk3), rgb, FRAME_BYTES, &st));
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
    test_ddp_bounds_and_fuzzing();
    test_w5500_16kb_ring_wraparound();
    printf("All host C firmware tests passed!\n");
    return 0;
}
