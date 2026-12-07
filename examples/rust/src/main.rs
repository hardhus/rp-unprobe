//! rp-unprobe example in Rust: blinks the LED of the Pico W / Pico 2 W (it hangs off the
//! `CYW43` Wi-Fi chip), logs, and crashes on request.
//!
//! ```sh
//! cargo run          # Pico 2 W
//! cargo run-w        # Pico W
//! CRASH=2 cargo run  # a HardFault (1..4, see `crash`)
//! ```
#![no_std]
#![no_main]

// The CYW43 SPI clock: the Pico 2 W's module (RM2) needs a slower one than the Pico W.
#[cfg(rp2040)]
use cyw43_pio::DEFAULT_CLOCK_DIVIDER as CYW43_CLOCK_DIVIDER;
use cyw43_pio::PioSpi;
#[cfg(rp2350)]
use cyw43_pio::RM2_CLOCK_DIVIDER as CYW43_CLOCK_DIVIDER;
use cyw43_setup::{CLM, FW, NVRAM};
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::dma::{self, Channel};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIO0};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_time::{Duration, Timer};
use static_cell::StaticCell;
use unprobe::{debug, info, warn};

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

/// Tells the RP2350 boot ROM this is a valid Arm image (the RP2040 uses boot2 instead).
#[cfg(rp2350)]
#[unsafe(link_section = ".start_block")]
#[used]
pub static IMAGE_DEF: embassy_rp::block::ImageDef = embassy_rp::block::ImageDef::secure_exe();

#[embassy_executor::task]
async fn cyw43_task(
    runner: cyw43::Runner<'static, cyw43::SpiBus<Output<'static>, PioSpi<'static, PIO0, 0>>>,
) -> ! {
    runner.run().await
}

/// `CRASH=n cargo run`: what each crash looks like on the next boot.
const CRASH: Option<&str> = option_env!("CRASH");

#[inline(never)]
#[allow(unconditional_recursion)]
fn recurse(n: u32) -> u32 {
    let buf = core::hint::black_box([n.to_le_bytes()[0]; 64]);
    recurse(n + 1) + u32::from(buf[0])
}

fn crash(which: &str) {
    warn!("crashing on purpose (CRASH={which})");
    match which {
        "1" => panic!("sensor {} not found", 3),
        "2" => {
            // jump to nowhere: HardFault
            // SAFETY: not sound on purpose; the HardFault is the point.
            let f: fn() = unsafe { core::mem::transmute(0x3000_0001usize) };
            f();
        }
        "3" => info!("{}", recurse(0)), // stack overflow
        "4" => {
            let empty: Option<u32> = core::hint::black_box(None);
            info!("{}", empty.unwrap());
        }
        _ => {}
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(embassy_rp::config::Config::default());
    unprobe::init!(spawner, p.USB);
    info!("hello from unprobe");

    let pwr = Output::new(p.PIN_23, Level::Low);
    let cs = Output::new(p.PIN_25, Level::High);
    let mut pio = Pio::new(p.PIO0, Irqs);
    let spi = PioSpi::new(
        &mut pio.common,
        pio.sm0,
        CYW43_CLOCK_DIVIDER,
        pio.irq0,
        cs,
        p.PIN_24,
        p.PIN_29,
        Channel::new(p.DMA_CH0, Irqs),
    );
    static STATE: StaticCell<cyw43::State> = StaticCell::new();
    let state = STATE.init(cyw43::State::new());
    let (_net_device, mut control, runner) = cyw43::new(state, pwr, spi, &FW, &NVRAM).await;
    spawner.spawn(cyw43_task(runner)).unwrap();
    control.init(CLM).await;

    let mut i = 0u32;
    loop {
        let on = i.is_multiple_of(2);
        control.gpio_set(0, on).await;
        info!("LED {}", if on { "ON" } else { "OFF" });
        if i == 2
            && let Some(s) = unprobe::stack_usage()
        {
            debug!("stack: {s}");
        }
        if i == 4
            && let Some(which) = CRASH
        {
            crash(which);
        }
        i += 1;
        Timer::after(Duration::from_millis(500)).await;
    }
}
