#include "ddp_parser.h"
#include <string.h>

static inline void ddp_state_reset_coverage(ddp_rx_state_t *state) {
    state->chunk_mask = 0u;
    state->range_count = 0u;
    state->range_overflow = false;
}

static void ddp_state_add_range(ddp_rx_state_t *state, uint32_t start, uint32_t end) {
    if (start >= end) {
        return;
    }

    if (state->range_count == 0u) {
        state->ranges[0].start = start;
        state->ranges[0].end = end;
        state->range_count = 1u;
        return;
    }

    // Fast path for in-order / adjacent tail appends.
    ddp_range_t *last = &state->ranges[state->range_count - 1u];
    if (start >= last->start && start <= last->end) {
        if (end > last->end) {
            last->end = end;
        }
        return;
    }
    if (start > last->end) {
        if (state->range_count < DDP_MAX_RANGES) {
            state->ranges[state->range_count].start = start;
            state->ranges[state->range_count].end = end;
            state->range_count++;
        } else {
            state->range_overflow = true;
        }
        return;
    }

    uint8_t i = 0u;
    while (i < state->range_count && state->ranges[i].end < start) {
        i++;
    }

    uint8_t j = i;
    uint32_t merged_start = start;
    uint32_t merged_end = end;
    while (j < state->range_count && state->ranges[j].start <= merged_end) {
        if (state->ranges[j].start < merged_start) {
            merged_start = state->ranges[j].start;
        }
        if (state->ranges[j].end > merged_end) {
            merged_end = state->ranges[j].end;
        }
        j++;
    }

    if (j > i) {
        state->ranges[i].start = merged_start;
        state->ranges[i].end = merged_end;
        uint8_t remove = (uint8_t)(j - i - 1u);
        if (remove > 0u) {
            for (uint8_t k = (uint8_t)(i + 1u); (uint8_t)(k + remove) < state->range_count; k++) {
                state->ranges[k] = state->ranges[k + remove];
            }
            state->range_count = (uint8_t)(state->range_count - remove);
        }
    } else {
        if (state->range_count >= DDP_MAX_RANGES) {
            state->range_overflow = true;
            return;
        }
        for (uint8_t k = state->range_count; k > i; k--) {
            state->ranges[k] = state->ranges[k - 1u];
        }
        state->ranges[i].start = start;
        state->ranges[i].end = end;
        state->range_count++;
    }
}

bool ddp_ingest_packet(const uint8_t *pkt, size_t len, uint8_t *dst_rgb, size_t max_bytes, ddp_rx_state_t *state) {
    if (!pkt || !dst_rgb || len < DDP_HEADER_LEN) {
        return false;
    }

    uint8_t flags = pkt[0];
    if ((flags & 0xC0) != DDP_FLAG_VER1) {
        return false;
    }
    if ((flags & (DDP_FLAG_QUERY | DDP_FLAG_REPLY | DDP_FLAG_STORAGE)) != 0) {
        return false;
    }

    size_t hdr_len = (flags & DDP_FLAG_TIME) ? 14u : (size_t)DDP_HEADER_LEN;
    if (len < hdr_len) {
        return false;
    }

    uint8_t data_type = pkt[2];
    if (data_type != 0x00u && data_type != DDP_TYPE_RGB && data_type != 0x0Bu) {
        return false;
    }

    uint8_t dst_id = pkt[3];
    if (dst_id != DDP_ID_DEFAULT && dst_id != DDP_ID_ALL) {
        return false;
    }

    uint32_t offset = ((uint32_t)pkt[4] << 24) |
                      ((uint32_t)pkt[5] << 16) |
                      ((uint32_t)pkt[6] << 8)  |
                      ((uint32_t)pkt[7]);
    uint16_t data_len = (uint16_t)(((uint16_t)pkt[8] << 8) | pkt[9]);

    if (data_len == 0u) {
        // Ignore empty payloads so a 0-byte PUSH cannot latch stale staging data.
        return false;
    }
    if (offset >= max_bytes || (size_t)data_len > (len - hdr_len)) {
        return false;
    }

    size_t copy_len = data_len;
    if (copy_len > max_bytes - offset) {
        copy_len = max_bytes - offset;
    }
    if (copy_len > (size_t)(UINT32_MAX - offset)) {
        return false;
    }

    memcpy(&dst_rgb[offset], &pkt[hdr_len], copy_len);

    if (state) {
        uint8_t seq = pkt[1] & 0x0Fu;
        if (seq == 0u) {
            // DDP v1 treats seq == 0 as "sequence unused".
            state->last_seq = 0u;
            if (flags & DDP_FLAG_PUSH) {
                ddp_state_reset_coverage(state);
                return true;
            }
            return false;
        }

        if (seq != state->last_seq) {
            ddp_state_reset_coverage(state);
            state->last_seq = seq;
        }

        uint32_t end_byte = offset + (uint32_t)copy_len;
        ddp_state_add_range(state, offset, end_byte);

        if (flags & DDP_FLAG_PUSH) {
            bool complete = !state->range_overflow &&
                            state->range_count == 1u &&
                            state->ranges[0].start == 0u &&
                            state->ranges[0].end >= end_byte;
            ddp_state_reset_coverage(state);
            // Hold last complete frame instead of latching torn partial frames.
            return complete;
        }
        return false;
    }

    return (flags & DDP_FLAG_PUSH) != 0u;
}
