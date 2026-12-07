//! Debug builds: the hardware stack limit (RP2350 only) and stack usage measurement, for
//! core 0's stack and (through `spawn_core1`) core 1's.
//!
//! cortex-m-rt puts the stack at the top of RAM, growing down towards the end of the
//! statics (`__euninit`). An overflow silently overwrites them.
//! - On the Cortex-M33, MSPLIM is set to that bottom + `RESERVE`: an overflow is a HardFault
//!   instead, and the handler uses the reserve to report it.
//! - The unused part of the stack is filled with a pattern; [`usage`] finds how far down it was
//!   overwritten.
//!
//! Both only happen for the standard layout while running on that stack. Anything else
//! (flip-link, a custom `_stack_start`, a limit that is already set) is left alone.
//!
//! `_stack_end` alone can't be trusted: with the usual RP2350 `memory.x` (`.end_block`
//! inserted after `.uninit`) it ends up pointing into flash. The bottom is `__euninit`,
//! or `_stack_end` if that is a higher address in RAM.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::StackUsage;

unsafe extern "C" {
    static _ram_start: u32;
    static _stack_start: u32;
    static _stack_end: u32;
    static __euninit: u32;
}

/// Kept free below core 0's stack limit for the HardFault handler. Larger than in the C
/// library (512 bytes): debug builds aren't optimized, so the handler needs more, and this
/// stack is most of the RAM. Core 1's limit is embassy-rp's, without a reserve.
#[cfg(all(unprobe_v8m, feature = "hardfault-handler"))]
const RESERVE: usize = 1024;
/// Left untouched below the current stack pointer when painting (this function's callees).
const PAINT_MARGIN: usize = 1024;
const PAINT: u32 = 0x5354_4b21;

/// Lowest painted address; 0 if the stack wasn't painted.
static PAINTED: AtomicUsize = AtomicUsize::new(0);
/// The stack limit, if it was set.
static LIMIT: AtomicUsize = AtomicUsize::new(0);

/// (bottom, top) of the stack, if the layout is the standard one.
fn bounds() -> Option<(usize, usize)> {
    let ram_start = &raw const _ram_start as usize;
    let top = &raw const _stack_start as usize;
    let euninit = &raw const __euninit as usize;
    let stack_end = &raw const _stack_end as usize;
    let mut bottom = euninit;
    if (euninit..top).contains(&stack_end) {
        bottom = stack_end;
    }
    (ram_start <= euninit && bottom < top).then_some((bottom, top))
}

// Inlined, so that it reads the caller's stack pointer, not that of a call to it.
#[allow(clippy::inline_always, reason = "must read the caller's stack pointer")]
#[inline(always)]
fn sp() -> usize {
    let sp: usize;
    // SAFETY: only copies the stack pointer into a register.
    unsafe {
        core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    sp
}

pub fn setup(paint: bool) {
    let Some((bottom, top)) = bounds() else {
        return;
    };
    let sp = sp();
    if !(bottom < sp && sp <= top && sp - bottom >= 8 * 1024) {
        return;
    }

    #[cfg(all(unprobe_v8m, feature = "hardfault-handler"))]
    // SAFETY: MSPLIM is only set if nothing set it yet, to a limit below the current stack
    // pointer (checked above), so the running code stays within it.
    unsafe {
        let current: usize;
        core::arch::asm!("mrs {}, MSPLIM", out(reg) current, options(nomem, nostack, preserves_flags));
        if current == 0 {
            let limit = bottom + RESERVE;
            core::arch::asm!("msr MSPLIM, {}", in(reg) limit, options(nomem, nostack, preserves_flags));
            LIMIT.store(limit, Ordering::Relaxed);
        }
    }

    if paint {
        // Interrupts may run below us meanwhile; what they leave there is dead once they
        // return, so painting over it is fine.
        let start = (bottom + 3) & !3;
        // SAFETY: start..end is the unused stack, below the current stack pointer (minus a
        // margin for this function's callees).
        unsafe { fill(start, (sp - PAINT_MARGIN) & !3) };
        PAINTED.store(start, Ordering::Relaxed);
    }
}

/// Core 0's stack usage.
pub fn usage() -> Option<StackUsage> {
    let start = PAINTED.load(Ordering::Relaxed);
    if start == 0 {
        return None;
    }
    let (bottom, top) = bounds()?;
    let floor = match LIMIT.load(Ordering::Relaxed) {
        0 => bottom,
        limit => limit,
    };
    Some(StackUsage {
        used: top - first_used(start, top),
        size: top - floor,
    })
}

/// Core 1's stack, set by [`prepare_core1`]: the lowest usable address (0: not prepared) and
/// the top.
static CORE1_FLOOR: AtomicUsize = AtomicUsize::new(0);
static CORE1_TOP: AtomicUsize = AtomicUsize::new(0);

/// Paints core 1's whole stack (`mem` of an `embassy_rp::multicore::Stack`) before core 1
/// starts on it. Its overflow guard is embassy-rp's: MSPLIM at `mem`'s start on the RP2350,
/// a 32-byte MPU region on the next 32-byte boundary on the RP2040.
///
/// # Safety
///
/// `mem` must be the stack core 1 is about to start on, not in use yet.
pub unsafe fn prepare_core1(mem: &mut [u8]) {
    let bottom = mem.as_mut_ptr() as usize;
    // embassy-rp uses whole 8-byte words (AAPCS stack alignment).
    let top = bottom + mem.len() / 8 * 8;
    #[cfg(unprobe_v6m)]
    let floor = ((bottom + 31) & !31) + 32;
    #[cfg(not(unprobe_v6m))]
    let floor = bottom;
    if floor >= top {
        return;
    }
    // SAFETY: floor..top is inside `mem`, which nothing uses yet (the caller's contract).
    unsafe { fill(floor, top) };
    CORE1_TOP.store(top, Ordering::Relaxed);
    // Publishes CORE1_TOP and the paint: whoever sees the floor sees them too.
    CORE1_FLOOR.store(floor, Ordering::Release);
}

/// The lowest usable address of core 1's stack (just above its guard), or 0 if
/// [`prepare_core1`] didn't set it up. For the RP2040's HardFault handler.
#[cfg(all(unprobe_v6m, feature = "hardfault-handler"))]
pub fn core1_floor() -> usize {
    CORE1_FLOOR.load(Ordering::Relaxed)
}

/// Core 1's stack usage, if [`prepare_core1`] painted it.
pub fn usage_core1() -> Option<StackUsage> {
    let floor = CORE1_FLOOR.load(Ordering::Acquire);
    if floor == 0 {
        return None;
    }
    let top = CORE1_TOP.load(Ordering::Relaxed);
    Some(StackUsage {
        used: top - first_used(floor, top),
        size: top - floor,
    })
}

/// Fills `start..end` (word-aligned) with the paint pattern.
///
/// # Safety
///
/// `start..end` must be RAM that nothing else uses meanwhile.
unsafe fn fill(start: usize, end: usize) {
    let mut p = start;
    while p < end {
        // SAFETY: p is in start..end (the caller's contract).
        unsafe { write_volatile(p as *mut u32, PAINT) };
        p += 4;
    }
}

/// The lowest address in `start..top` (a painted stack) that was written since: the deepest
/// the stack has been. Reading another core's live stack is fine: a stale word only makes
/// the result a little older.
fn first_used(start: usize, top: usize) -> usize {
    let mut p = start;
    // SAFETY: p stays within start..top, which is a stack, so RAM.
    while p < top && unsafe { read_volatile(p as *const u32) } == PAINT {
        p += 4;
    }
    p
}
