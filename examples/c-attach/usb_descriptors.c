/* Our own USB device: two serial ports. The unprobe log port must come first. */
#include <string.h>

#include "pico/unique_id.h"
#include "tusb.h"

static const tusb_desc_device_t device = {
    .bLength = sizeof(tusb_desc_device_t),
    .bDescriptorType = TUSB_DESC_DEVICE,
    .bcdUSB = 0x0200,
    .bDeviceClass = TUSB_CLASS_MISC,
    .bDeviceSubClass = MISC_SUBCLASS_COMMON,
    .bDeviceProtocol = MISC_PROTOCOL_IAD,
    .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
    .idVendor = 0xc0de,
    .idProduct = 0xca7e,
    .bcdDevice = 0x0100,
    .iManufacturer = 1,
    .iProduct = 2,
    .iSerialNumber = 3,
    .bNumConfigurations = 1,
};

enum { ITF_LOG, ITF_LOG_DATA, ITF_ECHO, ITF_ECHO_DATA, ITF_COUNT };

#define CONFIG_LEN (TUD_CONFIG_DESC_LEN + (2 * TUD_CDC_DESC_LEN))

// NOLINTBEGIN(bugprone-signed-bitwise): TinyUSB's descriptor macros shift signed values; not our
// code
static const uint8_t configuration[] = {
    TUD_CONFIG_DESCRIPTOR(1, ITF_COUNT, 0, CONFIG_LEN, 0, 100),
    /* CDC 0 = the unprobe log port: first, so it has the lowest interface number */
    TUD_CDC_DESCRIPTOR(ITF_LOG, 4, 0x81, 8, 0x02, 0x82, 64),
    /* CDC 1 = our echo port */
    TUD_CDC_DESCRIPTOR(ITF_ECHO, 5, 0x83, 8, 0x04, 0x84, 64),
};
// NOLINTEND(bugprone-signed-bitwise)

uint8_t const *tud_descriptor_device_cb(void) {
    return (uint8_t const *)&device;
}

uint8_t const *tud_descriptor_configuration_cb(uint8_t index) {
    (void)index;
    return configuration;
}

static const char *const strings[] = {
    NULL, "unprobe example", "attach: log + echo", NULL, "unprobe log", "echo",
};

uint16_t const *tud_descriptor_string_cb(uint8_t index, uint16_t langid) {
    (void)langid;
    static uint16_t desc[33];
    char serial[(2 * PICO_UNIQUE_BOARD_ID_SIZE_BYTES) + 1];
    const char *s = NULL;
    if (index == 0) {
        desc[1] = 0x0409;
        desc[0] = ((unsigned)TUSB_DESC_STRING << 8) | 4;
        return desc;
    }
    if (index == 3) {
        pico_get_unique_board_id_string(serial, sizeof serial);
        s = serial;
    } else if (index < sizeof strings / sizeof strings[0]) {
        s = strings[index];
    } else {
        return NULL;
    }
    size_t len = strlen(s);
    if (len > 32) {
        len = 32;
    }
    for (size_t i = 0; i < len; i++) {
        desc[1 + i] = (uint8_t)s[i];
    }
    desc[0] = (uint16_t)(((unsigned)TUSB_DESC_STRING << 8) | ((2 * len) + 2));
    return desc;
}
