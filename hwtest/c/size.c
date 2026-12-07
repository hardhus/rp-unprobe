/*
 * The size program in C (see ../README.md): built without rp-unprobe (`size_c_none`) and with
 * each feature. It uses what a typical program uses: settings at start, logging, the stack
 * usage. In a release build every variant must be byte-for-byte the same as the one without
 * rp-unprobe.
 */
#include "pico/stdlib.h"

#if WITH_UNPROBE
#include "unprobe.h"
#else
/* What unprobe.h is with unprobe off: nothing. */
#include <stddef.h>
#define unprobe_info(...)        ((void)0)
#define unprobe_warn(...)        ((void)0)
#define unprobe_set_level(level) ((void)0)
#define unprobe_set_format(fn)   ((void)0)
#define UNPROBE_LEVEL_INFO       3
#define unprobe_format_detailed  NULL
typedef struct {
    size_t used;
    size_t size;
} unprobe_stack_usage_t;
static inline bool unprobe_stack_usage(unprobe_stack_usage_t *usage) {
    (void)usage;
    return false;
}
#endif

int main(void) {
    unprobe_set_level(UNPROBE_LEVEL_INFO);
    unprobe_set_format(unprobe_format_detailed);
    for (unsigned i = 0;; i++) {
        unprobe_info("tick %u", i);
        if (i % 10 == 0) {
            unprobe_stack_usage_t s;
            if (unprobe_stack_usage(&s)) {
                unprobe_warn("%u ticks, stack %u of %u bytes", i, (unsigned)s.used,
                             (unsigned)s.size);
            }
        }
        sleep_ms(500);
    }
}
