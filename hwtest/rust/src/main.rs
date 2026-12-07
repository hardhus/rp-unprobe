//! rp-unprobe on real hardware: one firmware with every scenario of `cargo xtask hw-test`.
//!
//! Which scenario runs is the name in [`HWTEST_SCENARIO`], which the xtask patches into a
//! copy of the ELF before flashing it. So there is one build per board and profile, and the
//! ELF it flashes still has the debug info for the crash reports.
//!
//! Each scenario logs `HWTEST boot <name>` first and `HWTEST done <name>` when it got
//! through; the xtask looks for those and for what the scenario is about (see
//! xtask/src/main.rs for the expected lines). A name with a build prefix (`forced_panic`,
//! `o0_hardfault`) runs the scenario after the prefix, in that build.
#![no_std]
#![no_main]

use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

use embassy_executor::Spawner;
use embassy_rp::multicore::Stack;
use embassy_time::Timer;
use unprobe::{debug, error, info, trace, warn};

/// Tells the RP2350 boot ROM this is a valid Arm image (the RP2040 uses boot2 instead).
#[cfg(rp2350)]
#[unsafe(link_section = ".start_block")]
#[used]
pub static IMAGE_DEF: embassy_rp::block::ImageDef = embassy_rp::block::ImageDef::secure_exe();

/// The scenario's name, NUL-padded. Patched by the xtask; "none" here (not all zeros, which
/// could end up in .bss instead of flash, where it couldn't be patched).
#[unsafe(no_mangle)]
#[used]
static HWTEST_SCENARIO: [u8; 32] = *b"none\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// The patched name. Read with `read_volatile`: the compiler must not fold in "none".
fn scenario(buf: &mut [u8; 32]) -> &str {
    for (i, byte) in buf.iter_mut().enumerate() {
        // SAFETY: `i` is within the 32-byte static.
        *byte =
            unsafe { core::ptr::read_volatile((&raw const HWTEST_SCENARIO).cast::<u8>().add(i)) };
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..len]).unwrap_or("?")
}

/// Deep recursion: a stack overflow.
#[inline(never)]
#[allow(unconditional_recursion)]
fn recurse(n: u32) -> u32 {
    let buf = core::hint::black_box([n.to_le_bytes()[0]; 64]);
    recurse(n + 1) + u32::from(buf[0])
}

/// A call to an address without code: a HardFault.
fn jump_to_nowhere() {
    // SAFETY: not sound on purpose; the HardFault is the test.
    let f: fn() = unsafe { core::mem::transmute(0x3000_0001usize) };
    f();
}

/// Fills the log buffer: many lines at once, faster than USB sends them (the USB task can't
/// run in between, there is no `await`). The ones that don't fit are dropped and counted.
fn flood() {
    for i in 0..200 {
        info!("hwtest flood {i}");
    }
}

/// Lines timed in `bench`; they fit into the buffer together, so none is dropped.
const BENCH_LINES: u64 = 50;

/// `format_custom`: the user's own format.
fn custom_format(w: &mut dyn core::fmt::Write, r: &unprobe::log::Record<'_>) -> core::fmt::Result {
    write!(w, "CUSTOM {} {}", r.level(), r.args())
}

/// Uses some stack, so that `stack_usage` has something to measure.
#[inline(never)]
fn use_stack() -> u32 {
    let buf = core::hint::black_box([7u8; 1024]);
    buf.iter().map(|&b| u32::from(b)).sum()
}

/// Set before the watchdog resets the chip (`watchdog`); `.uninit` keeps it across the reset.
#[unsafe(link_section = ".uninit.hwtest")]
static mut WATCHDOG_MARK: MaybeUninit<u32> = MaybeUninit::uninit();
const WATCHDOG_FIRED: u32 = 0x5744_4f47; // "WDOG"

#[derive(Clone, Copy)]
enum Core1 {
    Log,
    Panic,
    HardFault,
    StackOverflow,
}

static mut CORE1_STACK: Stack<8192> = Stack::new();

fn start_core1(core1: embassy_rp::Peri<'static, embassy_rp::peripherals::CORE1>, what: Core1) {
    // SAFETY: the stack is only handed over here, once.
    let stack = unsafe { &mut *addr_of_mut!(CORE1_STACK) };
    unprobe::spawn_core1(core1, stack, move || {
        match what {
            Core1::Log => info!("hwtest core1 hello"),
            Core1::Panic => panic!("hwtest core1 panic"),
            Core1::HardFault => jump_to_nowhere(),
            Core1::StackOverflow => info!("{}", recurse(0)),
        }
        loop {
            cortex_m::asm::wfe();
        }
    });
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    let mut buf = [0; 32];
    let name = scenario(&mut buf);
    // The scenario without the build prefix.
    let what = ["forced_", "o0_"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name);

    // A panic before `init!`: the board goes to BOOTSEL (no reset loop).
    assert!(what != "panic_before_init", "hwtest panic before init");
    let format = match what {
        "format_detailed" => unprobe::Format::Detailed,
        "format_custom" => unprobe::Format::Custom(custom_format),
        _ => unprobe::Format::Plain,
    };
    let level = if what == "level_filter" {
        unprobe::log::LevelFilter::Info
    } else {
        unprobe::log::LevelFilter::Trace
    };
    unprobe::init!(
        spawner,
        p.USB,
        unprobe::Config {
            format,
            level,
            ..unprobe::Config::new()
        }
    );
    info!(
        "HWTEST boot {} uptime_ms={}",
        name,
        unprobe::uptime().as_millis()
    );

    // The crash scenarios crash right at boot, before the CLI is connected: the boot line
    // above is still in the buffer then, and must be shown before the report (the buffer
    // survives the reset). `last_words*` crash while it is connected, right after a line.
    match what {
        "log" | "log_file" | "force_enable" | "level_filter" => {
            error!("hwtest error {}", 1);
            warn!("hwtest warn {}", 2);
            info!("hwtest info {}", 3);
            debug!("hwtest debug {}", 4);
            trace!("hwtest trace {}", 5);
        }
        "format_detailed" => info!("hwtest detailed"),
        "format_custom" => warn!("hwtest custom {}", 7),
        "buffer_full" => {
            // Connected by now, and everything sent: the buffer is empty.
            Timer::after_secs(3).await;
            // Longer than the whole buffer: cut, with "..." at the end.
            info!("hwtest long {:0>3000}", "");
            Timer::after_millis(500).await;
            flood();
        }
        "crash_full_buffer" => {
            // Right at boot, not connected yet: the buffer fills up, then the crash. The
            // report must still come on the next boot.
            flood();
            panic!("hwtest full panic");
        }
        "bench" => {
            Timer::after_secs(3).await;
            let start = embassy_time::Instant::now();
            for i in 0..BENCH_LINES {
                info!("hwtest bench {} {} {}", i, i * 2, i * 3);
            }
            let micros = start.elapsed().as_micros();
            Timer::after_millis(500).await;
            info!("HWTEST bench ns_per_line={}", micros * 1000 / BENCH_LINES);
        }
        "panic" => panic!("hwtest panic {}", 42),
        "hardfault" => jump_to_nowhere(),
        "stack_overflow" => info!("{}", recurse(0)),
        "stack_usage" => {
            info!("hwtest used {}", use_stack());
            match unprobe::stack_usage() {
                Some(s) => info!("hwtest stack: {s}"),
                None => error!("hwtest stack: unknown"),
            }
        }
        "core1_log" => {
            start_core1(p.CORE1, Core1::Log);
            Timer::after_millis(500).await;
            match unprobe::stack_usage_core1() {
                Some(s) => info!("hwtest core1 stack: {s}"),
                None => error!("hwtest core1 stack: unknown"),
            }
        }
        "core1_panic" => start_core1(p.CORE1, Core1::Panic),
        "core1_hardfault" => start_core1(p.CORE1, Core1::HardFault),
        "core1_stack_overflow" => start_core1(p.CORE1, Core1::StackOverflow),
        "release" => {
            // A release build has no USB: go back to BOOTSEL by itself, so that the next
            // scenario can be flashed without the button.
            Timer::after_secs(3).await;
            unprobe::reboot_to_bootsel();
        }
        "last_words" => {
            Timer::after_secs(2).await;
            info!("hwtest last words");
            panic!("hwtest after last words");
        }
        "last_words_hardfault" => {
            Timer::after_secs(2).await;
            info!("hwtest last words");
            jump_to_nowhere();
        }
        "watchdog" => {
            // SAFETY: only this scenario touches the mark, from one place at a time.
            let mark = unsafe { &mut *addr_of_mut!(WATCHDOG_MARK) };
            // SAFETY: a u32: any bit pattern is valid (it is compared with a magic number).
            if unsafe { mark.assume_init_read() } == WATCHDOG_FIRED {
                mark.write(0);
                info!("HWTEST after watchdog");
            } else {
                // Stuck with interrupts off: the line below is never sent before the reset
                // (USB can't run). It has to come back after the reset, with a note.
                Timer::after_secs(2).await;
                mark.write(WATCHDOG_FIRED);
                let mut watchdog = embassy_rp::watchdog::Watchdog::new(p.WATCHDOG);
                cortex_m::interrupt::disable();
                info!("hwtest before watchdog");
                watchdog.start(embassy_time::Duration::from_millis(100));
                loop {
                    core::hint::spin_loop();
                }
            }
        }
        "reset" | "cli" | "wrong_chip" => {}
        _ => error!("hwtest: unknown scenario {name}"),
    }
    Timer::after_millis(200).await;
    info!("HWTEST done {name}");
    loop {
        Timer::after_secs(1).await;
    }
}
