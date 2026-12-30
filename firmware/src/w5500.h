#ifndef W5500_H
#define W5500_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include "hardware/spi.h"

#define W5500_SPI_PORT spi0
#define W5500_PIN_MISO 16
#define W5500_PIN_CS   17
#define W5500_PIN_SCK  18
#define W5500_PIN_MOSI 19
// W5500 RST tied to Pico RUN (GP20 is used for LED output)

#define DDP_UDP_PORT       4048
#define DISCOVERY_UDP_PORT 4049

typedef struct {
    uint8_t mac[6];
    uint8_t ip[4];
    uint8_t subnet[4];
    uint8_t gateway[4];
} w5500_net_config_t;

bool    w5500_init(const w5500_net_config_t *cfg);
void    w5500_apply_net_config(const w5500_net_config_t *cfg);
uint8_t w5500_version(void);
bool    w5500_verify_config(const w5500_net_config_t *cfg);
void    w5500_set_safe_spi_clock(void);
void    w5500_open_udp_socket(uint8_t sock, uint16_t port);
void    w5500_close_socket(uint8_t sock);
bool    w5500_link_up(void);
void    w5500_ensure_udp_socket(uint8_t sock, uint16_t port);
int     w5500_recv_udp(uint8_t sock, uint8_t *buf, size_t max_len);
int     w5500_recv_udp_from(uint8_t sock, uint8_t *buf, size_t max_len, uint8_t src_ip[4], uint16_t *src_port);
bool    w5500_send_udp_to(uint8_t sock, const uint8_t dst_ip[4], uint16_t dst_port, const uint8_t *data, size_t len);
bool    w5500_send_udp_broadcast(uint8_t sock, uint16_t dst_port, const uint8_t *data, size_t len);

#endif
