#include "ota.h"
#include "w5500.h"
#include "bit_transpose.h"

#include <string.h>
#include "pico/stdlib.h"
#include "pico/multicore.h"
#include "hardware/flash.h"
#include "hardware/sync.h"
#include "hardware/watchdog.h"

// RP2040 2 MB flash layout:
//   0x000000 .. 0x0FFFFF (1 MB): Running App (Slot A)
//   0x100000 .. 0x1DFFFF (896 KB): OTA Staging (Slot B)
//   0x1F0000 .. 0x1F0FFF (4 KB): Runtime Config (pins, leds_per_ch)
//   0x1F1000 .. 0x1F1FFF (4 KB): Hold Last State toggle flag (RAM-only hold; frames are never written to flash)
#define OTA_STAGE_OFFSET       (0x100000u)
#define OTA_MAX_SIZE           (0x0E0000u)
#define OTA_MAX_PAGES          (OTA_MAX_SIZE / FLASH_PAGE_SIZE)
#define OTA_PAGE_BITMAP_BYTES  ((OTA_MAX_PAGES + 7u) / 8u) // 448 B for 896 KB in 256 B pages
#define OTA_MIN_IMAGE_SIZE     (264u) // 256 B boot2 + initial SP (4 B) + reset vector (4 B)
#define OTA_SESSION_TIMEOUT_US (30000000u) // 30s idle auto-abort
#define CFG_FLASH_OFFSET       (0x1F0000u)
#define HOLD_FLASH_OFFSET      (0x1F1000u)
#define HOLD_MAGIC             (0x48464853u) // "HFHS"
#define CFG_MAGIC          (0x48465243u) // "HFRC" (v1 uniform)
#define CFG_V2_MAGIC       (0x48465232u) // "HFR2" (v2 per-GPIO pin_lengths)

#define OTA_MAGIC_0        'H'
#define OTA_MAGIC_1        'F'
#define OTA_MAGIC_2        'O'
#define OTA_MAGIC_3        'T'

#define OTA_CMD_BEGIN      1u
#define OTA_CMD_DATA       2u
#define OTA_CMD_COMMIT     3u
#define OTA_CMD_CFG        4u
#define OTA_CMD_PIN_CFG    5u
#define OTA_CMD_HOLD_STATE 6u
#define OTA_CMD_ACK_MASK   0x80u

volatile uint8_t g_hold_last_state = 0;

typedef struct {
    uint32_t magic;
    uint8_t  enabled;
    uint8_t  rsv[3];
    uint32_t crc32;
} persisted_hold_t;

typedef struct {
    uint32_t magic;
    uint8_t  num_channels;
    uint8_t  rsv;
    uint16_t leds_per_ch;
    uint32_t crc32;
} persisted_cfg_t;

typedef struct {
    uint32_t magic;
    uint8_t  num_channels;
    uint8_t  use_pin_lengths;
    uint16_t max_leds_per_ch;
    uint16_t pin_lengths[MAX_LED_CHANNELS];
    uint32_t crc32;
} persisted_cfg_v2_t;

static uint32_t ota_total_len = 0;
static uint32_t ota_expected_crc = 0;
static uint32_t ota_bytes_written = 0;
static bool     ota_active = false;
static uint8_t  ota_owner_ip[4] = {0};
static uint16_t ota_owner_port = 0;
static uint64_t ota_last_activity_us = 0;
static uint8_t  ota_page_bitmap[OTA_PAGE_BITMAP_BYTES];

static bool ip_is_valid_unicast_src(const uint8_t ip[4]) {
    uint32_t v = ((uint32_t)ip[0] << 24) |
                 ((uint32_t)ip[1] << 16) |
                 ((uint32_t)ip[2] << 8)  |
                 (uint32_t)ip[3];
    return v != 0x00000000u && v != 0xFFFFFFFFu && (ip[0] & 0xF0u) != 0xE0u;
}

static bool ota_all_pages_received(uint32_t total_len) {
    if (total_len == 0u || total_len > OTA_MAX_SIZE) return false;
    uint32_t total_pages = (total_len + FLASH_PAGE_SIZE - 1u) / FLASH_PAGE_SIZE;
    for (uint32_t pg = 0u; pg < total_pages; pg++) {
        if ((ota_page_bitmap[pg >> 3] & (uint8_t)(1u << (pg & 7u))) == 0u) {
            return false;
        }
    }
    return true;
}

static bool ota_sender_matches(const uint8_t src_ip[4], uint16_t src_port) {
    return memcmp(ota_owner_ip, src_ip, 4) == 0 && ota_owner_port == src_port;
}

static void ota_reset_session(void) {
    ota_active = false;
    ota_total_len = 0;
    ota_expected_crc = 0;
    ota_bytes_written = 0;
    memset(ota_owner_ip, 0, sizeof(ota_owner_ip));
    ota_owner_port = 0;
    ota_last_activity_us = 0;
    memset(ota_page_bitmap, 0, sizeof(ota_page_bitmap));
}

static void ota_expire_if_idle(void) {
    if (ota_active && (time_us_64() - ota_last_activity_us) >= OTA_SESSION_TIMEOUT_US) {
        ota_reset_session();
    }
}

static uint32_t crc32_compute(const uint8_t *data, size_t len) {
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0; i < len; i++) {
        crc ^= data[i];
        for (int b = 0; b < 8; b++) {
            uint32_t mask = -(int32_t)(crc & 1u);
            crc = (crc >> 1) ^ (0xEDB88320u & mask);
        }
    }
    return ~crc;
}

// RP2040 boot2 CRC32: polynomial 0x04C11DB7, init 0xFFFFFFFF, no reflect, no xorout.
static uint32_t rp2040_boot2_crc32(const uint8_t *data, size_t len) {
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0; i < len; i++) {
        crc ^= ((uint32_t)data[i] << 24);
        for (int b = 0; b < 8; b++) {
            if (crc & 0x80000000u) {
                crc = (crc << 1) ^ 0x04C11DB7u;
            } else {
                crc <<= 1;
            }
        }
    }
    return crc;
}

static uint32_t read_u32_le(const uint8_t *p) {
    return (uint32_t)p[0]
         | ((uint32_t)p[1] << 8)
         | ((uint32_t)p[2] << 16)
         | ((uint32_t)p[3] << 24);
}

static uint16_t read_u16_le(const uint8_t *p) {
    return (uint16_t)p[0] | ((uint16_t)p[1] << 8);
}

static void write_u32_le(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xFFu);
    p[1] = (uint8_t)((v >> 8) & 0xFFu);
    p[2] = (uint8_t)((v >> 16) & 0xFFu);
    p[3] = (uint8_t)((v >> 24) & 0xFFu);
}

void ota_load_saved_config(void) {
    const uint8_t *base = (const uint8_t *)(XIP_BASE + CFG_FLASH_OFFSET);
    uint32_t magic = read_u32_le(base);

    if (magic == CFG_V2_MAGIC) {
        const persisted_cfg_v2_t *v2 = (const persisted_cfg_v2_t *)base;
        uint32_t expected = crc32_compute((const uint8_t *)v2, offsetof(persisted_cfg_v2_t, crc32));
        if (v2->crc32 != expected) return;
        size_t total = 0;
        uint16_t max_l = 0;
        uint8_t active_ch = 0;
        for (int i = 0; i < MAX_LED_CHANNELS; i++) {
            uint16_t l = v2->pin_lengths[i];
            if (l > MAX_LEDS_PER_CH) return;
            total += (size_t)l;
            if (l > max_l) max_l = l;
            if (l > 0) active_ch++;
        }
        if (total == 0 || total > MAX_FRAME_LEDS) return;
        for (int i = 0; i < MAX_LED_CHANNELS; i++) {
            g_pin_lengths[i] = v2->pin_lengths[i];
        }
        g_use_pin_lengths = 1;
        g_num_channels = active_ch ? active_ch : 1;
        g_leds_per_ch = max_l;
        return;
    }

    const persisted_cfg_t *saved = (const persisted_cfg_t *)base;
    if (saved->magic != CFG_MAGIC) return;
    if (saved->num_channels == 0 || saved->num_channels > MAX_LED_CHANNELS) return;
    if (saved->leds_per_ch == 0 || saved->leds_per_ch > MAX_LEDS_PER_CH) return;
    if ((size_t)saved->num_channels * (size_t)saved->leds_per_ch > MAX_FRAME_LEDS) return;
    uint32_t expected = crc32_compute((const uint8_t *)saved, offsetof(persisted_cfg_t, crc32));
    if (saved->crc32 != expected) return;
    g_use_pin_lengths = 0;
    g_num_channels = saved->num_channels;
    g_leds_per_ch  = saved->leds_per_ch;
}

static bool save_runtime_config(uint8_t num_ch, uint16_t leds_per_ch) {
    uint8_t page[FLASH_PAGE_SIZE];
    memset(page, 0xFF, sizeof(page));
    persisted_cfg_t cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.magic = CFG_MAGIC;
    cfg.num_channels = num_ch;
    cfg.rsv = 0;
    cfg.leds_per_ch = leds_per_ch;
    cfg.crc32 = crc32_compute((const uint8_t *)&cfg, offsetof(persisted_cfg_t, crc32));
    memcpy(page, &cfg, sizeof(cfg));

    const uint8_t *flash_cfg = (const uint8_t *)(XIP_BASE + CFG_FLASH_OFFSET);
    bool flash_matches = (memcmp(flash_cfg, &cfg, sizeof(cfg)) == 0);
    bool ram_matches = (g_use_pin_lengths == 0 && g_num_channels == num_ch && g_leds_per_ch == leds_per_ch);
    if (flash_matches && ram_matches) {
        return false;
    }

    multicore_lockout_start_blocking();
    g_use_pin_lengths = 0;
    g_num_channels = num_ch;
    g_leds_per_ch  = leds_per_ch;
    if (!flash_matches) {
        uint32_t ints = save_and_disable_interrupts();
        flash_range_erase(CFG_FLASH_OFFSET, FLASH_SECTOR_SIZE);
        flash_range_program(CFG_FLASH_OFFSET, page, FLASH_PAGE_SIZE);
        restore_interrupts(ints);
    }
    multicore_lockout_end_blocking();
    return true;
}

static bool save_pin_lengths_config(const uint16_t lengths[MAX_LED_CHANNELS], uint8_t active_ch, uint16_t max_l) {
    uint8_t page[FLASH_PAGE_SIZE];
    memset(page, 0xFF, sizeof(page));
    persisted_cfg_v2_t cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.magic = CFG_V2_MAGIC;
    cfg.num_channels = active_ch;
    cfg.use_pin_lengths = 1;
    cfg.max_leds_per_ch = max_l;
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        cfg.pin_lengths[i] = lengths[i];
    }
    cfg.crc32 = crc32_compute((const uint8_t *)&cfg, offsetof(persisted_cfg_v2_t, crc32));
    memcpy(page, &cfg, sizeof(cfg));

    const uint8_t *flash_cfg = (const uint8_t *)(XIP_BASE + CFG_FLASH_OFFSET);
    bool flash_matches = (memcmp(flash_cfg, &cfg, sizeof(cfg)) == 0);
    bool ram_matches = (g_use_pin_lengths == 1 && g_num_channels == active_ch && g_leds_per_ch == max_l);
    if (ram_matches) {
        for (int i = 0; i < MAX_LED_CHANNELS; i++) {
            if (g_pin_lengths[i] != lengths[i]) {
                ram_matches = false;
                break;
            }
        }
    }
    if (flash_matches && ram_matches) {
        return false;
    }

    multicore_lockout_start_blocking();
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        g_pin_lengths[i] = lengths[i];
    }
    g_use_pin_lengths = 1;
    g_num_channels = active_ch;
    g_leds_per_ch = max_l;
    if (!flash_matches) {
        uint32_t ints = save_and_disable_interrupts();
        flash_range_erase(CFG_FLASH_OFFSET, FLASH_SECTOR_SIZE);
        flash_range_program(CFG_FLASH_OFFSET, page, FLASH_PAGE_SIZE);
        restore_interrupts(ints);
    }
    multicore_lockout_end_blocking();
    return true;
}

static void send_ack(uint8_t sock, const uint8_t dst_ip[4], uint16_t dst_port, uint8_t cmd, uint8_t ok, uint32_t val) {
    uint8_t pkt[12];
    pkt[0] = OTA_MAGIC_0;
    pkt[1] = OTA_MAGIC_1;
    pkt[2] = OTA_MAGIC_2;
    pkt[3] = OTA_MAGIC_3;
    pkt[4] = (uint8_t)(cmd | OTA_CMD_ACK_MASK);
    pkt[5] = ok;
    pkt[6] = 0;
    pkt[7] = 0;
    write_u32_le(&pkt[8], val);
    (void)w5500_send_udp_to(sock, dst_ip, dst_port, pkt, sizeof(pkt));
}

static void __no_inline_not_in_flash_func(ota_apply_and_reboot)(uint32_t total_len) {
    uint32_t erase_len = (total_len + FLASH_SECTOR_SIZE - 1u) & ~(FLASH_SECTOR_SIZE - 1u);
    uint8_t page[FLASH_PAGE_SIZE];
    const uint8_t *src = (const uint8_t *)(XIP_BASE + OTA_STAGE_OFFSET);

    save_and_disable_interrupts();
    for (uint32_t eoff = 0; eoff < erase_len; eoff += FLASH_SECTOR_SIZE) {
        watchdog_update();
        flash_range_erase(eoff, FLASH_SECTOR_SIZE);
    }

    for (uint32_t off = 0; off < total_len; off += FLASH_PAGE_SIZE) {
        watchdog_update();
        size_t n = total_len - off;
        if (n > FLASH_PAGE_SIZE) n = FLASH_PAGE_SIZE;
        memset(page, 0xFF, sizeof(page));
        memcpy(page, src + off, n);
        flash_range_program(off, page, FLASH_PAGE_SIZE);
    }

    watchdog_reboot(0, 0, 0);
    while (true) {
        tight_loop_contents();
    }
}

bool ota_is_active(void) {
    ota_expire_if_idle();
    return ota_active;
}

void ota_load_hold_state(void) {
    const persisted_hold_t *saved = (const persisted_hold_t *)(XIP_BASE + HOLD_FLASH_OFFSET);
    if (saved->magic != HOLD_MAGIC) {
        g_hold_last_state = 0;
        return;
    }
    uint32_t expected = crc32_compute((const uint8_t *)saved, offsetof(persisted_hold_t, crc32));
    if (saved->crc32 != expected) {
        g_hold_last_state = 0;
        return;
    }
    g_hold_last_state = saved->enabled ? 1u : 0u;
}

static void save_hold_state(uint8_t enabled) {
    uint8_t page[FLASH_PAGE_SIZE];
    memset(page, 0xFF, sizeof(page));
    persisted_hold_t st;
    memset(&st, 0, sizeof(st));
    st.magic = HOLD_MAGIC;
    st.enabled = enabled ? 1u : 0u;
    st.crc32 = crc32_compute((const uint8_t *)&st, offsetof(persisted_hold_t, crc32));
    memcpy(page, &st, sizeof(st));

    const uint8_t *flash_hold = (const uint8_t *)(XIP_BASE + HOLD_FLASH_OFFSET);
    if (memcmp(flash_hold, &st, sizeof(st)) == 0) {
        g_hold_last_state = st.enabled;
        return;
    }

    multicore_lockout_start_blocking();
    g_hold_last_state = st.enabled;
    uint32_t ints = save_and_disable_interrupts();
    flash_range_erase(HOLD_FLASH_OFFSET, FLASH_SECTOR_SIZE);
    flash_range_program(HOLD_FLASH_OFFSET, page, FLASH_PAGE_SIZE);
    restore_interrupts(ints);
    multicore_lockout_end_blocking();
}

bool ota_handle_packet(
    uint8_t sock,
    const uint8_t *buf,
    size_t len,
    const uint8_t src_ip[4],
    uint16_t src_port,
    bool *cfg_changed,
    bool *hold_changed
) {
    if (cfg_changed) *cfg_changed = false;
    if (hold_changed) *hold_changed = false;
    ota_expire_if_idle();
    if (!buf || !src_ip || len < 8) return false;
    if (!ip_is_valid_unicast_src(src_ip)) return false;
    if (buf[0] != OTA_MAGIC_0 || buf[1] != OTA_MAGIC_1 || buf[2] != OTA_MAGIC_2 || buf[3] != OTA_MAGIC_3) {
        return false;
    }

    uint8_t cmd = buf[4];

    if (cmd == OTA_CMD_HOLD_STATE) {
        if (ota_active && !ota_sender_matches(src_ip, src_port)) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint8_t enabled = buf[5] ? 1u : 0u;
        save_hold_state(enabled);
        if (hold_changed) *hold_changed = true;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, (uint32_t)enabled);
        return false;
    }

    if (cmd == OTA_CMD_CFG) {
        if (ota_active && !ota_sender_matches(src_ip, src_port)) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint8_t num_ch = buf[5];
        uint16_t leds_per_ch = read_u16_le(&buf[6]);
        if (num_ch == 0 || num_ch > MAX_LED_CHANNELS ||
            leds_per_ch == 0 || leds_per_ch > MAX_LEDS_PER_CH ||
            (size_t)num_ch * (size_t)leds_per_ch > MAX_FRAME_LEDS) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        bool changed = save_runtime_config(num_ch, leds_per_ch);
        if (cfg_changed) *cfg_changed = changed;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, ((uint32_t)num_ch << 16) | leds_per_ch);
        return false;
    }

    if (cmd == OTA_CMD_PIN_CFG) {
        if (ota_active && !ota_sender_matches(src_ip, src_port)) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint8_t count = buf[5];
        if (count == 0 || count > MAX_LED_CHANNELS || len < (size_t)(8 + count * 2)) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint16_t new_lens[MAX_LED_CHANNELS];
        memset(new_lens, 0, sizeof(new_lens));
        size_t total = 0;
        uint16_t max_l = 0;
        uint8_t active_ch = 0;
        for (int i = 0; i < count; i++) {
            uint16_t l = read_u16_le(&buf[8 + i * 2]);
            if (l > MAX_LEDS_PER_CH) {
                send_ack(sock, src_ip, src_port, cmd, 0, (uint32_t)i);
                return false;
            }
            new_lens[i] = l;
            total += (size_t)l;
            if (l > max_l) max_l = l;
            if (l > 0) active_ch++;
        }
        if (total == 0 || total > MAX_FRAME_LEDS) {
            send_ack(sock, src_ip, src_port, cmd, 0, (uint32_t)total);
            return false;
        }
        uint8_t active_ch_safe = active_ch ? active_ch : 1;
        bool changed = save_pin_lengths_config(new_lens, active_ch_safe, max_l);
        if (cfg_changed) *cfg_changed = changed;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, ((uint32_t)max_l << 16) | (uint32_t)total);
        return false;
    }

    if (cmd == OTA_CMD_BEGIN) {
        if (len < 16) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint32_t total = read_u32_le(&buf[8]);
        uint32_t crc   = read_u32_le(&buf[12]);
        if (total < OTA_MIN_IMAGE_SIZE || total > OTA_MAX_SIZE) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        if (ota_active) {
            if (!ota_sender_matches(src_ip, src_port)) {
                send_ack(sock, src_ip, src_port, cmd, 0, 0);
                return false;
            }
            // Ignore duplicate BEGIN retries (even after chunks arrived) so Slot B is not wiped.
            if (total == ota_total_len && crc == ota_expected_crc) {
                ota_last_activity_us = time_us_64();
                send_ack(sock, src_ip, src_port, cmd, 1, total);
                return false;
            }
        }
        uint32_t erase_len = (total + FLASH_SECTOR_SIZE - 1u) & ~(FLASH_SECTOR_SIZE - 1u);
        for (uint32_t eoff = 0; eoff < erase_len; eoff += FLASH_SECTOR_SIZE) {
            watchdog_update();
            multicore_lockout_start_blocking();
            uint32_t ints = save_and_disable_interrupts();
            flash_range_erase(OTA_STAGE_OFFSET + eoff, FLASH_SECTOR_SIZE);
            restore_interrupts(ints);
            multicore_lockout_end_blocking();
            sleep_us(200);
        }

        ota_total_len = total;
        ota_expected_crc = crc;
        ota_bytes_written = 0;
        memset(ota_page_bitmap, 0, sizeof(ota_page_bitmap));
        memcpy(ota_owner_ip, src_ip, 4);
        ota_owner_port = src_port;
        ota_last_activity_us = time_us_64();
        ota_active = true;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, total);
        return false;
    }

    if (cmd == OTA_CMD_DATA) {
        if (!ota_active || len < 12) {
            uint32_t off_hint = (len >= 12) ? read_u32_le(&buf[8]) : 0u;
            send_ack(sock, src_ip, src_port, cmd, 0, off_hint);
            return false;
        }
        uint16_t chunk_len = read_u16_le(&buf[6]);
        uint32_t offset    = read_u32_le(&buf[8]);
        if (!ota_sender_matches(src_ip, src_port)) {
            send_ack(sock, src_ip, src_port, cmd, 0, offset);
            return false;
        }
        if (chunk_len == 0 || chunk_len > 1024 || len < (size_t)(12 + chunk_len)) {
            send_ack(sock, src_ip, src_port, cmd, 0, offset);
            return false;
        }
        // Reject partial-page non-final chunks to prevent NOR flash bitwise-AND overlap corruption.
        if (offset >= ota_total_len ||
            chunk_len > ota_total_len - offset ||
            (offset % FLASH_PAGE_SIZE) != 0 ||
            ((chunk_len % FLASH_PAGE_SIZE) != 0 && (offset + chunk_len) != ota_total_len)) {
            send_ack(sock, src_ip, src_port, cmd, 0, offset);
            return false;
        }

        uint32_t prog_len = (chunk_len + FLASH_PAGE_SIZE - 1u) & ~(FLASH_PAGE_SIZE - 1u);
        static uint8_t aligned[1024];
        memset(aligned, 0xFF, prog_len);
        memcpy(aligned, &buf[12], chunk_len);

        multicore_lockout_start_blocking();
        uint32_t ints = save_and_disable_interrupts();
        flash_range_program(OTA_STAGE_OFFSET + offset, aligned, prog_len);
        restore_interrupts(ints);
        multicore_lockout_end_blocking();

        uint32_t first_page = offset / FLASH_PAGE_SIZE;
        uint32_t num_pages  = prog_len / FLASH_PAGE_SIZE;
        for (uint32_t i = 0; i < num_pages; i++) {
            uint32_t pg = first_page + i;
            if (pg < OTA_MAX_PAGES) {
                ota_page_bitmap[pg >> 3] |= (uint8_t)(1u << (pg & 7u));
            }
        }
        if (offset + chunk_len > ota_bytes_written) {
            ota_bytes_written = offset + chunk_len;
        }
        ota_last_activity_us = time_us_64();
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, offset);
        return false;
    }

    if (cmd == OTA_CMD_COMMIT) {
        if (!ota_active) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        if (!ota_sender_matches(src_ip, src_port)) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        if (ota_total_len < OTA_MIN_IMAGE_SIZE ||
            ota_total_len > OTA_MAX_SIZE ||
            ota_bytes_written < ota_total_len ||
            !ota_all_pages_received(ota_total_len)) {
            uint32_t written = ota_bytes_written;
            ota_reset_session();
            send_ack(sock, src_ip, src_port, cmd, 0, written);
            return false;
        }
        const uint8_t *staged = (const uint8_t *)(XIP_BASE + OTA_STAGE_OFFSET);
        watchdog_update();
        uint32_t actual_crc = crc32_compute(staged, ota_total_len);
        watchdog_update();
        if (actual_crc != ota_expected_crc) {
            ota_reset_session();
            send_ack(sock, src_ip, src_port, cmd, 0, actual_crc);
            return false;
        }
        uint32_t boot2_crc_calc   = rp2040_boot2_crc32(staged, 0xFCu);
        uint32_t boot2_crc_stored = read_u32_le(staged + 0xFCu);
        if (boot2_crc_calc != boot2_crc_stored) {
            ota_reset_session();
            send_ack(sock, src_ip, src_port, cmd, 0, boot2_crc_calc);
            return false;
        }
        uint32_t init_sp  = read_u32_le(staged + 0x100u);
        uint32_t reset_pc = read_u32_le(staged + 0x104u);
        uint32_t img_end  = 0x10000000u + ota_total_len;
        if (img_end > 0x10100000u) img_end = 0x10100000u;
        bool valid_sp  = (init_sp >= 0x20000000u && init_sp <= 0x20042000u && (init_sp & 3u) == 0u);
        bool valid_rst = ((reset_pc & 1u) != 0u && reset_pc >= 0x10000101u && reset_pc < img_end);
        if (!valid_sp || !valid_rst) {
            ota_reset_session();
            send_ack(sock, src_ip, src_port, cmd, 0, valid_sp ? reset_pc : init_sp);
            return false;
        }
        send_ack(sock, src_ip, src_port, cmd, 1, actual_crc);
        sleep_ms(10);
        send_ack(sock, src_ip, src_port, cmd, 1, actual_crc);
        sleep_ms(20);

        multicore_reset_core1();
        ota_apply_and_reboot(ota_total_len);
        return true;
    }

    return false;
}
