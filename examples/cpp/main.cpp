#include <cstdlib>
#include <exception>

#include "pico/stdlib.h"
#include "unprobe.hpp"
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
#include "pico/cyw43_arch.h"
#endif

namespace {

class Led {
  public:
    Led() {
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
        if (cyw43_arch_init()) {
            unprobe::panic("WiFi chip init failed");
        }
#elif defined(PICO_DEFAULT_LED_PIN)
        gpio_init(PICO_DEFAULT_LED_PIN);
        gpio_set_dir(PICO_DEFAULT_LED_PIN, GPIO_OUT);
#endif
    }

    void set(bool on) {
#ifdef CYW43_WL_GPIO_LED_PIN /* Pico W, Pico 2 W: the LED is on the WiFi chip */
        cyw43_arch_gpio_put(CYW43_WL_GPIO_LED_PIN, on);
#elif defined(PICO_DEFAULT_LED_PIN)
        gpio_put(PICO_DEFAULT_LED_PIN, on);
#endif
        on_ = on;
    }

    [[nodiscard]] bool on() const { return on_; }

  private:
    bool on_ = false;
};

// Your own types print with {} once they have an unprobe_format, like Display in Rust.
struct Blink {
    int count;
    bool on;
};

void unprobe_format(unprobe::Out &out, const Blink &blink) {
    out.print("blink #{} ({})", blink.count, blink.on ? "ON" : "OFF");
}

#ifdef CRASH
int recurse(int n) {
    volatile char buf[64];
    buf[0] = static_cast<char>(n);
    return recurse(n + 1) + buf[0];
}

void crash() {
    unprobe::warn("crashing on purpose (CRASH={})", CRASH);
    switch (CRASH) {
    case 1:
        unprobe::panic("sensor {} not found", 3);
    case 2:
        std::terminate(); // what an uncaught exception or a pure virtual call ends in
    case 3:
        reinterpret_cast<void (*)()>(0x30000000)();
        break; // HardFault
    case 4:
        unprobe::info("{}", recurse(0));
        break; // stack overflow
    }
}
#endif

} // namespace

int main() {
    Led led;
    unprobe::info("hello from {}", "unprobe");
    unprobe::debug("formatting: {:.2} {:#x} {:08b} {:>6}|{:<6}| {{}}", 3.14159, 255, 5, "right",
                   "left");

    for (int i = 0;; i++) {
        led.set(i % 2 == 0);
        unprobe::info("{}", Blink{i, led.on()});
        if (i == 2) {
            if (auto s = unprobe::stack_usage()) {
                unprobe::debug("stack: {} of {} bytes", s->used, s->size);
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
