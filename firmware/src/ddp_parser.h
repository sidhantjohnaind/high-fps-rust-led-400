#ifndef DDP_PARSER_H
#define DDP_PARSER_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#define DDP_HEADER_LEN   10
#define DDP_FLAG_VER1    0x40
#define DDP_FLAG_PUSH    0x01
#define DDP_FLAG_QUERY   0x02
#define DDP_FLAG_REPLY   0x04
#define DDP_FLAG_STORAGE 0x08
#define DDP_FLAG_TIME    0x10
#define DDP_ID_DEFAULT     1
#define DDP_ID_ALL         255
#define DDP_TYPE_RGB       0x01
#define DDP_MAX_CHUNK_DATA 1440u
#define DDP_MAX_RANGES     32u

typedef struct {
    uint32_t start;
    uint32_t end;
} ddp_range_t;

typedef struct {
    uint32_t    chunk_mask; // Retained at 0 for compatibility; coverage uses `ranges`.
    ddp_range_t ranges[DDP_MAX_RANGES];
    uint8_t     range_count;
    bool        range_overflow;
    uint8_t     last_seq;
} ddp_rx_state_t;

// Parses a DDP v1 packet into `dst_rgb` (of size `max_bytes`).
// Returns true if `DDP_FLAG_PUSH` is set and the frame should be latched.
bool ddp_ingest_packet(const uint8_t *pkt, size_t len, uint8_t *dst_rgb, size_t max_bytes, ddp_rx_state_t *state);

#endif
