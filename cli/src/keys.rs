//! Keyboard shortcuts while the log is shown: Ctrl+R resets the board, Ctrl+C quits.
//!
//! Only when stdin is a terminal: keys are read one by one ("raw mode"), so Ctrl+C arrives
//! as a key instead of a signal and is handled here (also while waiting for the board).
//! Otherwise (piped, CI) nothing changes and Ctrl+C is the usual signal.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal;

/// Raw mode is on (the terminal has to be put back before the process exits).
static RAW: AtomicBool = AtomicBool::new(false);
/// The monitor is streaming the log (see [`ctrl_c`]).
static STREAMING: AtomicBool = AtomicBool::new(false);
/// Ctrl+C was pressed while streaming.
static STOP: AtomicBool = AtomicBool::new(false);

pub struct Keys {
    reset: Receiver<()>,
}

impl Keys {
    /// Starts reading keys, or `None` when stdin is not a terminal.
    pub fn start() -> Option<Self> {
        if !std::io::stdin().is_terminal() || terminal::enable_raw_mode().is_err() {
            return None;
        }
        RAW.store(true, Ordering::Relaxed);
        keep_output_processing();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            while let Ok(ev) = event::read() {
                let Event::Key(KeyEvent {
                    code: KeyCode::Char(c),
                    modifiers,
                    kind: KeyEventKind::Press,
                    ..
                }) = ev
                else {
                    continue;
                };
                if !modifiers.contains(KeyModifiers::CONTROL) {
                    continue;
                }
                match c.to_ascii_lowercase() {
                    'c' => ctrl_c(),
                    'r' => {
                        let _ = tx.send(());
                    }
                    _ => {}
                }
            }
        });
        Some(Self { reset: rx })
    }

    /// Ctrl+R was pressed since the last call.
    pub fn reset_requested(&self) -> bool {
        let mut any = false;
        while self.reset.try_recv().is_ok() {
            any = true;
        }
        any
    }
}

/// Puts the terminal back (if raw mode is on).
pub fn restore() {
    if RAW.swap(false, Ordering::Relaxed) {
        let _ = terminal::disable_raw_mode();
    }
}

/// Ctrl+C, as a key or as the signal. While the log is streamed, the monitor stops at its
/// next read (within 0.2 s), so that a partial last line still gets written out. Otherwise,
/// or at a second Ctrl+C (in case the monitor is stuck), it quits right away.
pub fn ctrl_c() {
    if STREAMING.load(Ordering::Relaxed) && !STOP.swap(true, Ordering::Relaxed) {
        return;
    }
    quit();
}

/// The monitor starts (`true`) or stops (`false`) streaming the log.
pub fn set_streaming(on: bool) {
    STREAMING.store(on, Ordering::Relaxed);
}

/// Ctrl+C was pressed while streaming: the monitor should stop.
pub fn stop_requested() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Ends the program normally (exit code 0), so cargo doesn't report an error.
pub fn quit() -> ! {
    restore();
    eprintln!("\n--- stopped ---");
    std::process::exit(0);
}

/// Raw mode on Unix also turns off output processing, so "\n" would no longer return to
/// the start of the line. Turn that back on: only the input side has to be raw.
#[cfg(unix)]
fn keep_output_processing() {
    // SAFETY: plain termios calls on stdin, which is a terminal (checked above).
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &raw mut t) == 0 {
            t.c_oflag |= libc::OPOST;
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw const t);
        }
    }
}

#[cfg(not(unix))]
fn keep_output_processing() {}
