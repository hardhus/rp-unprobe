//! `unprobe`: the host tool for rp-unprobe. Flashes an RP2040/RP2350 over its BOOTSEL drive
//! (rebooting a running rp-unprobe firmware into BOOTSEL first, no button needed), streams
//! its USB serial log and shows source locations for crash reports. Used as a cargo runner:
//! `runner = "unprobe run"`.

mod drive;
mod keys;
mod output;
mod serial;
mod uf2;

use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use output::Output;
use serial::Device;

/// Flash RP2040/RP2350 over BOOTSEL without a probe and stream the rp-unprobe log.
#[derive(Parser)]
#[command(name = "unprobe", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Flash an ELF and show the log (for use as a cargo runner)
    Run {
        elf: PathBuf,
        /// Just flash, don't connect to serial
        #[arg(long)]
        no_monitor: bool,
        /// UF2 family ID (default: picked from the board and the ELF)
        #[arg(long, value_parser = parse_hex32)]
        family: Option<u32>,
        #[command(flatten)]
        dev: DeviceArgs,
        #[command(flatten)]
        log: LogArgs,
        /// Extra arguments cargo passes after the ELF (ignored)
        #[arg(trailing_var_arg = true, hide = true)]
        _rest: Vec<String>,
    },
    /// Connect to the log only (reconnects automatically after a reset)
    Monitor {
        #[command(flatten)]
        dev: DeviceArgs,
        #[command(flatten)]
        log: LogArgs,
        /// ELF of the running firmware, to show source locations in crash reports
        #[arg(long)]
        elf: Option<PathBuf>,
    },
    /// Reboot a running rp-unprobe firmware into BOOTSEL
    Reboot {
        #[command(flatten)]
        dev: DeviceArgs,
    },
    /// Reset a running rp-unprobe firmware (a fresh start, without unplugging) and show
    /// the log from the start
    Reset {
        /// Just reset, don't connect to serial
        #[arg(long)]
        no_monitor: bool,
        #[command(flatten)]
        dev: DeviceArgs,
        #[command(flatten)]
        log: LogArgs,
        /// ELF of the running firmware, to show source locations in crash reports
        #[arg(long)]
        elf: Option<PathBuf>,
    },
    /// Convert an ELF to UF2
    Uf2 {
        elf: PathBuf,
        out: Option<PathBuf>,
        /// UF2 family ID (default: picked from the ELF: RP2040, RP2350 Arm or RP2350 RISC-V)
        #[arg(long, value_parser = parse_hex32)]
        family: Option<u32>,
    },
}

// The defaults are DEFAULT_DEVICE, written as hex so that --help shows them that way.
#[derive(Args)]
struct DeviceArgs {
    /// USB VID of the rp-unprobe firmware (hex)
    #[arg(long, value_parser = parse_hex16, default_value = "c0de")]
    vid: u16,
    /// USB PID of the rp-unprobe firmware (hex)
    #[arg(long, value_parser = parse_hex16, default_value = "cafe")]
    pid: u16,
    /// How long to wait for the BOOTSEL drive / serial port (seconds)
    #[arg(long, default_value_t = 10)]
    timeout: u64,
}

#[derive(Args)]
struct LogArgs {
    /// Prefix each line with the host's local time. Optional strftime format,
    /// e.g. --timestamp="%Y-%m-%d %H:%M:%S" (default "%H:%M:%S%.3f")
    #[arg(long, value_name = "FORMAT", num_args = 0..=1, require_equals = true,
          default_missing_value = output::DEFAULT_TIME_FORMAT, value_parser = output::parse_time_format)]
    timestamp: Option<String>,
    /// Also write the log to this file (with --timestamp's times, the source locations of
    /// crash reports, and connects/disconnects). Appended to, never overwritten: each run
    /// starts with a "--- unprobe started <date time> ---" line
    #[arg(long, value_name = "PATH")]
    log_file: Option<PathBuf>,
    /// With --log-file: a new file for each run, with the start time in front of the name
    /// (night.log -> 20261120-031245-night.log). Optional strftime format for that time
    /// (default "%Y%m%d-%H%M%S")
    #[arg(long, value_name = "FORMAT", num_args = 0..=1, require_equals = true,
          default_missing_value = output::DEFAULT_FILE_TIME_FORMAT,
          value_parser = output::parse_time_format, requires = "log_file")]
    log_per_run: Option<String>,
    /// Source files under this directory are library code (repeatable), like the Pico SDK or
    /// FreeRTOS: crash reports show them as <dir name>/..., plus where your code called them
    #[arg(long, value_name = "DIR")]
    lib_dir: Vec<PathBuf>,
}

impl LogArgs {
    fn output(self, elf: Option<PathBuf>) -> Result<Output> {
        let Self {
            timestamp,
            log_file,
            log_per_run,
            lib_dir,
        } = self;
        let log_file = log_file.map(|path| match log_per_run {
            Some(format) => output::per_run_path(&path, &format, chrono::Local::now()),
            None => path,
        });
        if let Some(path) = &log_file {
            eprintln!("Log file: {}", path.display());
        }
        Output::new(
            std::io::stdout(),
            timestamp,
            log_file.as_deref(),
            elf,
            &lib_dir,
        )
    }
}

impl DeviceArgs {
    fn device(&self) -> Device {
        Device {
            vid: self.vid,
            pid: self.pid,
        }
    }
    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout)
    }
}

/// A hex number with or without `0x`.
fn hex_digits(s: &str) -> &str {
    s.strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s)
}

fn parse_hex16(s: &str) -> Result<u16, String> {
    u16::from_str_radix(hex_digits(s), 16).map_err(|e| format!("`{s}`: {e} (expected hex)"))
}

fn parse_hex32(s: &str) -> Result<u32, String> {
    u32::from_str_radix(hex_digits(s), 16).map_err(|e| format!("`{s}`: {e} (expected hex)"))
}

fn wait_drive(timeout: Duration) -> Option<drive::BootDrive> {
    let start = Instant::now();
    loop {
        if let Some(d) = drive::find() {
            return Some(d);
        }
        if start.elapsed() > timeout {
            return None;
        }
        sleep(Duration::from_millis(250));
    }
}

/// The default VID/PID of rp-unprobe (Rust `Config::new()`, C `unprobe_enable`).
const DEFAULT_DEVICE: Device = Device {
    vid: 0xc0de,
    pid: 0xcafe,
};

/// The serial port of a running rp-unprobe firmware to flash over: the one asked for, or
/// else one with the default VID/PID. The board may still run another project (say the
/// default identity, while this one uses its own VID/PID, e.g. with `attach!`): it gets
/// replaced all the same. Not for `reset`: that keeps the firmware, so it must be the one
/// asked for.
fn find_running(dev: Device) -> Option<String> {
    serial::find_port(dev).or_else(|| {
        if dev == DEFAULT_DEVICE {
            return None;
        }
        let port = serial::find_port(DEFAULT_DEVICE)?;
        eprintln!(
            "No firmware with {:04x}:{:04x} found, but one with the default {:04x}:{:04x} ({port}).",
            dev.vid, dev.pid, DEFAULT_DEVICE.vid, DEFAULT_DEVICE.pid
        );
        Some(port)
    })
}

fn reboot(dev: &DeviceArgs) -> Result<drive::BootDrive> {
    let port = find_running(dev.device()).context("no running rp-unprobe firmware found")?;
    reboot_port(&port, dev)
}

fn reboot_port(port: &str, dev: &DeviceArgs) -> Result<drive::BootDrive> {
    eprintln!("Running firmware found ({port}), rebooting into BOOTSEL...");
    // The board can reboot while the port is still being opened, so an open error
    // alone doesn't mean it failed: only report it if no BOOTSEL drive shows up.
    let touched = serial::touch(port);
    let wait = if touched.is_ok() {
        dev.timeout()
    } else {
        Duration::from_secs(3)
    };
    if let Some(d) = wait_drive(wait) {
        Ok(d)
    } else {
        touched?;
        bail!(
            "BOOTSEL drive did not appear (firmware built without the `bootsel-touch` feature?). \
             Hold BOOTSEL and plug the board in again."
        )
    }
}

/// Resets the board through the "2400 baud touch" and waits until it is gone from USB.
fn reset(dev: &DeviceArgs) -> Result<()> {
    // Only the firmware asked for (see `find_running`): after the reset the log of that same
    // VID/PID is shown.
    let d = dev.device();
    let port = serial::find_port(d).with_context(|| {
        format!(
            "no running rp-unprobe firmware with {:04x}:{:04x} found",
            d.vid, d.pid
        )
    })?;
    eprintln!("Running firmware found ({port}), resetting...");
    // As with the BOOTSEL touch, the board may reset while the port is still being opened.
    let touched = serial::touch_baud(&port, serial::RESET_BAUD);
    let start = Instant::now();
    while serial::port_exists(&port) {
        if start.elapsed() > Duration::from_secs(3) {
            touched?;
            bail!(
                "the board didn't reset: its firmware has rp-unprobe older than 0.3.0, or was \
                 built without the `bootsel-touch` feature (C: NO_BOOTSEL_TOUCH)"
            );
        }
        sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn run(
    elf: PathBuf,
    no_monitor: bool,
    family: Option<u32>,
    dev: &DeviceArgs,
    log: LogArgs,
) -> Result<()> {
    let data = std::fs::read(&elf).with_context(|| format!("can't read {}", elf.display()))?;

    let drive = match drive::find() {
        Some(d) => d,
        None => match find_running(dev.device()) {
            Some(port) => reboot_port(&port, dev)?,
            None => {
                bail!("RP2040/RP2350 BOOTSEL drive not found. Hold BOOTSEL and plug the board in.")
            }
        },
    };

    let parsed = uf2::parse(&data)?;
    let family = match family {
        Some(f) => f,
        None => parsed.family(Some(drive.rp2040))?,
    };
    let image = parsed.to_uf2(family)?;
    eprintln!(
        "Flashing {} KB ({}, family 0x{family:08x}) -> {}",
        // Each 512-byte UF2 block carries 256 bytes of flash.
        image.len() / 2 / 1024,
        drive.model,
        drive.root.display()
    );
    // The board reboots as soon as the last block is written.
    std::fs::write(drive.root.join("unprobe.uf2"), &image)
        .context("copy to the BOOTSEL drive failed")?;
    eprintln!("Flash complete.");

    // Wait until the drive goes away (the board is rebooting); otherwise the monitor
    // would mistake the old drive for a new BOOTSEL.
    let start = Instant::now();
    while drive::find().is_some() && start.elapsed() < Duration::from_secs(5) {
        sleep(Duration::from_millis(100));
    }

    if no_monitor {
        return Ok(());
    }
    eprintln!("Waiting for USB serial log...");
    let mut out = log.output(Some(elf))?;
    if !serial::monitor(dev.device(), dev.timeout(), &mut out)? {
        eprintln!("No serial port appeared (release build, or a firmware without rp-unprobe).");
    }
    Ok(())
}

fn main() -> Result<()> {
    // The keyboard shortcuts may have put the terminal in raw mode: put it back on every
    // way out (an error is returned below, a panic goes through the hook).
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        keys::restore();
        default_hook(info);
    }));
    let result = run_command(Cli::parse().cmd);
    keys::restore();
    result
}

fn run_command(cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Run {
            elf,
            no_monitor,
            family,
            dev,
            log,
            ..
        } => run(elf, no_monitor, family, &dev, log),
        Cmd::Monitor { dev, log, elf } => {
            eprintln!("Waiting for USB serial log...");
            let mut out = log.output(elf)?;
            serial::monitor(dev.device(), Duration::MAX, &mut out)?;
            Ok(())
        }
        Cmd::Reset {
            no_monitor,
            dev,
            log,
            elf,
        } => {
            // Opened before the reset, so that a bad --log-file path fails before the board
            // is touched (not opened at all with --no-monitor: there is no log to write).
            let out = if no_monitor {
                None
            } else {
                Some(log.output(elf)?)
            };
            reset(&dev)?;
            if let Some(mut out) = out {
                serial::monitor(dev.device(), dev.timeout(), &mut out)?;
            }
            Ok(())
        }
        Cmd::Reboot { dev } => {
            let d = reboot(&dev)?;
            eprintln!("BOOTSEL drive: {}", d.root.display());
            Ok(())
        }
        Cmd::Uf2 { elf, out, family } => {
            let data =
                std::fs::read(&elf).with_context(|| format!("can't read {}", elf.display()))?;
            let image = uf2::parse(&data)?;
            let family = match family {
                Some(f) => f,
                None => image.family(None)?,
            };
            let out = out.unwrap_or_else(|| elf.with_extension("uf2"));
            std::fs::write(&out, image.to_uf2(family)?)
                .with_context(|| format!("can't write {}", out.display()))?;
            eprintln!("{} (family 0x{family:08x})", out.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn hex_with_and_without_prefix() {
        assert_eq!(parse_hex16("c0de"), Ok(0xc0de));
        assert_eq!(parse_hex16("0xCAFE"), Ok(0xcafe));
        assert_eq!(parse_hex16("0Xcafe"), Ok(0xcafe));
        assert_eq!(parse_hex32("0xe48bff59"), Ok(uf2::RP2350_ARM_S));
        assert!(parse_hex16("10000").is_err());
        assert!(parse_hex16("xyz").is_err());
        assert!(parse_hex16("").is_err());
    }

    #[test]
    fn device_defaults_match_default_device() {
        let cli = Cli::try_parse_from(["unprobe", "reboot"]).unwrap();
        let Cmd::Reboot { dev } = cli.cmd else {
            panic!("not reboot");
        };
        assert_eq!(dev.device(), DEFAULT_DEVICE);
    }

    #[test]
    fn run_accepts_cargo_runner_arguments() {
        // cargo runs `unprobe run <elf> <args after -->`.
        let cli = Cli::try_parse_from(["unprobe", "run", "app.elf", "--", "x", "--y"]).unwrap();
        let Cmd::Run {
            elf, _rest: rest, ..
        } = cli.cmd
        else {
            panic!("not run");
        };
        assert_eq!(elf, PathBuf::from("app.elf"));
        assert_eq!(rest, ["x", "--y"]);
    }

    #[test]
    fn timestamp_needs_equals_and_checks_the_format() {
        let parse = |args: &[&str]| {
            let cli = Cli::try_parse_from(args)?;
            let Cmd::Monitor { log, .. } = cli.cmd else {
                panic!("not monitor");
            };
            Ok::<_, clap::Error>(log.timestamp)
        };
        assert_eq!(parse(&["unprobe", "monitor"]).unwrap(), None);
        assert_eq!(
            parse(&["unprobe", "monitor", "--timestamp"])
                .unwrap()
                .as_deref(),
            Some(output::DEFAULT_TIME_FORMAT)
        );
        assert_eq!(
            parse(&["unprobe", "monitor", "--timestamp=%H:%M"])
                .unwrap()
                .as_deref(),
            Some("%H:%M")
        );
        assert!(parse(&["unprobe", "monitor", "--timestamp=%Q"]).is_err());
    }

    #[test]
    fn log_per_run_needs_log_file() {
        let parse = |args: &[&str]| {
            let cli = Cli::try_parse_from(args)?;
            let Cmd::Monitor { log, .. } = cli.cmd else {
                panic!("not monitor");
            };
            Ok::<_, clap::Error>(log.log_per_run)
        };
        let base = ["unprobe", "monitor", "--log-file", "night.log"];
        assert_eq!(parse(&base).unwrap(), None);
        assert_eq!(
            parse(&[&base[..], &["--log-per-run"]].concat())
                .unwrap()
                .as_deref(),
            Some(output::DEFAULT_FILE_TIME_FORMAT)
        );
        assert_eq!(
            parse(&[&base[..], &["--log-per-run=%H%M"]].concat())
                .unwrap()
                .as_deref(),
            Some("%H%M")
        );
        assert!(parse(&["unprobe", "monitor", "--log-per-run"]).is_err());
    }
}
