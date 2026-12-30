#include "w5500.h"
#include <string.h>
#include "pico/stdlib.h"
#include "hardware/gpio.h"

// W5500 Common Register Block (BSB = 0x00)
#define REG_MR        0x0000
#define REG_GAR       0x0001
#define REG_SUBR      0x0005
#define REG_SHAR      0x0009
#define REG_SIPR      0x000F
#define REG_PHYCFGR   0x002E
#define REG_VERSIONR  0x0039

// Socket n Register Block (BSB = (n << 5) | 0x08)
#define Sn_MR         0x0000
#define Sn_CR         0x0001
#define Sn_IR         0x0002
#define Sn_SR         0x0003
#define Sn_PORT       0x0004
#define Sn_DIPR       0x000C
#define Sn_DPORT      0x0010
#define Sn_RXBUF_SIZE 0x001E
#define Sn_TXBUF_SIZE 0x001F
#define Sn_TX_FSR     0x0020
#define Sn_TX_WR      0x0024
#define Sn_RX_RSR     0x0026
#define Sn_RX_RD      0x0028

#define Sn_IR_TIMEOUT 0x08
#define Sn_IR_SEND_OK 0x10

#define Sn_MR_UDP     0x02
#define Sn_SR_UDP     0x22
#define Sn_CR_OPEN    0x01
#define Sn_CR_CLOSE   0x10
#define Sn_CR_SEND    0x20
#define Sn_CR_RECV    0x40

#define W5500_SPI_SAFE_HZ (10u * 1000u * 1000u)
#define W5500_SPI_FAST_HZ (25u * 1000u * 1000u)

static bool     s_force_safe_spi = false;
static bool     s_running_fast_spi = false;
static uint8_t  s_verify_fail_count = 0;
static uint16_t s_sock_port[8] = {0};
static bool     s_sock_tx_pending[8] = {false};

static inline void cs_select(void)   { gpio_put(W5500_PIN_CS, 0); }
static inline void cs_deselect(void) { gpio_put(W5500_PIN_CS, 1); }

static void w5500_write_buf(uint16_t addr, uint8_t bsb, const uint8_t *data, size_t len) {
    uint8_t hdr[3] = { (uint8_t)(addr >> 8), (uint8_t)(addr & 0xFF), (uint8_t)(bsb | 0x04) };
    cs_select();
    spi_write_blocking(W5500_SPI_PORT, hdr, 3);
    spi_write_blocking(W5500_SPI_PORT, data, len);
    cs_deselect();
}

static void w5500_read_buf(uint16_t addr, uint8_t bsb, uint8_t *data, size_t len) {
    uint8_t hdr[3] = { (uint8_t)(addr >> 8), (uint8_t)(addr & 0xFF), (uint8_t)(bsb & ~0x04) };
    cs_select();
    spi_write_blocking(W5500_SPI_PORT, hdr, 3);
    spi_read_blocking(W5500_SPI_PORT, 0x00, data, len);
    cs_deselect();
}

static void w5500_write_u8(uint16_t addr, uint8_t bsb, uint8_t val) { w5500_write_buf(addr, bsb, &val, 1); }
static uint8_t w5500_read_u8(uint16_t addr, uint8_t bsb) { uint8_t v = 0; w5500_read_buf(addr, bsb, &v, 1); return v; }

static uint16_t w5500_read_u16(uint16_t addr, uint8_t bsb) {
    uint8_t buf[2] = {0};
    w5500_read_buf(addr, bsb, buf, 2);
    return ((uint16_t)buf[0] << 8) | buf[1];
}

static void w5500_write_u16(uint16_t addr, uint8_t bsb, uint16_t val) {
    uint8_t buf[2] = { (uint8_t)(val >> 8), (uint8_t)(val & 0xFF) };
    w5500_write_buf(addr, bsb, buf, 2);
}

static bool w5500_wait_cr(uint8_t bsb) {
    for (uint32_t i = 0; i < 2000u; i++) {
        if (w5500_read_u8(Sn_CR, bsb) == 0) return true;
    }
    return false;
}

static uint8_t w5500_expected_rx_kb(uint8_t sock) {
    if (sock == 0) return 8u;
    if (sock == 2 || sock == 3) return 2u;
    return 0u;
}

static uint8_t w5500_expected_tx_kb(uint8_t sock) {
    if (sock <= 3) return 2u;
    return 0u;
}

static uint16_t w5500_rx_buf_size(uint8_t sock) {
    return (uint16_t)w5500_expected_rx_kb(sock) * 1024u;
}

void w5500_set_safe_spi_clock(void) {
    s_force_safe_spi = true;
    s_running_fast_spi = false;
    spi_set_baudrate(W5500_SPI_PORT, W5500_SPI_SAFE_HZ);
}

uint8_t w5500_version(void) {
    return w5500_read_u8(REG_VERSIONR, 0x00);
}

void w5500_apply_net_config(const w5500_net_config_t *cfg) {
    w5500_write_buf(REG_GAR,  0x00, cfg->gateway, 4);
    w5500_write_buf(REG_SUBR, 0x00, cfg->subnet,  4);
    w5500_write_buf(REG_SHAR, 0x00, cfg->mac,     6);
    w5500_write_buf(REG_SIPR, 0x00, cfg->ip,      4);
}

bool w5500_verify_config(const w5500_net_config_t *cfg) {
    uint8_t ip[4] = {0}, mac[6] = {0}, sub[4] = {0}, gw[4] = {0};
    w5500_read_buf(REG_SIPR, 0x00, ip, 4);
    w5500_read_buf(REG_SHAR, 0x00, mac, 6);
    w5500_read_buf(REG_SUBR, 0x00, sub, 4);
    w5500_read_buf(REG_GAR,  0x00, gw, 4);
    bool ok = memcmp(ip, cfg->ip, 4) == 0 &&
              memcmp(mac, cfg->mac, 6) == 0 &&
              memcmp(sub, cfg->subnet, 4) == 0 &&
              memcmp(gw, cfg->gateway, 4) == 0;
    if (ok) {
        for (uint8_t s = 0; s < 8; s++) {
            uint8_t s_bsb = (uint8_t)((s << 5) | 0x08);
            if (w5500_read_u8(Sn_RXBUF_SIZE, s_bsb) != w5500_expected_rx_kb(s) ||
                w5500_read_u8(Sn_TXBUF_SIZE, s_bsb) != w5500_expected_tx_kb(s)) {
                ok = false;
                break;
            }
        }
    }
    if (ok) {
        s_verify_fail_count = 0;
    } else if (s_running_fast_spi && ++s_verify_fail_count >= 3u) {
        w5500_set_safe_spi_clock();
    }
    return ok;
}

bool w5500_init(const w5500_net_config_t *cfg) {
    // Start at 10 MHz SPI for reliable cold-boot config on jumper wires
    s_running_fast_spi = false;
    s_verify_fail_count = 0;
    memset(s_sock_port, 0, sizeof(s_sock_port));
    memset(s_sock_tx_pending, 0, sizeof(s_sock_tx_pending));
    spi_init(W5500_SPI_PORT, W5500_SPI_SAFE_HZ);
    gpio_set_function(W5500_PIN_MISO, GPIO_FUNC_SPI);
    gpio_set_function(W5500_PIN_SCK,  GPIO_FUNC_SPI);
    gpio_set_function(W5500_PIN_MOSI, GPIO_FUNC_SPI);

    gpio_init(W5500_PIN_CS);
    // Preload output latch HIGH before enabling output driver so CS never pulses LOW.
    cs_deselect();
    gpio_set_dir(W5500_PIN_CS, GPIO_OUT);
    gpio_set_drive_strength(W5500_PIN_MISO, GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_CS,   GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_SCK,  GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_MOSI, GPIO_DRIVE_STRENGTH_4MA);
    sleep_ms(50);

    bool ok = false;
    for (int attempt = 0; attempt < 5; attempt++) {
        // Software reset via MR (W5500 RST tied to RUN)
        w5500_write_u8(REG_MR, 0x00, 0x80);
        sleep_ms(30);

        if (w5500_version() != 0x04) {
            sleep_ms(50);
            continue;
        }

        w5500_write_buf(REG_GAR,  0x00, cfg->gateway, 4);
        w5500_write_buf(REG_SUBR, 0x00, cfg->subnet,  4);
        w5500_write_buf(REG_SHAR, 0x00, cfg->mac,     6);
        w5500_write_buf(REG_SIPR, 0x00, cfg->ip,      4);

        // Socket 0: 8 KB RX / 2 KB TX (DDP); Socket 1: 2 KB TX (beacon); Socket 2: 2 KB RX/TX (OTA); Socket 3: 2 KB RX/TX (DHCP)
        for (uint8_t s = 0; s < 8; s++) {
            uint8_t s_bsb = (uint8_t)((s << 5) | 0x08);
            w5500_write_u8(Sn_RXBUF_SIZE, s_bsb, w5500_expected_rx_kb(s));
            w5500_write_u8(Sn_TXBUF_SIZE, s_bsb, w5500_expected_tx_kb(s));
        }

        if (w5500_verify_config(cfg)) {
            // Once cold-boot config is verified at 10 MHz, raise SPI to 25 MHz unless fallback is latched.
            if (!s_force_safe_spi) {
                spi_set_baudrate(W5500_SPI_PORT, W5500_SPI_FAST_HZ);
                s_running_fast_spi = true;
            } else {
                spi_set_baudrate(W5500_SPI_PORT, W5500_SPI_SAFE_HZ);
                s_running_fast_spi = false;
            }
            s_verify_fail_count = 0;
            ok = true;
            break;
        }
        sleep_ms(40);
    }
    return ok;
}

void w5500_close_socket(uint8_t sock) {
    if (sock >= 8) return;
    s_sock_port[sock] = 0;
    s_sock_tx_pending[sock] = false;
    uint8_t bsb = (uint8_t)((sock << 5) | 0x08);
    w5500_write_u8(Sn_CR, bsb, Sn_CR_CLOSE);
    w5500_wait_cr(bsb);
}

void w5500_open_udp_socket(uint8_t sock, uint16_t port) {
    if (sock >= 8) return;
    s_sock_port[sock] = port;
    s_sock_tx_pending[sock] = false;
    uint8_t bsb = (uint8_t)((sock << 5) | 0x08);
    w5500_write_u8(Sn_CR, bsb, Sn_CR_CLOSE);
    w5500_wait_cr(bsb);
    w5500_write_u8(Sn_IR, bsb, (uint8_t)(Sn_IR_SEND_OK | Sn_IR_TIMEOUT));
    w5500_write_u8(Sn_MR, bsb, Sn_MR_UDP);
    w5500_write_u16(Sn_PORT, bsb, port);
    w5500_write_u8(Sn_CR, bsb, Sn_CR_OPEN);
    w5500_wait_cr(bsb);
}

bool w5500_link_up(void) {
    return (w5500_read_u8(REG_PHYCFGR, 0x00) & 0x01) != 0;
}

void w5500_ensure_udp_socket(uint8_t sock, uint16_t port) {
    if (sock >= 8) return;
    uint8_t bsb = (uint8_t)((sock << 5) | 0x08);
    if (w5500_read_u8(Sn_SR, bsb) != Sn_SR_UDP) {
        w5500_open_udp_socket(sock, port);
    }
}

static void w5500_reopen_socket(uint8_t sock) {
    if (s_sock_port[sock] != 0) {
        w5500_open_udp_socket(sock, s_sock_port[sock]);
    } else {
        w5500_close_socket(sock);
    }
}

static bool w5500_read_u16_stable_ok(uint16_t addr, uint8_t bsb, uint16_t *out) {
    for (int i = 0; i < 16; i++) {
        uint16_t v1 = w5500_read_u16(addr, bsb);
        uint16_t v2 = w5500_read_u16(addr, bsb);
        if (v1 == v2) {
            *out = v2;
            return true;
        }
    }
    return false;
}

// Returns >0 on packet received, 0 when RX ring is empty, <0 on error or dropped datagram.
static int w5500_recv_udp_impl(uint8_t sock, uint8_t *buf, size_t max_len, uint8_t src_ip[4], uint16_t *src_port) {
    if (sock >= 8 || !buf || max_len == 0) return -1;
    uint16_t rx_buf_size = w5500_rx_buf_size(sock);
    if (rx_buf_size == 0) return -1;

    uint8_t reg_bsb = (uint8_t)((sock << 5) | 0x08);
    uint8_t rx_bsb  = (uint8_t)((sock << 5) | 0x18);

    uint16_t rsr = 0;
    if (!w5500_read_u16_stable_ok(Sn_RX_RSR, reg_bsb, &rsr)) return -1;
    if (rsr == 0) return 0;
    if (rsr < 8) {
        uint16_t rd = 0;
        if (w5500_read_u16_stable_ok(Sn_RX_RD, reg_bsb, &rd)) {
            w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + rsr));
            w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
            if (!w5500_wait_cr(reg_bsb)) {
                w5500_reopen_socket(sock);
            }
        } else {
            w5500_reopen_socket(sock);
        }
        return -1;
    }
    if (rsr > rx_buf_size) {
        w5500_reopen_socket(sock);
        return -1;
    }

    uint16_t rd = 0;
    if (!w5500_read_u16_stable_ok(Sn_RX_RD, reg_bsb, &rd)) return -1;
    uint8_t udp_hdr[8];
    w5500_read_buf(rd, rx_bsb, udp_hdr, 8);
    uint16_t pkt_len = ((uint16_t)udp_hdr[6] << 8) | udp_hdr[7];

    // Guard against SPI-glitched bogus lengths that would desync Sn_RX_RD permanently.
    if ((uint32_t)8 + (uint32_t)pkt_len > (uint32_t)rsr || pkt_len > 2048u) {
        w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + rsr));
        w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
        w5500_wait_cr(reg_bsb);
        return -1;
    }

    // Drop oversized datagrams whole instead of silently truncating them.
    if (pkt_len > max_len) {
        w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + 8 + pkt_len));
        w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
        w5500_wait_cr(reg_bsb);
        return -1;
    }

    if (pkt_len > 0) {
        w5500_read_buf((uint16_t)(rd + 8), rx_bsb, buf, pkt_len);
    }

    w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + 8 + pkt_len));
    w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
    w5500_wait_cr(reg_bsb);

    // Treat 0-byte UDP payloads as dropped so drain loops keep consuming queued packets.
    if (pkt_len == 0) return -1;

    if (src_ip) {
        src_ip[0] = udp_hdr[0]; src_ip[1] = udp_hdr[1]; src_ip[2] = udp_hdr[2]; src_ip[3] = udp_hdr[3];
    }
    if (src_port) {
        *src_port = ((uint16_t)udp_hdr[4] << 8) | udp_hdr[5];
    }
    return (int)pkt_len;
}

int w5500_recv_udp(uint8_t sock, uint8_t *buf, size_t max_len) {
    return w5500_recv_udp_impl(sock, buf, max_len, NULL, NULL);
}

int w5500_recv_udp_from(uint8_t sock, uint8_t *buf, size_t max_len, uint8_t src_ip[4], uint16_t *src_port) {
    return w5500_recv_udp_impl(sock, buf, max_len, src_ip, src_port);
}

bool w5500_send_udp_to(uint8_t sock, const uint8_t dst_ip[4], uint16_t dst_port, const uint8_t *data, size_t len) {
    if (sock >= 8 || !dst_ip || !data || len == 0 || len > 1472u) return false;
    uint8_t reg_bsb = (uint8_t)((sock << 5) | 0x08);
    uint8_t tx_bsb  = (uint8_t)((sock << 5) | 0x10);

    if (w5500_read_u8(Sn_SR, reg_bsb) != Sn_SR_UDP) return false;

    // Wait briefly for any prior send to complete before overwriting Sn_DIPR/Sn_DPORT.
    if (s_sock_tx_pending[sock]) {
        bool send_done = false;
        for (int tries = 0; tries < 50; tries++) {
            uint8_t ir = w5500_read_u8(Sn_IR, reg_bsb);
            uint8_t done_bits = (uint8_t)(ir & (Sn_IR_SEND_OK | Sn_IR_TIMEOUT));
            if (done_bits != 0) {
                w5500_write_u8(Sn_IR, reg_bsb, done_bits);
                s_sock_tx_pending[sock] = false;
                send_done = true;
                break;
            }
            sleep_us(50);
        }
        if (!send_done) {
            s_sock_tx_pending[sock] = false;
            w5500_reopen_socket(sock);
            return false;
        }
    } else {
        uint8_t stale_bits = (uint8_t)(w5500_read_u8(Sn_IR, reg_bsb) & (Sn_IR_SEND_OK | Sn_IR_TIMEOUT));
        if (stale_bits != 0) {
            w5500_write_u8(Sn_IR, reg_bsb, stale_bits);
        }
    }

    // Wait briefly for TX buffer free space so bursts never overwrite unsent data.
    bool has_space = false;
    for (int tries = 0; tries < 50; tries++) {
        uint16_t fsr = 0;
        if (w5500_read_u16_stable_ok(Sn_TX_FSR, reg_bsb, &fsr) && fsr >= len) {
            has_space = true;
            break;
        }
        sleep_us(50);
    }
    if (!has_space) return false;

    uint16_t wr = 0;
    if (!w5500_read_u16_stable_ok(Sn_TX_WR, reg_bsb, &wr)) return false;

    w5500_write_buf(Sn_DIPR, reg_bsb, dst_ip, 4);
    w5500_write_u16(Sn_DPORT, reg_bsb, dst_port);

    w5500_write_buf(wr, tx_bsb, data, len);
    w5500_write_u16(Sn_TX_WR, reg_bsb, (uint16_t)(wr + len));
    w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_SEND);
    bool sent = w5500_wait_cr(reg_bsb);
    if (sent) {
        s_sock_tx_pending[sock] = true;
    }
    return sent;
}

bool w5500_send_udp_broadcast(uint8_t sock, uint16_t dst_port, const uint8_t *data, size_t len) {
    uint8_t bcast[4] = {255, 255, 255, 255};
    return w5500_send_udp_to(sock, bcast, dst_port, data, len);
}
