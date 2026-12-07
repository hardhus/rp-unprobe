#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#include "pico/stdlib.h"
#include "unprobe.h"
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
#include "pico/cyw43_arch.h"
#endif

static void led_init(void) {
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
    if (cyw43_arch_init()) {
        unprobe_panic("WiFi chip init failed");
    }
#elif defined(PICO_DEFAULT_LED_PIN)
    gpio_init(PICO_DEFAULT_LED_PIN);
    gpio_set_dir(PICO_DEFAULT_LED_PIN, GPIO_OUT);
#endif
}

static void led_set(bool on) {
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
    cyw43_arch_gpio_put(CYW43_WL_GPIO_LED_PIN, on);
#elif defined(PICO_DEFAULT_LED_PIN)
    gpio_put(PICO_DEFAULT_LED_PIN, on);
#else
    (void)on;
#endif
}

#ifdef CRASH
/* What each crash looks like on the next boot. */
static volatile int zero;

static int recurse(int n) {
    volatile char buf[64];
    buf[0] = (char)n;
    return recurse(n + 1) + buf[0];
}

static void crash(void) {
    unprobe_warn("crashing on purpose (CRASH=%d)", CRASH);
    switch (CRASH) {
    case 1:
        unprobe_panic("sensor %d not found", 3);
    case 2:
        panic("the SDK's panic(): %s", "out of buffers");
    case 3:
        assert(zero == 1);
        break;
    case 4:
        ((void (*)(void))0x30000000)();
        break; /* jump to nowhere: HardFault */
    case 5:
        unprobe_info("%d", recurse(0));
        break; /* stack overflow */
    case 6:
        abort();
    case 7:
        exit(3);
    case 8:
        __builtin_trap(); /* an undefined instruction: HardFault */
    }
}
#endif

int main(void) {
    led_init();
    unprobe_info("hello from %s", "unprobe");
    printf("printf works too: %d + %d = %d\n", 2, 2, 4);

    for (int i = 0;; i++) {
        bool on = i % 2 == 0;
        led_set(on);
        unprobe_info("LED %s", on ? "ON" : "OFF");
        if (i == 2) {
            unprobe_stack_usage_t s;
            if (unprobe_stack_usage(&s)) {
                unprobe_debug("stack: %u of %u bytes", (unsigned)s.used, (unsigned)s.size);
            }
        }
#ifdef CRASH
        if (i == 4) {
            crash();
        }
#endif
        sleep_ms(500);
    }
}
