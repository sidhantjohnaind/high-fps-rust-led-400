#ifndef DHCP_H
#define DHCP_H

#include <stdbool.h>
#include <stdint.h>
#include "w5500.h"

#define DHCP_SOCK        3
#define DHCP_CLIENT_PORT 68
#define DHCP_SERVER_PORT 67

// Acquires IP/subnet/gateway via DHCP with Option 12 hostname "hfrl-pico-<node_id>".
// Returns true and fills `out_cfg` on DHCP ACK; returns false on timeout/error.
bool dhcp_acquire(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms);

#endif
