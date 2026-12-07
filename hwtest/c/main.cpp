// rp-unprobe on real hardware, C++ API (unprobe.hpp): one firmware with every scenario of
// `cargo xtask hw-test`. The same scenarios as ../rust/src/main.rs and main.c (see there).
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <string_view>

#include "hardware/watchdog.h"
#include "pico/multicore.h"
#include "pico/stdlib.h"
#include "unprobe.hpp"

// The scenario's name, NUL-padded; patched by the xtask (extern "C": an unmangled symbol).
extern "C" {
extern const volatile char HWTEST_SCENARIO[32];
const volatile char HWTEST_SCENARIO[32] = "none";
}

namespace {

char name[33];
// The scenario without the build prefix (`forced_panic` runs `panic`).
const char *what = name;

// The patched name; volatile reads, the compiler must not fold in "none".
void read_name() {
    for (std::size_t i = 0; i < 32; i++) {
        name[i] = HWTEST_SCENARIO[i];
    }
    name[32] = 0;
    what = std::strncmp(name, "forced_", 7) == 0 ? name + 7 : name;
}

bool is(const char *scenario) {
    return std::strcmp(what, scenario) == 0;
}

// Fills the log buffer: many lines at once, with interrupts off so that USB can't send any in
// between. The ones that don't fit are dropped and counted.
void flood() {
    const std::uint32_t irq = save_and_disable_interrupts();
    for (unsigned i = 0; i < 200; i++) {
        unprobe::info("hwtest flood {}", i);
    }
    restore_interrupts(irq);
}

// Lines timed in `bench`; they fit into the buffer together, so none is dropped.
constexpr unsigned bench_lines = 50;

// Longer than the whole log buffer (`buffer_full`).
char zeros[3000];

// Deep recursion: a stack overflow.
__attribute__((noinline)) unsigned recurse(unsigned n) {
    volatile std::uint8_t buf[64];
    buf[0] = static_cast<std::uint8_t>(n);
    return recurse(n + 1) + buf[0];
}

// A call to an address without code: a HardFault.
__attribute__((noinline)) void jump_to_nowhere() {
    // NOLINTNEXTLINE(cppcoreguidelines-pro-type-reinterpret-cast,performance-no-int-to-ptr)
    auto *nowhere = reinterpret_cast<void (*)()>(0x30000001u);
    nowhere();
}

// Uses some stack, so that unprobe::stack_usage has something to measure.
__attribute__((noinline)) unsigned use_stack() {
    volatile std::uint8_t buf[1024];
    unsigned sum = 0;
    for (auto &b : buf) {
        b = 7;
        sum += b;
    }
    return sum;
}

// Set before the watchdog resets the chip (`watchdog`); not zeroed at boot.
__attribute__((section(".uninitialized_data.hwtest"))) std::uint32_t watchdog_mark;
constexpr std::uint32_t watchdog_fired = 0x57444f47u; // "WDOG"

enum class Core1 { Log, Panic, HardFault, StackOverflow };
volatile Core1 core1_what = Core1::Log;

void core1_entry() {
    switch (core1_what) {
    case Core1::Log:
        unprobe::info("hwtest core1 hello");
        break;
    case Core1::Panic:
        unprobe::panic("hwtest core1 panic");
    case Core1::HardFault:
        jump_to_nowhere();
        break;
    case Core1::StackOverflow:
        unprobe::info("{}", recurse(0));
        break;
    }
    for (;;) {
        __wfe();
    }
}

void start_core1(Core1 what) {
    core1_what = what;
    multicore_launch_core1(core1_entry);
}

// unprobe starts in a constructor (priority 101); this one runs before it, on purpose with a
// priority GCC reserves for the implementation.
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wprio-ctor-dtor"
__attribute__((constructor(100))) void before_unprobe() {
    read_name();
    if (is("panic_before_init")) {
        panic("hwtest panic before init");
    }
}
#pragma GCC diagnostic pop

} // namespace

int main() {
    read_name();
    if (is("format_detailed")) {
        unprobe::set_format(unprobe::detailed);
    } else if (is("format_custom")) {
        unprobe::set_format([](unprobe::Out &out, const unprobe::Record &r) {
            out.print("CUSTOM {} ", unprobe::level_name(r.level));
            out.message(r);
        });
    } else if (is("level_filter")) {
        unprobe::set_level(unprobe::Level::Info);
    }
    unprobe::info("HWTEST boot {} uptime_ms={}", name, to_ms_since_boot(get_absolute_time()));

    // The crash scenarios crash right at boot, before the CLI is connected: the boot line
    // above must still be shown before the report. `last_words*` crash while connected.
    if (is("log") || is("log_file") || is("force_enable") || is("level_filter")) {
        unprobe::error("hwtest error {}", 1);
        unprobe::warn("hwtest warn {}", 2);
        // A volatile value (like a counter an interrupt changes) prints like any other.
        volatile int three = 3;
        unprobe::info("hwtest info {}", three);
        unprobe::debug("hwtest debug {}", 4);
        unprobe::trace("hwtest trace {}", 5);
    } else if (is("format_detailed")) {
        unprobe::info("hwtest detailed");
    } else if (is("format_custom")) {
        unprobe::warn("hwtest custom {}", 7);
    } else if (is("buffer_full")) {
        // Connected by now, and everything sent: the buffer is empty.
        sleep_ms(3000);
        // Longer than the whole buffer: cut, with "..." at the end.
        std::memset(zeros, '0', sizeof zeros);
        unprobe::info("hwtest long {}", std::string_view(zeros, sizeof zeros));
        sleep_ms(500);
        flood();
    } else if (is("crash_full_buffer")) {
        // Right at boot, not connected yet: the buffer fills up, then the crash. The report
        // must still come on the next boot.
        flood();
        unprobe::panic("hwtest full panic");
    } else if (is("bench")) {
        sleep_ms(3000);
        const std::uint32_t irq = save_and_disable_interrupts();
        const std::uint64_t start = time_us_64();
        for (unsigned i = 0; i < bench_lines; i++) {
            unprobe::info("hwtest bench {} {} {}", i, i * 2, i * 3);
        }
        const std::uint64_t micros = time_us_64() - start;
        restore_interrupts(irq);
        sleep_ms(500);
        unprobe::info("HWTEST bench ns_per_line={}", micros * 1000 / bench_lines);
    } else if (is("printf")) {
        std::printf("hwtest printf %d\n", 7);
    } else if (is("sdk_panic")) {
        panic("hwtest sdk panic %d", 7);
    } else if (is("assert")) {
        assert(std::strlen(name) == 0);
    } else if (is("abort")) {
        std::abort();
    } else if (is("terminate")) {
        std::terminate();
    } else if (is("exit")) {
        std::exit(3);
    } else if (is("panic")) {
        unprobe::panic("hwtest panic {}", 42);
    } else if (is("hardfault")) {
        jump_to_nowhere();
    } else if (is("stack_overflow")) {
        unprobe::info("{}", recurse(0));
    } else if (is("stack_usage")) {
        unprobe::info("hwtest used {}", use_stack());
        if (auto s = unprobe::stack_usage()) {
            unprobe::info("hwtest stack: {} of {} bytes", s->used, s->size);
        } else {
            unprobe::error("hwtest stack: unknown");
        }
    } else if (is("core1_log")) {
        start_core1(Core1::Log);
        sleep_ms(500);
        if (auto s = unprobe::stack_usage_core1()) {
            unprobe::info("hwtest core1 stack: {} of {} bytes", s->used, s->size);
        } else {
            unprobe::error("hwtest core1 stack: unknown");
        }
    } else if (is("core1_panic")) {
        start_core1(Core1::Panic);
    } else if (is("core1_hardfault")) {
        start_core1(Core1::HardFault);
    } else if (is("core1_stack_overflow")) {
        start_core1(Core1::StackOverflow);
    } else if (is("last_words")) {
        sleep_ms(2000);
        unprobe::info("hwtest last words");
        unprobe::panic("hwtest after last words");
    } else if (is("last_words_hardfault")) {
        sleep_ms(2000);
        unprobe::info("hwtest last words");
        jump_to_nowhere();
    } else if (is("release")) {
        // A release build has no USB: back to BOOTSEL by itself, for the next scenario.
        sleep_ms(3000);
        unprobe::reboot_to_bootsel();
    } else if (is("watchdog")) {
        if (watchdog_mark == watchdog_fired) {
            watchdog_mark = 0;
            unprobe::info("HWTEST after watchdog");
        } else {
            // Stuck with interrupts off: the line below is never sent before the reset (USB
            // can't run). It has to come back after the reset, with a note.
            sleep_ms(2000);
            watchdog_mark = watchdog_fired;
            (void)save_and_disable_interrupts();
            unprobe::info("hwtest before watchdog");
            watchdog_enable(100, false);
            for (;;) {
                tight_loop_contents();
            }
        }
    } else if (!is("reset") && !is("cli") && !is("wrong_chip")) {
        unprobe::error("hwtest: unknown scenario {}", name);
    }
    sleep_ms(200);
    unprobe::info("HWTEST done {}", name);
    for (;;) {
        sleep_ms(1000);
    }
}
