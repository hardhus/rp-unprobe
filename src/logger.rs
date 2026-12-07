//! The log buffer: one byte ring that whole lines are written into back to back, so a
//! short line only takes its own length. Its size is `UNPROBE_BUFFER_SIZE` (default 2048).
//!
//! A line is formatted straight into the free part of the ring with interrupts enabled:
//! only taking the writer slot and committing the line happen in (tiny) critical sections.
//! A line logged while another one is being formatted (from an interrupt, the other core,
//! or a `Display` impl that logs) is dropped and counted instead of waiting for it.
//!
//! The ring survives every reset that keeps the power on: it lives in `.uninit` (like the
//! panic and HardFault records), and its `head`/`len` are kept there too, sealed with a
//! check every time they change. The next boot takes back what was logged but not sent yet
//! ([`restore`]): after a panic or HardFault it comes before the report, after any other
//! reset (a watchdog, `unprobe reset`, the application's own) a note says so. So the last
//! lines before a reset are never lost, even when no terminal was connected yet. Only a power
//! loss clears them. Rebooting into BOOTSEL to flash ([`forget`]) starts the next firmware
//! empty.

use core::cell::{Cell, UnsafeCell};
use core::fmt::Write;
use core::mem::MaybeUninit;
use core::ptr::{read_volatile, write_volatile};

use embassy_rp::peripherals::USB;
use embassy_rp::usb::Driver;
use embassy_sync::blocking_mutex::CriticalSectionMutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb::class::cdc_acm::Sender;
use embassy_usb::driver::EndpointError;
use log::{Metadata, Record};

use crate::Format;

const SIZE: usize = buffer_size();
const TRUNCATED: &[u8] = b"...";

const fn buffer_size() -> usize {
    let Some(s) = option_env!("UNPROBE_BUFFER_SIZE") else {
        return 2048;
    };
    let s = s.as_bytes();
    assert!(
        !s.is_empty(),
        "UNPROBE_BUFFER_SIZE must be a number of bytes"
    );
    let mut n = 0;
    let mut i = 0;
    while i < s.len() {
        assert!(
            s[i].is_ascii_digit(),
            "UNPROBE_BUFFER_SIZE must be a number of bytes"
        );
        n = n * 10 + (s[i] - b'0') as usize;
        i += 1;
    }
    assert!(n >= 128, "UNPROBE_BUFFER_SIZE must be at least 128");
    n
}

/// The panic / HardFault report from the previous boot (sent before the first log line).
pub type Report = heapless::String<384>;

/// Bookkeeping, only touched inside the critical section.
#[derive(Clone, Copy)]
struct State {
    /// Index of the oldest unsent byte.
    head: usize,
    /// Committed (complete) bytes after `head`.
    len: usize,
    /// Someone is formatting a line into the free space.
    writing: bool,
    /// Lines dropped since the last drop marker.
    dropped: u32,
}

static STATE: CriticalSectionMutex<Cell<State>> = CriticalSectionMutex::new(Cell::new(State {
    head: 0,
    len: 0,
    writing: false,
    dropped: 0,
}));

struct Buf(UnsafeCell<MaybeUninit<[u8; SIZE]>>);
// SAFETY: the writer only touches free space (after head + len) and only while it holds
// the `writing` slot; the reader only touches committed bytes. The two never overlap.
unsafe impl Sync for Buf {}
/// Not initialized or zeroed by cortex-m-rt: what was logged survives a reset.
#[unsafe(link_section = ".uninit.unprobe.log")]
static BUF: Buf = Buf(UnsafeCell::new(MaybeUninit::uninit()));

/// The ring's bytes. Every byte read was written before: in this boot, or (after a crash,
/// see [`restore`]) in the previous one, and RAM keeps its contents across the reset.
fn buf() -> *mut u8 {
    BUF.0.get().cast::<u8>()
}

/// `head` and `len` of [`STATE`], kept up to date in `.uninit` for the next boot, with a
/// `check` over them (and over this firmware's ring) and a `magic`.
#[repr(C)]
struct Saved {
    magic: u32,
    head: u32,
    len: u32,
    check: u32,
}

struct SavedCell(UnsafeCell<MaybeUninit<Saved>>);
// SAFETY: written inside the state's critical section ([`with_state`]), at init before
// anything is logged ([`restore`]), and right before rebooting into BOOTSEL ([`forget`]).
unsafe impl Sync for SavedCell {}
#[unsafe(link_section = ".uninit.unprobe.logstate")]
static SAVED: SavedCell = SavedCell(UnsafeCell::new(MaybeUninit::uninit()));

const SAVED_MAGIC: u32 = 0x554e_4c47; // "UNLG"

fn saved() -> *mut Saved {
    SAVED.0.get().cast::<Saved>()
}

/// Over `head` and `len`, and over the ring's size and address: another firmware, with its
/// ring elsewhere or of another size, doesn't take it for its own.
fn saved_check(head: u32, len: u32) -> u32 {
    let ring = (buf() as usize as u32) ^ (SIZE as u32).rotate_left(8);
    (head ^ len.rotate_left(16) ^ ring ^ 0x9e37_79b9).wrapping_mul(0x0100_0193)
}

/// Writes `head` and `len` with their check, for the next boot. Inside the critical section.
fn save(head: usize, len: usize) {
    let s = saved();
    let (head, len) = (head as u32, len as u32);
    // SAFETY: plain u32 fields; only written inside the critical section (see `SavedCell`).
    // A reset between these writes leaves a wrong check: the next boot starts empty.
    unsafe {
        write_volatile(&raw mut (*s).head, head);
        write_volatile(&raw mut (*s).len, len);
        write_volatile(&raw mut (*s).check, saved_check(head, len));
        write_volatile(&raw mut (*s).magic, SAVED_MAGIC);
    }
}

/// Right before rebooting into BOOTSEL (to flash): the next firmware starts with an empty
/// ring, not with this one's lines.
pub fn forget() {
    // SAFETY: a plain u32 field; nothing logs anymore (the chip reboots right after).
    unsafe { write_volatile(&raw mut (*saved()).magic, 0) };
}

/// At init, before anything is logged: takes back what the previous boot logged but didn't
/// send, if it reset with the power on (a crash, a watchdog, a reset). Returns how many bytes
/// that is (sent before a crash report). Otherwise the ring starts empty.
pub fn restore() -> usize {
    let s = saved();
    // SAFETY: plain u32 fields; any bit pattern is valid (they are checked). Nothing else
    // runs on them yet.
    let (magic, head, len, check) = unsafe {
        (
            read_volatile(&raw const (*s).magic),
            read_volatile(&raw const (*s).head),
            read_volatile(&raw const (*s).len),
            read_volatile(&raw const (*s).check),
        )
    };
    let valid = magic == SAVED_MAGIC
        && check == saved_check(head, len)
        && (head as usize) < SIZE
        && (len as usize) <= SIZE;
    let (head, len) = if valid {
        (head as usize, len as usize)
    } else {
        (0, 0)
    };
    STATE.lock(|c| {
        let mut st = c.get();
        st.head = head;
        st.len = len;
        c.set(st);
        // Also when it is empty: what is saved now belongs to this firmware.
        save(head, len);
    });
    len
}

/// Wakes the log task when a line was committed.
static DATA: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Runs `f` on the state in the critical section; a new `head`/`len` is saved for the next
/// boot.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.lock(|c| {
        let old = c.get();
        let mut s = old;
        let r = f(&mut s);
        c.set(s);
        if (s.head, s.len) != (old.head, old.len) {
            save(s.head, s.len);
        }
        r
    })
}

/// Formats into the free space after the committed bytes. Nothing is visible to the
/// reader until the line is committed.
struct LineWriter {
    start: usize,
    /// Free bytes, minus 2 kept for the trailing "\r\n".
    room: usize,
    len: usize,
    full: bool,
}

impl LineWriter {
    fn put(&mut self, b: u8) {
        // SAFETY: the index is within the ring; this writer holds the `writing` slot and only
        // writes free space (see `Buf`).
        unsafe { buf().add((self.start + self.len) % SIZE).write(b) };
        self.len += 1;
    }

    /// Byte `i` of this line, already written by [`put`](Self::put).
    fn get(&self, i: usize) -> u8 {
        // SAFETY: as in `put`: within the ring, in this writer's free space.
        unsafe { buf().add((self.start + i) % SIZE).read() }
    }
}

impl Write for LineWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.len == self.room {
                self.full = true;
                return Err(core::fmt::Error);
            }
            self.put(b);
        }
        Ok(())
    }
}

/// Writes one line (plus "\r\n") with `f`. Returns false if it was dropped (and counted).
fn push_line(f: impl FnOnce(&mut LineWriter) -> core::fmt::Result) -> bool {
    push(false, |w, _| f(w))
}

/// Puts the drop marker into the buffer exactly where the gap is. True if it is there or
/// nothing was dropped; false if it didn't fit (or another line is being written).
fn push_dropped_marker() -> bool {
    push(true, |w, n| {
        write!(w, "[unprobe] {n} messages dropped (log buffer full)")
    })
}

/// [`push_line`] and [`push_dropped_marker`]. The marker takes the drop count in the same
/// critical section as the writer slot (`f` gets it) and gives it back if it doesn't fit; it
/// is never counted as dropped itself.
fn push(marker: bool, f: impl FnOnce(&mut LineWriter, u32) -> core::fmt::Result) -> bool {
    let slot = with_state(|s| {
        if marker && s.dropped == 0 {
            return Err(true);
        }
        if s.writing {
            if !marker {
                s.dropped += 1;
            }
            return Err(false);
        }
        s.writing = true;
        let dropped = if marker {
            core::mem::take(&mut s.dropped)
        } else {
            0
        };
        Ok((s.head + s.len, SIZE - s.len, s.len == 0, dropped))
    });
    let (start, free, was_empty, dropped) = match slot {
        Ok(slot) => slot,
        Err(done) => return done,
    };

    let mut w = LineWriter {
        start: start % SIZE,
        room: free.saturating_sub(2),
        len: 0,
        full: false,
    };
    let _ = f(&mut w, dropped);
    let keep = if !w.full {
        true
    } else if was_empty {
        // Longer than the whole buffer: cut it, it would never fit. Not in the middle of a
        // UTF-8 character: back up over its continuation bytes.
        w.len = w.room - TRUNCATED.len();
        while w.len > 0 && w.get(w.len) & 0xc0 == 0x80 {
            w.len -= 1;
        }
        for &b in TRUNCATED {
            w.put(b);
        }
        true
    } else {
        false
    };
    if keep {
        w.put(b'\r');
        w.put(b'\n');
    }

    with_state(|s| {
        s.writing = false;
        if keep {
            s.len += w.len;
        } else if marker {
            s.dropped += dropped;
        } else {
            s.dropped += 1;
        }
    });
    if keep {
        DATA.signal(());
    }
    keep
}

fn has_dropped() -> bool {
    with_state(|s| s.dropped > 0)
}

/// Copies up to `out.len()` committed bytes without consuming them.
fn peek(out: &mut [u8]) -> usize {
    let (head, len) = with_state(|s| (s.head, s.len));
    let n = len.min(out.len());
    for (i, b) in out[..n].iter_mut().enumerate() {
        // SAFETY: the index is within the ring; only committed bytes are read, which no
        // writer touches (see `Buf`), and which were written before (see `buf`).
        *b = unsafe { buf().add((head + i) % SIZE).read() };
    }
    n
}

fn consume(n: usize) {
    with_state(|s| {
        s.head = (s.head + n) % SIZE;
        s.len -= n;
    });
}

/// Splits into max-packet-size chunks; the trailing "\r\n" (a short packet) ends the transfer.
async fn write_report(
    sender: &mut Sender<'static, Driver<'static, USB>>,
    data: &[u8],
) -> Result<(), EndpointError> {
    let max = sender.max_packet_size() as usize;
    for chunk in data.chunks(max) {
        sender.write_packet(chunk).await?;
    }
    sender.write_packet(b"\r\n").await
}

/// Sends the log. `replay`: bytes the crashed previous boot logged but didn't send (see
/// [`restore`]); they come first, then its `report`.
#[embassy_executor::task]
pub async fn log_task(
    mut sender: Sender<'static, Driver<'static, USB>>,
    mut report: Option<Report>,
    mut replay: usize,
) {
    let mut packet = [0u8; 64];
    let max = (sender.max_packet_size() as usize).min(packet.len());
    loop {
        // Don't send anything until a terminal opens the port (DTR), so nothing is lost.
        while !sender.dtr() {
            crate::usb::CONTROL_CHANGED.wait().await;
        }

        while replay > 0 {
            let n = peek(&mut packet[..max.min(replay)]);
            if sender.write_packet(&packet[..n]).await.is_err() {
                break;
            }
            consume(n);
            replay -= n;
        }
        if replay > 0 {
            continue;
        }

        if let Some(r) = &report {
            if write_report(&mut sender, r.as_bytes()).await.is_err() {
                continue;
            }
            report = None;
        }

        // A full-size packet must be followed by a shorter one (or a zero-length packet)
        // before the host hands the data over.
        let mut last_full = false;
        loop {
            let n = peek(&mut packet[..max]);
            if n == 0 {
                // Drops at the very end, with no later line to carry the marker.
                if has_dropped() && push_dropped_marker() {
                    continue;
                }
                if last_full {
                    if sender.write_packet(&[]).await.is_err() {
                        break;
                    }
                    last_full = false;
                }
                DATA.wait().await;
                continue;
            }
            if !sender.dtr() {
                break;
            }
            // Only consumed once it was sent: after a disconnect it is sent again.
            if sender.write_packet(&packet[..n]).await.is_err() {
                break;
            }
            consume(n);
            last_full = n == max;
        }
    }
}

fn level_str(level: log::Level) -> &'static str {
    match level {
        log::Level::Error => "ERROR",
        log::Level::Warn => "WARN",
        log::Level::Info => "INFO",
        log::Level::Debug => "DEBUG",
        log::Level::Trace => "TRACE",
    }
}

/// `"[core 1] "` on core 1, nothing on core 0 (where single-core firmware runs).
fn core_tag() -> &'static str {
    if crate::core_id() == 0 {
        ""
    } else {
        "[core 1] "
    }
}

/// `[INFO] message`
fn plain(w: &mut dyn Write, r: &Record<'_>) -> core::fmt::Result {
    write!(w, "[{}] {}{}", level_str(r.level()), core_tag(), r.args())
}

/// ```text
/// 1.234567 INFO  message
/// └─ blinky @ src/main.rs:23
/// ```
fn detailed(w: &mut dyn Write, r: &Record<'_>) -> core::fmt::Result {
    write!(
        w,
        "{} {:<5} {}{}\r\n└─ {} @ {}:{}",
        crate::uptime(),
        level_str(r.level()),
        core_tag(),
        r.args(),
        r.module_path().unwrap_or("?"),
        Slashes(r.file().unwrap_or("?")),
        r.line().unwrap_or(0)
    )
}

/// A source path with `/` separators: `file!()` has `\` when built on Windows. The same as
/// the paths the CLI shows and those of the C library, on every OS.
pub struct Slashes<'a>(pub &'a str);

impl core::fmt::Display for Slashes<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, part) in self.0.split('\\').enumerate() {
            if i > 0 {
                f.write_char('/')?;
            }
            f.write_str(part)?;
        }
        Ok(())
    }
}

struct UsbLogger {
    format: Cell<Format>,
}

// SAFETY: `format` is only written in `init_logger`, before `log::set_logger` publishes the
// logger; after that it is only read.
unsafe impl Sync for UsbLogger {}

impl log::Log for UsbLogger {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let format = match self.format.get() {
            Format::Plain => plain,
            Format::Detailed => detailed,
            Format::Custom(f) => f,
        };
        if !push_dropped_marker() {
            with_state(|s| s.dropped += 1);
            return;
        }
        push_line(|w| format(w, record));
    }

    fn flush(&self) {}
}

/// Queues a line from unprobe itself (not through `log`).
pub fn notice(s: &str) {
    push_line(|w| w.write_str(s));
}

pub fn init_logger(level: log::LevelFilter, format: Format) -> Result<(), log::SetLoggerError> {
    static LOGGER: UsbLogger = UsbLogger {
        format: Cell::new(Format::Plain),
    };
    LOGGER.format.set(format);
    #[cfg(target_has_atomic = "ptr")]
    {
        log::set_logger(&LOGGER)?;
        log::set_max_level(level);
    }
    #[cfg(not(target_has_atomic = "ptr"))]
    // SAFETY: RP2040 (no atomic compare-and-swap): `log` only has the racy versions. `init!`
    // runs once, at the start of the application, so nothing calls them at the same time.
    unsafe {
        log::set_logger_racy(&LOGGER)?;
        log::set_max_level_racy(level);
    }
    Ok(())
}
