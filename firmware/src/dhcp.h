#ifndef DHCP_H
#define DHCP_H

#include <stdbool.h>
#include <stdint.h>
#include "w5500.h"

#define DHCP_SOCK        3
#define DHCP_CLIENT_PORT 68
#define DHCP_SERVER_PORT 67

// Acquires IP/subnet/gateway via DHCP with Option 12 hostname "hfrl-pico-<node_id>".
// Returns true and fills `cfg` on DHCP ACK; returns false on timeout/error.
bool dhcp_acquire(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms);

// Same as dhcp_acquire(), except when `core1_hb != NULL` the watchdog is only kicked
// when `*core1_hb` advances (preventing Core 0 from masking a hung Core 1).
bool dhcp_acquire_ex(w5500_net_config_t *cfg, uint8_t node_id, uint32_t timeout_ms, const volatile uint32_t *core1_hb);

// Lease timers (seconds) parsed from the most recent DHCP ACK (0 if not provided).
uint32_t dhcp_get_last_lease_s(void);
uint32_t dhcp_get_last_t1_s(void);
uint32_t dhcp_get_last_t2_s(void);

#endif
