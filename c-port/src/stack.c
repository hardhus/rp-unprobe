/*
 * The hardware stack limit (RP2350 Arm only) and stack usage measurement, for core 0's
 * main stack; and a stack guard plus stack usage for core 1's stack (at the end).
 *
 * The SDK puts that stack at the top of SCRATCH_Y (4 KB), growing down. Below it are the
 * SCRATCH_Y code/data (`__scratch_y_end__`) and then SCRATCH_X, core 1's stack. An overflow
 * silently overwrites them.
 * - On the Cortex-M33, MSPLIM is set to that bottom + RESERVE: an overflow is a HardFault
 *   instead, and the handler uses the reserve to report it.
 * - The unused part of the stack is filled with a pattern; unprobe_stack_usage() finds how
 *   far down it was overwritten.
 *
 * Both only happen for the standard layout while running on that stack. Anything else
 * (a custom linker script, a limit that is already set) is left alone.
 */
#include "unprobe.h"

#if UNPROBE_ENABLED

#include "internal.h"

#include "hardware/sync.h"

extern char __StackTop[];
extern char __StackBottom[];
extern char __scratch_y_end__[] __attribute__((weak));

#if defined(__ARM_ARCH_8M_MAIN__) && !UNPROBE_NO_HARDFAULT_HANDLER
#define SET_LIMIT 1
#else
#define SET_LIMIT 0
#endif

/* Kept free below core 0's stack limit for the HardFault handler. Smaller than in the Rust
 * library (1 KB): this stack is only 4 KB (SCRATCH_Y), and the handler, built with the SDK's
 * optimization even in Debug (-Og), needs little. Core 1 has none, as in Rust: on an
 * overflow there the handler runs below the stack until the reset. */
#define RESERVE 512u
/* Left untouched below the current stack pointer when painting (this function's callees). */
#define PAINT_MARGIN 256u
#define PAINT        0x53544b21u

/* Lowest painted address; 0 if the stack wasn't painted. */
static uintptr_t painted;
/* The stack limit, if it was set. */
static uintptr_t limit_set;

/* (bottom, top) of the stack, if the layout is the standard one. */
static bool bounds(uintptr_t *bottom, uintptr_t *top) {
    uintptr_t stack_top = (uintptr_t)__StackTop;
    uintptr_t floor = (uintptr_t)__scratch_y_end__;
    uintptr_t nominal = (uintptr_t)__StackBottom;
    if (floor == 0 || !(floor <= nominal && nominal < stack_top) || stack_top - floor > 0x10000) {
        return false;
    }
    *bottom = floor;
    *top = stack_top;
    return true;
}

static inline uintptr_t current_sp(void) {
    uintptr_t sp = 0;
    __asm volatile("mov %0, sp" : "=r"(sp));
    return sp;
}

void unprobe_priv_stack_setup(bool paint) {
    uintptr_t bottom = 0;
    uintptr_t top = 0;
    if (!bounds(&bottom, &top)) {
        return;
    }
    uintptr_t sp = current_sp();
    if (!(bottom < sp && sp <= top && sp - bottom >= RESERVE + PAINT_MARGIN + 256)) {
        return;
    }
#ifdef __arm__
    /* Thread mode on the process stack (an RTOS task): not the main stack. */
    uint32_t control = 0;
    __asm volatile("mrs %0, control" : "=r"(control));
    if (control & 2) {
        return;
    }
#endif

#if SET_LIMIT
    uintptr_t current = 0;
    __asm volatile("mrs %0, msplim" : "=r"(current));
    if (current == 0) {
        uintptr_t limit = (bottom + RESERVE + 7) & ~(uintptr_t)7;
        __asm volatile("msr msplim, %0" ::"r"(limit));
        limit_set = limit;
    }
#endif

    if (paint) {
        /* Interrupts may run below us meanwhile; what they leave there is dead once they
         * return, so painting over it is fine. */
        uintptr_t start = (bottom + 3) & ~(uintptr_t)3;
        uintptr_t end = (sp - PAINT_MARGIN) & ~(uintptr_t)3;
        for (uintptr_t p = start; p < end; p += 4) {
            *(volatile uint32_t *)p = PAINT;
        }
        painted = start;
    }
}

/* The lowest address in start..top (a painted stack) that was written since: the deepest
 * the stack has been. Reading the other core's live stack is fine: a stale word only makes
 * the result a little older. */
static uintptr_t first_used(uintptr_t start, uintptr_t top) {
    uintptr_t p = start;
    while (p < top && *(volatile uint32_t *)p == PAINT) {
        p += 4;
    }
    return p;
}

bool unprobe_stack_usage(unprobe_stack_usage_t *usage) {
    uintptr_t bottom = 0;
    uintptr_t top = 0;
    if (usage == NULL || painted == 0 || !bounds(&bottom, &top)) {
        return false;
    }
    uintptr_t floor = limit_set ? limit_set : bottom;
    usage->used = top - first_used(painted, top);
    usage->size = top - floor;
    return true;
}

/* ----- core 1 ------------------------------------------------------------------------- */
/*
 * The SDK calls runtime_init_per_core_install_stack_guard() as each core starts, with the
 * bottom of that core's stack, when PICO_RUNTIME_SKIP_INIT_PER_CORE_INSTALL_STACK_GUARD is
 * 0 (unprobe_enable sets it, and wraps the function: --wrap). Core 0 is set up by
 * unprobe_priv_stack_setup(); on core 1 the call comes from multicore_launch_core1(_with_stack),
 * on core 1's stack, before its entry function: it puts the guard at the bottom and paints
 * the rest. With PICO_USE_STACK_GUARDS=1 the SDK's own guard is used, for both cores.
 */

extern char __StackOneTop[];
extern char __StackOneBottom[];

void __real_runtime_init_per_core_install_stack_guard(void *stack_bottom);

/* Core 1's painted stack: the lowest usable address (0: not painted) and the top. */
static volatile uintptr_t core1_floor;
static volatile uintptr_t core1_top;
/* Core 1's lowest usable address, also without the paint (for the HardFault handler). */
static volatile uintptr_t core1_guarded;

uintptr_t unprobe_priv_core1_floor(void) {
    return core1_guarded;
}

#if PICO_USE_STACK_GUARDS

// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
void __wrap_runtime_init_per_core_install_stack_guard(void *stack_bottom) {
    __real_runtime_init_per_core_install_stack_guard(stack_bottom);
}

#else

#if PICO_RP2040
#include "hardware/structs/mpu.h"
#endif

// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
void __wrap_runtime_init_per_core_install_stack_guard(void *stack_bottom) {
    if (get_core_num() == 0) {
        return;
    }
    uintptr_t bottom = ((uintptr_t)stack_bottom + 7) & ~(uintptr_t)7;
    uintptr_t sp = current_sp();
    if (!(bottom < sp && sp - bottom >= PAINT_MARGIN + 256)) {
        return;
    }
    uintptr_t floor = bottom;
#if SET_LIMIT
    /* MSPLIM at the bottom, like embassy-rp in Rust: no reserve (see RESERVE). Only with
     * unprobe's HardFault handler, as on core 0: another one would fault again right at the
     * limit. */
    uintptr_t current = 0;
    __asm volatile("mrs %0, msplim" : "=r"(current));
    if (current == 0) {
        __asm volatile("msr msplim, %0" ::"r"(floor));
    }
#elif PICO_RP2040
    /* An MPU region without access rights on the lowest 32 bytes, like the SDK's guard. */
    if (mpu_hw->ctrl == 0) {
        uintptr_t guard = (bottom + 31u) & ~(uintptr_t)31u;
        uint32_t subregion_select = 0xffu ^ (1u << ((guard >> 5u) & 7u));
        mpu_hw->rbar = (guard & ~(uintptr_t)0xffu) | M0PLUS_MPU_RBAR_VALID_BITS | 0;
        uint32_t rasr = 1u;            /* enable the region */
        rasr |= 0x7u << 1;             /* 2^(7 + 1) = 256 bytes */
        rasr |= subregion_select << 8; /* only the 32-byte subregion of the guard */
        rasr |= 0x10000000u;           /* XN; no other bits: no access */
        mpu_hw->rasr = rasr;
        /* The MPU on once the region is set up, with the default map as background. */
        mpu_hw->ctrl = 5;
        /* The region is in effect before core 1 goes on. */
        __dsb();
        __isb();
        floor = guard + 32;
    }
#endif
    core1_guarded = floor;
#if !UNPROBE_NO_STACK_MEASURE
    /* The top: exact for the SDK's core 1 stack; for your own, where core 1's code starts. */
    uintptr_t top = bottom == (uintptr_t)__StackOneBottom ? (uintptr_t)__StackOneTop : sp;
    for (uintptr_t p = floor; p < ((sp - PAINT_MARGIN) & ~(uintptr_t)3); p += 4) {
        *(volatile uint32_t *)p = PAINT;
    }
    core1_top = top;
    /* The paint and the top are visible to the other core before the floor is. */
    __dmb();
    core1_floor = floor;
#endif
}

#endif /* PICO_USE_STACK_GUARDS */

bool unprobe_stack_usage_core1(unprobe_stack_usage_t *usage) {
    uintptr_t floor = core1_floor;
    if (usage == NULL || floor == 0) {
        return false;
    }
    __dmb();
    uintptr_t top = core1_top;
    usage->used = top - first_used(floor, top);
    usage->size = top - floor;
    return true;
}

#endif /* UNPROBE_ENABLED */
