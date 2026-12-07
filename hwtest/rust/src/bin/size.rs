//! A small program built with and without rp-unprobe, to measure what rp-unprobe costs
//! (`cargo xtask sizes` builds every variant). Without the `unprobe` feature it has no
//! rp-unprobe at all; with it, the `info!`/`warn!` calls, `init!` (with settings) and
//! `stack_usage` are rp-unprobe's: what a typical program uses.
//!
//! In release the two must be byte-for-byte the same: the stand-ins below are exactly what
//! rp-unprobe's macros are in a release build, and its panic handler is panic-halt's.
#![no_std]
#![no_main]

// The crates, in the same order in every variant. Without LTO the linker gets them in the
// order the program first uses them, and that order alone moves code around: moving a `use`
// line changes the binary, with or without rp-unprobe. So the variants load them alike, and
// rp-unprobe (which brings panic-halt along) where the baseline loads panic-halt. rustfmt
// sorts these lines: the crates are in alphabetical order, so formatting keeps the order.
use cortex_m as _;
use cortex_m_rt as _;
use embassy_executor as _;
use embassy_executor::Spawner;
use embassy_rp as _;
use embassy_time as _;
use embassy_time::Timer;
/// The usual panic handler of a project without rp-unprobe (and without the `panic-handler`
/// feature); rp-unprobe's release handler is this same one.
#[cfg(not(feature = "panic-handler"))]
use panic_halt as _;
#[cfg(feature = "unprobe")]
use unprobe::{info, warn};

#[cfg(not(feature = "unprobe"))]
macro_rules! info {
    ($($arg:tt)+) => {{ if false { let _ = ::core::format_args!($($arg)+); } }};
}

/// Tells the RP2350 boot ROM this is a valid Arm image (the RP2040 uses boot2 instead).
#[cfg(rp2350)]
#[unsafe(link_section = ".start_block")]
#[used]
pub static IMAGE_DEF: embassy_rp::block::ImageDef = embassy_rp::block::ImageDef::secure_exe();

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    #[cfg(feature = "unprobe")]
    unprobe::init!(
        spawner,
        p.USB,
        unprobe::Config {
            level: unprobe::log::LevelFilter::Info,
            format: unprobe::Format::Detailed,
            ..unprobe::Config::new()
        }
    );
    #[cfg(not(feature = "unprobe"))]
    {
        let _ = spawner;
        let _ = p.USB;
    }
    let mut i = 0u32;
    loop {
        info!("tick {i}");
        if i.is_multiple_of(10) {
            #[cfg(feature = "unprobe")]
            if let Some(s) = unprobe::stack_usage() {
                warn!("{i} ticks, stack {s}");
            }
        }
        i = i.wrapping_add(1);
        Timer::after_millis(500).await;
    }
}
