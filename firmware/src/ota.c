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
#define OTA_STAGE_OFFSET   (0x100000u)
#define OTA_MAX_SIZE       (0x0E0000u)
#define CFG_FLASH_OFFSET   (0x1F0000u)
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
#define OTA_CMD_ACK_MASK   0x80u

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

static void save_runtime_config(uint8_t num_ch, uint16_t leds_per_ch) {
    uint8_t page[FLASH_PAGE_SIZE];
    memset(page, 0xFF, sizeof(page));
    persisted_cfg_t cfg = {
        .magic = CFG_MAGIC,
        .num_channels = num_ch,
        .rsv = 0,
        .leds_per_ch = leds_per_ch,
        .crc32 = 0,
    };
    cfg.crc32 = crc32_compute((const uint8_t *)&cfg, offsetof(persisted_cfg_t, crc32));
    memcpy(page, &cfg, sizeof(cfg));

    multicore_lockout_start_blocking();
    g_use_pin_lengths = 0;
    g_num_channels = num_ch;
    g_leds_per_ch  = leds_per_ch;
    uint32_t ints = save_and_disable_interrupts();
    flash_range_erase(CFG_FLASH_OFFSET, FLASH_SECTOR_SIZE);
    flash_range_program(CFG_FLASH_OFFSET, page, FLASH_PAGE_SIZE);
    restore_interrupts(ints);
    multicore_lockout_end_blocking();
}

static void save_pin_lengths_config(const uint16_t lengths[MAX_LED_CHANNELS], uint8_t active_ch, uint16_t max_l) {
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

    multicore_lockout_start_blocking();
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        g_pin_lengths[i] = lengths[i];
    }
    g_use_pin_lengths = 1;
    g_num_channels = active_ch;
    g_leds_per_ch = max_l;
    uint32_t ints = save_and_disable_interrupts();
    flash_range_erase(CFG_FLASH_OFFSET, FLASH_SECTOR_SIZE);
    flash_range_program(CFG_FLASH_OFFSET, page, FLASH_PAGE_SIZE);
    restore_interrupts(ints);
    multicore_lockout_end_blocking();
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
    w5500_send_udp_to(sock, dst_ip, dst_port, pkt, sizeof(pkt));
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
    return ota_active;
}

bool ota_handle_packet(
    uint8_t sock,
    const uint8_t *buf,
    size_t len,
    const uint8_t src_ip[4],
    uint16_t src_port,
    bool *cfg_changed
) {
    if (cfg_changed) *cfg_changed = false;
    if (len < 8) return false;
    if (buf[0] != OTA_MAGIC_0 || buf[1] != OTA_MAGIC_1 || buf[2] != OTA_MAGIC_2 || buf[3] != OTA_MAGIC_3) {
        return false;
    }

    uint8_t cmd = buf[4];

    if (cmd == OTA_CMD_CFG && len >= 8) {
        uint8_t num_ch = buf[5];
        uint16_t leds_per_ch = read_u16_le(&buf[6]);
        if (num_ch == 0 || num_ch > MAX_LED_CHANNELS ||
            leds_per_ch == 0 || leds_per_ch > MAX_LEDS_PER_CH ||
            (size_t)num_ch * (size_t)leds_per_ch > MAX_FRAME_LEDS) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        save_runtime_config(num_ch, leds_per_ch);
        if (cfg_changed) *cfg_changed = true;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, ((uint32_t)num_ch << 16) | leds_per_ch);
        return false;
    }

    if (cmd == OTA_CMD_PIN_CFG && len >= 8) {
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
        save_pin_lengths_config(new_lens, active_ch_safe, max_l);
        if (cfg_changed) *cfg_changed = true;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, ((uint32_t)max_l << 16) | (uint32_t)total);
        return false;
    }

    if (cmd == OTA_CMD_BEGIN && len >= 16) {
        uint32_t total = read_u32_le(&buf[8]);
        uint32_t crc   = read_u32_le(&buf[12]);
        if (total == 0 || total > OTA_MAX_SIZE) {
            send_ack(sock, src_ip, src_port, cmd, 0, 0);
            return false;
        }
        uint32_t erase_len = (total + FLASH_SECTOR_SIZE - 1u) & ~(FLASH_SECTOR_SIZE - 1u);
        multicore_lockout_start_blocking();
        for (uint32_t eoff = 0; eoff < erase_len; eoff += FLASH_SECTOR_SIZE) {
            watchdog_update();
            uint32_t ints = save_and_disable_interrupts();
            flash_range_erase(OTA_STAGE_OFFSET + eoff, FLASH_SECTOR_SIZE);
            restore_interrupts(ints);
        }
        multicore_lockout_end_blocking();

        ota_total_len = total;
        ota_expected_crc = crc;
        ota_bytes_written = 0;
        ota_active = true;
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, total);
        return false;
    }

    if (cmd == OTA_CMD_DATA && len >= 12 && ota_active) {
        uint16_t chunk_len = read_u16_le(&buf[6]);
        uint32_t offset    = read_u32_le(&buf[8]);
        if (chunk_len == 0 || chunk_len > 1024 || len < (size_t)(12 + chunk_len)) {
            send_ack(sock, src_ip, src_port, cmd, 0, offset);
            return false;
        }
        if (offset > OTA_MAX_SIZE || chunk_len > OTA_MAX_SIZE - offset || (offset % FLASH_PAGE_SIZE) != 0) {
            send_ack(sock, src_ip, src_port, cmd, 0, offset);
            return false;
        }

        uint32_t prog_len = (chunk_len + FLASH_PAGE_SIZE - 1u) & ~(FLASH_PAGE_SIZE - 1u);
        uint8_t aligned[1024];
        memset(aligned, 0xFF, prog_len);
        memcpy(aligned, &buf[12], chunk_len);

        multicore_lockout_start_blocking();
        uint32_t ints = save_and_disable_interrupts();
        flash_range_program(OTA_STAGE_OFFSET + offset, aligned, prog_len);
        restore_interrupts(ints);
        multicore_lockout_end_blocking();

        if (offset + chunk_len > ota_bytes_written) {
            ota_bytes_written = offset + chunk_len;
        }
        watchdog_update();
        send_ack(sock, src_ip, src_port, cmd, 1, offset);
        return false;
    }

    if (cmd == OTA_CMD_COMMIT && ota_active) {
        const uint8_t *staged = (const uint8_t *)(XIP_BASE + OTA_STAGE_OFFSET);
        uint32_t actual_crc = crc32_compute(staged, ota_total_len);
        if (actual_crc != ota_expected_crc) {
            ota_active = false;
            send_ack(sock, src_ip, src_port, cmd, 0, actual_crc);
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
