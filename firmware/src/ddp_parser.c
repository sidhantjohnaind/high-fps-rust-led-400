#include "ddp_parser.h"
#include <string.h>

bool ddp_ingest_packet(const uint8_t *pkt, size_t len, uint8_t *dst_rgb, size_t max_bytes, ddp_rx_state_t *state) {
    if (!pkt || !dst_rgb || len < DDP_HEADER_LEN) {
        return false;
    }

    uint8_t flags = pkt[0];
    if ((flags & 0xC0) != DDP_FLAG_VER1) {
        return false;
    }

    uint32_t offset = ((uint32_t)pkt[4] << 24) |
                      ((uint32_t)pkt[5] << 16) |
                      ((uint32_t)pkt[6] << 8)  |
                      ((uint32_t)pkt[7]);
    uint16_t data_len = ((uint16_t)pkt[8] << 8) | pkt[9];

    if (offset >= max_bytes || (size_t)DDP_HEADER_LEN + (size_t)data_len > len) {
        return false;
    }

    size_t copy_len = data_len;
    if (offset + copy_len > max_bytes) {
        copy_len = max_bytes - offset;
    }

    memcpy(&dst_rgb[offset], &pkt[DDP_HEADER_LEN], copy_len);

    if (state) {
        uint8_t seq = pkt[1] & 0x0F;
        // All chunks of the same frame share one 4-bit sequence (1..15);
        // a new sequence resets chunk_mask so dropped-PUSH frames never splice.
        if (seq != state->last_seq) {
            state->chunk_mask = 0;
            state->last_seq = seq;
        }

        uint32_t chunk_idx = offset / 1440u;
        if (chunk_idx < 8u) {
            state->chunk_mask |= (uint8_t)(1u << chunk_idx);
        }
    }

    if (flags & DDP_FLAG_PUSH) {
        if (state) {
            state->chunk_mask = 0;
        }
        // Always push on DDP PUSH flag so a single dropped chunk never blanks the entire strip.
        return true;
    }
    return false;
}
