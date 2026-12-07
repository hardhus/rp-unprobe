/*
 * A HardFault handler that reports the fault on the next boot, like a panic.
 *
 * The handler stores the fault registers in RAM that survives a reset and resets; unprobe
 * then prints the report and halts. When a reset could just fault again (before unprobe
 * started, or while a previous report is shown), it reboots into BOOTSEL.
 *
 * On the RP2350 a stack overflow ends up here too (see stack.c): the first thing the
 * handler does is lift the stack limit, so it can run on the reserve below it. A task stack
 * overflow under FreeRTOS (PSPLIM, set by its Cortex-M33 port) is caught the same way.
 * On the RP2040 a stack overflow on core 1 hits its guard (an MPU region at the bottom of
 * the stack, see stack.c): it is one when the fault's frame is below core 1's stack.
 * It doesn't format anything (that happens on the next boot) and reads memory only where
 * it is known to exist, so it can't fault itself.
 */
#include "unprobe.h"

#if UNPROBE_ENABLED && !UNPROBE_NO_HARDFAULT_HANDLER && defined(__arm__)

#include "internal.h"

#include <stdio.h>

#include "hardware/structs/sio.h"

#define MAGIC 0x554e4846u /* "UNHF" */

#ifdef __ARM_ARCH_8M_MAIN__
#define V8M 1
#else
#define V8M 0
#endif

/* SRAM, where an exception frame can be. */
#define RAM_START 0x20000000u
#if PICO_RP2350
#define RAM_END 0x20082000u
#else
#define RAM_END 0x20042000u
#endif

#define SCB_CFSR  0xe000ed28u
#define SCB_HFSR  0xe000ed2cu
#define SCB_MMFAR 0xe000ed34u
#define SCB_BFAR  0xe000ed38u

/* CFSR: a stack overflow (stack limit). */
#define STKOF (1u << 20)

typedef struct {
    uint32_t magic;
    uint32_t core;
    uint32_t pc; /* 0 if the exception frame couldn't be read */
    uint32_t lr;
    uint32_t cfsr;
    uint32_t hfsr;
    uint32_t mmfar;
    uint32_t bfar;
    uint32_t checksum;
} fault_record_t;

/* Not zeroed at boot: survives a reset. Written only by the HardFault handler, with `magic`
 * last. */
static fault_record_t record __attribute__((section(".uninitialized_data.unprobe_fault")));

static uint32_t checksum(const fault_record_t *r) {
    const uint32_t fields[] = {r->core, r->pc, r->lr, r->cfsr, r->hfsr, r->mmfar, r->bfar};
    uint32_t hash = 0x9e3779b9u;
    for (size_t i = 0; i < sizeof fields / sizeof fields[0]; i++) {
        hash = (hash ^ fields[i]) * 0x01000193u;
    }
    return hash;
}

static inline uint32_t reg(uint32_t addr) {
    return *(volatile uint32_t *)addr;
}

/* r0 = the stack the frame was pushed to, r1 = EXC_RETURN, r2 = MSPLIM at the fault. */
// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
__attribute__((used, noreturn)) void unprobe_priv_hardfault(uint32_t sp, uint32_t exc_return,
                                                            uint32_t msplim) {
    /* Same rule as the panic handler: no reset loops. Nothing is recorded then: the report
     * can't be shown, and it would still be in RAM after the next flash (the boot ROM
     * keeps SRAM), halting the new firmware. */
    if (!unprobe_priv_usb_up || unprobe_priv_panicked) {
        unprobe_reboot_to_bootsel();
    }

    fault_record_t rec = {.core = sio_hw->cpuid};

    /* When there was no room to save the frame, the CPU leaves the stack pointer at the
     * limit and the frame is garbage. */
    uint32_t limit = 0;
#if V8M
    if (exc_return & 4) {
        __asm volatile("mrs %0, psplim" : "=r"(limit));
    } else {
        limit = msplim;
    }
#else
    (void)exc_return;
    (void)msplim;
#endif
    /* Basic frame: r0 r1 r2 r3 r12 lr pc xpsr. */
    bool frame_ok =
        sp % 4 == 0 && sp >= RAM_START && sp <= RAM_END - 32 && (limit == 0 || sp > limit);
    if (frame_ok) {
        rec.lr = reg(sp + 20);
        rec.pc = reg(sp + 24);
    }
#if V8M
    rec.cfsr = reg(SCB_CFSR);
    rec.hfsr = reg(SCB_HFSR);
    rec.mmfar = reg(SCB_MMFAR);
    rec.bfar = reg(SCB_BFAR);
#else
    /* The Cortex-M0+ has no fault status: a frame below core 1's stack can only be an
     * overflow, so it is marked as one, as the M33 would. */
    if (rec.core == 1 && frame_ok && sp < unprobe_priv_core1_floor()) {
        rec.cfsr = STKOF;
    }
#endif
    rec.checksum = checksum(&rec);
    record = rec;
    /* `magic` last: a reset in between leaves no record rather than a broken one. */
    __compiler_memory_barrier();
    record.magic = MAGIC;
    unprobe_priv_reset();
}

/* The vector table points here (it replaces the SDK's default isr_hardfault). */
// NOLINTNEXTLINE(misc-use-internal-linkage): extern, called from asm or via --wrap
__attribute__((naked)) void isr_hardfault(void) {
#if V8M
    __asm volatile(
        /* The stack pointer may sit right at the limit: lift it before anything is pushed. */
        "mrs r2, msplim\n"
        "movs r0, #0\n"
        "msr msplim, r0\n"
        "mov r1, lr\n"
        "tst r1, #4\n"
        "ite eq\n"
        "mrseq r0, msp\n"
        "mrsne r0, psp\n"
        "b unprobe_priv_hardfault\n");
#else
    __asm volatile("mov r1, lr\n"
                   "movs r2, #4\n"
                   "tst r1, r2\n"
                   "bne 1f\n"
                   "mrs r0, msp\n"
                   "b 2f\n"
                   "1:\n"
                   "mrs r0, psp\n"
                   "2:\n"
                   "movs r2, #0\n"
                   "ldr r3, =unprobe_priv_hardfault\n"
                   "bx r3\n"
                   ".ltorg\n");
#endif
}

/* ----- the report --------------------------------------------------------------------- */

/* Where code can be: boot ROM, flash (XIP), SRAM. */
static bool is_code(uint32_t addr) {
    return addr % 2 == 0 &&
           ((addr >= 0x100 && addr < 0x8000) || (addr >= 0x10000000u && addr < 0x14000000u) ||
            (addr >= RAM_START && addr < RAM_END));
}

static const char *cause(const fault_record_t *r) {
    static const struct {
        uint32_t bit;
        const char *text;
    } causes[] = {
        {STKOF, "stack overflow"},
        {1u << 16, "undefined instruction"},
        {1u << 17, "invalid state (a bad function pointer?)"},
        {1u << 18, "invalid exception return"},
        {1u << 19, "FPU/coprocessor not enabled"},
        {1u << 24, "unaligned access"},
        {1u << 25, "division by zero"},
        {1u << 9, "bus fault"},
        {1u << 10, "bus fault (imprecise)"},
        {1u << 8, "bus fault on instruction fetch"},
        {1u << 12, "bus fault while stacking"},
        {1u << 1, "memory access violation"},
        {1u << 0, "instruction access violation"},
    };
    for (size_t i = 0; i < sizeof causes / sizeof causes[0]; i++) {
        if (r->cfsr & causes[i].bit) {
            return causes[i].text;
        }
    }
    return r->hfsr & (1u << 1) ? "vector table read fault" : "hard fault";
}

bool unprobe_priv_take_fault_report(char *out, size_t size) {
    fault_record_t rec = record;
    if (rec.magic != MAGIC) {
        return false;
    }
    record.magic = 0;
    if (rec.checksum != checksum(&rec) || out == NULL) {
        return false;
    }

    unprobe_out_t r = unprobe_priv_out_buffer(out, size - 1);
    unprobe_out_printf(&r, "[HARDFAULT] %s on core %lu", cause(&rec), (unsigned long)rec.core);
    /* The fault address registers, when they hold one. */
    if ((rec.cfsr & (1u << 15)) && (rec.cfsr & (1u << 9))) {
        unprobe_out_printf(&r, ", address 0x%08lx", (unsigned long)rec.bfar);
    } else if ((rec.cfsr & (1u << 7)) && (rec.cfsr & (1u << 1))) {
        unprobe_out_printf(&r, ", address 0x%08lx", (unsigned long)rec.mmfar);
    }
    if (is_code(rec.pc)) {
        unprobe_out_printf(&r, " at PC=0x%08lx", (unsigned long)rec.pc);
        if (is_code(rec.lr & ~1u)) {
            unprobe_out_printf(&r, " LR=0x%08lx", (unsigned long)rec.lr);
        }
    } else if (is_code(rec.lr & ~1u)) {
        /* e.g. a call through a bad function pointer: the caller is still known */
        unprobe_out_printf(&r, " (PC=0x%08lx is not code) LR=0x%08lx", (unsigned long)rec.pc,
                           (unsigned long)rec.lr);
    } else if (rec.cfsr & STKOF) {
        /* The stack was too full to save where it happened. */
        unprobe_out_puts(&r, " (location unknown: no room on the stack to save it)");
    } else {
        unprobe_out_puts(&r, " (location unknown)");
    }
#if V8M
    unprobe_out_printf(&r, " [CFSR=0x%08lx HFSR=0x%08lx]", (unsigned long)rec.cfsr,
                       (unsigned long)rec.hfsr);
#endif
    unprobe_out_puts(
        &r, "\r\n[unprobe] firmware halted after HardFault; flash again, or replug to restart");
    out[r.len] = '\0';
    return true;
}

#endif
