//! Picks the board from the target, copies its memory layout to where the linker finds it
//! as `memory.x`, and sets `rp2350` / `rp2040` for `#[cfg]` in the code.
//!
//! - thumbv6m-none-eabi: Pico W (RP2040), `memory-rp2040.x`
//! - thumbv8m.main-none-eabihf: Pico 2 W (RP2350), `memory-rp2350.x`
//!
//! There is no `memory.x` in this directory on purpose: the linker looks in the current
//! directory before the search path, so one here would always win.
//!
//! `CRASH=1..4 cargo run` builds in a crash (see main.rs).

use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(rp2040, rp2350)");
    let target = std::env::var("TARGET").unwrap();
    let rp2040 = target.starts_with("thumbv6m");
    println!(
        "cargo::rustc-cfg={}",
        if rp2040 { "rp2040" } else { "rp2350" }
    );

    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let memory = if rp2040 {
        "memory-rp2040.x"
    } else {
        "memory-rp2350.x"
    };
    fs::copy(memory, out.join("memory.x")).unwrap();
    println!("cargo::rerun-if-changed={memory}");
    println!("cargo::rustc-link-search={}", out.display());
    println!("cargo::rerun-if-env-changed=CRASH");
}
