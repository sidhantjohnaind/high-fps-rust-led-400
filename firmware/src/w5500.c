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

#define Sn_MR_UDP     0x02
#define Sn_SR_UDP     0x22
#define Sn_CR_OPEN    0x01
#define Sn_CR_SEND    0x20
#define Sn_CR_RECV    0x40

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

static void w5500_wait_cr(uint8_t bsb) {
    for (uint32_t i = 0; i < 50000; i++) {
        if (w5500_read_u8(Sn_CR, bsb) == 0) return;
    }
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
    uint8_t ip[4] = {0}, mac[6] = {0};
    w5500_read_buf(REG_SIPR, 0x00, ip, 4);
    w5500_read_buf(REG_SHAR, 0x00, mac, 6);
    return memcmp(ip, cfg->ip, 4) == 0 && memcmp(mac, cfg->mac, 6) == 0;
}

bool w5500_init(const w5500_net_config_t *cfg) {
    // 10 MHz SPI for rock-solid reliability on jumper wires (still >120x faster than 400 FPS DDP needs)
    spi_init(W5500_SPI_PORT, 10 * 1000 * 1000);
    gpio_set_function(W5500_PIN_MISO, GPIO_FUNC_SPI);
    gpio_set_function(W5500_PIN_SCK,  GPIO_FUNC_SPI);
    gpio_set_function(W5500_PIN_MOSI, GPIO_FUNC_SPI);

    gpio_init(W5500_PIN_CS);
    gpio_set_dir(W5500_PIN_CS, GPIO_OUT);
    gpio_set_drive_strength(W5500_PIN_MISO, GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_CS,   GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_SCK,  GPIO_DRIVE_STRENGTH_4MA);
    gpio_set_drive_strength(W5500_PIN_MOSI, GPIO_DRIVE_STRENGTH_4MA);
    cs_deselect();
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
        w5500_write_u8(Sn_RXBUF_SIZE, (0 << 5) | 0x08, 8);
        w5500_write_u8(Sn_TXBUF_SIZE, (0 << 5) | 0x08, 2);
        w5500_write_u8(Sn_RXBUF_SIZE, (1 << 5) | 0x08, 0);
        w5500_write_u8(Sn_TXBUF_SIZE, (1 << 5) | 0x08, 2);
        w5500_write_u8(Sn_RXBUF_SIZE, (2 << 5) | 0x08, 2);
        w5500_write_u8(Sn_TXBUF_SIZE, (2 << 5) | 0x08, 2);
        w5500_write_u8(Sn_RXBUF_SIZE, (3 << 5) | 0x08, 2);
        w5500_write_u8(Sn_TXBUF_SIZE, (3 << 5) | 0x08, 2);
        for (uint8_t s = 4; s < 8; s++) {
            uint8_t s_bsb = (uint8_t)((s << 5) | 0x08);
            w5500_write_u8(Sn_RXBUF_SIZE, s_bsb, 0);
            w5500_write_u8(Sn_TXBUF_SIZE, s_bsb, 0);
        }

        if (w5500_verify_config(cfg)) {
            // Once cold-boot config is verified at 10 MHz, raise SPI to 25 MHz for 2,200-LED high-FPS DDP.
            spi_set_baudrate(W5500_SPI_PORT, 25 * 1000 * 1000);
            ok = true;
            break;
        }
        sleep_ms(40);
    }
    return ok;
}

void w5500_open_udp_socket(uint8_t sock, uint16_t port) {
    uint8_t bsb = (uint8_t)((sock << 5) | 0x08);
    w5500_write_u8(Sn_MR, bsb, Sn_MR_UDP);
    w5500_write_u16(Sn_PORT, bsb, port);
    w5500_write_u8(Sn_CR, bsb, Sn_CR_OPEN);
    w5500_wait_cr(bsb);
}

bool w5500_link_up(void) {
    return (w5500_read_u8(REG_PHYCFGR, 0x00) & 0x01) != 0;
}

void w5500_ensure_udp_socket(uint8_t sock, uint16_t port) {
    uint8_t bsb = (uint8_t)((sock << 5) | 0x08);
    if (w5500_read_u8(Sn_SR, bsb) != Sn_SR_UDP) {
        w5500_open_udp_socket(sock, port);
    }
}

static uint16_t w5500_read_u16_stable(uint16_t addr, uint8_t bsb) {
    uint16_t v1 = 0, v2 = 0;
    do {
        v1 = w5500_read_u16(addr, bsb);
        v2 = w5500_read_u16(addr, bsb);
    } while (v1 != v2);
    return v2;
}

int w5500_recv_udp(uint8_t sock, uint8_t *buf, size_t max_len) {
    uint8_t reg_bsb = (uint8_t)((sock << 5) | 0x08);
    uint8_t rx_bsb  = (uint8_t)((sock << 5) | 0x18);

    uint16_t rsr = w5500_read_u16_stable(Sn_RX_RSR, reg_bsb);
    if (rsr < 8) return 0;

    uint16_t rd = w5500_read_u16(Sn_RX_RD, reg_bsb);
    uint8_t udp_hdr[8];
    w5500_read_buf(rd, rx_bsb, udp_hdr, 8);
    uint16_t pkt_len = ((uint16_t)udp_hdr[6] << 8) | udp_hdr[7];

    // Guard against SPI-glitched bogus lengths that would desync Sn_RX_RD permanently.
    if ((uint32_t)8 + (uint32_t)pkt_len > (uint32_t)rsr || pkt_len > 2048u) {
        w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + rsr));
        w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
        w5500_wait_cr(reg_bsb);
        return 0;
    }

    size_t copy_len = pkt_len < max_len ? pkt_len : max_len;
    if (copy_len > 0) {
        w5500_read_buf((uint16_t)(rd + 8), rx_bsb, buf, copy_len);
    }

    w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + 8 + pkt_len));
    w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
    w5500_wait_cr(reg_bsb);
    return (int)copy_len;
}

int w5500_recv_udp_from(uint8_t sock, uint8_t *buf, size_t max_len, uint8_t src_ip[4], uint16_t *src_port) {
    uint8_t reg_bsb = (uint8_t)((sock << 5) | 0x08);
    uint8_t rx_bsb  = (uint8_t)((sock << 5) | 0x18);

    uint16_t rsr = w5500_read_u16_stable(Sn_RX_RSR, reg_bsb);
    if (rsr < 8) return 0;

    uint16_t rd = w5500_read_u16(Sn_RX_RD, reg_bsb);
    uint8_t udp_hdr[8];
    w5500_read_buf(rd, rx_bsb, udp_hdr, 8);
    if (src_ip) {
        src_ip[0] = udp_hdr[0]; src_ip[1] = udp_hdr[1]; src_ip[2] = udp_hdr[2]; src_ip[3] = udp_hdr[3];
    }
    if (src_port) {
        *src_port = ((uint16_t)udp_hdr[4] << 8) | udp_hdr[5];
    }
    uint16_t pkt_len = ((uint16_t)udp_hdr[6] << 8) | udp_hdr[7];

    if ((uint32_t)8 + (uint32_t)pkt_len > (uint32_t)rsr || pkt_len > 2048u) {
        w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + rsr));
        w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
        w5500_wait_cr(reg_bsb);
        return 0;
    }

    size_t copy_len = pkt_len < max_len ? pkt_len : max_len;
    if (copy_len > 0) {
        w5500_read_buf((uint16_t)(rd + 8), rx_bsb, buf, copy_len);
    }

    w5500_write_u16(Sn_RX_RD, reg_bsb, (uint16_t)(rd + 8 + pkt_len));
    w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_RECV);
    w5500_wait_cr(reg_bsb);
    return (int)copy_len;
}

void w5500_send_udp_to(uint8_t sock, const uint8_t dst_ip[4], uint16_t dst_port, const uint8_t *data, size_t len) {
    if (len == 0 || len > 1472u) return;
    uint8_t reg_bsb = (uint8_t)((sock << 5) | 0x08);
    uint8_t tx_bsb  = (uint8_t)((sock << 5) | 0x10);

    // Wait briefly for TX buffer free space so bursts never overwrite unsent data.
    bool has_space = false;
    for (int tries = 0; tries < 50; tries++) {
        uint16_t fsr = w5500_read_u16_stable(Sn_TX_FSR, reg_bsb);
        if (fsr >= len) {
            has_space = true;
            break;
        }
        sleep_us(50);
    }
    if (!has_space) return;

    w5500_write_buf(Sn_DIPR, reg_bsb, dst_ip, 4);
    w5500_write_u16(Sn_DPORT, reg_bsb, dst_port);

    uint16_t wr = w5500_read_u16(Sn_TX_WR, reg_bsb);
    w5500_write_buf(wr, tx_bsb, data, len);
    w5500_write_u16(Sn_TX_WR, reg_bsb, (uint16_t)(wr + len));
    w5500_write_u8(Sn_CR, reg_bsb, Sn_CR_SEND);
    w5500_wait_cr(reg_bsb);
}

void w5500_send_udp_broadcast(uint8_t sock, uint16_t dst_port, const uint8_t *data, size_t len) {
    uint8_t bcast[4] = {255, 255, 255, 255};
    w5500_send_udp_to(sock, bcast, dst_port, data, len);
}
