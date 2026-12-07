#include "pico/stdlib.h"
#include "tusb.h"
#include "unprobe.h"

#define ECHO 1 /* CDC instance of our own port */

/* Our own TinyUSB callback. unprobe sees the line coding first (a 1200 baud open of the
 * log port reboots into BOOTSEL), then this runs as usual. */
void tud_cdc_line_coding_cb(uint8_t itf, cdc_line_coding_t const *coding) {
    if (itf == ECHO) {
        unprobe_info("echo port: %lu baud", (unsigned long)coding->bit_rate);
    }
}

int main(void) {
    /* unprobe already started TinyUSB (and runs tud_task() in the background); calling
     * tusb_init() again is harmless, which keeps this code the same without unprobe. */
    tusb_init();
    unprobe_info("hello from the attach example");

    uint32_t last = 0;
    for (;;) {
        /* Calling tud_task() here is fine too: it never runs twice at the same time. */
        tud_task();

        if (tud_cdc_n_available(ECHO)) {
            char buf[64];
            uint32_t n = tud_cdc_n_read(ECHO, buf, sizeof buf);
            tud_cdc_n_write(ECHO, buf, n);
            tud_cdc_n_write_flush(ECHO);
            unprobe_info("echoed %lu bytes: %.*s", (unsigned long)n, (int)n, buf);
        }

        uint32_t now = to_ms_since_boot(get_absolute_time());
        if (now - last >= 2000) {
            last = now;
            unprobe_info("alive, %lu ms", (unsigned long)now);
        }
    }
}
