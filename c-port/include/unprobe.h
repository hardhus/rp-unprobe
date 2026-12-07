/*
 * rp-unprobe for the Raspberry Pi Pico SDK (C and C++).
 *
 * Probe-less development for RP2040 / RP2350: the board's own USB port becomes the debug
 * probe.
 *   - Logs over USB serial: unprobe_info("x = %d", x) and plain printf().
 *     Lines are kept until a terminal opens the port, so nothing printed at boot is lost,
 *     and they survive a reset (a crash, a watchdog; anything but a power loss).
 *   - Panic capture: panic(), assert(), abort(), unprobe_panic() and returning from main()
 *     are saved, the chip resets, and the message is shown on the next boot. The firmware
 *     then halts, like stopping at a breakpoint.
 *   - HardFault and stack overflow capture, with the source line (the `unprobe` CLI looks
 *     it up in the ELF).
 *   - No BOOTSEL button: `unprobe run` reboots the board into BOOTSEL, flashes it and
 *     streams the log.
 *
 * Usage (CMakeLists.txt):
 *
 *     unprobe_enable(my_app)
 *
 * and in the code:
 *
 *     #include "unprobe.h"
 *
 *     int main(void) {
 *         unprobe_info("hello from %s", "unprobe");
 *     }
 *
 * There is nothing to initialize: unprobe starts itself before main() (and before C++
 * static constructors). It is on in Debug builds (and with FORCE_ENABLE); in the others
 * every macro is empty and nothing of unprobe ends up in the binary.
 *
 * C++: include "unprobe.hpp" for type-safe `{}` formatting: unprobe::info("x = {}", x).
 */
#ifndef UNPROBE_H
#define UNPROBE_H

#include "pico.h"
#include "pico/bootrom.h"
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifndef UNPROBE_ENABLED
#define UNPROBE_ENABLED 0
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* ---------------------------------------------------------------------------------------
 * Log levels. UNPROBE_LEVEL is the most verbose level compiled in (CMake: LEVEL info);
 * the macros above it compile to nothing.
 * ------------------------------------------------------------------------------------- */
#define UNPROBE_LEVEL_OFF   0
#define UNPROBE_LEVEL_ERROR 1
#define UNPROBE_LEVEL_WARN  2
#define UNPROBE_LEVEL_INFO  3
#define UNPROBE_LEVEL_DEBUG 4
#define UNPROBE_LEVEL_TRACE 5

#ifndef UNPROBE_LEVEL
#define UNPROBE_LEVEL UNPROBE_LEVEL_TRACE
#endif

#define unprobe_error(...) UNPROBE_PRIV_LOG(UNPROBE_LEVEL_ERROR, __VA_ARGS__)
#define unprobe_warn(...)  UNPROBE_PRIV_LOG(UNPROBE_LEVEL_WARN, __VA_ARGS__)
#define unprobe_info(...)  UNPROBE_PRIV_LOG(UNPROBE_LEVEL_INFO, __VA_ARGS__)
#define unprobe_debug(...) UNPROBE_PRIV_LOG(UNPROBE_LEVEL_DEBUG, __VA_ARGS__)
#define unprobe_trace(...) UNPROBE_PRIV_LOG(UNPROBE_LEVEL_TRACE, __VA_ARGS__)

/* Panics with a printf-style message and the source location:
 *     unprobe_panic("sensor %d not found", id);
 * The message is shown on the next boot as `[PANIC] sensor 3 not found at src/main.c:42`.
 * With unprobe off it is the SDK's panic(). */
#define unprobe_panic(...) UNPROBE_PRIV_PANIC(__VA_ARGS__)

/* ---------------------------------------------------------------------------------------
 * Log format. Plain (default): `[INFO] message`. Detailed:
 *     1.234567 INFO  message
 *     └─ main @ src/main.c:23
 * or your own function (see unprobe_set_format). Plain and detailed mark lines logged on
 * core 1 with `[core 1]` before the message.
 * ------------------------------------------------------------------------------------- */

/* Where a format function writes to. */
typedef struct unprobe_out unprobe_out_t;

/* One log call. */
typedef struct unprobe_record {
    int level;        /* UNPROBE_LEVEL_ERROR .. UNPROBE_LEVEL_TRACE */
    const char *file; /* relative to the project (CMake strips the source directory) */
    int line;
    const char *func;
    /* private: writes the message, see unprobe_out_message() */
    void (*write_message)(unprobe_out_t *out, const struct unprobe_record *r);
    const void *message;
} unprobe_record_t;

/* Formats one log line (without the line ending). It may write several lines; separate
 * them with "\r\n". */
typedef void (*unprobe_format_fn)(unprobe_out_t *out, const unprobe_record_t *r);

/* The level as text: "ERROR", "WARN", "INFO", "DEBUG", "TRACE". */
static inline const char *unprobe_level_name(int level) {
    switch (level) {
    case UNPROBE_LEVEL_ERROR:
        return "ERROR";
    case UNPROBE_LEVEL_WARN:
        return "WARN";
    case UNPROBE_LEVEL_INFO:
        return "INFO";
    case UNPROBE_LEVEL_DEBUG:
        return "DEBUG";
    default:
        return "TRACE";
    }
}

#if UNPROBE_ENABLED

/* Built-in formats, for unprobe_set_format(). */
void unprobe_format_plain(unprobe_out_t *out, const unprobe_record_t *r);
void unprobe_format_detailed(unprobe_out_t *out, const unprobe_record_t *r);

/* Sets the log format: unprobe_set_format(unprobe_format_detailed), or your own:
 *
 *     static void my_format(unprobe_out_t *out, const unprobe_record_t *r) {
 *         uint64_t ms = time_us_64() / 1000;
 *         unprobe_out_printf(out, "%llu ms %s ", ms, unprobe_level_name(r->level));
 *         unprobe_out_message(out, r);
 *     }
 *     unprobe_set_format(my_format);
 *
 * The default comes from CMake (FORMAT plain|detailed). */
void unprobe_set_format(unprobe_format_fn format_fn);

/* Lowers the most verbose level that is sent, at run time (it can't go above UNPROBE_LEVEL). */
void unprobe_set_level(int level);

/* For format functions: write text, printf, or the log message itself. */
void unprobe_out_write(unprobe_out_t *out, const char *text, size_t len);
void unprobe_out_puts(unprobe_out_t *out, const char *text);
void unprobe_out_printf(unprobe_out_t *out, const char *fmt, ...)
    __attribute__((format(printf, 2, 3)));
void unprobe_out_vprintf(unprobe_out_t *out, const char *fmt, va_list args);
void unprobe_out_message(unprobe_out_t *out, const unprobe_record_t *r);

/* How much of a stack was used so far, at the deepest point. */
typedef struct unprobe_stack_usage {
    size_t used; /* bytes used at the deepest point so far */
    size_t size; /* bytes available in total */
} unprobe_stack_usage_t;

/* Fills `usage` and returns true; false with unprobe off, with NO_STACK_MEASURE, or with an
 * unusual stack layout. It scans the unused stack, which takes a few microseconds.
 *     unprobe_stack_usage_t s;
 *     if (unprobe_stack_usage(&s)) unprobe_info("stack: %u of %u bytes", s.used, s.size);
 */
bool unprobe_stack_usage(unprobe_stack_usage_t *usage);

/* The same for core 1's stack, once core 1 runs (multicore_launch_core1, with the SDK's or
 * your own stack). As core 1 starts, unprobe also puts a guard at the bottom of its stack:
 * an overflow is reported as `[HARDFAULT] stack overflow on core 1`. On the RP2040 the guard
 * is an MPU region: if the overflow happens while the CPU saves where the fault was, core 1
 * locks up instead, which can't be reported. Not with PICO_USE_STACK_GUARDS=1: then the SDK
 * guards the stacks and this returns false. */
bool unprobe_stack_usage_core1(unprobe_stack_usage_t *usage);

/* Starts unprobe. It already runs by itself before main(); calling it again does nothing.
 * Only needed with NO_AUTO_INIT. If the previous boot panicked or faulted, it shows the
 * report and never returns. */
void unprobe_init(void);

/* Reboots into BOOTSEL (USB mass storage), as if the button was held. Use it instead of the
 * SDK's reset_usb_boot(): the next firmware then starts with an empty log, not with this
 * one's unsent lines. With unprobe off it is reset_usb_boot(0, 0). */
__attribute__((noreturn)) void unprobe_reboot_to_bootsel(void);

/* Writes one log line. Use the unprobe_info() etc. macros instead. */
void unprobe_priv_log(int level, const char *file, int line, const char *func, const char *fmt, ...)
    __attribute__((format(printf, 5, 6)));
void unprobe_priv_log_record(const unprobe_record_t *r);
__attribute__((noreturn)) void unprobe_priv_panic(const char *file, int line, const char *fmt, ...)
    __attribute__((format(printf, 3, 4)));
__attribute__((noreturn)) void unprobe_priv_panic_record(const unprobe_record_t *r);

#define UNPROBE_PRIV_LOG(lvl, ...)                                                                 \
    do {                                                                                           \
        if ((lvl) <= UNPROBE_LEVEL)                                                                \
            unprobe_priv_log((lvl), __FILE__, __LINE__, __func__, __VA_ARGS__);                    \
    } while (0)
#if UNPROBE_NO_PANIC_HANDLER
#define UNPROBE_PRIV_PANIC(...) panic(__VA_ARGS__)
#else
#define UNPROBE_PRIV_PANIC(...) unprobe_priv_panic(__FILE__, __LINE__, __VA_ARGS__)
#endif

#else /* !UNPROBE_ENABLED: nothing ends up in the binary */

/* The stubs keep the real functions' signatures and stay valid C, also when included from
 * C++: variadic like printf, and `(void)` parameter lists. */
// NOLINTBEGIN(modernize-avoid-variadic-functions,modernize-redundant-void-arg)

/* The arguments are still type-checked (so a typo shows up in every build), but
 * `if (0)` removes them completely. */
static inline __attribute__((format(printf, 1, 2), always_inline)) void
unprobe_priv_check(const char *fmt, ...) {
    (void)fmt;
}
#define UNPROBE_PRIV_LOG(lvl, ...)                                                                 \
    do {                                                                                           \
        if (0)                                                                                     \
            unprobe_priv_check(__VA_ARGS__);                                                       \
    } while (0)

/* The SDK's panic() (from pico.h): prints to stdio (if any) and halts. */
#define UNPROBE_PRIV_PANIC(...) panic(__VA_ARGS__)

typedef struct unprobe_stack_usage {
    size_t used;
    size_t size;
} unprobe_stack_usage_t;

static inline void unprobe_format_plain(unprobe_out_t *out, const unprobe_record_t *r) {
    (void)out;
    (void)r;
}
static inline void unprobe_format_detailed(unprobe_out_t *out, const unprobe_record_t *r) {
    (void)out;
    (void)r;
}
static inline void unprobe_set_format(unprobe_format_fn format_fn) {
    (void)format_fn;
}
static inline void unprobe_set_level(int level) {
    (void)level;
}
static inline void unprobe_out_write(unprobe_out_t *out, const char *text, size_t len) {
    (void)out;
    (void)text;
    (void)len;
}
static inline void unprobe_out_puts(unprobe_out_t *out, const char *text) {
    (void)out;
    (void)text;
}
static inline __attribute__((format(printf, 2, 3))) void unprobe_out_printf(unprobe_out_t *out,
                                                                            const char *fmt, ...) {
    (void)out;
    (void)fmt;
}
static inline void unprobe_out_vprintf(unprobe_out_t *out, const char *fmt, va_list args) {
    (void)out;
    (void)fmt;
    (void)args;
}
static inline void unprobe_out_message(unprobe_out_t *out, const unprobe_record_t *r) {
    (void)out;
    (void)r;
}
static inline bool unprobe_stack_usage(unprobe_stack_usage_t *usage) {
    (void)usage;
    return false;
}
static inline bool unprobe_stack_usage_core1(unprobe_stack_usage_t *usage) {
    (void)usage;
    return false;
}
static inline void unprobe_init(void) {}
__attribute__((noreturn)) static inline void unprobe_reboot_to_bootsel(void) {
    reset_usb_boot(0, 0);
}

// NOLINTEND(modernize-avoid-variadic-functions,modernize-redundant-void-arg)

#endif /* UNPROBE_ENABLED */

#ifdef __cplusplus
}
#endif

#endif /* UNPROBE_H */
