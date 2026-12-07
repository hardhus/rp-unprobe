/*
 * The log buffer: one byte ring that whole lines are written into back to back, so a short
 * line only takes its own length. Its size is UNPROBE_BUFFER_SIZE (default 2048).
 *
 * A line is formatted straight into the free part of the ring with interrupts enabled:
 * only taking the writer slot and committing the line happen in (tiny) critical sections.
 * A line logged while another one is being formatted (from an interrupt, the other core,
 * or a format function that logs) is dropped and counted instead of waiting for it.
 *
 * printf() lands here too (unprobe registers itself as a stdio driver), as raw bytes.
 *
 * The ring survives every reset that keeps the power on: it lives in .uninitialized_data
 * (like the panic and HardFault records), and its head/len are kept there too, sealed with a
 * check every time they change. The next boot takes back what was logged but not sent yet:
 * after a panic or HardFault it comes before the report, after any other reset (a watchdog,
 * `unprobe reset`, the application's own) a note says so. So the last lines before a reset
 * are never lost, even when no terminal was connected yet. Only a power loss clears them.
 * Rebooting into BOOTSEL to flash (unprobe_priv_log_forget) starts the next firmware empty.
 * The same as in the Rust library.
 */
#include "unprobe.h"

#if UNPROBE_ENABLED

#include "internal.h"

#include <stdio.h>
#include <string.h>

#include "pico/stdio.h"
#include "pico/stdio/driver.h"
#include "pico/sync.h"
#include "pico/time.h"
#if LIB_PICO_PRINTF_PICO
#include "pico/printf.h"
#endif

#ifndef UNPROBE_BUFFER_SIZE
#define UNPROBE_BUFFER_SIZE 2048
#endif
#if UNPROBE_BUFFER_SIZE < 128
#error "UNPROBE_BUFFER_SIZE must be at least 128"
#endif
#define SIZE ((size_t)UNPROBE_BUFFER_SIZE)

#ifndef UNPROBE_FORMAT
#define UNPROBE_FORMAT unprobe_format_plain
#endif

static const char TRUNCATED[] = "...";

/* Not zeroed at boot: what was logged survives a reset. */
static uint8_t buf[SIZE] __attribute__((section(".uninitialized_data.unprobe_log")));

/* Bookkeeping, only changed inside the critical section. Read outside it only as a hint
 * (has_dropped(), unprobe_priv_log_pending()), with atomic loads. */
static struct {
    size_t head;      /* index of the oldest unsent byte */
    size_t len;       /* committed (complete) bytes after head */
    bool writing;     /* someone is formatting into the free space */
    uint32_t dropped; /* lines dropped since the last drop marker */
} ring;

/* ring.head and ring.len, kept up to date for the next boot (mirror()) with a check over them
 * (and over this firmware's ring) and a magic. Not zeroed at boot either. */
static volatile struct {
    uint32_t magic;
    uint32_t head;
    uint32_t len;
    uint32_t check;
} saved __attribute__((section(".uninitialized_data.unprobe_log_state")));

#define SAVED_MAGIC 0x554e4c47u /* "UNLG" */

/* Over head and len, and over the ring's size and address: another firmware, with its ring
 * elsewhere or of another size, doesn't take it for its own. */
static uint32_t saved_check(uint32_t head, uint32_t len) {
    uint32_t this_ring = (uint32_t)(uintptr_t)buf ^ ((uint32_t)SIZE << 8);
    return (head ^ ((len << 16) | (len >> 16)) ^ this_ring ^ 0x9e3779b9u) * 0x01000193u;
}

/* Inside the critical section, after ring.head or ring.len changed. A reset between these
 * writes leaves a wrong check: the next boot starts empty. */
static inline void mirror(void) {
    saved.head = (uint32_t)ring.head;
    saved.len = (uint32_t)ring.len;
    saved.check = saved_check(saved.head, saved.len);
    saved.magic = SAVED_MAGIC;
}

void unprobe_priv_log_forget(void) {
    saved.magic = 0;
}

/* At start, before anything is logged: takes back what the previous boot logged but didn't
 * send, if it reset with the power on (a crash, a watchdog, a reset). Returns how many bytes
 * that is; otherwise the ring starts empty. */
static size_t restore(void) {
    uint32_t head = saved.head;
    uint32_t len = saved.len;
    if (saved.magic == SAVED_MAGIC && saved.check == saved_check(head, len) && head < SIZE &&
        len <= SIZE) {
        ring.head = head;
        ring.len = len;
    }
    mirror();
    return ring.len;
}

static critical_section_t lock;
static bool ready;
static volatile int max_level = UNPROBE_LEVEL;
static unprobe_format_fn format = UNPROBE_FORMAT;

/* ----- writing ------------------------------------------------------------------------ */

static inline void put(unprobe_out_t *w, uint8_t byte) {
    w->base[(w->start + w->len) % w->cap] = byte;
    w->len++;
}

void unprobe_out_write(unprobe_out_t *out, const char *text, size_t len) {
    for (size_t i = 0; i < len; i++) {
        if (out->len >= out->room) {
            out->full = true;
            return;
        }
        put(out, (uint8_t)text[i]);
    }
}

void unprobe_out_puts(unprobe_out_t *out, const char *text) {
    if (text) {
        unprobe_out_write(out, text, strlen(text));
    }
}

#if LIB_PICO_PRINTF_PICO
static void out_char(char c, void *arg) {
    unprobe_out_write((unprobe_out_t *)arg, &c, 1);
}

void unprobe_out_vprintf(unprobe_out_t *out, const char *fmt, va_list args) {
    vfctprintf(out_char, out, fmt, args);
}
#else
/* Another printf implementation (pico_set_printf_implementation): format in pieces. */
void unprobe_out_vprintf(unprobe_out_t *out, const char *fmt, va_list args) {
    char tmp[128];
    int n = vsnprintf(tmp, sizeof tmp, fmt, args);
    if (n < 0) {
        return;
    }
    if ((size_t)n >= sizeof tmp) {
        unprobe_out_write(out, tmp, sizeof tmp - 1 - (sizeof TRUNCATED - 1));
        unprobe_out_puts(out, TRUNCATED);
    } else {
        unprobe_out_write(out, tmp, (size_t)n);
    }
}
#endif

void unprobe_out_printf(unprobe_out_t *out, const char *fmt, ...) {
    va_list args;
    va_start(args, fmt);
    unprobe_out_vprintf(out, fmt, args);
    va_end(args);
}

void unprobe_out_message(unprobe_out_t *out, const unprobe_record_t *r) {
    if (r->write_message) {
        r->write_message(out, r);
    }
}

/* ----- the ring ----------------------------------------------------------------------- */

typedef void (*fill_fn)(unprobe_out_t *out, const void *ctx);

/* Writes with `fill` into the free space and commits it. A line gets "\r\n" and, if it is
 * longer than the whole buffer, is cut; raw bytes (printf) are kept or dropped whole.
 * Returns false if it was dropped (and counted).
 *
 * `marker`: this is the drop marker. It takes the drop count into *marker in the same
 * critical section as the writer slot (`fill` reads it from there), gives it back if it
 * doesn't fit, and is never counted as dropped itself. True right away if nothing was
 * dropped. */
/* The writer slot: where the free space starts and how much there is. */
typedef struct {
    size_t start;
    size_t free;
    bool was_empty;
} slot_t;

/* Takes the writer slot (see push_with). 1: taken; 0: dropped; -1: no marker needed. */
static int take_slot(slot_t *slot, uint32_t *marker) {
    int result = 1;
    critical_section_enter_blocking(&lock);
    if (marker && ring.dropped == 0) {
        result = -1;
    } else if (ring.writing) {
        if (!marker) {
            ring.dropped++;
        }
        result = 0;
    } else {
        ring.writing = true;
        if (marker) {
            *marker = ring.dropped;
            ring.dropped = 0;
        }
        slot->start = (ring.head + ring.len) % SIZE;
        slot->free = SIZE - ring.len;
        slot->was_empty = ring.len == 0;
    }
    critical_section_exit(&lock);
    return result;
}

/* A line longer than the whole buffer: cut it, it would never fit. Not in the middle of a
 * UTF-8 character: back up over its continuation bytes. */
static void cut(unprobe_out_t *w) {
    w->len = w->room - (sizeof TRUNCATED - 1);
    while (w->len > 0 && (buf[(w->start + w->len) % SIZE] & 0xc0u) == 0x80u) {
        w->len--;
    }
    for (const char *p = TRUNCATED; *p; p++) {
        put(w, (uint8_t)*p);
    }
}

static bool push_with(fill_fn fill, const void *ctx, bool line, uint32_t *marker) {
    if (!ready) {
        return false;
    }
    slot_t slot;
    int taken = take_slot(&slot, marker);
    if (taken <= 0) {
        return taken < 0;
    }

    /* A line keeps 2 bytes for the trailing "\r\n". */
    size_t room = slot.free;
    if (line) {
        room = slot.free >= 2 ? slot.free - 2 : 0;
    }
    unprobe_out_t w = {buf, SIZE, slot.start, room, 0, false};
    fill(&w, ctx);
    bool keep = !w.full || (line && slot.was_empty);
    if (w.full && keep) {
        cut(&w);
    }
    if (keep && line) {
        put(&w, '\r');
        put(&w, '\n');
    }

    critical_section_enter_blocking(&lock);
    ring.writing = false;
    if (keep) {
        ring.len += w.len;
        mirror();
    } else if (marker) {
        ring.dropped += *marker;
    } else {
        ring.dropped++;
    }
    critical_section_exit(&lock);
    if (keep) {
        unprobe_priv_usb_kick();
    }
    return keep;
}

static void fill_dropped(unprobe_out_t *out, const void *ctx) {
    unprobe_out_printf(out, "[unprobe] %lu messages dropped (log buffer full)",
                       (unsigned long)*(const uint32_t *)ctx);
}

static bool push(fill_fn fill, const void *ctx, bool line) {
    return push_with(fill, ctx, line, NULL);
}

/* A hint, outside the lock: push_dropped_marker() checks again inside it. */
static bool has_dropped(void) {
    return __atomic_load_n(&ring.dropped, __ATOMIC_RELAXED) > 0;
}

/* Puts the drop marker into the buffer exactly where the gap is. True if it is there or
 * nothing was dropped; false if it didn't fit (or another line is being written). */
static bool push_dropped_marker(void) {
    uint32_t n = 0;
    return push_with(fill_dropped, &n, true, &n);
}

static void fill_record(unprobe_out_t *out, const void *ctx) {
    /* Read once: another core may be switching formats right now. */
    unprobe_format_fn current = __atomic_load_n(&format, __ATOMIC_RELAXED);
    current(out, (const unprobe_record_t *)ctx);
}

void unprobe_priv_log_record(const unprobe_record_t *r) {
    if (r->level > max_level || !ready) {
        return;
    }
    if (has_dropped() && !push_dropped_marker()) {
        critical_section_enter_blocking(&lock);
        ring.dropped++;
        critical_section_exit(&lock);
        return;
    }
    push(fill_record, r, true);
}

/* The message of a C log call: the format string and its arguments. */
typedef struct {
    const char *fmt;
    va_list *args;
} c_message_t;

static void write_c_message(unprobe_out_t *out, const unprobe_record_t *r) {
    const c_message_t *msg = (const c_message_t *)r->message;
    va_list copy;
    va_copy(copy, *msg->args);
    unprobe_out_vprintf(out, msg->fmt, copy);
    va_end(copy);
}

void unprobe_priv_log(int level, const char *file, int line, const char *func, const char *fmt,
                      ...) {
    if (level > max_level) {
        return;
    }
    va_list args;
    va_start(args, fmt);
    c_message_t msg = {fmt, &args};
    unprobe_record_t r = {level, file, line, func, write_c_message, &msg};
    unprobe_priv_log_record(&r);
    va_end(args);
}

static void fill_text(unprobe_out_t *out, const void *ctx) {
    unprobe_out_puts(out, (const char *)ctx);
}

void unprobe_priv_notice(const char *text) {
    push(fill_text, text, true);
}

/* ----- formats ------------------------------------------------------------------------ */

void unprobe_set_format(unprobe_format_fn format_fn) {
    __atomic_store_n(&format, format_fn ? format_fn : unprobe_format_plain, __ATOMIC_RELAXED);
}

void unprobe_set_level(int level) {
    max_level = level < UNPROBE_LEVEL ? level : UNPROBE_LEVEL;
}

/* "[core 1] " on core 1, nothing on core 0 (where single-core firmware runs). */
static const char *core_tag(void) {
    return get_core_num() == 0 ? "" : "[core 1] ";
}

/* `[INFO] message` */
void unprobe_format_plain(unprobe_out_t *out, const unprobe_record_t *r) {
    unprobe_out_printf(out, "[%s] %s", unprobe_level_name(r->level), core_tag());
    unprobe_out_message(out, r);
}

/* 1.234567 INFO  message
 * └─ main @ src/main.c:23 */
void unprobe_format_detailed(unprobe_out_t *out, const unprobe_record_t *r) {
    uint64_t now = time_us_64();
    unprobe_out_printf(out, "%lu.%06lu %-5s %s", (unsigned long)(now / 1000000u),
                       (unsigned long)(now % 1000000u), unprobe_level_name(r->level), core_tag());
    unprobe_out_message(out, r);
    unprobe_out_printf(out, "\r\n\xe2\x94\x94\xe2\x94\x80 %s @ %s:%d", r->func ? r->func : "?",
                       r->file ? r->file : "?", r->line);
}

/* ----- printf ------------------------------------------------------------------------- */

typedef struct {
    const char *buf;
    int len;
} chars_t;

static void fill_chars(unprobe_out_t *out, const void *ctx) {
    const chars_t *c = (const chars_t *)ctx;
    unprobe_out_write(out, c->buf, (size_t)c->len);
}

static void stdio_out_chars(const char *s, int len) {
    if (len <= 0) {
        return;
    }
    if (has_dropped() && !push_dropped_marker()) {
        critical_section_enter_blocking(&lock);
        ring.dropped++;
        critical_section_exit(&lock);
        return;
    }
    chars_t c = {s, len};
    push(fill_chars, &c, false);
}

static stdio_driver_t stdio_driver = {
    .out_chars = stdio_out_chars,
#if PICO_STDIO_ENABLE_CRLF_SUPPORT
    .crlf_enabled = true,
#endif
};

/* ----- the reader (USB) --------------------------------------------------------------- */

bool unprobe_priv_log_pending(void) {
    return __atomic_load_n(&ring.len, __ATOMIC_RELAXED) > 0 || has_dropped();
}

void unprobe_priv_log_flush_dropped(void) {
    if (__atomic_load_n(&ring.len, __ATOMIC_RELAXED) == 0 && has_dropped()) {
        push_dropped_marker();
    }
}

/* Copies up to `max` committed bytes without consuming them. */
size_t unprobe_priv_log_peek(uint8_t *out, size_t max) {
    critical_section_enter_blocking(&lock);
    size_t head = ring.head;
    size_t n = ring.len < max ? ring.len : max;
    critical_section_exit(&lock);
    for (size_t i = 0; i < n; i++) {
        out[i] = buf[(head + i) % SIZE];
    }
    return n;
}

void unprobe_priv_log_consume(size_t n) {
    critical_section_enter_blocking(&lock);
    ring.head = (ring.head + n) % SIZE;
    ring.len -= n;
    mirror();
    critical_section_exit(&lock);
}

size_t unprobe_priv_log_init(void) {
    size_t restored = restore();
    critical_section_init(&lock);
    ready = true;
    stdio_set_driver_enabled(&stdio_driver, true);
    return restored;
}

#endif /* UNPROBE_ENABLED */
