#include "dhcp.h"
#include <stdio.h>
#include <string.h>
#include "pico/stdlib.h"
#include "hardware/watchdog.h"

#define DHCP_MSG_DISCOVER 1
#define DHCP_MSG_OFFER    2
#define DHCP_MSG_REQUEST  3
#define DHCP_MSG_ACK      5
#define DHCP_MSG_NAK      6

#define DHCP_HDR_LEN      240
#define DHCP_BUF_LEN      548

static uint32_t dhcp_make_xid(const uint8_t mac[6], uint8_t node_id) {
    uint32_t t = time_us_32();
    return t ^ ((uint32_t)mac[4] << 16) ^ ((uint32_t)mac[5] << 8) ^ (0x48460000u | node_id);
}

static size_t dhcp_build_packet(
    uint8_t *buf,
    uint8_t msg_type,
    uint32_t xid,
    const uint8_t mac[6],
    uint8_t node_id,
    const uint8_t *req_ip,
    const uint8_t *server_id
) {
    memset(buf, 0, DHCP_BUF_LEN);
    buf[0] = 1; // BOOTREQUEST
    buf[1] = 1; // Ethernet
    buf[2] = 6; // MAC length
    buf[3] = 0; // hops

    buf[4] = (uint8_t)(xid >> 24);
    buf[5] = (uint8_t)(xid >> 16);
    buf[6] = (uint8_t)(xid >> 8);
    buf[7] = (uint8_t)(xid & 0xFF);

    buf[10] = 0x80; // Broadcast flag so router replies reach 0.0.0.0 client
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

    // Option 12: Hostname ("hfrl-pico-<id>")
    char hostname[24];
    int hlen = snprintf(hostname, sizeof(hostname), "hfrl-pico-%u", (unsigned)node_id);
    if (hlen > 0 && hlen < (int)sizeof(hostname) && p + 2 + (size_t)hlen + 20 < DHCP_BUF_LEN) {
        buf[p++] = 12; buf[p++] = (uint8_t)hlen;
        memcpy(&buf[p], hostname, (size_t)hlen); p += (size_t)hlen;
    }

    if (msg_type == DHCP_MSG_REQUEST && req_ip && server_id) {
        // Option 50: Requested IP Address
        buf[p++] = 50; buf[p++] = 4;
        memcpy(&buf[p], req_ip, 4); p += 4;
        // Option 54: Server Identifier
        buf[p++] = 54; buf[p++] = 4;
        memcpy(&buf[p], server_id, 4); p += 4;
    }

    // Option 55: Parameter Request List (Subnet, Router, DNS)
    buf[p++] = 55; buf[p++] = 3; buf[p++] = 1; buf[p++] = 3; buf[p++] = 6;

    // End option
    buf[p++] = 255;
    return p < 300 ? 300 : p;
}

typedef struct {
    uint8_t msg_type;
    uint8_t yiaddr[4];
    uint8_t subnet[4];
    uint8_t gateway[4];
    uint8_t server_id[4];
    bool    has_subnet;
    bool    has_gateway;
    bool    has_server_id;
} dhcp_reply_t;

static bool dhcp_parse_reply(const uint8_t *buf, size_t len, uint32_t xid, const uint8_t mac[6], dhcp_reply_t *out) {
    if (len < DHCP_HDR_LEN + 4) return false;
    if (buf[0] != 2) return false; // BOOTREPLY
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
        if (p + olen > len) break;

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
        }
        p += olen;
    }
    return out->msg_type != 0;
}

bool dhcp_acquire(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms) {
    // Temporarily set IP to 0.0.0.0 for RFC-compliant DHCP broadcast
    w5500_net_config_t zero_cfg = {0};
    memcpy(zero_cfg.mac, cfg->mac, 6);
    w5500_apply_net_config(&zero_cfg);
    w5500_open_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);

    static uint8_t tx[DHCP_BUF_LEN];
    static uint8_t rx[DHCP_BUF_LEN];
    uint32_t xid = dhcp_make_xid(cfg->mac, node_id);
    uint64_t deadline = time_us_64() + (uint64_t)timeout_ms * 1000u;
    uint64_t next_tx = 0;

    bool requesting = false;
    uint8_t req_attempts = 0;
    uint8_t offered_ip[4] = {0};
    uint8_t server_id[4] = {0};
    dhcp_reply_t rep;

    while (time_us_64() < deadline) {
        watchdog_update();
        uint64_t now = time_us_64();
        if (now >= next_tx) {
            if (requesting && req_attempts >= 2) {
                requesting = false;
                req_attempts = 0;
                xid = dhcp_make_xid(cfg->mac, node_id);
            }
            size_t tlen = requesting
                ? dhcp_build_packet(tx, DHCP_MSG_REQUEST, xid, cfg->mac, node_id, offered_ip, server_id)
                : dhcp_build_packet(tx, DHCP_MSG_DISCOVER, xid, cfg->mac, node_id, NULL, NULL);
            if (requesting) req_attempts++;
            w5500_ensure_udp_socket(DHCP_SOCK, DHCP_CLIENT_PORT);
            w5500_send_udp_broadcast(DHCP_SOCK, DHCP_SERVER_PORT, tx, tlen);
            next_tx = now + 900000u;
        }

        int n = w5500_recv_udp(DHCP_SOCK, rx, sizeof(rx));
        if (n > 0 && dhcp_parse_reply(rx, (size_t)n, xid, cfg->mac, &rep)) {
            if (!requesting && rep.msg_type == DHCP_MSG_OFFER && rep.has_server_id) {
                memcpy(offered_ip, rep.yiaddr, 4);
                memcpy(server_id, rep.server_id, 4);
                requesting = true;
                req_attempts = 0;
                next_tx = 0; // Send REQUEST immediately
            } else if (requesting && rep.msg_type == DHCP_MSG_ACK) {
                memcpy(cfg->ip, rep.yiaddr, 4);
                if (rep.has_subnet) memcpy(cfg->subnet, rep.subnet, 4);
                if (rep.has_gateway) memcpy(cfg->gateway, rep.gateway, 4);
                w5500_apply_net_config(cfg);
                return true;
            } else if (rep.msg_type == DHCP_MSG_NAK) {
                requesting = false;
                req_attempts = 0;
                xid = dhcp_make_xid(cfg->mac, node_id);
                next_tx = now + 200000u;
            }
        }
        sleep_ms(5);
    }

    // Fallback to default static IP if no DHCP server responded
    w5500_apply_net_config(cfg);
    return false;
}
