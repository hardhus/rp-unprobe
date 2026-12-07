# Hardware tests

rp-unprobe tested on a real board, without a debug probe and without anyone at the
keyboard: plug in the board, run one command, wait.

```sh
just verify pico2_w                  # everything: `just check`, then the tests on the board
just hw-test pico2_w                 # Rust, C and C++ (or: cargo xtask hw-test pico2_w)
just hw-test pico_w
just hw-test pico2_w rust            # one language
just hw-test pico2_w c cpp panic     # these languages, only this scenario
just hw-test pico2_w --no-sizes      # skip the size tables
just sizes                           # only the sizes, no board needed
just sizes --readme                  # and write them into the READMEs
```

Run `just verify` for both boards before every release. It needs the Rust targets
(`rustup target add thumbv8m.main-none-eabihf thumbv6m-none-eabi`) and, for C and C++, what
`just check c` needs (Pico SDK, arm-none-eabi-gcc, cmake, ninja, a C++ compiler for the
computer). The first flash needs the board in BOOTSEL (hold the button while plugging it
in); after that every scenario, crashes included, gets the board back by itself.

The same scenarios run in all three languages: `hwtest/rust` (the Rust library) and
`hwtest/c` (the C library, through its C API in `main.c` and its C++ API in `main.cpp`).
Some only exist in one of them (the C library's `printf`, `assert`, ...; Rust's unoptimized
build).

## What it does

1. **Sizes.** `hwtest/rust/src/bin/size.rs` (and `hwtest/c/size.c`, `size.cpp`) is a small
   program that does what a typical one does: settings at start, logging, the stack usage.
   It is built without rp-unprobe, with each feature, and with `force-enable`, in the usual
   debug and release builds (Rust: cargo's default profiles; C/C++: the SDK's Debug and
   Release), and the table shows what rp-unprobe adds to flash and RAM. In release every
   variant must be byte-for-byte the same as the one without rp-unprobe (Rust: with cargo's
   default release profile and with LTO); if not, the test fails. `just sizes --readme` writes the tables into README.md and c-port/README.md.
2. **Scenarios.** `hwtest/rust/src/main.rs` is one firmware with every scenario. For each,
   the xtask patches the scenario's name into a copy of the ELF, flashes it with the
   workspace's own `unprobe` CLI (so the CLI is tested too) and checks the log for the
   expected lines, in order (see `SCENARIOS` in `xtask/src/main.rs`).
3. **Report.** The results, the time a log line takes (`bench`) and the sizes go to
   `target/hwtest/<board>/report.md`.

| Scenario | Checks |
|---|---|
| `log` | every level, in order |
| `log_file` | `--log-file`: the file has the log, the start line and the connect note |
| `level_filter` | the level set at start (`Info`): debug and trace never show up |
| `format_detailed` | `Format::Detailed`: time, level, `└─ module @ file:line` |
| `format_custom` | your own format function (C: `unprobe_set_format`, C++: a lambda) |
| `printf` | C/C++: `printf` goes to the log |
| `buffer_full` | a line longer than the buffer is cut with `...`; a flood that doesn't fit: every line is either shown or counted in `[unprobe] N messages dropped` |
| `bench` | the time one log line takes (in the report) |
| `panic` | `[PANIC] message at file:line` on the next boot; the firmware stays halted |
| `hardfault` | `[HARDFAULT]` report, with the CLI's source line for `LR`; stays halted |
| `stack_overflow` | `[HARDFAULT] stack overflow on core 0`, in `recurse`, or `location unknown` when the stack was too full to save it (RP2350 only) |
| `crash_full_buffer` | a panic with the log buffer full: the report still comes, after the buffered lines |
| `sdk_panic` | C/C++: the SDK's `panic()`, with the source line of the call |
| `assert` | C/C++: `assert()`, with the expression and file:line |
| `abort` | C/C++: `abort()`, with the source line of the call |
| `terminate` | C++: `std::terminate()` |
| `exit` | C/C++: `exit(3)` |
| `stack_usage` | `stack_usage()`: `used of size bytes`, with 0 < used <= size |
| `core1_log` | lines from core 1 are marked `[core 1]`; `stack_usage_core1()` as above |
| `core1_panic` | a panic on core 1 resets the whole chip and is reported |
| `core1_hardfault` | `[HARDFAULT] ... on core 1`, with the source line |
| `core1_stack_overflow` | `stack overflow on core 1`, in `recurse` or `location unknown` |
| `last_words` | a line logged right before a panic (while connected) comes back before the report |
| `last_words_hardfault` | the same with a HardFault |
| `watchdog` | after a watchdog reset the unsent line comes back, with `logged before a reset` |
| `panic_before_init` | a panic before `init!` reboots into BOOTSEL (no reset loop) |
| `reset` | `unprobe reset` restarts the firmware (a fresh boot) |
| `cli` | `run --no-monitor`, `monitor --elf --timestamp --log-file --log-per-run` (a time on every line, a file per run), `reboot` (once, in Rust) |
| `wrong_chip` | the other chip's ELF is refused and the board stays in BOOTSEL (once, in Rust) |
| `release` | a release build has no USB at all |
| `force_enable` | a release build with `force-enable` logs |
| `forced_panic`, `forced_hardfault` | crash reports in an optimized `force-enable` build |
| `o0_panic`, `o0_hardfault`, `o0_stack_overflow`, `o0_stack_usage` | Rust: the same in an unoptimized build (cargo's default debug profile): the handlers work, and fit, there too |

## Still by hand

These need a person; check them before a release too:

- **Ctrl+R** in `unprobe monitor` (in a terminal) resets the board and the log starts again.
- **Ctrl+C** with a line without a line ending yet: it still ends up in the `--log-file`.
- **`attach!`** (sharing USB with your own device): run `examples/rust` with your own
  classes, or the C example `examples/c-attach`.
- **A power loss** clears the kept log: unplug and plug in, the log starts empty.
