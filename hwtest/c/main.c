/*
 * rp-unprobe on real hardware, C API: one firmware with every scenario of `cargo xtask
 * hw-test`. The same scenarios as ../rust/src/main.rs (see there): the xtask patches the
 * scenario's name into HWTEST_SCENARIO before flashing, and checks the log. Some only exist
 * in C and C++ (printf, the SDK's panic, assert, abort, exit).
 */
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hardware/watchdog.h"
#include "pico/multicore.h"
#include "pico/stdlib.h"
#include "unprobe.h"

/* The scenario's name, NUL-padded; patched by the xtask. */
const volatile char HWTEST_SCENARIO[32] = "none";

static char name[33];
/* The scenario without the build prefix (`forced_panic` runs `panic`). */
static const char *what = name;

/* The patched name; volatile reads, the compiler must not fold in "none". */
static void read_name(void) {
    for (size_t i = 0; i < 32; i++) {
        name[i] = HWTEST_SCENARIO[i];
    }
    name[32] = 0;
    what = strncmp(name, "forced_", 7) == 0 ? name + 7 : name;
}

static bool is(const char *scenario) {
    return strcmp(what, scenario) == 0;
}

/* Fills the log buffer: many lines at once, with interrupts off so that USB can't send any
 * in between. The ones that don't fit are dropped and counted. */
static void flood(void) {
    uint32_t irq = save_and_disable_interrupts();
    for (unsigned i = 0; i < 200; i++) {
        unprobe_info("hwtest flood %u", i);
    }
    restore_interrupts(irq);
}

/* Lines timed in `bench`; they fit into the buffer together, so none is dropped. */
#define BENCH_LINES 50u

/* `format_custom`: the user's own format. */
static void custom_format(unprobe_out_t *out, const unprobe_record_t *r) {
    unprobe_out_printf(out, "CUSTOM %s ", unprobe_level_name(r->level));
    unprobe_out_message(out, r);
}

/* Longer than the whole log buffer (`buffer_full`). */
static char zeros[3000];

/* Deep recursion: a stack overflow. */
__attribute__((noinline)) static unsigned recurse(unsigned n) {
    volatile uint8_t buf[64];
    buf[0] = (uint8_t)n;
    return recurse(n + 1) + buf[0];
}

/* A call to an address without code: a HardFault. */
__attribute__((noinline)) static void jump_to_nowhere(void) {
    void (*nowhere)(void) = (void (*)(void))0x30000001u;
    nowhere();
}

/* Uses some stack, so that unprobe_stack_usage has something to measure. */
__attribute__((noinline)) static unsigned use_stack(void) {
    volatile uint8_t buf[1024];
    unsigned sum = 0;
    for (size_t i = 0; i < sizeof buf; i++) {
        buf[i] = 7;
        sum += buf[i];
    }
    return sum;
}

/* Set before the watchdog resets the chip (`watchdog`); not zeroed at boot. */
static uint32_t watchdog_mark __attribute__((section(".uninitialized_data.hwtest")));
#define WATCHDOG_FIRED 0x57444f47u /* "WDOG" */

enum core1_what { CORE1_LOG, CORE1_PANIC, CORE1_HARDFAULT, CORE1_STACK_OVERFLOW };
static volatile enum core1_what core1_what;

static void core1_entry(void) {
    switch (core1_what) {
    case CORE1_LOG:
        unprobe_info("hwtest core1 hello");
        break;
    case CORE1_PANIC:
        unprobe_panic("hwtest core1 panic");
    case CORE1_HARDFAULT:
        jump_to_nowhere();
        break;
    case CORE1_STACK_OVERFLOW:
        unprobe_info("%u", recurse(0));
        break;
    }
    for (;;) {
        __wfe();
    }
}

static void start_core1(enum core1_what what) {
    core1_what = what;
    multicore_launch_core1(core1_entry);
}

/* unprobe starts in a constructor (priority 101); this one runs before it, on purpose with a
 * priority GCC reserves for the implementation. */
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wprio-ctor-dtor"
__attribute__((constructor(100))) static void before_unprobe(void) {
    read_name();
    if (is("panic_before_init")) {
        panic("hwtest panic before init");
    }
}
#pragma GCC diagnostic pop

int main(void) {
    read_name();
    if (is("format_detailed")) {
        unprobe_set_format(unprobe_format_detailed);
    } else if (is("format_custom")) {
        unprobe_set_format(custom_format);
    } else if (is("level_filter")) {
        unprobe_set_level(UNPROBE_LEVEL_INFO);
    }
    unprobe_info("HWTEST boot %s uptime_ms=%lu", name,
                 (unsigned long)to_ms_since_boot(get_absolute_time()));

    /* The crash scenarios crash right at boot, before the CLI is connected: the boot line
     * above must still be shown before the report. `last_words*` crash while connected. */
    if (is("log") || is("log_file") || is("force_enable") || is("level_filter")) {
        unprobe_error("hwtest error %d", 1);
        unprobe_warn("hwtest warn %d", 2);
        unprobe_info("hwtest info %d", 3);
        unprobe_debug("hwtest debug %d", 4);
        unprobe_trace("hwtest trace %d", 5);
    } else if (is("format_detailed")) {
        unprobe_info("hwtest detailed");
    } else if (is("format_custom")) {
        unprobe_warn("hwtest custom %d", 7);
    } else if (is("buffer_full")) {
        /* Connected by now, and everything sent: the buffer is empty. */
        sleep_ms(3000);
        /* Longer than the whole buffer: cut, with "..." at the end. */
        memset(zeros, '0', sizeof zeros);
        unprobe_info("hwtest long %.*s", (int)sizeof zeros, zeros);
        sleep_ms(500);
        flood();
    } else if (is("crash_full_buffer")) {
        /* Right at boot, not connected yet: the buffer fills up, then the crash. The report
         * must still come on the next boot. */
        flood();
        unprobe_panic("hwtest full panic");
    } else if (is("bench")) {
        sleep_ms(3000);
        uint32_t irq = save_and_disable_interrupts();
        uint64_t start = time_us_64();
        for (unsigned i = 0; i < BENCH_LINES; i++) {
            unprobe_info("hwtest bench %u %u %u", i, i * 2, i * 3);
        }
        uint64_t micros = time_us_64() - start;
        restore_interrupts(irq);
        sleep_ms(500);
        unprobe_info("HWTEST bench ns_per_line=%lu", (unsigned long)(micros * 1000 / BENCH_LINES));
    } else if (is("printf")) {
        printf("hwtest printf %d\n", 7);
    } else if (is("sdk_panic")) {
        panic("hwtest sdk panic %d", 7);
    } else if (is("assert")) {
        assert(strlen(name) == 0);
    } else if (is("abort")) {
        abort();
    } else if (is("exit")) {
        exit(3);
    } else if (is("panic")) {
        unprobe_panic("hwtest panic %d", 42);
    } else if (is("hardfault")) {
        jump_to_nowhere();
    } else if (is("stack_overflow")) {
        unprobe_info("%u", recurse(0));
    } else if (is("stack_usage")) {
        unprobe_info("hwtest used %u", use_stack());
        unprobe_stack_usage_t s;
        if (unprobe_stack_usage(&s)) {
            unprobe_info("hwtest stack: %u of %u bytes", (unsigned)s.used, (unsigned)s.size);
        } else {
            unprobe_error("hwtest stack: unknown");
        }
    } else if (is("core1_log")) {
        start_core1(CORE1_LOG);
        sleep_ms(500);
        unprobe_stack_usage_t s;
        if (unprobe_stack_usage_core1(&s)) {
            unprobe_info("hwtest core1 stack: %u of %u bytes", (unsigned)s.used, (unsigned)s.size);
        } else {
            unprobe_error("hwtest core1 stack: unknown");
        }
    } else if (is("core1_panic")) {
        start_core1(CORE1_PANIC);
    } else if (is("core1_hardfault")) {
        start_core1(CORE1_HARDFAULT);
    } else if (is("core1_stack_overflow")) {
        start_core1(CORE1_STACK_OVERFLOW);
    } else if (is("last_words")) {
        sleep_ms(2000);
        unprobe_info("hwtest last words");
        unprobe_panic("hwtest after last words");
    } else if (is("last_words_hardfault")) {
        sleep_ms(2000);
        unprobe_info("hwtest last words");
        jump_to_nowhere();
    } else if (is("release")) {
        /* A release build has no USB: back to BOOTSEL by itself, for the next scenario. */
        sleep_ms(3000);
        unprobe_reboot_to_bootsel();
    } else if (is("watchdog")) {
        if (watchdog_mark == WATCHDOG_FIRED) {
            watchdog_mark = 0;
            unprobe_info("HWTEST after watchdog");
        } else {
            /* Stuck with interrupts off: the line below is never sent before the reset (USB
             * can't run). It has to come back after the reset, with a note. */
            sleep_ms(2000);
            watchdog_mark = WATCHDOG_FIRED;
            (void)save_and_disable_interrupts();
            unprobe_info("hwtest before watchdog");
            watchdog_enable(100, false);
            for (;;) {
                tight_loop_contents();
            }
        }
    } else if (!is("reset") && !is("cli") && !is("wrong_chip")) {
        unprobe_error("hwtest: unknown scenario %s", name);
    }
    sleep_ms(200);
    unprobe_info("HWTEST done %s", name);
    for (;;) {
        sleep_ms(1000);
    }
}
