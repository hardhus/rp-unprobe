# rp-unprobe for C and C++ (Pico SDK)

**Probe-less development for RP2040 / RP2350 with the [Pico SDK](https://github.com/raspberrypi/pico-sdk).** The same as the Rust crate, with the same `unprobe` CLI: no Rust needed.

The board's own USB port becomes the debug probe, in Debug builds:

- **Logs over USB serial**: `unprobe_info("x = %d", x)`, or `unprobe::info("x = {}", x)` in C++, and plain `printf`. Lines wait until a terminal opens the port, so nothing printed at boot is lost; the buffer even survives a reset (a crash, a watchdog, `unprobe reset`; anything but a power loss), so the last lines before it are shown on the next boot.
- **Panic capture**: `panic()`, `assert()`, `abort()` (and C++ `std::terminate`), `unprobe_panic()` and returning from `main()` are saved, the chip resets, and the message is shown on the next boot. The firmware then halts, like stopping at a breakpoint.
- **HardFault and stack overflow capture**, with the source line. On the RP2350 a stack overflow is caught by the stack limit register, also in FreeRTOS tasks.
- **No BOOTSEL button**: `cmake --build build --target run` reboots the running firmware into BOOTSEL, flashes it and streams the log.

Nothing to initialize: unprobe starts itself before `main()`. In Release builds all of it is gone, and the binary is byte-for-byte the same as without unprobe.

```text
$ cmake --build --preset pico2_w --target run
Running firmware found (COM9), rebooting into BOOTSEL...
Flashing 275 KB (Raspberry Pi RP2350, family 0xe48bff59) -> E:\
Flash complete.
Waiting for USB serial log...
Connected: COM9 (Ctrl+R to reset, Ctrl+C to quit)
[INFO] hello from unprobe
[INFO] LED ON
[WARN] crashing on purpose (CRASH=5)
--- device disconnected, waiting... ---
Connected: COM10 (Ctrl+R to reset, Ctrl+C to quit)
[HARDFAULT] stack overflow on core 0 at PC=0x100001e6 LR=0x10000225 [CFSR=0x00100000 HFSR=0x40000000]
  └─ PC recurse @ main.c:36
  └─ LR recurse @ main.c:39 (return address, can be stale)
[unprobe] firmware halted after HardFault; flash again, or replug to restart
```

## Quick start

**1. Add it to your `CMakeLists.txt`**, after `pico_sdk_init()`:

```cmake
include(FetchContent)
FetchContent_Declare(unprobe
    GIT_REPOSITORY https://github.com/hardhus/rp-unprobe
    GIT_TAG v0.3.0
    SOURCE_SUBDIR c-port)
FetchContent_MakeAvailable(unprobe)

add_executable(app main.c)
target_link_libraries(app pico_stdlib)
unprobe_enable(app)
```

(Or `add_subdirectory(path/to/rp-unprobe/c-port unprobe)` with a copy or a git submodule.)

**2. Log**:

```c
#include "unprobe.h"

int main(void) {
    unprobe_info("hello from %s", "unprobe");
    printf("printf works too\n");
}
```

**3. Build Debug and run**. The first time, hold BOOTSEL while plugging in the board; after that, the button isn't needed:

```sh
cmake -B build -G Ninja -DPICO_BOARD=pico2_w -DCMAKE_BUILD_TYPE=Debug
cmake --build build --target run
```

The `unprobe` CLI comes by itself: CMake uses the one in your `PATH` (from `cargo install unprobe-cli`), or else downloads the prebuilt one for your computer from the matching [GitHub release](https://github.com/hardhus/rp-unprobe/releases).

The SDK builds **Release** when no build type is given, and unprobe is only on in Debug builds. Pass `-DCMAKE_BUILD_TYPE=Debug`, or use presets like the [examples](../examples/README.md) do (`cmake --preset pico2_w`).

## Debug vs. release

Like the Rust crate: on in **Debug**, gone in **Release**, **MinSizeRel** and **RelWithDebInfo**. Off means only the header is added: the macros are empty and nothing of unprobe is compiled or linked. Release binaries are byte-for-byte the same as without unprobe.

Firmware that has to run optimized keeps it with `FORCE_ENABLE`:

```cmake
unprobe_enable(app FORCE_ENABLE)        # or for every target: -DUNPROBE_FORCE_ENABLE=ON
```

unprobe then also adds `-g`, so crash reports get source lines: the debug info stays in the ELF on your computer and doesn't change the code or the flashed image. (C's `assert()` is still compiled out by `NDEBUG` in those builds.)

### Size cost

`just sizes` builds a small app (`hwtest/c/size.c`, `size.cpp`: settings at start, a loop that logs a counter, the stack usage) without unprobe, with each part, and with `FORCE_ENABLE`, and measures what unprobe adds to flash and RAM: TinyUSB, the formatting, the handlers; the RAM includes the 2 KB log buffer (`BUFFER_SIZE`). Debug and Release are the SDK's CMake build types (`-Og`, `-O3`).

The first row is the app without unprobe, in bytes; the others are what unprobe adds to it (from top to bottom: the logger with `NO_PANIC_HANDLER NO_HARDFAULT_HANDLER NO_BOOTSEL_TOUCH`, then one of those options fewer per row, see [`unprobe_enable` options](#unprobe_enable-options)). In Release it adds nothing: the test fails unless every Release build is byte-for-byte the same as without it. Only `FORCE_ENABLE` keeps it there, on purpose. `just sizes --readme` measures again and writes these tables.

<!-- sizes -->
**Pico 2 W (RP2350), C**: the Pico SDK's CMake build types: Debug (-Og) and Release (-O3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 13468 | 6252 | 5748 | 5248 |
| logger only | +18336 | +6740 | +0 | +0 |
| + panic handler | +19240 | +7016 | +0 | +0 |
| + HardFault handler | +20824 | +7056 | +0 | +0 |
| all (default features) | +20864 | +7056 | +0 | +0 |
| all + force-enable | – | – | +28096 | +8700 |

**Pico 2 W (RP2350), C++**: the Pico SDK's CMake build types: Debug (-Og) and Release (-O3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 13508 | 6252 | 5748 | 5248 |
| logger only | +20488 | +6744 | +0 | +0 |
| + panic handler | +21392 | +7020 | +0 | +0 |
| + HardFault handler | +22976 | +7060 | +0 | +0 |
| all (default features) | +23016 | +7060 | +0 | +0 |
| all + force-enable | – | – | +30800 | +8704 |

**Pico W (RP2040), C**: the Pico SDK's CMake build types: Debug (-Og) and Release (-O3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 14288 | 5696 | 6384 | 5556 |
| logger only | +19116 | +7424 | +0 | +0 |
| + panic handler | +19868 | +7700 | +0 | +0 |
| + HardFault handler | +21348 | +7736 | +0 | +0 |
| all (default features) | +21404 | +7736 | +0 | +0 |
| all + force-enable | – | – | +28888 | +8612 |

**Pico W (RP2040), C++**: the Pico SDK's CMake build types: Debug (-Og) and Release (-O3).

| | Debug flash | Debug RAM | Release flash | Release RAM |
|---|---:|---:|---:|---:|
| without rp-unprobe | 14328 | 5696 | 6384 | 5556 |
| logger only | +21292 | +7428 | +0 | +0 |
| + panic handler | +22044 | +7704 | +0 | +0 |
| + HardFault handler | +23524 | +7740 | +0 | +0 |
| all (default features) | +23580 | +7740 | +0 | +0 |
| all + force-enable | – | – | +31576 | +8616 |
<!-- /sizes -->

## C API

```c
unprobe_error("..."), unprobe_warn(...), unprobe_info(...), unprobe_debug(...), unprobe_trace(...)
    printf-style. Off: empty (the arguments are still type-checked).
printf(...)
    also goes to the log port (unprobe is a stdio driver).
unprobe_panic("sensor %d not found", id)
    -> [PANIC] sensor 3 not found at src/main.c:42. Off: the SDK's panic().
unprobe_stack_usage(&usage)
    how deep the main stack has been so far: usage.used, usage.size (false if unknown).
unprobe_stack_usage_core1(&usage)
    the same for core 1's stack, once core 1 runs.
unprobe_set_level(UNPROBE_LEVEL_INFO)
    lower the level at run time.
unprobe_set_format(unprobe_format_detailed)
    or your own function, see below.
unprobe_reboot_to_bootsel()
    reboot into BOOTSEL (use it instead of the SDK's reset_usb_boot(): the next firmware
    then starts with an empty log). Off: reset_usb_boot(0, 0).
```

Panics also come from the SDK: `panic()`, `hard_assert()`, `assert()` (in Debug), `abort()`, `exit()` and returning from `main()`. For the ones without a location (`panic()`, `abort()`), the report has the calling address and the CLI turns it into the source line.

### Log format

| Format | Looks like |
|---|---|
| `plain` (default) | `[INFO] LED ON` |
| `detailed` | `1.234567 INFO  LED ON`<br>`└─ main @ src/main.c:23` |
| your own | whatever your function writes |

```c
static void my_format(unprobe_out_t *out, const unprobe_record_t *r) {
    unprobe_out_printf(out, "%llu ms %s ", time_us_64() / 1000, unprobe_level_name(r->level));
    unprobe_out_message(out, r);
}

unprobe_set_format(my_format);
```

The record has `level`, `file`, `line` and `func`. File names are relative to the project (`src/main.c`): unprobe maps the source directory away with `-fmacro-prefix-map`.

## C++ API

`#include "unprobe.hpp"` (C++17): type-safe `{}` formatting, like Rust's. The Pico SDK selects C++11 (and overwrites `CMAKE_CXX_STANDARD` in `pico_sdk_init()`), so turn on C++17 for your target:

```cmake
target_compile_features(my_app PRIVATE cxx_std_17)
```

The C API (`unprobe.h`) works in C++11 too.

```cpp
unprobe::info("hello from {}", "unprobe");
unprobe::debug("{:.2} {:#x} {:08b} {:>6}|{:<6}| {{}}", 3.14159, 255, 5, "right", "left");
//             3.14 0xff 00000101  right|left  | {}

if (auto s = unprobe::stack_usage()) {
    unprobe::debug("stack: {} of {} bytes", s->used, s->size);
}

unprobe::panic("sensor {} not found", 3);
```

Spec: `{:[<|>][#][0][width][.precision][type]}`, type `x X o b` for integers and `e f g` for floats. Too few arguments print `{?}`.

Your own types print with `{}` once they have an `unprobe_format` next to them (found by argument-dependent lookup), like `Display` in Rust:

```cpp
struct Point { int x, y; };

void unprobe_format(unprobe::Out &out, const Point &p) {
    out.print("({}, {})", p.x, p.y);
}

unprobe::info("at {}", Point{1, 2});    // at (1, 2)
```

Your own log format: `unprobe::set_format([](unprobe::Out &out, const unprobe::Record &r) { ... })`, with `out.print(...)` and `out.message(r)`.

With unprobe off the C++ calls are empty too, and an ordinary call adds nothing to the binary. But they are functions, not macros, so their arguments are still evaluated: `unprobe::info("{}", read_sensor())` still calls `read_sensor()` in Release (the C macros don't). For an argument with a side effect, or one that takes time, use the macro of the same call, or `if constexpr`:

```cpp
UNPROBE_INFO("temperature {}", read_sensor());   // also UNPROBE_ERROR, _WARN, _DEBUG, _TRACE

if constexpr (unprobe::enabled) {               // for more than one call
    unprobe::info("temperature {}", read_sensor());
}
```

With unprobe off both are dropped while compiling: `read_sensor()` is not called, and nothing of it is in the binary. The arguments are still checked, so a typo shows up in every build.

## Two cores

Nothing to do: start core 1 as usual (`multicore_launch_core1`, with the SDK's or your own stack).

- Logging works from both cores; lines logged on core 1 are marked: `[INFO] [core 1] sensor ready`. Lines logged by both cores at the very same moment don't wait for each other: one of them is dropped and counted.
- A panic or HardFault on core 1 is reported like one on core 0 (a HardFault says `on core 1`) and resets the whole chip.
- As core 1 starts, unprobe puts a guard at the bottom of its stack. An overflow is then reported as `[HARDFAULT] stack overflow on core 1`, on both chips. On the RP2040 the guard is an MPU region: if the overflow happens while the CPU saves where the fault was, core 1 locks up instead, which can't be reported. `unprobe_stack_usage_core1()` tells how deep core 1's stack has been.
- With `PICO_USE_STACK_GUARDS=1` the SDK guards both stacks itself; `unprobe_stack_usage_core1()` then returns false.

## `unprobe_enable` options

```cmake
unprobe_enable(app
    FORCE_ENABLE                  # also in optimized builds
    VID 0x1234 PID 0x5678         # USB identity (default c0de:cafe); the run target passes it on
    MANUFACTURER "Me" PRODUCT "My Board"
    LEVEL info                    # most verbose level compiled in (default trace)
    FORMAT detailed               # plain (default) or detailed
    BUFFER_SIZE 512               # log buffer in bytes (default 2048)
    NO_PANIC_HANDLER              # leave panic/assert/abort/exit to the SDK
    NO_HARDFAULT_HANDLER          # keep the SDK's isr_hardfault (and no stack limit)
    NO_BOOTSEL_TOUCH              # no reboot (1200 baud) or reset (2400 baud) through the port
    NO_STACK_MEASURE              # don't paint the free stack
    NO_AUTO_INIT                  # call unprobe_init() yourself
    NO_RUN_TARGET                 # no run/monitor targets
    ATTACH [CDC n]                # your own USB device, see below
    RUN_ARGS --timestamp          # extra arguments for `unprobe run`
)
```

Targets: `run` (flash and show the log) and `monitor` (only the log), plus `run_<target>` / `monitor_<target>` for each target. `UNPROBE_CLI` sets the CLI's path; `-DUNPROBE_CLI_DOWNLOAD=OFF` never downloads it.

## Sharing USB with your own device (ATTACH)

If the firmware has its own TinyUSB device (HID, MIDI, more serial ports, ...), add the log port to it instead, like `attach!` in Rust:

```cmake
unprobe_enable(app ATTACH VID 0xc0de PID 0xca7e)   # your device's VID/PID, for the CLI
```

- `tusb_config.h` and the descriptors are yours. Set `CFG_TUD_CDC` to at least 1: the log port is CDC instance 0 (`CDC n` to pick another).
- Put the log port's CDC interface **first** in the configuration descriptor: the CLI finds it by the lowest interface number.
- unprobe runs `tud_task()` in the background (in a low-priority interrupt). Calling `tud_task()` in your loop as well is fine: the two never run at the same time.
- Your own `tud_cdc_line_coding_cb` keeps working; unprobe sees the line coding first.
- With FreeRTOS, keep TinyUSB's `CFG_TUSB_OS` at its default (`OPT_OS_NONE`): unprobe runs `tud_task()` in an interrupt, where TinyUSB's FreeRTOS layer can't be used, and a `tud_task()` of yours that waits for events would hold the log back while it waits.

See [`examples/c-attach`](../examples/c-attach): a log port plus an echo port.

## FreeRTOS

It works as it is: unprobe starts before the scheduler, and logging, `printf` and panics work from tasks, interrupts and the other core. On the RP2350 the FreeRTOS port sets a stack limit (PSPLIM) for every task, so a task stack overflow is reported as a HardFault with the source line. Route FreeRTOS's own checks to unprobe:

```c
#define configASSERT(x) assert(x)       // FreeRTOSConfig.h

void vApplicationStackOverflowHook(TaskHandle_t task, char *name) {
    unprobe_panic("stack overflow in task '%s'", name);
}
```

See [`examples/freertos`](../examples/freertos).

## Good to know

- **USB is unprobe's.** It replaces `pico_enable_stdio_usb` (that is turned off for the target; with both, the build stops with a message). `printf` goes over the unprobe port. For your own USB device, use `ATTACH`.
- **Crash before unprobe starts** (very early, before C++ static constructors): the board goes to BOOTSEL, since the message can't be shown without USB. Same for a crash while a previous report is shown: no reset loops.
- **After a panic** unprobe halts right before `main()`, after all constructors (it links with `-Wl,--wrap=main`).
- **Stack.** The SDK puts core 0's stack at the top of `SCRATCH_Y` (4 KB). On the RP2350 unprobe sets the stack limit just above the `SCRATCH_Y` data, keeping 512 bytes below it for the fault handler, so the stack can use the rest of `SCRATCH_Y`, not only `PICO_STACK_SIZE`. With a custom linker script that puts the stack elsewhere, unprobe leaves it alone.
- **1200 and 2400 baud.** Opening the log port at 1200 baud reboots into BOOTSEL, at 2400 baud resets the board (`unprobe reset`, Ctrl+R in the monitor). `NO_BOOTSEL_TOUCH` turns both off.
- **picotool isn't needed.** The SDK builds picotool from source in every new build directory, but only uses it for its own UF2 output, signing, and an RP2350 disassembly listing. `unprobe run` flashes and makes the UF2 itself, so `-DPICO_NO_PICOTOOL=ON` skips all of it (the examples' presets do). Leave it off if you use the SDK's UF2 output (`pico_add_extra_outputs`) or signing.
- **`CMAKE_TOOLCHAIN_FILE` in the environment** (e.g. from vcpkg) makes the Pico SDK skip its own toolchain, and the firmware gets built by the host compiler (`Unsupported toolchain`). Unset it for Pico projects, or pass `-DPICO_COMPILER=pico_arm_cortex_m33_gcc` (RP2350) / `pico_arm_cortex_m0plus_gcc` (RP2040), as the examples' presets do.
- **Tested:** Pico SDK 2.3.1, GCC 15.2, Pico 2 W and Pico W, bare metal and FreeRTOS, on Windows. RISC-V builds log and catch panics, but have no HardFault handler.
