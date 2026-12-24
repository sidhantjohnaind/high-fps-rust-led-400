#ifndef DDP_PARSER_H
#define DDP_PARSER_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#define DDP_HEADER_LEN 10
#define DDP_FLAG_VER1  0x40
#define DDP_FLAG_PUSH  0x01

typedef struct {
    uint8_t chunk_mask;
    uint8_t last_seq;
} ddp_rx_state_t;

// Parses a DDP v1 packet into `dst_rgb` (of size `max_bytes`).
// Returns true if `DDP_FLAG_PUSH` is set and the frame should be latched.
bool ddp_ingest_packet(const uint8_t *pkt, size_t len, uint8_t *dst_rgb, size_t max_bytes, ddp_rx_state_t *state);

#endif
