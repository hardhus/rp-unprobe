//! Finds the rp-unprobe serial port by VID/PID, the baud rate "touches" (1200: BOOTSEL,
//! 2400: reset) and log monitoring.

use std::io::{ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serialport::{SerialPort, SerialPortBuilder, SerialPortType};

use crate::output::Output;

/// The USB identity of an rp-unprobe firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    pub vid: u16,
    pub pid: u16,
}

/// With `attach!` (Rust) or `ATTACH` (C) the device can have several serial ports with the
/// same VID/PID. The log port is the one with the lowest USB interface number, which is why
/// it has to come first in the device.
pub fn find_port(dev: Device) -> Option<String> {
    find_ports(dev).into_iter().next().map(|(_, name)| name)
}

/// The matching ports, log port first, with their USB interface numbers (`None`: not a
/// composite device, so the only port).
fn find_ports(dev: Device) -> Vec<(Option<u8>, String)> {
    static NOTED: AtomicBool = AtomicBool::new(false);

    let mut ports: Vec<(Option<u8>, String)> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| match p.port_type {
            SerialPortType::UsbPort(u) if u.vid == dev.vid && u.pid == dev.pid => {
                Some((u.interface, p.port_name))
            }
            _ => None,
        })
        .collect();
    // `None` (non-composite, a single port) never comes with `Some`, so plain order is fine.
    ports.sort();

    if ports.len() > 1 && !NOTED.swap(true, Ordering::Relaxed) {
        let names: Vec<_> = ports.iter().map(|(_, n)| n.as_str()).collect();
        eprintln!(
            "Note: {} serial ports match {:04x}:{:04x}; the log is on {}, the lowest USB \
             interface (if not, the log port isn't first in the device: call attach! before \
             adding your own classes, or put it first in the configuration descriptor).",
            names.join(", "),
            dev.vid,
            dev.pid,
            names[0]
        );
    }
    ports
}

/// Opening a port waits for the device to answer. A board whose CPU locked up (e.g. a
/// stack overflow on the RP2040) still has its port listed but never answers, so say so
/// instead of hanging silently. It keeps waiting: unplugging the board ends the open.
fn open_port(builder: SerialPortBuilder) -> serialport::Result<Box<dyn SerialPort>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(builder.open());
    });
    if let Ok(r) = rx.recv_timeout(Duration::from_secs(3)) {
        return r;
    }
    eprintln!(
        "--- the board doesn't answer on its serial port (its CPU seems locked up, e.g. a \
         stack overflow on the RP2040). Unplug it; to flash again, plug it in with BOOTSEL held. ---"
    );
    rx.recv().unwrap_or_else(|_| {
        Err(serialport::Error::new(
            serialport::ErrorKind::Unknown,
            "open failed",
        ))
    })
}

/// Opening the port at this rate reboots the board into BOOTSEL.
pub const BOOTSEL_BAUD: u32 = 1200;
/// Opening the port at this rate resets the board (rp-unprobe 0.3.0 and later).
pub const RESET_BAUD: u32 = 2400;

/// Is this serial port still there?
pub fn port_exists(port: &str) -> bool {
    serialport::available_ports().is_ok_and(|ports| ports.iter().any(|p| p.port_name == port))
}

/// Opens and closes the port at 1200 baud; rp-unprobe reboots the board into BOOTSEL.
pub fn touch(port: &str) -> Result<()> {
    touch_baud(port, BOOTSEL_BAUD)
}

/// Opens and closes the port at `baud` (a "touch": 1200 BOOTSEL, 2400 reset).
pub fn touch_baud(port: &str, baud: u32) -> Result<()> {
    match open_port(serialport::new(port, baud).timeout(Duration::from_millis(100))) {
        Ok(p) => {
            drop(p);
            Ok(())
        }
        Err(e) => anyhow::bail!(
            "can't open {port} ({e}). Is another program using it, e.g. `unprobe monitor` \
             or a serial monitor? Close it and try again. (If the board locked up, an earlier \
             `unprobe` may still be waiting for it: unplug the board.)"
        ),
    }
}

/// Opens the log port. The OS lists the port a little before it can actually be opened, so
/// this tries for about 5 seconds.
fn open(port: &str) -> Result<Box<dyn SerialPort>> {
    const ATTEMPTS: u32 = 20;
    let mut attempt = 1;
    loop {
        match open_port(serialport::new(port, 115_200).timeout(Duration::from_millis(200))) {
            Ok(mut p) => {
                p.write_data_terminal_ready(true)?;
                return Ok(p);
            }
            Err(e) if attempt == ATTEMPTS => {
                return Err(e).with_context(|| format!("can't open {port}"));
            }
            Err(_) => {}
        }
        attempt += 1;
        sleep(Duration::from_millis(250));
    }
}

/// What [`wait_port_or_bootsel`] found.
pub enum Seen {
    Port(String),
    Bootsel,
    Nothing,
}

/// Waits for either the log port or the BOOTSEL drive to show up.
pub fn wait_port_or_bootsel(dev: Device, timeout: Duration) -> Seen {
    /// How long to wait for interface 0 when only higher interfaces of the device are listed.
    const PARTIAL_WAIT: Duration = Duration::from_secs(1);

    let start = Instant::now();
    // When the first matching port showed up without being interface 0.
    let mut partial_since: Option<Instant> = None;
    loop {
        if let Some((itf, name)) = find_ports(dev).into_iter().next() {
            // A composite device's ports don't all show up at the same moment. The log port
            // comes first in the device, so it is interface 0 (or `None`: a non-composite
            // device, only one port): once that is listed, it is the right one, no waiting.
            // Otherwise either it isn't listed yet, or the user put another class first:
            // take the lowest after a while, so that setup still works.
            let since = *partial_since.get_or_insert_with(Instant::now);
            if matches!(itf, None | Some(0)) || since.elapsed() > PARTIAL_WAIT {
                return Seen::Port(name);
            }
        }
        if crate::drive::find().is_some() {
            return Seen::Bootsel;
        }
        if start.elapsed() > timeout {
            return Seen::Nothing;
        }
        sleep(Duration::from_millis(200));
    }
}

const BOOTSEL_NOTE: &str = "--- board is in BOOTSEL mode: it panicked or crashed (HardFault) before unprobe started \
(`unprobe::init!`, or in C before main()), so the message can't be shown without USB; or a \
1200 baud open requested it. Fix it and flash again (no button needed). ---";

/// Ctrl+C as a signal (stdin is not a terminal); in a terminal it is a key, see `keys`.
fn exit_on_ctrl_c() {
    let _ = ctrlc::set_handler(crate::keys::ctrl_c);
}

/// Streams the log. When the board resets (e.g. after a panic) it waits and reconnects.
/// Returns `false` if neither the port nor a BOOTSEL drive appeared within `first_timeout`.
pub fn monitor(dev: Device, first_timeout: Duration, out: &mut Output) -> Result<bool> {
    exit_on_ctrl_c();
    let keys = crate::keys::Keys::start();
    let hint = if keys.is_some() {
        "Ctrl+R to reset, Ctrl+C to quit"
    } else {
        "Ctrl+C to quit"
    };
    let mut buf = [0u8; 512];
    // After the first connection, wait for the board as long as it takes.
    let mut timeout = first_timeout;
    loop {
        let port_name = match wait_port_or_bootsel(dev, timeout) {
            Seen::Port(p) => p,
            Seen::Bootsel => {
                eprintln!("{BOOTSEL_NOTE}");
                out.note(BOOTSEL_NOTE)?;
                return Ok(true);
            }
            Seen::Nothing => return Ok(false),
        };
        timeout = Duration::MAX;
        let mut port = open(&port_name)?;
        eprintln!("Connected: {port_name} ({hint})");
        out.note(&format!("--- connected: {port_name} ---"))?;
        crate::keys::set_streaming(true);
        loop {
            if crate::keys::stop_requested() {
                // Ctrl+C: write out a partial last line, then end normally.
                out.flush()?;
                out.note("--- stopped ---")?;
                eprintln!("\n--- stopped ---");
                return Ok(true);
            }
            let idle = match port.read(&mut buf) {
                Ok(0) => true,
                Ok(n) => {
                    out.write(&buf[..n])?;
                    false
                }
                Err(e) if e.kind() == ErrorKind::TimedOut => true,
                Err(_) => break,
            };
            // On some systems a disconnect only shows up as endless timeouts. Only checked
            // while nothing arrives (listing the ports is slow, on Windows above all), and by
            // name: another board with the same VID/PID doesn't keep this one connected.
            if idle && !port_exists(&port_name) {
                break;
            }
            if keys
                .as_ref()
                .is_some_and(crate::keys::Keys::reset_requested)
            {
                // Switching the open port to 2400 baud is the "reset touch".
                eprintln!("--- resetting ---");
                out.note("--- reset (Ctrl+R) ---")?;
                let _ = port.set_baud_rate(RESET_BAUD);
            }
        }
        // Not streaming while waiting: there is no partial line to save, Ctrl+C quits at once.
        crate::keys::set_streaming(false);
        drop(port);
        out.flush()?;
        eprintln!("--- device disconnected, waiting... ---");
        out.note("--- device disconnected ---")?;
    }
}
