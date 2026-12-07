/* A stand-in for the Pico SDK's pico/bootrom.h, for the tests on the computer. */
#ifndef HOST_PICO_BOOTROM_H
#define HOST_PICO_BOOTROM_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif
__attribute__((noreturn)) void reset_usb_boot(uint32_t gpio_mask, uint32_t disable_mask);
#ifdef __cplusplus
}
#endif

#endif
