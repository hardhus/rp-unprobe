# rp-unprobe

**Probe-less development for RP2040 / RP2350 with [Embassy](https://embassy.dev).**

No debug probe? `rp-unprobe` turns the board's own USB port into one, in debug builds only:

- **Logs over USB serial**: `info!`, `warn!`, `error!`, `debug!`, `trace!`, plain or with time since boot and source location, or in your own format.
- **Panic capture**: the message survives a reset and is shown on the next boot; the firmware then halts, like stopping at a breakpoint.
- **HardFault and stack overflow capture**: bad pointers, invalid instructions and (on the RP2350) stack overflows are reported the same way, with the source line, instead of a silent hang or memory corruption. What [flip-link](https://github.com/knurling-rs/flip-link) and a probe would give you.
- **Stack usage**: how deep the stack has been so far, before it overflows.
- **No BOOTSEL button**: `cargo run` reboots the running firmware into BOOTSEL, flashes it and streams the log into your terminal.

In **release** builds all of it is gone: no USB stack, no logger, no format strings, no fault handler. The release binary is byte-for-byte the same as one built with `panic-halt` and no logging (without LTO, as long as your code uses its crates in the same order; see [Size cost](#size-cost)). Firmware that has to run optimized can keep it with the [`force-enable`](#release-builds-with-unprobe) feature.

**C and C++ with the Pico SDK:** the same thing, with the same CLI (no Rust needed): see [`c-port/`](c-port/README.md). Bare metal and FreeRTOS.

```text
$ cargo run
Running firmware found (COM5), rebooting into BOOTSEL...
Flashing 298 KB (Raspberry Pi RP2350, family 0xe48bff59) -> E:\
Flash complete.
Waiting for USB serial log...
Connected: COM5 (Ctrl+C to quit)
[INFO] System started, initializing CYW43...
[INFO] LED ON
[INFO] LED OFF
--- device disconnected, waiting... ---
Connected: COM5 (Ctrl+C to quit)
[HARDFAULT] stack overflow on core 0 at PC=0x10004f34 LR=0x10004f57 [CFSR=0x00100000 HFSR=0x40000000]
  └─ PC app::parse @ src/main.rs:28
  └─ LR app::parse @ src/main.rs:31 (return address, can be stale)
[unprobe] firmware halted after HardFault; `cargo run` to reflash, or replug to restart
```

The repository has two crates and the C library, always released with the same version:

| | What it is |
|---|---|
| [`rp-unprobe`](https://crates.io/crates/rp-unprobe) (lib name `unprobe`) | `no_std` library for the firmware (Rust, Embassy) |
| [`unprobe-cli`](https://crates.io/crates/unprobe-cli) (command `unprobe`) | host tool: cargo runner, flasher, log monitor |
| [`c-port/`](c-port/README.md) | the library for C and C++ with the Pico SDK (CMake) |
| [`examples/`](examples/README.md) | the same blinky in Rust, C, C++ (and with FreeRTOS), for the Pico W and Pico 2 W |

## Quick start

**1. Install the CLI**

```sh
cargo install unprobe-cli
```

Or take the prebuilt one for Windows, Linux or macOS from the [GitHub releases](https://github.com/hardhus/rp-unprobe/releases) and put it in your `PATH`.

**2. Add the library** (`Cargo.toml` of your firmware)

```toml
[dependencies]
rp-unprobe = "0.3"
```

`rp-unprobe` provides the panic handler and the HardFault handler, so remove `panic-halt` / `panic-probe` (or see [Cargo features](#cargo-features)).

**3. Start it in `main`**

```rust
use unprobe::info;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    unprobe::init!(spawner, p.USB);

    info!("hello from {}", "unprobe");
}
```

**4. Use the CLI as the cargo runner** (`.cargo/config.toml`)

```toml
[target.'cfg(all(target_arch = "arm", target_os = "none"))']
runner = "unprobe run"
```

**5. Run.** The first time, hold BOOTSEL while plugging in the board. After that, the button isn't needed:

```sh
cargo run            # debug: flash + live log
cargo run --release  # release: flash only, nothing of unprobe in the binary
```

## Debug vs. release

| | Debug (`cargo run`) | Release (`cargo run --release`) |
|---|---|---|
| Log macros | sent over USB serial | removed at compile time |
| USB | CDC-ACM serial port | not touched (`p.USB` is just consumed) |
| Panic | message saved, reset, shown on the next boot, then the firmware **halts** | **halts** (same code as `panic-halt`) |
| HardFault, stack overflow | saved, reset, shown on the next boot with the source line, then the firmware **halts** | cortex-m-rt's default handler (halts) |
| Next `cargo run` | no button needed | needs the BOOTSEL button (there is no USB to talk to) |
| Size cost | the USB stack, the formatting, the handlers ([details](#size-cost)) | **0** |

Debug and release are told apart by `debug_assertions`, the same switch `cargo build` / `cargo build --release` flips.

### Release builds with unprobe

If the firmware has to run optimized (timing, size), keep unprobe in the release build with the `force-enable` feature:

```sh
cargo run --release --features rp-unprobe/force-enable
```

Everything then works as in debug. Add debug info to the release profile, so crash reports get source lines; it stays in the ELF on your computer and doesn't change the flashed image:

```toml
[profile.release]
debug = "line-tables-only"
```

Without the feature, a release build is unchanged: byte-for-byte the same as without unprobe (see [Size cost](#size-cost) for the one case where the bytes can move).

### Size cost

`just sizes` builds a small app (`hwtest/rust/src/bin/size.rs`: settings at start, a loop that logs a counter, the stack usage) without `rp-unprobe`, with each feature, and with `force-enable`, and measures what `rp-unprobe` adds to flash and RAM. Everything it adds is counted, including the USB stack and `core::fmt`; an app that already uses those pays less. It is measured with cargo's default profiles, what a project without a `[profile]` section gets: with `opt-level = "z"` and LTO (as in `examples/rust`) debug is several times smaller.

The first row is the app without `rp-unprobe`, in bytes; the others are what `rp-unprobe` adds to it (the features add up from top to bottom, see [Cargo features](#cargo-features)). In release it adds nothing: the test fails unless every release build is byte-for-byte the same as without it, with cargo's default release profile and with LTO. Only `force-enable` keeps it in release, on purpose.

One thing to know when you compare release binaries yourself: without LTO, the order in which your code first uses its crates decides where the linker puts their code. Moving a `use` line can change the binary, with or without unprobe, and so can adding `use unprobe::...` above other crates: the same code and the same size, only placed in another order. The size app uses its crates in the same order in every variant (see `hwtest/rust/src/bin/size.rs`), and then the bytes are the same. With LTO (`lto = true`) the order doesn't matter: byte-for-byte the same in any case. `just sizes --readme` measures again and writes these tables.

<!-- sizes -->
**Pico 2 W (RP2350), Rust**: cargo's default profiles: `cargo build` (opt-level 0) and `cargo build --release` (opt-level 3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 46204 | 372 | 11796 | 376 |
| logger only | +106940 | +4824 | +0 | +0 |
| + panic handler | +112796 | +5100 | +0 | +0 |
| + HardFault handler | +117672 | +5136 | +0 | +0 |
| all (default features) | +117752 | +5136 | +0 | +0 |
| all + force-enable | – | – | +36144 | +5136 |

**Pico W (RP2040), Rust**: cargo's default profiles: `cargo build` (opt-level 0) and `cargo build --release` (opt-level 3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 43760 | 372 | 11996 | 380 |
| logger only | +99124 | +4824 | +0 | +0 |
| + panic handler | +105008 | +5100 | +0 | +0 |
| + HardFault handler | +109536 | +5144 | +0 | +0 |
| all (default features) | +109592 | +5152 | +0 | +0 |
| all + force-enable | – | – | +33524 | +5144 |
<!-- /sizes -->

The RAM includes the 2 KB log buffer: `UNPROBE_BUFFER_SIZE` (see [Log buffer size](#log-buffer-size)) makes it smaller, e.g. `512` saves 1.5 KB. The stack measurement takes no memory: it uses the free stack (`measure_stack: false` turns it off). On the RP2040 the panic handler costs the most: it formats the panic messages, which keeps the messages and the formatting code of every panic in the program (`panic-halt` lets them be removed).

## The CLI

```text
unprobe run <ELF>   flash and show the log (the cargo runner)
                    --no-monitor  just flash
                    --family HEX  override the UF2 family ID
unprobe monitor     only show the log; reconnects after resets
                    --elf PATH    to show source lines in a HardFault report
unprobe reset       reset the running firmware (a fresh start, no unplugging) and show the log
                    --elf PATH    as for monitor; --no-monitor to just reset
unprobe reboot      reboot a running debug firmware into BOOTSEL
unprobe uf2 <ELF>   convert to UF2 only
```

`run`, `monitor`, `reset` and `reboot` also take `--vid`, `--pid` (default `c0de:cafe`) and `--timeout` (seconds, default 10). When nothing with the given VID/PID runs but a firmware with the default `c0de:cafe` does (say, the board still has another project on it), `run` and `reboot` take that one.

While the log is shown in a terminal: **Ctrl+R** resets the board, **Ctrl+C** quits.

`run`, `monitor` and `reset` take `--log-file PATH` to also write the log to a file, e.g. for a test that runs overnight. The file gets everything shown: `--timestamp`'s times, the source locations of crash reports, and when the board disconnected and came back. It is written line by line, so it is complete whenever the run ends.

The file is appended to, never overwritten: each run starts with a `--- unprobe started 2026-11-20 03:12:45 ---` line, so starting again doesn't lose the night's log. For a separate file per run, add `--log-per-run`: `--log-file night.log --log-per-run` writes to `20261120-031245-night.log` (the start time in front, so the files sort by time; `--log-per-run=FORMAT` changes it, strftime syntax). In a cargo runner:

```toml
runner = "unprobe run --log-file night.log --log-per-run"
```

In a crash report, a line in library code (the standard library, a dependency, the Pico SDK) also shows where your code called it. Rust's libraries are found by their cargo paths. For other libraries, `--lib-dir DIR` (repeatable) says that the source files under `DIR` are library code; the CMake integration passes the Pico SDK and FreeRTOS this way.

`run`, `monitor` and `reset` take `--timestamp` to put the computer's local time in front of every line, optionally with a [strftime](https://docs.rs/chrono/latest/chrono/format/strftime/index.html) format:

```text
unprobe run --timestamp                         14:32:05.123 [INFO] LED ON
unprobe run --timestamp="%Y-%m-%d %H:%M:%S"     2026-10-30 14:32:05 [INFO] LED ON
```

To always have it, put it in the runner: `runner = "unprobe run --timestamp"`. This is the time a line *arrived*: lines logged before the terminal connected all arrive at once. For the time on the board, use [`Format::Detailed`](#log-format) or `unprobe::uptime()`.

- **Ctrl+C** stops the monitor with exit code 0, so cargo doesn't print an error.
- **HardFault reports** get the source location of the `PC`/`LR` addresses from the ELF's debug info (Rust, C and C++). When the fault is inside library code (often inlined), the line in your own code is shown too.
- Flashing is a plain file copy to the BOOTSEL drive, so it needs no admin rights, drivers or libusb.
- The UF2 family ID comes from the board's `INFO_UF2.TXT` and the ELF: RP2040, RP2350 Arm or RP2350 RISC-V. For `unprobe uf2`, from the ELF alone.
- **Wrong board:** the Pico W and the Pico 2 W look alike. If the ELF was built for the other chip (it says which core it targets), `unprobe run` stops before flashing and tells you, instead of writing a firmware that can't start. `--family` skips this check.
- BOOTSEL drives are looked up in drive letters on Windows, `/media/$USER`, `/run/media/$USER` and `/media` on Linux, and `/Volumes` on macOS.

## Configuration

```rust
unprobe::init!(spawner, p.USB, unprobe::Config {
    product: "My Board",              // shown by the OS
    level: unprobe::log::LevelFilter::Info, // default: Trace
    format: unprobe::Format::Detailed, // default: Plain
    ..unprobe::Config::new()
});
```

`Config` also has `vid`, `pid`, `manufacturer` and `measure_stack`. If you change the VID/PID, pass them to the CLI too: `runner = "unprobe run --vid 1234 --pid 5678"`.

### Log format

| `Format` | Looks like |
|---|---|
| `Plain` (default) | `[INFO] LED ON` |
| `Detailed` | `1.234567 INFO  LED ON`<br>`└─ blinky @ src/main.rs:23` |
| `Custom(fn)` | whatever your function writes |

```rust
fn my_format(w: &mut dyn core::fmt::Write, r: &unprobe::log::Record<'_>) -> core::fmt::Result {
    write!(w, "{} ms {} {}", unprobe::uptime().as_millis(), r.level(), r.args())
}

unprobe::init!(spawner, p.USB, unprobe::Config {
    format: unprobe::Format::Custom(my_format),
    ..unprobe::Config::new()
});
```

`unprobe::log` is the `log` crate, so you don't need it in your own `Cargo.toml`. The `Record` gives you the level, the message (`args()`), `module_path()`, `file()` and `line()`. A format can write several lines; separate them with `\r\n`. Like everything else, the format function is not in a release build.

`unprobe::uptime()` is the time since boot from the chip's 1 MHz timer (it doesn't need embassy-time's driver). It prints as seconds (`12.345678`) and has `as_micros()` / `as_millis()`.

### Log buffer size

Lines wait in one byte buffer until USB sends them. A line takes only its own length, so short lines leave room for many. The default is 2048 bytes; set it in your `.cargo/config.toml`:

```toml
[env]
UNPROBE_BUFFER_SIZE = "512"   # less RAM; or bigger if you log a lot at once
```

Cargo rebuilds the library when the value changes. In release there is no buffer at all.

### Sharing USB with your own device

If the firmware already uses USB (HID, MIDI, ...), add the log port to your own builder instead of `init!`. The board then shows up as a composite device:

```rust
let mut builder = embassy_usb::Builder::new(driver, config, ...);
unprobe::attach!(spawner, &mut builder);   // first, before your own classes
// ... add your own classes ...
spawner.spawn(usb_task(builder.build())).unwrap();
unprobe::halt_if_panicked!();
```

The driver, the `USBCTRL_IRQ` binding, the VID/PID and `UsbDevice::run` stay yours. In release, nothing is added to your device.

Call `attach!` before adding your own classes. If your device has serial ports of its own, they share the VID/PID with the log port; the CLI picks the log port by its lowest USB interface number.

## Crashes: panic, HardFault, stack overflow

All three end the same way in debug: the details are saved in RAM that survives a reset, the chip resets, `init!` shows the report over USB and the firmware halts there.

- **HardFault** covers bus faults (a bad pointer), undefined instructions, a bad function pointer, unaligned access and the like. The report names the cause, the core, the faulting address if there is one, and `PC`/`LR`. The CLI turns those into source lines.
- **Stack overflow (RP2350).** `init!` sets the Cortex-M33's stack limit register (MSPLIM) just above the end of your statics, keeping 1 KB below it for the fault handler. Instead of silently overwriting your statics (the usual way an overflow shows up without flip-link), the CPU faults right away and you get `[HARDFAULT] stack overflow`. Use it instead of flip-link: no extra linker step, and you see the message without a probe.
- **Location unknown.** If the stack is so full that the CPU can't even save where it was, the report says `location unknown: no room on the stack to save it`. It's still reported as a stack overflow; `stack_usage()` helps you find which part grows.
- **`LR`** is the return address: usually the caller, but in a function that hasn't called anything yet it can be left over from an earlier call. The CLI marks it as such.
- **Core 1.** A panic or HardFault on core 1 is reported the same way (a HardFault says `on core 1`) and resets the whole chip, not just core 1. A stack overflow on core 1 is caught by embassy-rp's stack guard and reported as `[HARDFAULT] stack overflow on core 1`, on both chips. On the RP2040 the guard is an MPU region: if the overflow happens while the CPU saves where the fault was, core 1 locks up instead, which can't be reported. See [Two cores](#two-cores).

### Stack usage

```rust
info!("stack: {}", unprobe::stack_usage().unwrap()); // stack: 3120 of 513640 bytes
```

At start, `init!` fills the unused stack with a pattern. `stack_usage()` returns how deep the stack has been at any point since then (the deepest point, not the current depth). It takes about a millisecond, since it scans the unused part. It's `None` in release, with `measure_stack: false`, or with a stack layout it doesn't recognize.

### Two cores

Call `init!` (or `attach!`) once, on the core that runs USB, usually core 0. Logging then works from both cores, and lines logged on core 1 are marked:

```text
[INFO] [core 1] sensor ready
```

Start core 1 with `unprobe::spawn_core1` instead of `embassy_rp::multicore::spawn_core1` (same arguments) to also measure its stack:

```rust
static mut CORE1_STACK: Stack<4096> = Stack::new();
unprobe::spawn_core1(p.CORE1, unsafe { &mut *addr_of_mut!(CORE1_STACK) }, move || {
    // runs on core 1
});
info!("core 1 stack: {}", unprobe::stack_usage_core1().unwrap());
```

Lines logged by both cores at the very same moment don't wait for each other: one of them is dropped and counted (`[unprobe] 1 messages dropped`). `unprobe::core_id()` tells which core runs, e.g. for a `Format::Custom`.

## Cargo features

All features are on by default.

| Feature | What it does |
|---|---|
| `panic-handler` | Provides `#[panic_handler]`. Turn it off to use your own (`panic-halt`, `panic-probe`, ...). |
| `hardfault-handler` | Provides the `HardFault` handler and, on the RP2350, the stack limit. Turn it off to use your own `#[exception] fn HardFault`. |
| `bootsel-touch` | Opening the port at 1200 baud reboots into BOOTSEL, at 2400 baud resets the board. This is what makes `cargo run` work without the button (and `unprobe reset`). |
| `force-enable` | Off by default. Keeps unprobe in release builds too, see [Release builds with unprobe](#release-builds-with-unprobe). |

Logger only:

```toml
rp-unprobe = { version = "0.3", default-features = false }
panic-halt = "1"
```

## Good to know

- **Crash before `init!`.** The message can't be shown without USB, and a reset could crash again in a loop. So the board goes straight to BOOTSEL, and the CLI says so. The same happens for a crash while a previous report is being shown. The board never gets stuck in a reset loop.
- **Halting after a crash.** In debug, the application does not run again after a panic or HardFault, so motors, relays and the like are not restarted behind your back. `cargo run` reflashes it; unplugging the board starts it normally again.
- **Nothing is written to flash.** Reports are kept in RAM only, so crashes can't wear out or damage the flash.
- **GPIOs after a crash.** Debug resets the chip, so pins go back to their reset state. Release halts in place, so pins keep their last state, as with `panic-halt`.
- **Lines before a reset are kept.** The log buffer survives every reset that keeps the power on: a panic or HardFault, a watchdog, `unprobe reset`, your own reset. The lines still waiting in it (the last ones before the reset, or all of them if no terminal was connected yet) are shown on the next boot: before the crash report, or followed by `[unprobe] the lines above were logged before a reset`. Only a power loss clears them, and flashing (the reboot into BOOTSEL) starts the new firmware with an empty log. If logging is faster than USB and the buffer fills up, lines are dropped and a `[unprobe] N messages dropped` line marks where. A line longer than the whole buffer is cut and ends with `...`.
- **Logs wait for the terminal.** Nothing is sent until a terminal opens the port, so early messages are not lost (as many as fit in the buffer).
- **Logging doesn't block interrupts.** A line is formatted with interrupts enabled; only reserving buffer space and committing the line happen in short critical sections. If an interrupt (or the other core) logs while a line is being formatted, its line is dropped and counted instead of waiting.
- **A heap at `cortex_m_rt::heap_start()`** lives in the RAM the stack measurement paints at start. Set `measure_stack: false` if you use one. A heap in a `static` array (the usual way with `embedded-alloc`) is fine.
- **flip-link, or your own stack layout.** If the stack isn't where cortex-m-rt normally puts it, or something already set the stack limit, `init!` leaves the stack alone: no limit, no measurement.
- **Use `unprobe::info!`, not `log::info!`.** Calling the `log` macros directly also works in debug. In release, though, the call stays in the binary unless your app enables `log`'s `release_max_level_off` feature. This crate doesn't enable it for you, because that would affect every crate in your build.
- **Another logger.** `unprobe` installs itself as the `log` logger. If something else already did, `init!` doesn't panic; it prints a notice over USB, and log output goes to the other logger.
- **One program per port.** On Windows only one program can open the serial port at a time. Close `unprobe monitor` or any other serial monitor before `cargo run`; the CLI tells you when the port is busy.
- **Windows opens Explorer** every time the board enters BOOTSEL, because it shows up as a USB drive. To stop this, go to Settings → Bluetooth & devices → AutoPlay → Removable drive → "Take no action".
- **1200 and 2400 baud.** Any program that opens the port at 1200 baud reboots the board into BOOTSEL, and at 2400 baud resets it. Turn off `bootsel-touch` if that's a problem.
- **VID/PID `c0de:cafe`** is a test ID that the Embassy examples also use. If another device with the same ID is plugged in, give your firmware its own ID with `Config`.
- **Interrupt.** `init!` binds `USBCTRL_IRQ` itself; use `attach!` if you need USB for something else.
- **Chips.** The stack limit needs the RP2350's Cortex-M33; the RP2040 (Cortex-M0+) has none, so there a stack overflow is not caught (other HardFaults are). It usually ends with the CPU locked up while the USB port is still listed. The board then never answers: the CLI says so after 3 seconds, and it (or any serial monitor) can't finish until the board is unplugged, not even with Ctrl+C. Unplug the board, and plug it in with BOOTSEL held to flash again. On RISC-V there is no HardFault handler.
- **Versions.** Built for `embassy-rp` 0.10, `embassy-executor` 0.9 and `embassy-usb` 0.6. The chip feature of `embassy-rp` (`rp235xa`, `rp2040`, ...) is chosen by your application. On the RP2040, enable `portable-atomic`'s `critical-section` feature in your app (as for most Embassy RP2040 apps).
- **Tested hardware:** Raspberry Pi Pico 2 W (RP2350, Arm) and Pico W (RP2040), on Windows. RISC-V, Linux and macOS are supported by design but not tested yet. Reports are welcome.

## How it works

- **Logging:** a `log` logger formats each line straight into a byte ring buffer. A task sends it over USB CDC-ACM in 64-byte packets once the terminal has opened the port (DTR).
- **Panic:** the handler writes the message, with a checksum, into a `.uninit` RAM section that cortex-m-rt doesn't clear, then does a soft reset. SRAM survives the reset. `init!` finds the record, sends it and halts.
- **HardFault:** a small assembly entry first lifts the stack limit, so the handler can run on the 1 KB reserve even when the stack is full. The handler copies the fault registers and the stacked `PC`/`LR` (only from addresses known to be RAM) into `.uninit` and resets; the message is formatted on the next boot. Core 1 resets the chip through the boot ROM, since its own reset request only resets that core.
- **BOOTSEL:** when the host sets the line coding to 1200 baud, the firmware calls the boot ROM's `reset_to_usb_boot`; at 2400 baud it resets.
- **Release:** every macro expands to nothing, or to `if false { format_args!(..) }`, which still type-checks the arguments. The modules behind `cfg(debug_assertions)` (or the `force-enable` feature) aren't compiled at all.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
