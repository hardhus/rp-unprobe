# Examples

The same blinky in each language, for the **Pico 2 W** (RP2350) and the **Pico W** (RP2040): it blinks the LED, logs, prints the stack usage, and crashes on request so you can see the reports.

| Example | What it shows |
|---|---|
| [`rust/`](rust) | Embassy, `unprobe::init!` |
| [`c/`](c) | C, `unprobe_info()` and `printf` |
| [`cpp/`](cpp) | C++, `unprobe::info("{}", x)`, your own types with `{}`, the detailed format |
| [`c-attach/`](c-attach) | your own USB device (two serial ports) with the log port added: `ATTACH` |
| [`freertos/`](freertos) | FreeRTOS tasks: logging, panics, a task stack overflow caught by PSPLIM |

The first time, hold BOOTSEL while plugging in the board. After that, the button isn't needed.

## Rust

```sh
cd rust
cargo run          # Pico 2 W
cargo run-w        # Pico W
cargo run --release --features rp-unprobe/force-enable   # optimized, unprobe kept
CRASH=2 cargo run  # a crash: 1 panic, 2 bad function pointer, 3 stack overflow, 4 unwrap on None
```

Needs `cargo install unprobe-cli` and the targets: `rustup target add thumbv8m.main-none-eabihf thumbv6m-none-eabi`.

## C, C++, attach, FreeRTOS

```sh
cd c                                            # or cpp, c-attach, freertos
cmake --preset pico2_w                          # or pico_w, pico2, pico
cmake --build --preset pico2_w --target run     # flash and show the log
cmake --preset pico2_w -DCRASH=4                # a crash (see main.c), then build and run again
cmake --preset pico2_w-release                  # Release: nothing of unprobe in the binary
```

Each preset builds in `build/<preset>`. They need the Arm GCC toolchain (`arm-none-eabi-gcc`), CMake 3.23+ and Ninja (no picotool: the presets set `PICO_NO_PICOTOOL`, `unprobe run` flashes). The Pico SDK comes from `PICO_SDK_PATH`, or is downloaded (2.3.1) the first time; FreeRTOS from `FREERTOS_KERNEL_PATH`, or is downloaded. The `unprobe` CLI is taken from your `PATH`, or downloaded from the GitHub release.

`CRASH` values: C 1 `unprobe_panic`, 2 the SDK's `panic()`, 3 `assert`, 4 bad function pointer, 5 stack overflow, 6 `abort()`, 7 `exit()`, 8 undefined instruction; C++ 1 `unprobe::panic`, 2 `std::terminate`, 3 bad function pointer, 4 stack overflow; FreeRTOS 1 task stack overflow, 2 `configASSERT`, 3 `unprobe_panic` in a task.
