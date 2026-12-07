/* Shared between the unprobe sources. Only compiled with UNPROBE_ENABLED. */
#ifndef UNPROBE_INTERNAL_H
#define UNPROBE_INTERNAL_H

#include "unprobe.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Options from unprobe_enable() (NO_PANIC_HANDLER etc.) */
#ifndef UNPROBE_NO_PANIC_HANDLER
#define UNPROBE_NO_PANIC_HANDLER 0
#endif
#ifndef UNPROBE_NO_HARDFAULT_HANDLER
#define UNPROBE_NO_HARDFAULT_HANDLER 0
#endif
#ifndef UNPROBE_NO_BOOTSEL_TOUCH
#define UNPROBE_NO_BOOTSEL_TOUCH 0
#endif
#ifndef UNPROBE_NO_STACK_MEASURE
#define UNPROBE_NO_STACK_MEASURE 0
#endif
#ifndef UNPROBE_NO_AUTO_INIT
#define UNPROBE_NO_AUTO_INIT 0
#endif

/* The panic / HardFault report from the previous boot. */
#define UNPROBE_REPORT_SIZE 384

/* USB and the logger are fully set up (a panic can be reported over USB).
 * Starts out false on every boot (.bss). */
extern volatile bool unprobe_priv_usb_up;
/* The previous boot ended in a panic or HardFault: the app must not run again. */
extern volatile bool unprobe_priv_panicked;

/* Where text is formatted into: the free part of the log ring, or a plain buffer
 * (cap == its size). `room` is how much may be written; after that `full` is set and the
 * rest is dropped. */
struct unprobe_out {
    uint8_t *base;
    size_t cap;
    size_t start;
    size_t room;
    size_t len;
    bool full;
};

/* An unprobe_out that writes into `buf` (no NUL terminator). */
static inline unprobe_out_t unprobe_priv_out_buffer(char *buf, size_t size) {
    unprobe_out_t out = {(uint8_t *)buf, size, 0, size, 0, false};
    return out;
}

/* log.c */
/* Returns how many bytes of the previous boot's unsent log came back (see log.c). */
size_t unprobe_priv_log_init(void);
/* Right before rebooting into BOOTSEL (to flash): the next firmware starts with an empty log. */
void unprobe_priv_log_forget(void);
/* Queues a line from unprobe itself (not through a log level). */
void unprobe_priv_notice(const char *text);
/* Copies up to `max` committed bytes into `out` without consuming them; how many. */
size_t unprobe_priv_log_peek(uint8_t *out, size_t max);
/* Consumes `n` bytes, once they were sent. */
void unprobe_priv_log_consume(size_t n);
/* Puts the "messages dropped" marker in when the buffer is empty. */
void unprobe_priv_log_flush_dropped(void);
/* Something waits to be sent (a hint, read without the lock). */
bool unprobe_priv_log_pending(void);

/* usb.c */
/* `report`: the previous boot's crash report (or NULL), sent after the first `replay` bytes
 * of the log (what that boot logged but didn't send), before anything else. Not through the
 * log buffer, so it gets through even when that is full. */
void unprobe_priv_usb_init(const char *report, size_t replay);
/* Disconnects from the host (before a reset). */
void unprobe_priv_usb_detach(void);
/* Wakes the USB worker: new data to send. */
void unprobe_priv_usb_kick(void);

/* panic.c / fault.c: write the report from the previous boot into `out` and clear it.
 * False if there is none. With `out` NULL it is only cleared. */
bool unprobe_priv_take_panic_report(char *out, size_t size);
bool unprobe_priv_take_fault_report(char *out, size_t size);

/* stack.c: core 0's stack (core 1's is set up as core 1 starts, see stack.c). */
void unprobe_priv_stack_setup(bool paint);
/* stack.c: the lowest usable address of core 1's stack (just above its guard), 0 if unknown. */
uintptr_t unprobe_priv_core1_floor(void);

/* Resets the whole chip; RAM is kept (the report survives). */
__attribute__((noreturn)) void unprobe_priv_reset(void);

#endif
