//! Debug: the panic message is written to RAM that isn't cleared on reset (`.uninit`) and
//! the chip resets. On the next boot `init!` sees the record, prints it over USB and halts
//! there without running the application again, like stopping at a breakpoint.
//! Whenever a reset could just panic again (before `init!` finished, while a previous
//! panic report is being shown, or a panic inside the panic handler), the chip reboots
//! into BOOTSEL instead, so it never ends up in a reset loop.
//! Release: halts, the same as panic-halt.

#[cfg(unprobe_on)]
pub use debug::take_report;

#[cfg(unprobe_on)]
mod debug {
    use core::fmt::Write;
    use core::mem::MaybeUninit;
    use core::panic::PanicInfo;
    use core::ptr::{read_volatile, write_volatile};
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use crate::__private::{PANICKED, USB_UP};
    use crate::logger::Report;

    const MAGIC: u32 = 0x554e_5052; // "UNPR"
    const MSG_LEN: usize = 256;

    #[repr(C)]
    struct PanicRecord {
        magic: u32,
        len: u32,
        checksum: u32,
        msg: [u8; MSG_LEN],
    }

    struct RecordCell(core::cell::UnsafeCell<MaybeUninit<PanicRecord>>);
    // SAFETY: only the panic handler (one core at a time, see `claim`) and `take_report` at
    // init use it, never at once.
    unsafe impl Sync for RecordCell {}
    /// Not initialized or zeroed by cortex-m-rt: survives a reset. Only accessed through
    /// volatile reads and writes, like the log's saved state.
    #[unsafe(link_section = ".uninit.unprobe")]
    static RECORD: RecordCell = RecordCell(core::cell::UnsafeCell::new(MaybeUninit::uninit()));

    fn record() -> *mut PanicRecord {
        RECORD.0.get().cast::<PanicRecord>()
    }

    /// Per core: its panic handler is running.
    static IN_PANIC: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
    /// Which core waits when both panic at once (Peterson's lock: the RP2040 has no
    /// compare-and-swap).
    static WAITING: AtomicU32 = AtomicU32::new(0);

    /// Makes this core the only one writing the record. If the other core panics too, the
    /// later one waits here until the first one resets the chip.
    fn claim(core: u32) {
        let other = 1 - core;
        IN_PANIC[core as usize].store(true, Ordering::SeqCst);
        WAITING.store(core, Ordering::SeqCst);
        while IN_PANIC[other as usize].load(Ordering::SeqCst)
            && WAITING.load(Ordering::SeqCst) == core
        {
            core::hint::spin_loop();
        }
    }

    const HASH_START: u32 = 0x9e37_79b9;

    fn hash(h: u32, v: u32) -> u32 {
        (h ^ v).wrapping_mul(0x0100_0193)
    }

    /// Writes the message straight into the record (no copy on the stack), hashing it on the
    /// way. Cut at `MSG_LEN` bytes.
    struct MsgWriter {
        rec: *mut PanicRecord,
        len: usize,
        hash: u32,
    }

    impl Write for MsgWriter {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.len().min(MSG_LEN - self.len);
            for &b in &s.as_bytes()[..n] {
                // SAFETY: `len` is below MSG_LEN; only this core uses the record (`claim`).
                unsafe { write_volatile(&raw mut (*self.rec).msg[self.len], b) };
                self.hash = hash(self.hash, u32::from(b));
                self.len += 1;
            }
            Ok(())
        }
    }

    #[panic_handler]
    fn panic(info: &PanicInfo<'_>) -> ! {
        #[cfg(target_arch = "arm")]
        cortex_m::interrupt::disable();

        // In these cases a reset would likely panic again, in a loop. Go to BOOTSEL
        // instead: `unprobe run` can reflash right away.
        // - panic inside the panic handler
        // - USB not up yet: the message couldn't be shown anyway
        // - a panic while the previous panic's report is shown
        let core = crate::core_id();
        if IN_PANIC[core as usize].load(Ordering::SeqCst) {
            crate::reboot_to_bootsel();
        }
        claim(core);
        if !USB_UP.load(Ordering::Relaxed) || PANICKED.load(Ordering::Relaxed) {
            crate::reboot_to_bootsel();
        }

        let rec = record();
        let mut w = MsgWriter {
            rec,
            len: 0,
            hash: HASH_START,
        };
        let _ = write!(w, "{}", info.message());
        if let Some(loc) = info.location() {
            let _ = write!(
                w,
                " at {}:{}",
                crate::logger::Slashes(loc.file()),
                loc.line()
            );
        }
        let len = w.len as u32;
        // SAFETY: plain integer fields of the record, which only this core uses now (`claim`).
        // `magic` comes last: a reset in between leaves no record rather than a broken one.
        unsafe {
            write_volatile(&raw mut (*rec).len, len);
            write_volatile(&raw mut (*rec).checksum, hash(w.hash, len));
            write_volatile(&raw mut (*rec).magic, MAGIC);
        }

        #[cfg(target_arch = "arm")]
        crate::reset::chip();
        #[cfg(not(target_arch = "arm"))]
        crate::reboot_to_bootsel();
    }

    /// Returns the panic report from the previous boot, if there is one, and clears it.
    pub fn take_report() -> Option<Report> {
        let rec = record();
        // SAFETY: plain integer fields; any bit pattern is valid (they are checked). The panic
        // handler can't run yet: this is `init!`, before the application.
        let (magic, len, check) = unsafe {
            (
                read_volatile(&raw const (*rec).magic),
                read_volatile(&raw const (*rec).len),
                read_volatile(&raw const (*rec).checksum),
            )
        };
        if magic != MAGIC || len as usize > MSG_LEN {
            return None;
        }
        // SAFETY: as above.
        unsafe { write_volatile(&raw mut (*rec).magic, 0) };
        let mut buf = [0u8; MSG_LEN];
        let msg = &mut buf[..len as usize];
        for (i, b) in msg.iter_mut().enumerate() {
            // SAFETY: as above; `i` is below `len`, which was checked.
            *b = unsafe { read_volatile(&raw const (*rec).msg[i]) };
        }
        let h = msg.iter().fold(HASH_START, |h, &b| hash(h, u32::from(b)));
        if check != hash(h, len) {
            return None;
        }

        // A truncated message can end in the middle of a UTF-8 character.
        let text = match core::str::from_utf8(msg) {
            Ok(s) => s,
            Err(e) => core::str::from_utf8(&msg[..e.valid_up_to()]).unwrap_or_default(),
        };
        let mut report = Report::new();
        let _ = report.push_str("[PANIC] ");
        let _ = report.push_str(text);
        let _ = report.push_str("\r\n[unprobe] firmware halted after panic; `cargo run` to reflash, or replug to restart");
        Some(report)
    }
}

// In release the panic handler is panic-halt's own, not a copy of it: the same code from the
// same crate, so the linker puts it where it would put panic-halt's, and a release binary is
// byte-for-byte the same as one with panic-halt.
#[cfg(not(unprobe_on))]
use panic_halt as _;
