//! Resets the whole chip, from either core: after a panic or a HardFault, and for the
//! "2400 baud touch" (`unprobe reset`).
//!
//! SYSRESETREQ (`SCB::sys_reset`) only resets the core that asks for it. From core 0 that
//! restarts the application; from core 1 it would only restart core 1, while core 0 runs on
//! and the report isn't shown. Core 1 resets the chip another way.

/// Resets the whole chip.
pub fn chip() -> ! {
    // Everything written before (a crash record, the log's state) is in RAM before the
    // reset: the compiler may not move those writes past the register write that resets.
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    if crate::core_id() == 0 {
        cortex_m::peripheral::SCB::sys_reset()
    }
    from_core1()
}

/// RP2350: a normal reboot through the boot ROM.
#[cfg(unprobe_v8m)]
fn from_core1() -> ! {
    const REBOOT_TYPE_NORMAL: u32 = 0x0;
    const NO_RETURN_ON_SUCCESS: u32 = 0x100;
    embassy_rp::rom_data::reboot(REBOOT_TYPE_NORMAL | NO_RETURN_ON_SUCCESS, 1, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

/// RP2040: like embassy-rp's `Watchdog::trigger_reset`, everything except the oscillators.
#[cfg(not(unprobe_v8m))]
fn from_core1() -> ! {
    const PSM_WDSEL: u32 = 0x4001_0008;
    const WATCHDOG_CTRL: u32 = 0x4005_8000;
    // SAFETY: the RP2040's PSM and watchdog registers, written the same way as embassy-rp's
    // `Watchdog::trigger_reset`; the chip resets, nothing runs after it.
    unsafe {
        core::ptr::write_volatile(PSM_WDSEL as *mut u32, 0x0001_ffff & !0b11);
        core::ptr::write_volatile(WATCHDOG_CTRL as *mut u32, 1 << 31);
    }
    loop {
        core::hint::spin_loop();
    }
}
