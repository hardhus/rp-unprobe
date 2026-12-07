//! Sets the cfgs the library is built with:
//! - `unprobe_on`: everything is there (debug builds, or the `force-enable` feature).
//! - `unprobe_v8m` / `unprobe_v6m`: the core (whether it has MSPLIM), from the target name, since
//!   rustc has no cfg for that.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(unprobe_on)");
    println!("cargo::rustc-check-cfg=cfg(unprobe_v8m)");
    println!("cargo::rustc-check-cfg=cfg(unprobe_v6m)");
    println!("cargo::rerun-if-changed=build.rs");
    // Cargo sets these for build scripts: debug assertions of the crate being built, and
    // the features enabled for it.
    if std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some()
        || std::env::var_os("CARGO_FEATURE_FORCE_ENABLE").is_some()
    {
        println!("cargo::rustc-cfg=unprobe_on");
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.starts_with("thumbv8m.main") {
        // RP2350 Arm cores (Cortex-M33)
        println!("cargo::rustc-cfg=unprobe_v8m");
    } else if target.starts_with("thumbv6m") {
        // RP2040 (Cortex-M0+)
        println!("cargo::rustc-cfg=unprobe_v6m");
    }
}
