/*
 * Starts unprobe: by itself before main() (a constructor that runs after the SDK's own
 * runtime init and before C++ static constructors), or by unprobe_init() with NO_AUTO_INIT.
 *
 * If the previous boot panicked, the application must not run again. The halt can't happen
 * in the constructor itself: the constructors after it would never run, and libraries set
 * themselves up there (FreeRTOS creates the lock its SDK integration needs, and without it
 * USB stops working). So unprobe starts early (USB up, report queued) and halts right
 * before main(), through -Wl,--wrap=main (set by unprobe_enable).
 */
#include "unprobe.h"

#if UNPROBE_ENABLED

#include "internal.h"

#include <string.h>

#include "hardware/sync.h"

volatile bool unprobe_priv_usb_up;
volatile bool unprobe_priv_panicked;

static bool started;
static char report[UNPROBE_REPORT_SIZE];

#if UNPROBE_NO_HARDFAULT_HANDLER || !defined(__arm__)
bool unprobe_priv_take_fault_report(char *out, size_t size) {
    (void)out;
    (void)size;
    return false;
}
#endif

/* The previous boot panicked: stay here; USB keeps running in its interrupt (log + the
 * BOOTSEL / reset touch). */
__attribute__((noreturn)) static void halt(void) {
    /* Interrupts may be masked here: FreeRTOS leaves them masked (BASEPRI, or PRIMASK on
     * the RP2040) after any of its calls until its scheduler starts, and its constructor
     * already made one. The application never runs again, so unmask them for USB. */
#ifdef __ARM_ARCH_8M_MAIN__
    __asm volatile("msr basepri, %0" ::"r"(0) : "memory");
#endif
#ifdef __arm__
    __asm volatile("cpsie i" ::: "memory");
#endif
    for (;;) {
        __wfi();
    }
}

static void start(void) {
    if (started) {
        return;
    }
    started = true;

    unprobe_priv_stack_setup(!UNPROBE_NO_STACK_MEASURE);
    /* Both are taken (and cleared), even if both cores crashed at once: one left over would
     * halt the next boot, even after a reflash. */
    bool panicked = unprobe_priv_take_panic_report(report, sizeof report - 2);
    bool faulted = unprobe_priv_take_fault_report(panicked ? NULL : report, sizeof report - 2);
    bool have = panicked || faulted;
    unprobe_priv_panicked = have;
    if (have) {
        strcat(report, "\r\n"); /* room was kept for it */
    }

    /* What the previous boot logged but couldn't send yet: before its crash report, or,
     * after any other reset, followed by a note. */
    size_t restored = unprobe_priv_log_init();
    unprobe_priv_usb_init(have ? report : NULL, restored);
    if (!have && restored > 0) {
        unprobe_priv_notice("[unprobe] the lines above were logged before a reset");
    }
    /* Only now: a panic during setup goes to BOOTSEL instead of a reset loop. */
    unprobe_priv_usb_up = true;
}

void unprobe_init(void) {
    start();
    if (unprobe_priv_panicked) {
        halt();
    }
}

#if !UNPROBE_NO_AUTO_INIT
__attribute__((constructor(101))) static void unprobe_auto_init(void) {
    start();
}

int __real_main(int argc, char **argv);

// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
int __wrap_main(int argc, char **argv) {
    if (unprobe_priv_panicked) {
        halt();
    }
    return __real_main(argc, argv);
}
#endif

#endif /* UNPROBE_ENABLED */
