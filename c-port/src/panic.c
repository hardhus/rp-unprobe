/*
 * Panic capture. The message is written to RAM that isn't cleared on reset
 * (.uninitialized_data) and the chip resets. On the next boot unprobe sees the record,
 * prints it over USB and halts there without running the application again, like stopping
 * at a breakpoint.
 *
 * Caught: unprobe_panic(), the SDK's panic() and hard_assert(), assert(), abort() (also
 * C++ std::terminate) and exit() / returning from main().
 *
 * Whenever a reset could just panic again (before unprobe started, while a previous report
 * is shown, or a panic inside the panic handler), the chip reboots into BOOTSEL instead, so
 * it never ends up in a reset loop: `unprobe run` can reflash right away.
 */
#include "unprobe.h"

#if UNPROBE_ENABLED

#include "internal.h"

#include <stdio.h>
#include <string.h>

#include "hardware/structs/psm.h"
#include "hardware/structs/watchdog.h"
#include "hardware/sync.h"
#include "pico/bootrom.h"
#if !PICO_RP2040
#include "boot/picoboot_constants.h"
#endif

#if !UNPROBE_NO_PANIC_HANDLER
#define MAGIC   0x554e5052u /* "UNPR" */
#define MSG_LEN 256

typedef struct {
    uint32_t magic;
    uint32_t len;
    uint32_t checksum;
    char msg[MSG_LEN];
} panic_record_t;

/* Not zeroed at boot: survives a reset. Written only by the panic handler, on one core at a
 * time (claim()), with `magic` last (finish()). */
static panic_record_t record __attribute__((section(".uninitialized_data.unprobe_panic")));

/* Per core: its panic handler is running. */
static volatile bool in_panic[2];
/* Which core waits when both panic at once (Peterson's lock: the RP2040 has no
 * compare-and-swap). */
static volatile uint32_t waiting;

static uint32_t checksum(uint32_t len, const char *msg) {
    uint32_t hash = len ^ 0x9e3779b9u;
    for (uint32_t i = 0; i < len; i++) {
        hash = (hash ^ (uint8_t)msg[i]) * 0x01000193u;
    }
    return hash;
}
#endif

/* ----- resets ------------------------------------------------------------------------- */

void unprobe_reboot_to_bootsel(void) {
    /* The next firmware (flashed now) starts with an empty log, not with this one's lines. */
    unprobe_priv_log_forget();
    reset_usb_boot(0, 0);
    /* Only reached if the ROM call fails. */
    for (;;) {
        tight_loop_contents();
    }
}

void unprobe_priv_reset(void) {
    /* Everything written before (a crash record, the log's state) is in RAM before the
     * reset; __dsb() is also a compiler barrier: no write moves past it. */
    __dsb();
    unprobe_priv_usb_detach();
#ifdef __arm__
    if (get_core_num() == 0) {
        /* SCB->AIRCR = VECTKEY | SYSRESETREQ */
        __dsb();
        *(volatile uint32_t *)(PPB_BASE + 0xed0c) = 0x05fa0004u;
        __dsb();
        for (;;) {
            tight_loop_contents();
        }
    }
#endif
    /* SYSRESETREQ only resets the core that asks for it: core 1 resets the whole chip. */
#if PICO_RP2040
    /* Like the watchdog reset: everything except the oscillators. */
    psm_hw->wdsel = PSM_WDSEL_BITS & ~(PSM_WDSEL_ROSC_BITS | PSM_WDSEL_XOSC_BITS);
    hw_set_bits(&watchdog_hw->ctrl, WATCHDOG_CTRL_TRIGGER_BITS);
#else
    rom_reboot(REBOOT2_FLAG_REBOOT_TYPE_NORMAL | REBOOT2_FLAG_NO_RETURN_ON_SUCCESS, 1, 0, 0);
#endif
    for (;;) {
        tight_loop_contents();
    }
}

#if !UNPROBE_NO_PANIC_HANDLER

/* ----- recording ---------------------------------------------------------------------- */

/* Makes this core the only one writing the record. If the other core panics too, the later
 * one waits here until the first one resets the chip. */
static void claim(uint32_t core) {
    uint32_t other = 1 - core;
    in_panic[core] = true;
    __dmb();
    waiting = core;
    __dmb();
    while (in_panic[other] && waiting == core) {
        tight_loop_contents();
    }
    __dmb();
}

/* Interrupts off; goes to BOOTSEL when a reset would not help. (The lines logged just
 * before the panic aren't lost: the log survives the reset, see log.c.) */
static void begin(void) {
    save_and_disable_interrupts();
    uint32_t core = get_core_num();
    /* A reset would likely panic again, in a loop:
     * - a panic inside the panic handler
     * - USB not up yet: the message couldn't be shown anyway
     * - a panic while the previous panic's report is shown */
    if (in_panic[core]) {
        unprobe_reboot_to_bootsel();
    }
    claim(core);
    if (!unprobe_priv_usb_up || unprobe_priv_panicked) {
        unprobe_reboot_to_bootsel();
    }
}

static unprobe_out_t message(void) {
    return unprobe_priv_out_buffer(record.msg, MSG_LEN);
}

__attribute__((noreturn)) static void finish(const unprobe_out_t *out) {
    record.len = (uint32_t)out->len;
    record.checksum = checksum(record.len, record.msg);
    /* `magic` last: a reset in between leaves no record rather than a broken one. */
    __compiler_memory_barrier();
    record.magic = MAGIC;
    unprobe_priv_reset();
}

/* The call instruction before a return address: where the panic was called from. */
static uint32_t call_site(void *return_address) {
    return ((uint32_t)(uintptr_t)return_address & ~1u) - 2;
}

void unprobe_priv_panic(const char *file, int line, const char *fmt, ...) {
    begin();
    unprobe_out_t out = message();
    va_list args;
    va_start(args, fmt);
    unprobe_out_vprintf(&out, fmt, args);
    va_end(args);
    unprobe_out_printf(&out, " at %s:%d", file, line);
    finish(&out);
}

/* C++: unprobe::panic("...{}", x) */
void unprobe_priv_panic_record(const unprobe_record_t *r) {
    begin();
    unprobe_out_t out = message();
    unprobe_out_message(&out, r);
    unprobe_out_printf(&out, " at %s:%d", r->file, r->line);
    finish(&out);
}

/* The SDK's panic() and hard_assert(), via PICO_PANIC_FUNCTION (set by unprobe_enable).
 * The SDK jumps here with the caller's return address still in LR. */
// NOLINTNEXTLINE(misc-use-internal-linkage): extern, the SDK's panic() calls it
__attribute__((noreturn, noinline)) void unprobe_priv_sdk_panic(const char *fmt, ...) {
    uint32_t pc = call_site(__builtin_return_address(0));
    begin();
    unprobe_out_t out = message();
    if (fmt) {
        va_list args;
        va_start(args, fmt);
        unprobe_out_vprintf(&out, fmt, args);
        va_end(args);
    } else {
        unprobe_out_puts(&out, "panic");
    }
    /* trim the trailing newline SDK messages often have */
    while (out.len > 0 && (record.msg[out.len - 1] == '\n' || record.msg[out.len - 1] == '\r')) {
        out.len--;
    }
    out.full = false;
    unprobe_out_printf(&out, " (panic() called at PC=0x%08lx)", (unsigned long)pc);
    finish(&out);
}

/* assert() */
void __assert_func(const char *file, int line, const char *func, const char *expr) {
    begin();
    unprobe_out_t out = message();
    unprobe_out_printf(&out, "assertion failed: %s", expr);
    if (func) {
        unprobe_out_printf(&out, " in %s()", func);
    }
    unprobe_out_printf(&out, " at %s:%d", file, line);
    finish(&out);
}

/* abort(), also what C++ calls for std::terminate. unprobe_enable links with
 * -Wl,--wrap=abort so it ends up here. */
// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
__attribute__((noreturn, noinline)) void __wrap_abort(void) {
    uint32_t pc = call_site(__builtin_return_address(0));
    begin();
    unprobe_out_t out = message();
    unprobe_out_printf(&out, "abort() called at PC=0x%08lx", (unsigned long)pc);
    finish(&out);
}

/* exit(), and returning from main(). */
void _exit(int status) {
    begin();
    unprobe_out_t out = message();
    unprobe_out_printf(&out, "exit(%d) called, or main() returned", status);
    finish(&out);
}

/* ----- the report --------------------------------------------------------------------- */

bool unprobe_priv_take_panic_report(char *out, size_t size) {
    if (record.magic != MAGIC || record.len > MSG_LEN) {
        return false;
    }
    bool valid = record.checksum == checksum(record.len, record.msg);
    record.magic = 0;
    if (!valid || out == NULL) {
        return false;
    }
    snprintf(
        out, size,
        "[PANIC] %.*s\r\n[unprobe] firmware halted after panic; flash again, or replug to restart",
        (int)record.len, record.msg);
    return true;
}

#else /* UNPROBE_NO_PANIC_HANDLER */

bool unprobe_priv_take_panic_report(char *out, size_t size) {
    (void)out;
    (void)size;
    return false;
}

#endif

#endif /* UNPROBE_ENABLED */
