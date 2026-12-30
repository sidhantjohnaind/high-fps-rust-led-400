#include "dhcp.h"
#include <stdio.h>
#include <string.h>
#include "pico/stdlib.h"
#include "hardware/watchdog.h"
#include "hardware/structs/watchdog.h"

#define DHCP_MSG_DISCOVER 1
#define DHCP_MSG_OFFER    2
#define DHCP_MSG_REQUEST  3
#define DHCP_MSG_ACK      5
#define DHCP_MSG_NAK      6

#define DHCP_HDR_LEN      240u
#define DHCP_TX_BUF_LEN   548u
#define DHCP_RX_BUF_LEN   1472u

static uint32_t s_last_lease_s = 0;
static uint32_t s_last_t1_s    = 0;
static uint32_t s_last_t2_s    = 0;
static uint8_t  s_last_server_id[4] = {0};
static uint8_t  s_last_ip[4]        = {0};
static bool     s_have_lease        = false;
static uint32_t s_xid_counter       = 0;

static bool     s_renew_active      = false;
static uint32_t s_renew_xid         = 0;
static uint64_t s_renew_deadline_us = 0;
static uint64_t s_renew_next_tx_us  = 0;
static uint8_t  s_renew_attempts    = 0;
static uint8_t  s_renew_expected_ip[4] = {0};

static uint8_t  s_tx[DHCP_TX_BUF_LEN];
static uint8_t  s_rx[DHCP_RX_BUF_LEN];

static uint32_t read_u32_be(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) |
           ((uint32_t)p[2] << 8)  | (uint32_t)p[3];
}

static bool ip_is_zero(const uint8_t ip[4]) {
    return (ip[0] | ip[1] | ip[2] | ip[3]) == 0;
}

static inline void dhcp_kick_watchdog_if_enabled(void) {
    if ((watchdog_hw->ctrl & WATCHDOG_CTRL_ENABLE_BITS) != 0u) {
        watchdog_update();
    }
}

uint32_t dhcp_get_last_lease_s(void) { return s_last_lease_s; }
uint32_t dhcp_get_last_t1_s(void)    { return s_last_t1_s; }
uint32_t dhcp_get_last_t2_s(void)    { return s_last_t2_s; }

static uint32_t dhcp_make_xid(const uint8_t mac[6], uint8_t node_id) {
    uint32_t x = time_us_32();
    s_xid_counter++;
    x ^= ((uint32_t)mac[0] << 24) ^ ((uint32_t)mac[1] << 16) ^
         ((uint32_t)mac[2] << 8)  ^ (uint32_t)mac[3];
    x ^= ((uint32_t)mac[4] << 16) ^ ((uint32_t)mac[5] << 8);
    x ^= 0x48460000u ^ ((uint32_t)node_id << 8) ^ s_xid_counter;
    x ^= x >> 16;
    x *= 0x7FEB352Du;
    x ^= x >> 15;
    x *= 0x846CA68Bu;
    x ^= x >> 16;
    return x ? x : 1u;
}

static size_t dhcp_build_packet(
    uint8_t *buf,
    uint8_t msg_type,
    uint32_t xid,
    const uint8_t mac[6],
    uint8_t node_id,
    const uint8_t *ciaddr,
    const uint8_t *req_ip,
    const uint8_t *server_id
) {
    memset(buf, 0, DHCP_TX_BUF_LEN);
    buf[0] = 1; // BOOTREQUEST
    buf[1] = 1; // Ethernet
    buf[2] = 6; // MAC length
    buf[3] = 0; // hops

    buf[4] = (uint8_t)(xid >> 24);
    buf[5] = (uint8_t)(xid >> 16);
    buf[6] = (uint8_t)(xid >> 8);
    buf[7] = (uint8_t)(xid & 0xFF);

    bool is_renew = (ciaddr != NULL && !ip_is_zero(ciaddr));
    if (is_renew) {
        // RFC 2131 T1 RENEW: ciaddr = current IP, unicast reply flag (0x0000), omit Options 50/54.
        buf[10] = 0x00;
        buf[11] = 0x00;
        memcpy(&buf[12], ciaddr, 4);
    } else {
        buf[10] = 0x80; // Broadcast flag so router replies reach 0.0.0.0 client
        buf[11] = 0x00;
    }
    memcpy(&buf[28], mac, 6);

    // Magic cookie 99.130.83.99
    buf[236] = 99;
    buf[237] = 130;
    buf[238] = 83;
    buf[239] = 99;

    size_t p = DHCP_HDR_LEN;
    // Option 53: DHCP Message Type
    buf[p++] = 53; buf[p++] = 1; buf[p++] = msg_type;

    // Option 61: Client Identifier (0x01 + MAC)
    buf[p++] = 61; buf[p++] = 7; buf[p++] = 1;
    memcpy(&buf[p], mac, 6); p += 6;

    // Option 57: Maximum DHCP Message Size (matches independent rx buffer size)
    buf[p++] = 57; buf[p++] = 2;
    buf[p++] = (uint8_t)(DHCP_RX_BUF_LEN >> 8);
    buf[p++] = (uint8_t)(DHCP_RX_BUF_LEN & 0xFFu);

    // Option 12: Hostname ("hfrl-pico-<id>")
    char hostname[24];
    int hlen = snprintf(hostname, sizeof(hostname), "hfrl-pico-%u", (unsigned)node_id);
    if (hlen > 0 && hlen < (int)sizeof(hostname) && p + 2 + (size_t)hlen + 24 < DHCP_TX_BUF_LEN) {
        buf[p++] = 12; buf[p++] = (uint8_t)hlen;
        memcpy(&buf[p], hostname, (size_t)hlen); p += (size_t)hlen;
    }

    if (!is_renew && msg_type == DHCP_MSG_REQUEST && req_ip && server_id) {
        // Option 50: Requested IP Address
        buf[p++] = 50; buf[p++] = 4;
        memcpy(&buf[p], req_ip, 4); p += 4;
        // Option 54: Server Identifier
        buf[p++] = 54; buf[p++] = 4;
        memcpy(&buf[p], server_id, 4); p += 4;
    }

    // Option 55: Parameter Request List (Subnet, Router, DNS, Lease, T1, T2)
    buf[p++] = 55; buf[p++] = 6;
    buf[p++] = 1; buf[p++] = 3; buf[p++] = 6;
    buf[p++] = 51; buf[p++] = 58; buf[p++] = 59;

    // End option
    buf[p++] = 255;
    return p < 300 ? 300 : p;
}

typedef struct {
    uint8_t  msg_type;
    uint8_t  yiaddr[4];
    uint8_t  subnet[4];
    uint8_t  gateway[4];
    uint8_t  server_id[4];
    uint32_t lease_s;
    uint32_t t1_s;
    uint32_t t2_s;
    bool     has_subnet;
    bool     has_gateway;
    bool     has_server_id;
    bool     has_lease;
    bool     has_t1;
    bool     has_t2;
} dhcp_reply_t;

static void dhcp_record_lease_timers(const dhcp_reply_t *rep) {
    s_last_lease_s = rep->has_lease ? rep->lease_s : 0u;
    if (rep->has_lease && rep->lease_s == 0xFFFFFFFFu) {
        // RFC 2131: 0xFFFFFFFF denotes an infinite lease (no T1/T2 renewal needed).
        s_last_t1_s = 0xFFFFFFFFu;
        s_last_t2_s = 0xFFFFFFFFu;
    } else {
        uint32_t default_t1 = 0u;
        uint32_t default_t2 = 0u;
        if (rep->has_lease && rep->lease_s > 0u) {
            default_t1 = rep->lease_s / 2u;
            if (default_t1 == 0u) default_t1 = 1u;
            default_t2 = (uint32_t)(((uint64_t)rep->lease_s * 7u) / 8u);
            if (default_t2 == 0u) default_t2 = 1u;
        }
        s_last_t1_s = (rep->has_t1 && rep->t1_s > 0u) ? rep->t1_s : default_t1;
        s_last_t2_s = (rep->has_t2 && rep->t2_s > 0u) ? rep->t2_s : default_t2;
    }
}

static bool dhcp_parse_reply(const uint8_t *buf, size_t len, uint32_t xid, const uint8_t mac[6], dhcp_reply_t *out) {
    if (len < DHCP_HDR_LEN + 4) return false;
    if (buf[0] != 2) return false; // BOOTREPLY
    if (buf[1] != 1 || buf[2] != 6) return false; // Ethernet, 6-byte MAC
    uint32_t rx_xid = ((uint32_t)buf[4] << 24) | ((uint32_t)buf[5] << 16) |
                      ((uint32_t)buf[6] << 8) | buf[7];
    if (rx_xid != xid) return false;
    if (memcmp(&buf[28], mac, 6) != 0) return false;
    if (buf[236] != 99 || buf[237] != 130 || buf[238] != 83 || buf[239] != 99) return false;

    memset(out, 0, sizeof(*out));
    memcpy(out->yiaddr, &buf[16], 4);

    size_t p = DHCP_HDR_LEN;
    while (p < len) {
        uint8_t opt = buf[p++];
        if (opt == 0) continue;
        if (opt == 255) break;
        if (p >= len) break;
        uint8_t olen = buf[p++];
        if (olen > len - p) break;

        if (opt == 53 && olen >= 1) {
            out->msg_type = buf[p];
        } else if (opt == 1 && olen >= 4) {
            memcpy(out->subnet, &buf[p], 4);
            out->has_subnet = true;
        } else if (opt == 3 && olen >= 4) {
            memcpy(out->gateway, &buf[p], 4);
            out->has_gateway = true;
        } else if (opt == 54 && olen >= 4) {
            memcpy(out->server_id, &buf[p], 4);
            out->has_server_id = true;
        } else if (opt == 51 && olen >= 4) {
            out->lease_s = read_u32_be(&buf[p]);
            out->has_lease = true;
        } else if (opt == 58 && olen >= 4) {
            out->t1_s = read_u32_be(&buf[p]);
            out->has_t1 = true;
        } else if (opt == 59 && olen >= 4) {
            out->t2_s = read_u32_be(&buf[p]);
            out->has_t2 = true;
        }
        p += olen;
    }
    return out->msg_type != 0;
}

bool dhcp_can_unicast_renew(const w5500_net_config_t *cfg) {
    if (!cfg || !s_have_lease) return false;
    return !ip_is_zero(cfg->ip) &&
           !ip_is_zero(s_last_server_id) &&
           memcmp(cfg->ip, s_last_ip, 4) == 0;
}

void dhcp_renew_cancel(void) {
    if (s_renew_active) {
        w5500_close_socket(DHCP_SOCK);
        s_renew_active = false;
    }
}

bool dhcp_renew_start(const w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms) {
    if (!dhcp_can_unicast_renew(cfg) || timeout_ms == 0u) return false;
    // Keep current SIPR and sockets 0..2 untouched during RFC 2131 T1 unicast renewal.
    s_renew_xid = dhcp_make_xid(cfg->mac, node_id);
    memcpy(s_renew_expected_ip, cfg->ip, 4);
    s_renew_deadline_us = time_us_64() + (uint64_t)timeout_ms * 1000u;
    s_renew_next_tx_us = 0;
    s_renew_attempts = 0;
    s_renew_active = true;
    w5500_open_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);
    return true;
}

// Returns 1 on renew ACK, 0 while pending, -1 on timeout/NAK/error.
int dhcp_renew_poll(w5500_net_config_t *cfg, uint8_t node_id) {
    if (!s_renew_active || !cfg) return -1;
    uint64_t now = time_us_64();
    if (now >= s_renew_deadline_us) {
        w5500_close_socket(DHCP_SOCK);
        s_renew_active = false;
        return -1;
    }

    if (now >= s_renew_next_tx_us && s_renew_attempts < 3u) {
        size_t tlen = dhcp_build_packet(s_tx, DHCP_MSG_REQUEST, s_renew_xid, cfg->mac, node_id,
                                        s_renew_expected_ip, NULL, NULL);
        w5500_ensure_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);
        (void)w5500_send_udp_to(DHCP_SOCK, s_last_server_id, DHCP_SERVER_PORT, s_tx, tlen);
        s_renew_attempts++;
        s_renew_next_tx_us = now + 900000u;
    }

    dhcp_reply_t rep;
    int n = w5500_recv_udp(DHCP_SOCK, s_rx, sizeof(s_rx));
    if (n > 0 && dhcp_parse_reply(s_rx, (size_t)n, s_renew_xid, cfg->mac, &rep)) {
        if (rep.msg_type == DHCP_MSG_ACK) {
            bool valid_ack = rep.has_server_id &&
                             memcmp(rep.server_id, s_last_server_id, 4) == 0 &&
                             memcmp(rep.yiaddr, s_renew_expected_ip, 4) == 0 &&
                             (rep.has_subnet ? !ip_is_zero(rep.subnet) : !ip_is_zero(cfg->subnet));
            if (valid_ack) {
                bool changed = (memcmp(cfg->ip, rep.yiaddr, 4) != 0);
                memcpy(cfg->ip, rep.yiaddr, 4);
                if (rep.has_subnet) {
                    if (memcmp(cfg->subnet, rep.subnet, 4) != 0) changed = true;
                    memcpy(cfg->subnet, rep.subnet, 4);
                }
                if (rep.has_gateway) {
                    if (memcmp(cfg->gateway, rep.gateway, 4) != 0) changed = true;
                    memcpy(cfg->gateway, rep.gateway, 4);
                }
                memcpy(s_last_ip, cfg->ip, 4);
                memcpy(s_last_server_id, rep.server_id, 4);
                s_have_lease = true;
                dhcp_record_lease_timers(&rep);
                if (changed) {
                    w5500_apply_net_config(cfg);
                }
                w5500_close_socket(DHCP_SOCK);
                s_renew_active = false;
                return 1;
            }
        } else if (rep.msg_type == DHCP_MSG_NAK &&
                   rep.has_server_id &&
                   memcmp(rep.server_id, s_last_server_id, 4) == 0) {
            s_have_lease = false;
            memset(s_last_server_id, 0, sizeof(s_last_server_id));
            memset(s_last_ip, 0, sizeof(s_last_ip));
            w5500_close_socket(DHCP_SOCK);
            s_renew_active = false;
            return -1;
        }
    }
    return 0;
}

bool dhcp_acquire_ex(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms, const volatile uint32_t *core1_hb) {
    if (!cfg || timeout_ms == 0u) return false;
    dhcp_renew_cancel();

    uint64_t deadline = time_us_64() + (uint64_t)timeout_ms * 1000u;
    uint32_t last_hb = core1_hb ? *core1_hb : 0u;

    // Try non-disruptive RFC 2131 T1 unicast RENEW before wiping SIPR to 0.0.0.0 for T2/cold fallback.
    if (dhcp_can_unicast_renew(cfg)) {
        uint32_t renew_ms = (timeout_ms > 1000u) ? 900u : (timeout_ms / 2u);
        if (renew_ms > 0u && dhcp_renew_start(cfg, node_id, renew_ms)) {
            while (s_renew_active) {
                if (core1_hb) {
                    uint32_t hb = *core1_hb;
                    if (hb != last_hb) {
                        last_hb = hb;
                        watchdog_update();
                    }
                } else {
                    dhcp_kick_watchdog_if_enabled();
                }
                int rc = dhcp_renew_poll(cfg, node_id);
                if (rc > 0) return true;
                if (rc < 0) break;
                sleep_ms(5);
            }
        }
    }

    if (time_us_64() >= deadline) return false;

    // Cold acquire / T2 fallback: temporarily set IP to 0.0.0.0 for RFC-compliant DHCP broadcast.
    w5500_net_config_t zero_cfg = {0};
    memcpy(zero_cfg.mac, cfg->mac, 6);
    w5500_apply_net_config(&zero_cfg);
    w5500_open_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);

    uint32_t xid = dhcp_make_xid(cfg->mac, node_id);
    uint64_t next_tx = 0;

    bool requesting = false;
    uint8_t req_attempts = 0;
    uint8_t offered_ip[4] = {0};
    uint8_t server_id[4] = {0};
    dhcp_reply_t rep;

    while (time_us_64() < deadline) {
        if (core1_hb) {
            uint32_t hb = *core1_hb;
            if (hb != last_hb) {
                last_hb = hb;
                watchdog_update();
            }
        } else {
            dhcp_kick_watchdog_if_enabled();
        }
        uint64_t now = time_us_64();
        if (now >= next_tx) {
            if (requesting && req_attempts >= 2) {
                requesting = false;
                req_attempts = 0;
                xid = dhcp_make_xid(cfg->mac, node_id);
            }
            size_t tlen = requesting
                ? dhcp_build_packet(s_tx, DHCP_MSG_REQUEST, xid, cfg->mac, node_id, NULL, offered_ip, server_id)
                : dhcp_build_packet(s_tx, DHCP_MSG_DISCOVER, xid, cfg->mac, node_id, NULL, NULL, NULL);
            if (requesting) req_attempts++;
            w5500_ensure_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);
            (void)w5500_send_udp_broadcast(DHCP_SOCK, DHCP_SERVER_PORT, s_tx, tlen);
            next_tx = now + 900000u;
        }

        int n = w5500_recv_udp(DHCP_SOCK, s_rx, sizeof(s_rx));
        if (n > 0 && dhcp_parse_reply(s_rx, (size_t)n, xid, cfg->mac, &rep)) {
            if (!requesting && rep.msg_type == DHCP_MSG_OFFER && rep.has_server_id && !ip_is_zero(rep.yiaddr)) {
                memcpy(offered_ip, rep.yiaddr, 4);
                memcpy(server_id, rep.server_id, 4);
                requesting = true;
                req_attempts = 0;
                next_tx = 0; // Send REQUEST immediately
            } else if (requesting && rep.msg_type == DHCP_MSG_ACK) {
                bool valid_ack = rep.has_server_id &&
                                 memcmp(rep.server_id, server_id, 4) == 0 &&
                                 memcmp(rep.yiaddr, offered_ip, 4) == 0 &&
                                 !ip_is_zero(rep.yiaddr) &&
                                 rep.has_subnet &&
                                 !ip_is_zero(rep.subnet);
                if (valid_ack) {
                    memcpy(cfg->ip, rep.yiaddr, 4);
                    memcpy(cfg->subnet, rep.subnet, 4);
                    if (rep.has_gateway) {
                        memcpy(cfg->gateway, rep.gateway, 4);
                    } else {
                        memset(cfg->gateway, 0, 4);
                    }
                    memcpy(s_last_ip, cfg->ip, 4);
                    memcpy(s_last_server_id, rep.server_id, 4);
                    s_have_lease = true;
                    dhcp_record_lease_timers(&rep);
                    w5500_apply_net_config(cfg);
                    w5500_close_socket(DHCP_SOCK);
                    return true;
                }
            } else if (requesting && rep.msg_type == DHCP_MSG_NAK &&
                       rep.has_server_id &&
                       memcmp(rep.server_id, server_id, 4) == 0) {
                requesting = false;
                req_attempts = 0;
                xid = dhcp_make_xid(cfg->mac, node_id);
                next_tx = now + 200000u;
            }
        }
        sleep_ms(5);
    }

    // Fallback to previous/static IP if no DHCP server responded
    w5500_apply_net_config(cfg);
    w5500_close_socket(DHCP_SOCK);
    return false;
}

// Intended for pre-watchdog boot init (passes core1_hb = NULL); watchdog_update() is skipped
// when hardware watchdog is not yet enabled. Post-watchdog callers should use dhcp_acquire_ex()
// with Core 1's heartbeat pointer (or dhcp_renew_start/poll for non-disruptive T1 renewals).
bool dhcp_acquire(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms) {
    return dhcp_acquire_ex(cfg, node_id, timeout_ms, NULL);
}
