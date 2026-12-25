#ifndef OTA_H
#define OTA_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#define OTA_UDP_PORT 4050
#define OTA_SOCK     2

// Load saved runtime pin/LED config from flash (if valid) into g_num_channels / g_leds_per_ch.
void ota_load_saved_config(void);

// Returns true while a firmware OTA upload is in progress (so DHCP retry stays out of the way).
bool ota_is_active(void);

// Return true if firmware should stop normal loop (rebooting into new image)
// Sets *cfg_changed = true if runtime pins/leds_per_ch changed live via OTA_CMD_CFG.
bool ota_handle_packet(
    uint8_t sock,
    const uint8_t *buf,
    size_t len,
    const uint8_t src_ip[4],
    uint16_t src_port,
    bool *cfg_changed
);

#endif
