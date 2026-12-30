#include <stdio.h>
#include <string.h>
#include "pico/stdlib.h"
#include "pico/multicore.h"
#include "hardware/pio.h"
#include "hardware/dma.h"
#include "hardware/clocks.h"
#include "hardware/watchdog.h"
#include "hardware/gpio.h"
#include "hardware/sync.h"
#include "ws2811.pio.h"
#include "w5500.h"
#include "dhcp.h"
#include "ota.h"
#include "bit_transpose.h"
#include "ddp_parser.h"

// Non-disruptive RFC 2131 T1 unicast renewal helpers implemented in dhcp.c
extern bool dhcp_can_unicast_renew(const w5500_net_config_t *cfg);
extern bool dhcp_renew_start(const w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms);
extern int  dhcp_renew_poll(w5500_net_config_t *cfg, uint8_t node_id);
extern void dhcp_renew_cancel(void);

#ifndef PICO_NODE_ID
#define PICO_NODE_ID 1
#endif
#if PICO_NODE_ID < 1 || PICO_NODE_ID > 54
#error "PICO_NODE_ID must be in 1..54 so static fallback IP (200 + PICO_NODE_ID) fits in a unicast octet"
#endif
#ifndef STATIC_IP_A
#define STATIC_IP_A 192
#endif
#ifndef STATIC_IP_B
#define STATIC_IP_B 168
#endif
#ifndef STATIC_IP_C
#define STATIC_IP_C 1
#endif
#ifndef STATIC_GW_D
#define STATIC_GW_D 1
#endif

#define STATUS_LED_PIN    (25u)
#define PACKET_TIMEOUT_US (10000000u) // 10s blanking safety timeout (prevents blinks on brief stalls)
#define WS2811_RESET_US   (320u)     // >300 us reset latch after FIFO drains
#define WATCHDOG_MS       (3000u)
#define BEACON_PERIOD_US  (3000000u) // 3s UDP dynamic discovery beacon

// Double-buffered RGB staging + double-buffered PIO bit-planes (runtime sized up to MAX_*)
static uint8_t  staging_rgb[2][MAX_FRAME_BYTES];
static uint32_t pio_bitplanes[2][MAX_BITPLANES];
static uint8_t  udp_rx_buf[1500];
static volatile uint32_t core1_heartbeat = 0;

// Lock-free Core 0 -> Core 1 frame handoff (keeps SIO multicore FIFO exclusively
// for pico_multicore lockout IRQ so multicore_lockout_handler never eats frames).
static volatile uint32_t frame_pub_seq = 0;
static volatile uint32_t frame_ack_seq = 0;
static volatile uint8_t  frame_pub_idx = 0;

static PIO pio = pio0;
static uint sm = 0;
static int dma_chan = -1;

static volatile uint32_t dbg_rx = 0, dbg_ok = 0, dbg_c1 = 0, dbg_off = 0;
static volatile uint16_t dbg_len = 0, dbg_dlen = 0;
static volatile uint8_t  dbg_fl = 0, dbg_r0 = 0, dbg_g0 = 0, dbg_b0 = 0;

static inline bool frame_mailbox_ready(void) {
    if (frame_pub_seq == frame_ack_seq) {
        __dmb();
        return true;
    }
    return false;
}

static inline void frame_mailbox_publish(uint8_t idx) {
    frame_pub_idx = idx;
    __dmb();
    frame_pub_seq = frame_pub_seq + 1u;
    __sev();
}

static int format_beacon(char *buf, size_t cap, const w5500_net_config_t *net_cfg) {
    if (!buf || cap == 0) return 0;
    int n = snprintf(
        buf, cap,
        "HFRL400:%u:%u.%u.%u.%u:%02x:%02x:%02x:%02x:%02x:%02x:%u:%u rx=%lu ok=%lu c1=%lu len=%u fl=%02x off=%lu dl=%u rgb=%u,%u,%u hs=%u",
        (unsigned)PICO_NODE_ID,
        net_cfg->ip[0], net_cfg->ip[1], net_cfg->ip[2], net_cfg->ip[3],
        net_cfg->mac[0], net_cfg->mac[1], net_cfg->mac[2],
        net_cfg->mac[3], net_cfg->mac[4], net_cfg->mac[5],
        (unsigned)g_num_channels, (unsigned)g_leds_per_ch,
        (unsigned long)dbg_rx, (unsigned long)dbg_ok, (unsigned long)dbg_c1,
        (unsigned)dbg_len, (unsigned)dbg_fl, (unsigned long)dbg_off, (unsigned)dbg_dlen,
        (unsigned)dbg_r0, (unsigned)dbg_g0, (unsigned)dbg_b0,
        (unsigned)g_hold_last_state
    );
    if (n < 0) { buf[0] = '\0'; return 0; }
    if ((size_t)n >= cap) return (int)(cap - 1u);
    return n;
}

static void ws2811_pio_init(void) {
    uint offset = pio_add_program(pio, &ws2811_parallel_program);
    pio_sm_config c = ws2811_parallel_program_get_default_config(offset);

    uint32_t all_pins_mask = 0;
    for (int i = 0; i < MAX_LED_CHANNELS; i++) {
        uint8_t pin = LED_PINS[i];
        pio_gpio_init(pio, pin);
        gpio_set_drive_strength(pin, GPIO_DRIVE_STRENGTH_12MA);
        gpio_set_slew_rate(pin, GPIO_SLEW_RATE_SLOW);
        all_pins_mask |= (1u << pin);
    }
    pio_sm_set_pindirs_with_mask(pio, sm, all_pins_mask, all_pins_mask);

    sm_config_set_out_pins(&c, 0, 32);
    sm_config_set_out_shift(&c, false, false, 32);

    // 12.5 MHz (exact integer divider 10 from 125 MHz clk_sys -> 80 ns/cycle)
    float div = (float)clock_get_hz(clk_sys) / 12500000.0f;
    sm_config_set_clkdiv(&c, div);

    pio_sm_init(pio, sm, offset, &c);
    pio_sm_set_enabled(pio, sm, true);

    dma_chan = dma_claim_unused_channel(true);
    dma_channel_config dc = dma_channel_get_default_config(dma_chan);
    channel_config_set_transfer_data_size(&dc, DMA_SIZE_32);
    channel_config_set_read_increment(&dc, true);
    channel_config_set_write_increment(&dc, false);
    channel_config_set_dreq(&dc, pio_get_dreq(pio, sm, true));

    dma_channel_configure(
        dma_chan,
        &dc,
        &pio->txf[sm],
        pio_bitplanes[0],
        active_bitplanes(),
        false
    );
}

static void core1_render_entry(void) {
    multicore_lockout_victim_init();
    uint8_t back_buf = 0;
    uint32_t seen_seq = 0;
    uint64_t last_frame_us = time_us_64();

    while (true) {
        uint32_t pub = frame_pub_seq;
        if (pub != seen_seq) {
            __dmb();
            uint8_t read_idx = frame_pub_idx & 1u;
            uint32_t snap_ints = save_and_disable_interrupts();
            uint8_t num_ch = g_num_channels;
            uint16_t leds_per_ch = g_leds_per_ch;
            uint8_t use_pl = g_use_pin_lengths;
            uint16_t pin_snap[MAX_LED_CHANNELS];
            uint16_t max_l = leds_per_ch;
            if (use_pl) {
                max_l = 0;
                for (int i = 0; i < MAX_LED_CHANNELS; i++) {
                    uint16_t l = g_pin_lengths[i];
                    if (l > MAX_LEDS_PER_CH) l = MAX_LEDS_PER_CH;
                    pin_snap[i] = l;
                    if (l > max_l) max_l = l;
                }
            } else {
                memset(pin_snap, 0, sizeof(pin_snap));
                if (max_l > MAX_LEDS_PER_CH) max_l = MAX_LEDS_PER_CH;
            }
            restore_interrupts(snap_ints);
            size_t bp_count = (size_t)max_l * 24u;
            if (bp_count > MAX_BITPLANES) bp_count = MAX_BITPLANES;

            if (bp_count > 0) {
                transpose_bitplanes_rgb_snap(staging_rgb[read_idx], pio_bitplanes[back_buf],
                                             num_ch, leds_per_ch, use_pl, pin_snap, max_l);
            }
            __dmb();
            seen_seq = pub;
            frame_ack_seq = pub;
            dbg_c1++;
            last_frame_us = time_us_64();

            if (bp_count == 0) {
                core1_heartbeat++;
                continue;
            }

            dma_channel_wait_for_finish_blocking(dma_chan);
            while (!pio_sm_is_tx_fifo_empty(pio, sm)) {
                tight_loop_contents();
            }
            busy_wait_us(WS2811_RESET_US);

            dma_channel_set_trans_count(dma_chan, (uint32_t)bp_count, false);
            dma_channel_set_read_addr(dma_chan, pio_bitplanes[back_buf], true);
            back_buf ^= 1;
            core1_heartbeat++;
        } else {
            uint64_t now = time_us_64();
            if ((now - last_frame_us) >= PACKET_TIMEOUT_US) {
                last_frame_us = now;
                if (!g_hold_last_state) {
                    uint32_t snap_ints = save_and_disable_interrupts();
                    size_t bp_count = active_bitplanes();
                    restore_interrupts(snap_ints);
                    if (bp_count > MAX_BITPLANES) bp_count = MAX_BITPLANES;
                    if (bp_count > 0) {
                        memset(pio_bitplanes[back_buf], 0, bp_count * sizeof(uint32_t));
                        dma_channel_wait_for_finish_blocking(dma_chan);
                        while (!pio_sm_is_tx_fifo_empty(pio, sm)) {
                            tight_loop_contents();
                        }
                        busy_wait_us(WS2811_RESET_US);

                        dma_channel_set_trans_count(dma_chan, (uint32_t)bp_count, false);
                        dma_channel_set_read_addr(dma_chan, pio_bitplanes[back_buf], true);
                        back_buf ^= 1;
                    }
                }
            } else {
                tight_loop_contents();
            }
            core1_heartbeat++;
        }
    }
}

static inline uint64_t compute_next_dhcp_renew_us(uint64_t now_us) {
    uint32_t t1_s = dhcp_get_last_t1_s();
    if (t1_s == 0u) {
        uint32_t lease_s = dhcp_get_last_lease_s();
        if (lease_s > 0u && lease_s != 0xFFFFFFFFu) {
            t1_s = lease_s / 2u;
            if (t1_s == 0u) t1_s = 1u;
        }
    }
    if (t1_s > 0u && t1_s != 0xFFFFFFFFu) {
        return now_us + (uint64_t)t1_s * 1000000u;
    }
    return 0u;
}

int main(void) {
    stdio_init_all();
    gpio_init(STATUS_LED_PIN);
    gpio_set_dir(STATUS_LED_PIN, GPIO_OUT);
    gpio_put(STATUS_LED_PIN, 1);

    ota_load_saved_config();
    ota_load_hold_state();
    sleep_ms(300);

    w5500_net_config_t net_cfg = {
        .mac     = {0x02, 0x00, 0x00, 0x28, 0x11, (uint8_t)PICO_NODE_ID},
        .ip      = {(uint8_t)STATIC_IP_A, (uint8_t)STATIC_IP_B, (uint8_t)STATIC_IP_C, (uint8_t)(200 + PICO_NODE_ID)},
        .subnet  = {255, 255, 255, 0},
        .gateway = {(uint8_t)STATIC_IP_A, (uint8_t)STATIC_IP_B, (uint8_t)STATIC_IP_C, (uint8_t)STATIC_GW_D},
    };

    bool net_ok = w5500_init(&net_cfg);
    bool dhcp_ok = false;
    uint64_t next_dhcp_renew_us = 0;
    if (net_ok) {
        // Wait up to 4s for Ethernet link, then request conflict-free IP via DHCP (hostname: hfrl-pico-<id>)
        for (int w = 0; w < 40 && !w5500_link_up(); w++) sleep_ms(100);
        if (w5500_link_up()) {
            dhcp_ok = dhcp_acquire(&net_cfg, (uint8_t)PICO_NODE_ID, 6000u);
            if (dhcp_ok) {
                next_dhcp_renew_us = compute_next_dhcp_renew_us(time_us_64());
            }
        }
        w5500_open_udp_socket(0, DDP_UDP_PORT);
        w5500_open_udp_socket(1, DISCOVERY_UDP_PORT);
        w5500_open_udp_socket(OTA_SOCK, OTA_UDP_PORT);
    }
    ws2811_pio_init();

    char beacon_msg[180];

    multicore_launch_core1(core1_render_entry);
    watchdog_enable(WATCHDOG_MS, 1);

    uint8_t write_idx = 0;
    bool have_unpublished = false;
    bool pending_alt_clear = false;
    bool dhcp_renewing = false;
    uint8_t dhcp_renew_fails = 0;
    static ddp_rx_state_t ddp_state;
    memset(&ddp_state, 0, sizeof(ddp_state));
    uint32_t last_c1_hb = 0;
    uint32_t poll_iters = 0;
    uint64_t last_ddp_rx_us = 0;
    uint64_t next_beacon_us = time_us_64() + 500000u;
    uint64_t next_dhcp_retry_us = time_us_64() + 10000000u;
    uint64_t next_link_us = 0;
    uint64_t next_blink_us = 0;
    bool led_state = false;
    bool link_ok = false;
    bool need_dhcp_on_link = false;
    uint8_t link_fail_streak = 0;

    while (true) {
        if (pending_alt_clear && frame_mailbox_ready()) {
            memset(staging_rgb[write_idx ^ 1u], 0, MAX_FRAME_BYTES);
            pending_alt_clear = false;
        }
#ifdef SELF_TEST_RGB
        static uint64_t next_test_us = 0;
        static uint8_t test_phase = 0;
        uint64_t tnow = time_us_64();
        if (tnow >= next_test_us && frame_mailbox_ready()) {
            next_test_us = tnow + 700000u;
            uint8_t r = (test_phase == 0 || test_phase == 3) ? 180 : 0;
            uint8_t g = (test_phase == 1 || test_phase == 3) ? 180 : 0;
            uint8_t b = (test_phase == 2 || test_phase == 3) ? 180 : 0;
            test_phase = (test_phase + 1) & 3;
            uint8_t *dst = staging_rgb[write_idx];
            size_t fbytes_t = active_frame_bytes();
            for (size_t i = 0; i + 2 < fbytes_t; i += 3) {
                dst[i] = r; dst[i + 1] = g; dst[i + 2] = b;
            }
            frame_mailbox_publish(write_idx);
            write_idx ^= 1;
        }
#else
        if (have_unpublished && frame_mailbox_ready()) {
            frame_mailbox_publish(write_idx);
            write_idx ^= 1;
            have_unpublished = false;
        }
        size_t fbytes = active_frame_bytes();
        // Drain up to 8 queued UDP DDP packets per iteration so back-to-back chunks never stall.
        // Publish & flip write_idx immediately on PUSH=1 so frame N+1 never tears frame N.
        if (net_ok && !have_unpublished) {
            for (int pkt_i = 0; pkt_i < 8; pkt_i++) {
                int len = w5500_recv_udp(0, udp_rx_buf, sizeof(udp_rx_buf));
                if (len == 0) break;
                if (len < 0) continue; // Error or dropped datagram; keep draining queued packets.
                dbg_rx++;
                dbg_len = (uint16_t)len;
                if (len >= DDP_HEADER_LEN) {
                    dbg_fl = udp_rx_buf[0];
                    dbg_off = ((uint32_t)udp_rx_buf[4] << 24) |
                              ((uint32_t)udp_rx_buf[5] << 16) |
                              ((uint32_t)udp_rx_buf[6] << 8)  |
                              ((uint32_t)udp_rx_buf[7]);
                    dbg_dlen = (uint16_t)(((uint16_t)udp_rx_buf[8] << 8) | udp_rx_buf[9]);
                    if (ddp_ingest_packet(udp_rx_buf, (size_t)len, staging_rgb[write_idx], fbytes, &ddp_state)) {
                        dbg_ok++;
                        last_ddp_rx_us = time_us_64();
                        dbg_r0 = staging_rgb[write_idx][0];
                        dbg_g0 = staging_rgb[write_idx][1];
                        dbg_b0 = staging_rgb[write_idx][2];
                        if (frame_mailbox_ready()) {
                            if (pending_alt_clear) {
                                memset(staging_rgb[write_idx ^ 1u], 0, MAX_FRAME_BYTES);
                                pending_alt_clear = false;
                            }
                            frame_mailbox_publish(write_idx);
                            write_idx ^= 1;
                        } else {
                            have_unpublished = true;
                            break; // Core 1 still transposing previous buffer; publish next loop
                        }
                    }
                }
            }
        }
#endif

        if (net_ok && (ota_is_active() || (poll_iters & 0x0Fu) == 0)) {
            uint8_t ota_ip[4] = {0};
            uint16_t ota_port = 0;
            int ota_len = w5500_recv_udp_from(OTA_SOCK, udp_rx_buf, sizeof(udp_rx_buf), ota_ip, &ota_port);
            if (ota_len > 0) {
                bool cfg_changed = false;
                bool hold_changed = false;
                ota_handle_packet(OTA_SOCK, udp_rx_buf, (size_t)ota_len, ota_ip, ota_port, &cfg_changed, &hold_changed);
                (void)hold_changed;
                if (cfg_changed) {
                    have_unpublished = false;
                    memset(staging_rgb[write_idx], 0, MAX_FRAME_BYTES);
                    if (frame_mailbox_ready()) {
                        memset(staging_rgb[write_idx ^ 1u], 0, MAX_FRAME_BYTES);
                        pending_alt_clear = false;
                    } else {
                        pending_alt_clear = true;
                    }
                    memset(&ddp_state, 0, sizeof(ddp_state));
                    int beacon_len = format_beacon(beacon_msg, sizeof(beacon_msg), &net_cfg);
                    if (link_ok) {
                        w5500_ensure_udp_socket(1, DISCOVERY_UDP_PORT);
                        (void)w5500_send_udp_broadcast(1, DISCOVERY_UDP_PORT, (const uint8_t *)beacon_msg, (size_t)beacon_len);
                    }
                }
            }
        }

        uint64_t now = time_us_64();

        if (now >= next_link_us) {
            next_link_us = now + 250000u;
            if (net_ok && w5500_link_up()) {
                link_ok = true;
                link_fail_streak = 0;
            } else {
                if (link_fail_streak < 3u) link_fail_streak++;
                if (link_fail_streak >= 3u) {
                    if (link_ok) need_dhcp_on_link = true;
                    link_ok = false;
                    if (dhcp_renewing) {
                        dhcp_renew_cancel();
                        dhcp_renewing = false;
                    }
                    dhcp_renew_fails = 0;
                }
            }
        }

        if (net_ok && link_ok) {
            gpio_put(STATUS_LED_PIN, 1);
            led_state = true;
        } else if (now >= next_blink_us) {
            led_state = !led_state;
            gpio_put(STATUS_LED_PIN, led_state);
            next_blink_us = now + (net_ok ? 500000u : 100000u);
        }

        if (dhcp_renewing && (!net_ok || !link_ok || ota_is_active())) {
            dhcp_renew_cancel();
            dhcp_renewing = false;
        }

        bool ddp_idle = (last_ddp_rx_us == 0) || ((now - last_ddp_rx_us) >= PACKET_TIMEOUT_US);
        if (dhcp_renewing) {
            int rc = dhcp_renew_poll(&net_cfg, (uint8_t)PICO_NODE_ID);
            if (rc > 0) {
                dhcp_renewing = false;
                dhcp_renew_fails = 0;
                dhcp_ok = true;
                need_dhcp_on_link = false;
                next_dhcp_renew_us = compute_next_dhcp_renew_us(time_us_64());
                next_dhcp_retry_us = time_us_64() + 30000000u;
                int beacon_len = format_beacon(beacon_msg, sizeof(beacon_msg), &net_cfg);
                w5500_ensure_udp_socket(1, DISCOVERY_UDP_PORT);
                (void)w5500_send_udp_broadcast(1, DISCOVERY_UDP_PORT, (const uint8_t *)beacon_msg, (size_t)beacon_len);
            } else if (rc < 0) {
                dhcp_renewing = false;
                dhcp_renew_fails++;
                if (!dhcp_can_unicast_renew(&net_cfg)) {
                    // Server NAK'd lease; reacquire via cold DHCP once DDP is idle.
                    dhcp_ok = false;
                    dhcp_renew_fails = 0;
                    next_dhcp_renew_us = 0;
                    next_dhcp_retry_us = time_us_64() + 5000000u;
                } else {
                    uint64_t retry_at = time_us_64() + 30000000u;
                    next_dhcp_renew_us = retry_at;
                    next_dhcp_retry_us = retry_at;
                }
            }
        } else if (net_ok && link_ok && !ota_is_active()) {
            // Non-disruptive RFC 2131 T1 unicast renew runs even while DDP is streaming.
            if (dhcp_ok && !need_dhcp_on_link &&
                next_dhcp_renew_us != 0 && now >= next_dhcp_renew_us &&
                dhcp_can_unicast_renew(&net_cfg) &&
                (!ddp_idle || dhcp_renew_fails == 0)) {
                if (dhcp_renew_start(&net_cfg, (uint8_t)PICO_NODE_ID, 2500u)) {
                    dhcp_renewing = true;
                } else {
                    dhcp_renew_fails++;
                    next_dhcp_renew_us = now + 30000000u;
                }
            } else {
                // Only run cold acquire / T2 fallback (which may wipe SIPR to 0.0.0.0) when DDP is idle.
                bool should_dhcp_cold = (!dhcp_ok && now >= next_dhcp_retry_us) ||
                                        (dhcp_ok && need_dhcp_on_link && now >= next_dhcp_retry_us) ||
                                        (dhcp_ok && next_dhcp_renew_us != 0 && now >= next_dhcp_renew_us);
                if (ddp_idle && should_dhcp_cold) {
                    if (dhcp_acquire_ex(&net_cfg, (uint8_t)PICO_NODE_ID, 2500u, &core1_heartbeat)) {
                        dhcp_ok = true;
                        dhcp_renew_fails = 0;
                        need_dhcp_on_link = false;
                        next_dhcp_renew_us = compute_next_dhcp_renew_us(time_us_64());
                        next_dhcp_retry_us = time_us_64() + 30000000u;
                        w5500_open_udp_socket(0, DDP_UDP_PORT);
                        w5500_open_udp_socket(1, DISCOVERY_UDP_PORT);
                        w5500_open_udp_socket(OTA_SOCK, OTA_UDP_PORT);
                        int beacon_len = format_beacon(beacon_msg, sizeof(beacon_msg), &net_cfg);
                        (void)w5500_send_udp_broadcast(1, DISCOVERY_UDP_PORT, (const uint8_t *)beacon_msg, (size_t)beacon_len);
                    } else {
                        dhcp_renew_fails = 0;
                        uint64_t retry_at = time_us_64() + 30000000u;
                        next_dhcp_retry_us = retry_at;
                        if (next_dhcp_renew_us != 0 && now >= next_dhcp_renew_us) {
                            next_dhcp_renew_us = retry_at;
                        }
                        w5500_open_udp_socket(0, DDP_UDP_PORT);
                        w5500_open_udp_socket(1, DISCOVERY_UDP_PORT);
                        w5500_open_udp_socket(OTA_SOCK, OTA_UDP_PORT);
                    }
                }
            }
        }

        if (now >= next_beacon_us) {
            next_beacon_us = now + BEACON_PERIOD_US;
            static uint8_t cfg_fail_streak = 0;
            if (!net_ok || !w5500_verify_config(&net_cfg)) {
                if (!net_ok || ++cfg_fail_streak >= 3) {
                    cfg_fail_streak = 0;
                    if (dhcp_renewing) {
                        dhcp_renew_cancel();
                        dhcp_renewing = false;
                    }
                    net_ok = w5500_init(&net_cfg);
                    if (net_ok) {
                        w5500_open_udp_socket(0, DDP_UDP_PORT);
                        w5500_open_udp_socket(1, DISCOVERY_UDP_PORT);
                        w5500_open_udp_socket(OTA_SOCK, OTA_UDP_PORT);
                    }
                }
            } else {
                cfg_fail_streak = 0;
            }
            if (net_ok && link_ok) {
                int beacon_len = format_beacon(beacon_msg, sizeof(beacon_msg), &net_cfg);
                w5500_ensure_udp_socket(1, DISCOVERY_UDP_PORT);
                w5500_ensure_udp_socket(OTA_SOCK, OTA_UDP_PORT);
                (void)w5500_send_udp_broadcast(1, DISCOVERY_UDP_PORT, (const uint8_t *)beacon_msg, (size_t)beacon_len);
            }
        }

        // Check Core 1 heartbeat every 256 poll iterations and refresh watchdog when Core 1 progresses.
        if ((++poll_iters & 0xFFu) == 0) {
            uint32_t hb = core1_heartbeat;
            if (hb != last_c1_hb) {
                last_c1_hb = hb;
                watchdog_update();
            }
            if (net_ok && link_ok && (poll_iters & 0x3FFFu) == 0) {
                w5500_ensure_udp_socket(0, DDP_UDP_PORT);
            }
        }
    }

    return 0;
}
