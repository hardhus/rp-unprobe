//! Development tasks for rp-unprobe (not published).
//!
//! `cargo xtask hw-test <pico2_w|pico_w> [rust] [c] [cpp] [scenario...] [--no-sizes]`: tests
//! rp-unprobe on the board that is plugged in, with nobody at the keyboard, in Rust, C and C++
//! (all three unless some are named; every scenario unless some are named):
//! - **Sizes**: what rp-unprobe costs (see `sizes` below), for this board. In release every variant
//!   must be byte-for-byte the same as the program without rp-unprobe.
//! - **Scenarios**: builds the hwtest firmware (hwtest/rust, hwtest/c), and for each scenario
//!   flashes it with the workspace's own `unprobe` CLI and checks the log for the expected lines.
//!
//! The results, the time a log line takes and the sizes also go to
//! `target/hwtest/<board>/report.md`.
//!
//! `cargo xtask sizes [pico2_w] [pico_w] [rust] [c] [cpp] [--readme]`: no board needed. Builds
//! a small program without rp-unprobe and with each feature, in the usual debug and release
//! builds, and prints what rp-unprobe adds to flash and RAM (release must stay byte-for-byte the
//! same; for Rust also with LTO).
//! `--readme` writes the tables into README.md (Rust) and c-port/README.md (C, C++).
//!
//! See hwtest/README.md for what is covered and what still has to be checked by hand.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use std::{fs, thread};

use anyhow::{Context, Result, bail};
use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol, SectionFlags, SectionKind};

const USAGE: &str = "usage: cargo xtask hw-test <pico2_w|pico_w> [rust] [c] [cpp] [scenario...] \
                     [--no-sizes]\n       cargo xtask sizes [pico2_w] [pico_w] [rust] [c] [cpp] \
                     [--readme]";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hw-test") => {
            let board = Board::parse(args.get(1).context(USAGE)?)?;
            let mut sizes = true;
            let mut langs = Vec::new();
            let mut only = Vec::new();
            for arg in &args[2..] {
                match arg.as_str() {
                    "--no-sizes" => sizes = false,
                    flag if flag.starts_with("--") => bail!("unknown option `{flag}`\n{USAGE}"),
                    name => match Lang::parse(name) {
                        Ok(lang) => langs.push(lang),
                        Err(_) => only.push(name),
                    },
                }
            }
            if langs.is_empty() {
                langs = Lang::ALL.to_vec();
            }
            hw_test(board, &langs, sizes, &only)
        }
        Some("sizes") => {
            let mut boards = Vec::new();
            let mut langs = Vec::new();
            let mut readme = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--readme" => readme = true,
                    flag if flag.starts_with("--") => bail!("unknown option `{flag}`\n{USAGE}"),
                    name => match Lang::parse(name) {
                        Ok(lang) => langs.push(lang),
                        Err(_) => boards.push(Board::parse(name)?),
                    },
                }
            }
            if readme && !(boards.is_empty() && langs.is_empty()) {
                bail!("--readme writes every table: name no board or language with it");
            }
            if boards.is_empty() {
                boards = Board::ALL.to_vec();
            }
            if langs.is_empty() {
                langs = Lang::ALL.to_vec();
            }
            sizes_command(&boards, &langs, readme)
        }
        _ => bail!(USAGE),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Board {
    Pico2W,
    PicoW,
}

impl Board {
    const ALL: [Self; 2] = [Self::Pico2W, Self::PicoW];

    fn parse(name: &str) -> Result<Self> {
        match name {
            "pico2_w" => Ok(Self::Pico2W),
            "pico_w" => Ok(Self::PicoW),
            _ => bail!("unknown board `{name}` (pico2_w or pico_w)\n{USAGE}"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pico2W => "pico2_w",
            Self::PicoW => "pico_w",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Pico2W => "Pico 2 W (RP2350)",
            Self::PicoW => "Pico W (RP2040)",
        }
    }

    fn target(self) -> &'static str {
        match self {
            Self::Pico2W => "thumbv8m.main-none-eabihf",
            Self::PicoW => "thumbv6m-none-eabi",
        }
    }

    /// The board with the other chip (`wrong_chip` flashes its firmware).
    fn other(self) -> Self {
        match self {
            Self::Pico2W => Self::PicoW,
            Self::PicoW => Self::Pico2W,
        }
    }

    /// The RP2350 has a stack limit register, so stack overflows are reported there.
    fn rp2350(self) -> bool {
        self == Self::Pico2W
    }
}

/// The language of the firmware: the Rust library, or the C library with its C or C++ API.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    C,
    Cpp,
}

impl Lang {
    const ALL: [Self; 3] = [Self::Rust, Self::C, Self::Cpp];

    fn parse(name: &str) -> Result<Self> {
        match name {
            "rust" => Ok(Self::Rust),
            "c" => Ok(Self::C),
            "cpp" => Ok(Self::Cpp),
            _ => bail!("unknown language `{name}` (rust, c or cpp)\n{USAGE}"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::C => "c",
            Self::Cpp => "cpp",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::C => "C",
            Self::Cpp => "C++",
        }
    }

    /// The scenario firmware's source file, as it appears in the log (`{src}` in `expect`).
    fn src(self) -> &'static str {
        match self {
            Self::Rust => "src/main.rs",
            Self::C => "main.c",
            Self::Cpp => "main.cpp",
        }
    }

    /// How the size program's debug and release builds are made: the usual builds.
    fn profiles(self) -> &'static str {
        match self {
            Self::Rust => {
                "cargo's default profiles: `cargo build` (opt-level 0) and `cargo build \
                 --release` (opt-level 3)"
            }
            Self::C | Self::Cpp => {
                "the Pico SDK's CMake build types: Debug (-Og) and Release (-O3)"
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Debug,
    Release,
}

/// Which profiles a Rust build of hwtest/rust uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Profiles {
    /// hwtest/rust's own (the same as examples/rust: opt-level "z" + LTO, also in debug).
    Hwtest,
    /// cargo's defaults, as a project without a `[profile]` section gets them.
    CargoDefaults,
    /// cargo's defaults with LTO in release (`lto = true`), as embedded projects often have.
    CargoDefaultsLto,
}

/// The repository root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ is in the repository root")
        .to_path_buf()
}

fn cargo(dir: &Path, args: &[&str]) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let status = Command::new(&cargo)
        .current_dir(dir)
        .args(args)
        .status()
        .with_context(|| format!("can't run {cargo}"))?;
    if !status.success() {
        bail!("`cargo {}` failed in {}", args.join(" "), dir.display());
    }
    Ok(())
}

/// Builds the workspace's CLI, so that the test also covers the CLI as it is now.
fn build_cli() -> Result<PathBuf> {
    let root = root();
    cargo(&root, &["build", "-q", "-p", "unprobe-cli"])?;
    Ok(root
        .join("target/debug")
        .join(format!("unprobe{}", std::env::consts::EXE_SUFFIX)))
}

/// cargo's default profiles (overriding hwtest/rust's `[profile]` sections).
const CARGO_DEFAULTS: [&str; 8] = [
    "profile.dev.opt-level=0",
    "profile.dev.lto=false",
    "profile.dev.codegen-units=256",
    "profile.dev.debug=true",
    "profile.release.opt-level=3",
    "profile.release.lto=false",
    "profile.release.codegen-units=16",
    "profile.release.debug=false",
];

/// Builds a binary of hwtest/rust and returns its ELF.
fn build_firmware(
    board: Board,
    bin: &str,
    features: &str,
    profile: Profile,
    profiles: Profiles,
) -> Result<PathBuf> {
    let dir = root().join("hwtest/rust");
    let mut args = vec![
        "build",
        "-q",
        "--target",
        board.target(),
        "--bin",
        bin,
        "--no-default-features",
    ];
    if !features.is_empty() {
        args.extend(["--features", features]);
    }
    if profile == Profile::Release {
        args.push("--release");
    }
    // A target directory of its own: switching profiles back and forth would rebuild all.
    let target_dir = match profiles {
        Profiles::Hwtest => "target",
        Profiles::CargoDefaults => "target/cargo-defaults",
        Profiles::CargoDefaultsLto => "target/cargo-defaults-lto",
    };
    if profiles != Profiles::Hwtest {
        args.extend(["--target-dir", target_dir]);
        for setting in CARGO_DEFAULTS {
            args.extend(["--config", setting]);
        }
        if profiles == Profiles::CargoDefaultsLto {
            args.extend(["--config", "profile.release.lto=true"]);
        }
    }
    cargo(&dir, &args)?;
    let profile_dir = match profile {
        Profile::Debug => "debug",
        Profile::Release => "release",
    };
    Ok(dir
        .join(target_dir)
        .join(board.target())
        .join(profile_dir)
        .join(bin))
}

/// Configures and builds hwtest/c (both languages, every target) with a preset of the
/// examples (`pico2_w`, `pico2_w-release`, ...); returns the build directory.
fn build_c(board: Board, profile: Profile) -> Result<PathBuf> {
    let dir = root().join("hwtest/c");
    let preset = match profile {
        Profile::Debug => board.name().to_string(),
        Profile::Release => format!("{}-release", board.name()),
    };
    for args in [
        vec!["--preset", &preset, "-DUNPROBE_CLI_DOWNLOAD=OFF"],
        vec!["--build", "--preset", &preset],
    ] {
        let out = Command::new("cmake")
            .current_dir(&dir)
            .args(&args)
            .output()
            .context("can't run cmake")?;
        if !out.status.success() {
            println!("{}", String::from_utf8_lossy(&out.stdout));
            println!("{}", String::from_utf8_lossy(&out.stderr));
            bail!("`cmake {}` failed in {}", args.join(" "), dir.display());
        }
    }
    Ok(dir.join("build").join(preset))
}

// ----- sizes ---------------------------------------------------------------------------------

/// Flash and RAM a firmware takes, and the bytes it puts into flash.
struct Footprint {
    flash: u64,
    ram: u64,
    image: Vec<(u64, Vec<u8>)>,
}

const FLASH: std::ops::Range<u64> = 0x1000_0000..0x1400_0000;
const RAM: std::ops::Range<u64> = 0x2000_0000..0x3000_0000;

fn footprint(elf: &Path) -> Result<Footprint> {
    let data = fs::read(elf).with_context(|| format!("can't read {}", elf.display()))?;
    let file = object::File::parse(&*data)?;
    let (mut flash, mut ram) = (0, 0);
    for section in file.sections() {
        let SectionFlags::Elf { sh_flags } = section.flags() else {
            continue;
        };
        if sh_flags & u64::from(object::elf::SHF_ALLOC) == 0 {
            continue;
        }
        let (addr, size) = (section.address(), section.size());
        if FLASH.contains(&addr) {
            flash += size;
        } else if RAM.contains(&addr) {
            ram += size;
            // Initialized data (.data) is also stored in flash, to be copied at start.
            if section.kind() != SectionKind::UninitializedData {
                flash += size;
            }
        }
    }
    let mut image = Vec::new();
    for segment in file.segments() {
        let bytes = segment.data()?;
        if !bytes.is_empty() {
            image.push((segment.address(), bytes.to_vec()));
        }
    }
    Ok(Footprint { flash, ram, image })
}

/// A build of the size program: rp-unprobe with some features. The C/C++ targets are in
/// hwtest/c/CMakeLists.txt.
struct Variant {
    name: &'static str,
    rust_features: &'static str,
    c_target: &'static str,
    /// Measured in debug too (force-enable only matters in release).
    debug: bool,
    /// Must be byte-for-byte the same as the baseline in release.
    release_zero: bool,
}

const fn variant(
    name: &'static str,
    rust_features: &'static str,
    c_target: &'static str,
) -> Variant {
    Variant {
        name,
        rust_features,
        c_target,
        debug: true,
        release_zero: true,
    }
}

/// The first is the baseline, without rp-unprobe.
const VARIANTS: [Variant; 6] = [
    variant("without rp-unprobe", "", "none"),
    variant("logger only", "unprobe", "logger"),
    variant("+ panic handler", "panic-handler", "panic"),
    variant(
        "+ HardFault handler",
        "panic-handler,hardfault-handler",
        "hardfault",
    ),
    variant("all (default features)", "full", "full"),
    Variant {
        debug: false,
        release_zero: false,
        ..variant("all + force-enable", "full,force-enable", "forced")
    },
];

/// One variant, measured.
struct Measured {
    variant: &'static Variant,
    debug: Option<Footprint>,
    release: Footprint,
    /// Rust: release with LTO too, which must be byte-for-byte the same as well.
    release_lto: Option<Footprint>,
}

/// The size table of one board and language.
struct Sizes {
    board: Board,
    lang: Lang,
    rows: Vec<Measured>,
}

impl Sizes {
    fn measure(board: Board, lang: Lang) -> Result<Self> {
        let c_dirs = match lang {
            Lang::Rust => None,
            Lang::C | Lang::Cpp => Some((
                build_c(board, Profile::Debug)?,
                build_c(board, Profile::Release)?,
            )),
        };
        let mut rows = Vec::new();
        for v in &VARIANTS {
            let elf = |profile: Profile| -> Result<PathBuf> {
                match &c_dirs {
                    None => build_firmware(
                        board,
                        "size",
                        v.rust_features,
                        profile,
                        Profiles::CargoDefaults,
                    ),
                    Some((debug_dir, release_dir)) => {
                        let dir = match profile {
                            Profile::Debug => debug_dir,
                            Profile::Release => release_dir,
                        };
                        Ok(dir.join(format!("size_{}_{}.elf", lang.name(), v.c_target)))
                    }
                }
            };
            let debug = if v.debug {
                Some(footprint(&elf(Profile::Debug)?)?)
            } else {
                None
            };
            let release_lto = if lang == Lang::Rust && v.release_zero {
                let elf = build_firmware(
                    board,
                    "size",
                    v.rust_features,
                    Profile::Release,
                    Profiles::CargoDefaultsLto,
                )?;
                Some(footprint(&elf)?)
            } else {
                None
            };
            rows.push(Measured {
                variant: v,
                debug,
                release: footprint(&elf(Profile::Release)?)?,
                release_lto,
            });
        }
        Ok(Self { board, lang, rows })
    }

    /// Whether a variant's release builds are byte-for-byte the same as the baseline's.
    fn release_identical(&self, row: &Measured) -> bool {
        let base = &self.rows[0];
        let lto_same = match (&row.release_lto, &base.release_lto) {
            (Some(lto), Some(base_lto)) => lto.image == base_lto.image,
            _ => true,
        };
        row.release.image == base.release.image && lto_same
    }

    /// The variants whose release build isn't byte-for-byte the same as the one without
    /// rp-unprobe.
    fn release_differs(&self) -> Vec<&'static str> {
        self.rows[1..]
            .iter()
            .filter(|r| r.variant.release_zero && !self.release_identical(r))
            .map(|r| r.variant.name)
            .collect()
    }

    /// The cells of a row: debug flash, debug RAM, release flash, release RAM. The baseline
    /// in bytes, the others as what rp-unprobe adds.
    fn cells(&self, i: usize) -> [String; 4] {
        let base = &self.rows[0];
        let row = &self.rows[i];
        let cell = |value: Option<u64>, base: Option<u64>| match (value, base) {
            (Some(v), _) if i == 0 => v.to_string(),
            (Some(v), Some(b)) => format!("{:+}", i128::from(v) - i128::from(b)),
            _ => "–".to_string(),
        };
        let debug =
            |f: fn(&Footprint) -> u64| cell(row.debug.as_ref().map(f), base.debug.as_ref().map(f));
        [
            debug(|f| f.flash),
            debug(|f| f.ram),
            cell(Some(row.release.flash), Some(base.release.flash)),
            cell(Some(row.release.ram), Some(base.release.ram)),
        ]
    }

    fn print(&self) {
        println!(
            "\n== Sizes ({}, {}): bytes; {}",
            self.board.name(),
            self.lang.name(),
            self.lang.profiles()
        );
        println!(
            "{:<24} {:>11} {:>9}   {:>13} {:>11}",
            "", "debug flash", "RAM", "release flash", "RAM"
        );
        for (i, row) in self.rows.iter().enumerate() {
            let [df, dr, rf, rr] = self.cells(i);
            let note = match (i, row.variant.release_zero, self.release_identical(row)) {
                (0, ..) | (_, false, _) => "",
                (_, true, true) if row.release_lto.is_some() => {
                    "release byte-for-byte the same as without (also with LTO)"
                }
                (_, true, true) => "release byte-for-byte the same as without",
                (_, true, false) => "RELEASE DIFFERS from without",
            };
            println!(
                "{:<24} {df:>11} {dr:>9}   {rf:>13} {rr:>11}   {note}",
                row.variant.name
            );
        }
    }

    fn markdown(&self) -> String {
        let mut md = format!(
            "**{}, {}**: {}.\n\n| | Debug flash | Debug RAM | Release flash | Release RAM |\n\
             |---|---:|---:|---:|---:|\n",
            self.board.title(),
            self.lang.title(),
            self.lang.profiles()
        );
        for (i, row) in self.rows.iter().enumerate() {
            let [df, dr, rf, rr] = self.cells(i);
            let _ = writeln!(md, "| {} | {df} | {dr} | {rf} | {rr} |", row.variant.name);
        }
        md
    }
}

/// `cargo xtask sizes`.
fn sizes_command(boards: &[Board], langs: &[Lang], readme: bool) -> Result<()> {
    let mut tables = Vec::new();
    for &board in boards {
        for &lang in langs {
            let sizes = Sizes::measure(board, lang)?;
            sizes.print();
            tables.push(sizes);
        }
    }
    let differs: Vec<String> = tables
        .iter()
        .flat_map(|t| {
            t.release_differs()
                .into_iter()
                .map(|v| format!("{} {} `{v}`", t.board.name(), t.lang.name()))
        })
        .collect();
    if !differs.is_empty() {
        bail!(
            "release builds differ from the one without rp-unprobe: {}",
            differs.join(", ")
        );
    }
    if readme {
        let block = |want: &[Lang]| {
            tables
                .iter()
                .filter(|t| want.contains(&t.lang))
                .map(Sizes::markdown)
                .collect::<Vec<_>>()
                .join("\n")
        };
        write_block(&root().join("README.md"), "sizes", &block(&[Lang::Rust]))?;
        write_block(
            &root().join("c-port/README.md"),
            "sizes",
            &block(&[Lang::C, Lang::Cpp]),
        )?;
        println!("\nWrote the tables into README.md and c-port/README.md.");
    }
    Ok(())
}

/// Replaces what is between `<!-- tag -->` and `<!-- /tag -->` in a file.
fn write_block(path: &Path, tag: &str, content: &str) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("can't read {}", path.display()))?;
    let (begin, end) = (format!("<!-- {tag} -->\n"), format!("<!-- /{tag} -->"));
    let start = text
        .find(&begin)
        .with_context(|| format!("no `{}` in {}", begin.trim(), path.display()))?
        + begin.len();
    let stop = start
        + text[start..]
            .find(&end)
            .with_context(|| format!("no `{end}` in {}", path.display()))?;
    let new = format!("{}{content}{}", &text[..start], &text[stop..]);
    fs::write(path, new).with_context(|| format!("can't write {}", path.display()))
}

// ----- scenarios -----------------------------------------------------------------------------

/// Which build of the hwtest firmware a scenario uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Build {
    Debug,
    Release,
    /// Release with rp-unprobe's `force-enable`.
    ReleaseForced,
    /// Rust only: cargo's default, unoptimized debug profile (a project without a `[profile]`
    /// section): the crash handlers must also work, and fit, there.
    DebugUnoptimized,
}

/// More checks on the whole log of a scenario.
type Check = fn(&[String]) -> Result<(), String>;

struct Scenario {
    name: &'static str,
    build: Build,
    /// Lines that must appear, in this order. Each one is a substring of a line, or several
    /// separated by `…` that must appear in that order in one line; `{src}` is the language's
    /// source file.
    expect: &'static [&'static str],
    /// Lines that must not appear after the expected ones (within a few seconds).
    not_after: &'static [&'static str],
    /// Lines that must not appear at all.
    never: &'static [&'static str],
    /// Only on the RP2350 (stack overflows need its stack limit register).
    rp2350_only: bool,
    /// Only in these languages (all if empty).
    langs: &'static [Lang],
    check: Option<Check>,
}

impl Scenario {
    fn runs_in(&self, lang: Lang) -> bool {
        self.langs.is_empty() || self.langs.contains(&lang)
    }
}

const LOG_ERROR: &str = "[ERROR] hwtest error 1";
const LOG_WARN: &str = "[WARN] hwtest warn 2";
const LOG_INFO: &str = "[INFO] hwtest info 3";
const LOG_DEBUG: &str = "[DEBUG] hwtest debug 4";
const LOG_TRACE: &str = "[TRACE] hwtest trace 5";

/// After a crash report the firmware halts: it must not start again.
const HALTED: &[&str] = &["HWTEST boot"];

/// The log buffer's size (the default `UNPROBE_BUFFER_SIZE`).
const BUFFER_SIZE: usize = 2048;
/// Lines the firmware's `flood()` logs at once.
const FLOOD_LINES: u64 = 200;

const C_ONLY: &[Lang] = &[Lang::C, Lang::Cpp];
const RUST_ONLY: &[Lang] = &[Lang::Rust];

const fn scenario(name: &'static str, expect: &'static [&'static str]) -> Scenario {
    Scenario {
        name,
        build: Build::Debug,
        expect,
        not_after: &[],
        never: &[],
        rp2350_only: false,
        langs: &[],
        check: None,
    }
}

/// A crash scenario: the report, and then the firmware stays halted.
const fn crash(name: &'static str, expect: &'static [&'static str]) -> Scenario {
    Scenario {
        not_after: HALTED,
        ..scenario(name, expect)
    }
}

const SCENARIOS: &[Scenario] = &[
    // ----- logging
    scenario(
        "log",
        &[
            "HWTEST boot log",
            LOG_ERROR,
            LOG_WARN,
            LOG_INFO,
            LOG_DEBUG,
            LOG_TRACE,
            "HWTEST done log",
        ],
    ),
    scenario(
        "log_file",
        &["HWTEST boot log_file", LOG_INFO, "HWTEST done log_file"],
    ),
    Scenario {
        never: &["hwtest debug 4", "hwtest trace 5"],
        ..scenario(
            "level_filter",
            &[
                "HWTEST boot level_filter",
                LOG_ERROR,
                LOG_WARN,
                LOG_INFO,
                "HWTEST done level_filter",
            ],
        )
    },
    scenario(
        "format_detailed",
        &[
            "HWTEST boot format_detailed",
            "INFO  hwtest detailed",
            "└─ …@ {src}:",
            "HWTEST done format_detailed",
        ],
    ),
    scenario(
        "format_custom",
        &[
            "CUSTOM INFO HWTEST boot format_custom",
            "CUSTOM WARN hwtest custom 7",
            "CUSTOM INFO HWTEST done format_custom",
        ],
    ),
    Scenario {
        langs: C_ONLY,
        ..scenario(
            "printf",
            &[
                "HWTEST boot printf",
                "hwtest printf 7",
                "HWTEST done printf",
            ],
        )
    },
    Scenario {
        check: Some(check_buffer_full),
        ..scenario(
            "buffer_full",
            &[
                "HWTEST boot buffer_full",
                "hwtest long 000…0...",
                "messages dropped (log buffer full)",
                "HWTEST done buffer_full",
            ],
        )
    },
    Scenario {
        check: Some(check_bench),
        ..scenario(
            "bench",
            &[
                "HWTEST boot bench",
                "HWTEST bench ns_per_line=",
                "HWTEST done bench",
            ],
        )
    },
    // ----- crashes
    crash(
        "panic",
        &["HWTEST boot panic", "[PANIC] hwtest panic 42 at {src}:"],
    ),
    crash(
        "hardfault",
        &[
            "HWTEST boot hardfault",
            "[HARDFAULT]",
            "jump_to_nowhere @ …{src}:",
        ],
    ),
    Scenario {
        rp2350_only: true,
        check: Some(check_overflow_location),
        ..crash(
            "stack_overflow",
            &[
                "HWTEST boot stack_overflow",
                "[HARDFAULT] stack overflow on core 0",
            ],
        )
    },
    // The buffer is full when it crashes: the report comes all the same.
    crash(
        "crash_full_buffer",
        &[
            "HWTEST boot crash_full_buffer",
            "hwtest flood 0",
            "[PANIC] hwtest full panic at {src}:",
        ],
    ),
    Scenario {
        langs: C_ONLY,
        ..crash(
            "sdk_panic",
            &[
                "HWTEST boot sdk_panic",
                "[PANIC] hwtest sdk panic 7 (panic() called at PC=",
                "└─ PC …{src}:",
            ],
        )
    },
    Scenario {
        langs: C_ONLY,
        ..crash(
            "assert",
            &[
                "HWTEST boot assert",
                "[PANIC] assertion failed: …strlen(name) == 0…{src}:",
            ],
        )
    },
    Scenario {
        langs: C_ONLY,
        ..crash(
            "abort",
            &[
                "HWTEST boot abort",
                "[PANIC] abort() called at PC=",
                "└─ PC …{src}:",
            ],
        )
    },
    // std::terminate calls abort() from the C++ library: no line of main.cpp to show.
    Scenario {
        langs: &[Lang::Cpp],
        ..crash(
            "terminate",
            &["HWTEST boot terminate", "[PANIC] abort() called at PC="],
        )
    },
    Scenario {
        langs: C_ONLY,
        ..crash(
            "exit",
            &[
                "HWTEST boot exit",
                "[PANIC] exit(3) called, or main() returned",
            ],
        )
    },
    // ----- the stack
    Scenario {
        check: Some(check_stack),
        ..scenario(
            "stack_usage",
            &[
                "HWTEST boot stack_usage",
                "hwtest stack: ",
                "HWTEST done stack_usage",
            ],
        )
    },
    // ----- core 1
    Scenario {
        check: Some(check_stack_core1),
        ..scenario(
            "core1_log",
            &[
                "HWTEST boot core1_log",
                "[INFO] [core 1] hwtest core1 hello",
                "hwtest core1 stack: ",
                "HWTEST done core1_log",
            ],
        )
    },
    crash(
        "core1_panic",
        &[
            "HWTEST boot core1_panic",
            "[PANIC] hwtest core1 panic at {src}:",
        ],
    ),
    crash(
        "core1_hardfault",
        &[
            "HWTEST boot core1_hardfault",
            "[HARDFAULT]…on core 1",
            "jump_to_nowhere",
        ],
    ),
    Scenario {
        check: Some(check_overflow_location),
        ..crash(
            "core1_stack_overflow",
            &[
                "HWTEST boot core1_stack_overflow",
                "[HARDFAULT] stack overflow on core 1",
            ],
        )
    },
    // ----- resets
    crash(
        "last_words",
        &[
            "HWTEST boot last_words",
            "[INFO] hwtest last words",
            "[PANIC] hwtest after last words at {src}:",
        ],
    ),
    crash(
        "last_words_hardfault",
        &[
            "HWTEST boot last_words_hardfault",
            "[INFO] hwtest last words",
            "[HARDFAULT]",
        ],
    ),
    // Any reset with the power on, not only a crash: the unsent line comes back, with a note.
    scenario(
        "watchdog",
        &[
            "HWTEST boot watchdog",
            "[INFO] hwtest before watchdog",
            "[unprobe] the lines above were logged before a reset",
            "HWTEST after watchdog",
        ],
    ),
    scenario("panic_before_init", &["board is in BOOTSEL mode"]),
    scenario("reset", &["HWTEST boot reset uptime_ms="]),
    // ----- the CLI (the same in every language: run once)
    // run --no-monitor, monitor --elf --timestamp --log-file --log-per-run, reboot.
    Scenario {
        langs: RUST_ONLY,
        ..scenario("cli", &[])
    },
    // The other chip's firmware: refused, and the board stays in BOOTSEL.
    Scenario {
        langs: RUST_ONLY,
        ..scenario("wrong_chip", &[])
    },
    // ----- other builds
    Scenario {
        build: Build::Release,
        never: &["Connected:"],
        ..scenario("release", &["Flash complete", "board is in BOOTSEL mode"])
    },
    Scenario {
        build: Build::ReleaseForced,
        ..scenario(
            "force_enable",
            &[
                "HWTEST boot force_enable",
                LOG_INFO,
                "HWTEST done force_enable",
            ],
        )
    },
    Scenario {
        build: Build::ReleaseForced,
        ..crash(
            "forced_panic",
            &[
                "HWTEST boot forced_panic",
                "[PANIC] hwtest panic 42 at {src}:",
            ],
        )
    },
    Scenario {
        build: Build::ReleaseForced,
        ..crash(
            "forced_hardfault",
            &[
                "HWTEST boot forced_hardfault",
                "[HARDFAULT]",
                // LR found in the source (the debug info); which function is up to -O3.
                "└─ LR …@ …{src}:",
            ],
        )
    },
    Scenario {
        build: Build::DebugUnoptimized,
        langs: RUST_ONLY,
        ..crash(
            "o0_panic",
            &["HWTEST boot o0_panic", "[PANIC] hwtest panic 42 at {src}:"],
        )
    },
    Scenario {
        build: Build::DebugUnoptimized,
        langs: RUST_ONLY,
        ..crash(
            "o0_hardfault",
            &["HWTEST boot o0_hardfault", "[HARDFAULT]", "jump_to_nowhere"],
        )
    },
    Scenario {
        build: Build::DebugUnoptimized,
        langs: RUST_ONLY,
        rp2350_only: true,
        check: Some(check_overflow_location),
        ..crash(
            "o0_stack_overflow",
            &[
                "HWTEST boot o0_stack_overflow",
                "[HARDFAULT] stack overflow on core 0",
            ],
        )
    },
    Scenario {
        build: Build::DebugUnoptimized,
        langs: RUST_ONLY,
        check: Some(check_stack),
        ..scenario(
            "o0_stack_usage",
            &[
                "HWTEST boot o0_stack_usage",
                "hwtest stack: ",
                "HWTEST done o0_stack_usage",
            ],
        )
    },
];

/// `stack_usage`: "hwtest stack: <used> of <size> bytes", with 0 < used <= size.
/// A stack overflow: where it happened (`recurse`), or, when the stack was too full for the
/// CPU to save that, the report says so. Which one depends on the instruction that overflowed.
fn check_overflow_location(lines: &[String]) -> Result<(), String> {
    let found = lines.iter().any(|l| {
        l.contains("recurse") || l.contains("(location unknown: no room on the stack to save it)")
    });
    if found {
        Ok(())
    } else {
        Err("neither the place of the overflow (`recurse`) nor why it's unknown".to_string())
    }
}

fn check_stack(lines: &[String]) -> Result<(), String> {
    check_stack_line(lines, "hwtest stack: ")
}

fn check_stack_core1(lines: &[String]) -> Result<(), String> {
    check_stack_line(lines, "hwtest core1 stack: ")
}

fn check_stack_line(lines: &[String], prefix: &str) -> Result<(), String> {
    let line = lines
        .iter()
        .find_map(|l| l.split(prefix).nth(1))
        .ok_or_else(|| format!("no `{prefix}` line"))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let (used, size) = match words.as_slice() {
        [used, "of", size, "bytes", ..] => (used.parse::<u64>(), size.parse::<u64>()),
        _ => return Err(format!("`{prefix}{line}`: not `<used> of <size> bytes`")),
    };
    match (used, size) {
        (Ok(used), Ok(size)) if used > 0 && used <= size => Ok(()),
        _ => Err(format!("`{prefix}{line}`: not 0 < used <= size")),
    }
}

/// `buffer_full`: the long line is cut to the buffer's size and ends with "..."; every line
/// of the flood is either shown or counted as dropped.
fn check_buffer_full(lines: &[String]) -> Result<(), String> {
    let long = lines
        .iter()
        .find(|l| l.contains("hwtest long "))
        .ok_or("no long line")?;
    if !long.ends_with("...") || long.len() > BUFFER_SIZE || long.len() < BUFFER_SIZE - 100 {
        return Err(format!(
            "the long line isn't cut to the buffer ({} bytes, ends with `{}`)",
            long.len(),
            &long[long.len().saturating_sub(8)..]
        ));
    }
    let shown = lines.iter().filter(|l| l.contains("hwtest flood ")).count() as u64;
    let dropped = lines
        .iter()
        .find_map(|l| {
            l.split("[unprobe] ")
                .nth(1)?
                .split(" messages dropped")
                .next()?
                .parse::<u64>()
                .ok()
        })
        .ok_or("no `messages dropped` count")?;
    if dropped == 0 || shown + dropped != FLOOD_LINES {
        return Err(format!(
            "{shown} flood lines shown + {dropped} dropped, not {FLOOD_LINES}"
        ));
    }
    Ok(())
}

/// `bench`: the time a log line takes, in ns.
fn bench_ns(lines: &[String]) -> Option<u64> {
    lines.iter().find_map(|l| {
        l.split("HWTEST bench ns_per_line=")
            .nth(1)?
            .trim()
            .parse()
            .ok()
    })
}

fn check_bench(lines: &[String]) -> Result<(), String> {
    match bench_ns(lines) {
        Some(ns) if ns > 0 => Ok(()),
        _ => Err("no time per line".to_string()),
    }
}

/// A line matches a pattern: the pattern's parts (separated by `…`) appear in it, in order.
fn matches(line: &str, pattern: &str) -> bool {
    let mut rest = line;
    for part in pattern.split('…') {
        match rest.find(part) {
            Some(pos) => rest = &rest[pos + part.len()..],
            None => return false,
        }
    }
    true
}

/// The result of one run of the CLI.
struct Run {
    lines: Vec<String>,
    error: Option<String>,
}

/// Runs `command`, merging stdout and stderr, until the expected lines appeared (then a few
/// more seconds to check `not_after`), a `never` line appears, or the time is up. Without
/// expected lines it runs until the CLI ends.
fn run_cli(
    mut command: Command,
    expect: &[&str],
    not_after: &[&str],
    never: &[&str],
) -> Result<Run> {
    const TIMEOUT: Duration = Duration::from_secs(45);
    const GRACE: Duration = Duration::from_secs(3);

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("can't start the unprobe CLI")?;
    let (tx, rx) = mpsc::channel();
    let readers: Vec<Box<dyn Read + Send>> = vec![
        Box::new(child.stdout.take().context("no stdout")?),
        Box::new(child.stderr.take().context("no stderr")?),
    ];
    for reader in readers {
        let tx = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if tx.send(line.trim_end().to_string()).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    let start = Instant::now();
    let mut lines = Vec::new();
    let mut next = 0;
    let mut done_at: Option<Instant> = None;
    let error = loop {
        if let Some(t) = done_at {
            if t.elapsed() >= GRACE {
                break None;
            }
        } else if start.elapsed() >= TIMEOUT {
            break Some(match expect.get(next) {
                Some(want) => format!("timed out waiting for `{want}`"),
                None => "timed out waiting for the CLI to end".to_string(),
            });
        }
        let line = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                break match expect.get(next) {
                    Some(want) if done_at.is_none() => {
                        Some(format!("the CLI ended before `{want}`"))
                    }
                    _ => None,
                };
            }
        };
        lines.push(line.clone());
        if let Some(bad) = never.iter().find(|n| line.contains(*n)) {
            break Some(format!("unexpected `{bad}`"));
        }
        if done_at.is_some() {
            if let Some(bad) = not_after.iter().find(|n| line.contains(*n)) {
                break Some(format!("`{bad}` after the expected lines"));
            }
        } else if next < expect.len() && matches(&line, expect[next]) {
            next += 1;
            if next == expect.len() {
                done_at = Some(Instant::now());
            }
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Ok(Run { lines, error })
}

/// Copies `elf` with the scenario's name patched into `HWTEST_SCENARIO`.
fn patch(elf: &Path, scenario: &str, out: &Path) -> Result<()> {
    const FIELD: usize = 32;
    if scenario.len() > FIELD {
        bail!("scenario name `{scenario}` is longer than {FIELD} bytes");
    }
    let mut data = fs::read(elf).with_context(|| format!("can't read {}", elf.display()))?;
    let offset = {
        let file = object::File::parse(&*data)?;
        let symbol = file
            .symbols()
            .find(|s| s.name() == Ok("HWTEST_SCENARIO"))
            .context("no HWTEST_SCENARIO in the firmware")?;
        let section = file.section_by_index(
            symbol
                .section_index()
                .context("HWTEST_SCENARIO has no section")?,
        )?;
        let (file_offset, _) = section
            .file_range()
            .context("HWTEST_SCENARIO is not stored in the file (in .bss?)")?;
        usize::try_from(file_offset + (symbol.address() - section.address()))?
    };
    let field = data
        .get_mut(offset..offset + FIELD)
        .context("HWTEST_SCENARIO is outside the file")?;
    field.fill(0);
    field[..scenario.len()].copy_from_slice(scenario.as_bytes());
    fs::write(out, data).with_context(|| format!("can't write {}", out.display()))
}

struct Outcome {
    lang: Lang,
    name: &'static str,
    result: Result<(), String>,
    seconds: u64,
    /// `bench`: ns per log line.
    bench: Option<u64>,
}

/// The builds of a language's scenario firmware a test run needs (copied to `out_dir`).
struct Firmware {
    debug: PathBuf,
    release: Option<PathBuf>,
    forced: Option<PathBuf>,
    unoptimized: Option<PathBuf>,
    /// The other chip's firmware (`wrong_chip`).
    other_chip: Option<PathBuf>,
}

impl Firmware {
    fn get(&self, build: Build) -> Result<&Path> {
        let elf = match build {
            Build::Debug => Some(&self.debug),
            Build::Release => self.release.as_ref(),
            Build::ReleaseForced => self.forced.as_ref(),
            Build::DebugUnoptimized => self.unoptimized.as_ref(),
        };
        elf.map(PathBuf::as_path)
            .context("that build of the firmware wasn't made")
    }
}

fn build_scenarios(
    board: Board,
    lang: Lang,
    out_dir: &Path,
    needs: impl Fn(Build) -> bool,
    needs_other_chip: bool,
) -> Result<Firmware> {
    // Each build is copied away right after it: in hwtest/rust the release and the
    // force-enable build go to the same path.
    let keep = |elf: PathBuf, copy: &str| -> Result<PathBuf> {
        let kept = out_dir.join(format!("{}-{copy}.elf", lang.name()));
        fs::copy(&elf, &kept).with_context(|| format!("can't copy {}", elf.display()))?;
        Ok(kept)
    };
    let get = |profile: Profile, forced: bool| -> Result<PathBuf> {
        match lang {
            Lang::Rust => {
                let features = if forced { "full,force-enable" } else { "full" };
                build_firmware(board, "hwtest", features, profile, Profiles::Hwtest)
            }
            Lang::C | Lang::Cpp => {
                let suffix = if forced { "_forced" } else { "" };
                Ok(build_c(board, profile)?.join(format!("hwtest_{}{suffix}.elf", lang.name())))
            }
        }
    };
    let rust_only = |what: &str| -> Result<()> {
        if lang != Lang::Rust {
            bail!("{what} is only built for Rust");
        }
        Ok(())
    };
    let debug = keep(get(Profile::Debug, false)?, "build-debug")?;
    let release = if needs(Build::Release) {
        Some(keep(get(Profile::Release, false)?, "build-release")?)
    } else {
        None
    };
    let forced = if needs(Build::ReleaseForced) {
        Some(keep(get(Profile::Release, true)?, "build-release-forced")?)
    } else {
        None
    };
    let unoptimized = if needs(Build::DebugUnoptimized) {
        rust_only("the unoptimized build")?;
        let elf = build_firmware(
            board,
            "hwtest",
            "full",
            Profile::Debug,
            Profiles::CargoDefaults,
        )?;
        Some(keep(elf, "build-unoptimized")?)
    } else {
        None
    };
    let other_chip = if needs_other_chip {
        rust_only("the other chip's firmware")?;
        let elf = build_firmware(
            board.other(),
            "hwtest",
            "full",
            Profile::Debug,
            Profiles::Hwtest,
        )?;
        Some(keep(elf, "build-other-chip")?)
    } else {
        None
    };
    Ok(Firmware {
        debug,
        release,
        forced,
        unoptimized,
        other_chip,
    })
}

fn hw_test(board: Board, langs: &[Lang], with_sizes: bool, only: &[&str]) -> Result<()> {
    let cli = build_cli()?;
    let selected: Vec<&Scenario> = SCENARIOS
        .iter()
        .filter(|s| only.is_empty() || only.contains(&s.name))
        .collect();
    if selected.is_empty() {
        bail!("no such scenario: {}", only.join(", "));
    }
    let out_dir = root().join("target/hwtest").join(board.name());
    fs::create_dir_all(&out_dir)?;

    let mut report = format!("# rp-unprobe hardware test: {}\n", board.title());
    let mut size_differs = Vec::new();
    let mut outcomes = Vec::new();
    for &lang in langs {
        if with_sizes {
            let sizes = Sizes::measure(board, lang)?;
            sizes.print();
            size_differs.extend(
                sizes
                    .release_differs()
                    .into_iter()
                    .map(|v| format!("{} `{v}`", lang.name())),
            );
            let _ = write!(report, "\n{}", sizes.markdown());
        }
        let here: Vec<&Scenario> = selected
            .iter()
            .copied()
            .filter(|s| s.runs_in(lang))
            .collect();
        if here.is_empty() {
            continue;
        }
        let firmware = build_scenarios(
            board,
            lang,
            &out_dir,
            |build| here.iter().any(|s| s.build == build),
            here.iter().any(|s| s.name == "wrong_chip"),
        )?;
        println!(
            "\n== Scenarios ({}, {}): plug in the board, nothing else to do",
            board.name(),
            lang.name()
        );
        for s in here {
            if s.rp2350_only && !board.rp2350() {
                outcomes.push(Outcome {
                    lang,
                    name: s.name,
                    result: Err("skipped (RP2350 only)".to_string()),
                    seconds: 0,
                    bench: None,
                });
                continue;
            }
            let elf = firmware.get(s.build)?;
            let patched = out_dir.join(format!("{}-{}.elf", lang.name(), s.name));
            patch(elf, s.name, &patched)?;
            println!("-- {} {}", lang.name(), s.name);
            let start = Instant::now();
            let run = run_scenario(&cli, lang, s, &patched, &firmware, &out_dir)?;
            if let Err(why) = &run.result {
                println!("   FAILED: {why}");
            }
            outcomes.push(Outcome {
                lang,
                name: s.name,
                result: run.result,
                seconds: start.elapsed().as_secs(),
                bench: bench_ns(&run.lines),
            });
        }
    }

    let failed = results(board, &outcomes, &mut report);
    let report_path = out_dir.join("report.md");
    fs::write(&report_path, &report)
        .with_context(|| format!("can't write {}", report_path.display()))?;
    println!("\nReport: {}", report_path.display());

    if !size_differs.is_empty() {
        println!(
            "sizes: release builds differ from the one without rp-unprobe: {}",
            size_differs.join(", ")
        );
    }
    match (failed, size_differs.is_empty()) {
        (0, true) => {}
        (0, false) => bail!("a release build differs from the one without rp-unprobe"),
        (n, true) => bail!("{n} scenario(s) failed"),
        (n, false) => bail!(
            "{n} scenario(s) failed, and a release build differs from the one without rp-unprobe"
        ),
    }
    println!("All passed.");
    Ok(())
}

/// Prints the results (and the time per log line), and adds them to the report; returns how
/// many scenarios failed.
fn results(board: Board, outcomes: &[Outcome], report: &mut String) -> usize {
    println!("\n== Results ({})", board.name());
    report.push_str(
        "\n## Scenarios\n\n| Language | Scenario | Seconds | Result |\n|---|---|---:|---|\n",
    );
    let mut failed = 0;
    for o in outcomes {
        let status = match &o.result {
            Ok(()) => "ok".to_string(),
            Err(why) if why.starts_with("skipped") => why.clone(),
            Err(why) => {
                failed += 1;
                format!("FAILED: {why}")
            }
        };
        println!(
            "{:<5} {:<22} {:>4}s  {status}",
            o.lang.name(),
            o.name,
            o.seconds
        );
        let first_line = status.lines().next().unwrap_or_default();
        let _ = writeln!(
            report,
            "| {} | {} | {} | {first_line} |",
            o.lang.title(),
            o.name,
            o.seconds
        );
    }
    let bench: Vec<&Outcome> = outcomes.iter().filter(|o| o.bench.is_some()).collect();
    if !bench.is_empty() {
        println!("\n== Time per log line (`bench`: a line with 3 numbers, into the buffer)");
        report.push_str(
            "\n## Time per log line\n\n`bench`: `info(\"hwtest bench {} {} {}\", ...)` into the \
             buffer (formatting included), averaged over 50 lines.\n\n| Language | ns per line \
             |\n|---|---:|\n",
        );
        for o in bench {
            let ns = o.bench.unwrap_or_default();
            println!("{:<5} {ns:>7} ns", o.lang.name());
            let _ = writeln!(report, "| {} | {ns} |", o.lang.title());
        }
    }
    failed
}

/// What a scenario showed, and whether it passed (`Err` with the reason and the log).
struct Checked {
    result: Result<(), String>,
    lines: Vec<String>,
}

impl Checked {
    fn failed(why: &str, lines: Vec<String>) -> Self {
        Self {
            result: Err(with_log(why, &lines)),
            lines,
        }
    }
}

/// Runs one scenario.
fn run_scenario(
    cli: &Path,
    lang: Lang,
    s: &Scenario,
    elf: &Path,
    firmware: &Firmware,
    out_dir: &Path,
) -> Result<Checked> {
    match s.name {
        "cli" => return cli_scenario(cli, elf, out_dir),
        "wrong_chip" => {
            let other = firmware
                .other_chip
                .as_ref()
                .context("the other chip's firmware")?;
            return wrong_chip(cli, elf, other);
        }
        _ => {}
    }
    let mut command = Command::new(cli);
    command.arg("run");
    let log_file = out_dir.join(format!("{}-log_file.log", lang.name()));
    match s.name {
        "log_file" => {
            let _ = fs::remove_file(&log_file);
            command.arg("--log-file").arg(&log_file);
        }
        "release" => {
            command.args(["--timeout", "10"]);
        }
        _ => {}
    }
    command.arg(elf);
    let expect: Vec<String> = s
        .expect
        .iter()
        .map(|e| e.replace("{src}", lang.src()))
        .collect();
    let expect: Vec<&str> = expect.iter().map(String::as_str).collect();
    let run = run_cli(command, &expect, s.not_after, s.never)?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(&why, run.lines));
    }
    if let Some(check) = s.check {
        if let Err(why) = check(&run.lines) {
            return Ok(Checked::failed(&why, run.lines));
        }
    }

    match s.name {
        // The log file has what was shown, plus the CLI's own notes.
        "log_file" => {
            let text = fs::read_to_string(&log_file).unwrap_or_default();
            for want in ["--- unprobe started ", "--- connected: ", LOG_INFO] {
                if !text.contains(want) {
                    return Ok(Checked::failed(
                        &format!("the log file has no `{want}`"),
                        run.lines,
                    ));
                }
            }
        }
        // `unprobe reset` restarts the firmware: it boots again, freshly.
        "reset" => {
            let mut command = Command::new(cli);
            command.arg("reset");
            let reset = run_cli(
                command,
                &["resetting", "HWTEST boot reset uptime_ms="],
                &[],
                &[],
            )?;
            if let Some(why) = reset.error {
                return Ok(Checked::failed(
                    &format!("unprobe reset: {why}"),
                    reset.lines,
                ));
            }
            let uptime = reset
                .lines
                .iter()
                .find_map(|l| l.split("uptime_ms=").nth(1))
                .and_then(|v| v.trim().parse::<u64>().ok());
            if uptime.is_none_or(|ms| ms >= 5000) {
                return Ok(Checked::failed(
                    &format!("not a fresh boot after the reset (uptime {uptime:?} ms)"),
                    reset.lines,
                ));
            }
        }
        _ => {}
    }
    Ok(Checked {
        result: Ok(()),
        lines: run.lines,
    })
}

/// `cli`: the CLI's other commands and options. Flash only (`run --no-monitor`), then
/// connect (`monitor --elf --timestamp --log-file --log-per-run`), then `reboot` into BOOTSEL.
fn cli_scenario(cli: &Path, elf: &Path, out_dir: &Path) -> Result<Checked> {
    let mut command = Command::new(cli);
    command.args(["run", "--no-monitor"]).arg(elf);
    let run = run_cli(command, &[], &[], &["Waiting for USB serial log"])?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(
            &format!("run --no-monitor: {why}"),
            run.lines,
        ));
    }
    if !run.lines.iter().any(|l| l.contains("Flash complete")) {
        return Ok(Checked::failed("run --no-monitor didn't flash", run.lines));
    }

    let logs = out_dir.join("cli-logs");
    let _ = fs::remove_dir_all(&logs);
    fs::create_dir_all(&logs)?;
    let mut command = Command::new(cli);
    command
        .args(["monitor", "--timestamp", "--log-per-run", "--elf"])
        .arg(elf)
        .arg("--log-file")
        .arg(logs.join("cli.log"));
    let run = run_cli(command, &["HWTEST boot cli", "HWTEST done cli"], &[], &[])?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(&format!("monitor: {why}"), run.lines));
    }
    // --timestamp: "12:34:56.789 [INFO] HWTEST boot cli"
    let boot = run
        .lines
        .iter()
        .find(|l| l.contains("HWTEST boot cli"))
        .map_or("", String::as_str);
    let stamp: Vec<char> = boot.chars().take(12).collect();
    let is_time = stamp.len() == 12
        && stamp.iter().enumerate().all(|(i, c)| match i {
            2 | 5 => *c == ':',
            8 => *c == '.',
            _ => c.is_ascii_digit(),
        });
    if !is_time {
        return Ok(Checked::failed(
            &format!("--timestamp: no time at the start of `{boot}`"),
            run.lines,
        ));
    }
    // --log-per-run: a file of its own, `<date>-<time>-cli.log`.
    let files: Vec<PathBuf> = fs::read_dir(&logs)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    let per_run = files.iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("-cli.log") && n != "cli.log")
    });
    let Some(per_run) = per_run else {
        return Ok(Checked::failed(
            &format!("--log-per-run: no <time>-cli.log in {}", logs.display()),
            run.lines,
        ));
    };
    if !fs::read_to_string(per_run)
        .unwrap_or_default()
        .contains("HWTEST boot cli")
    {
        return Ok(Checked::failed(
            &format!("{} has no `HWTEST boot cli`", per_run.display()),
            run.lines,
        ));
    }

    let mut command = Command::new(cli);
    command.arg("reboot");
    let run = run_cli(command, &["BOOTSEL drive:"], &[], &[])?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(&format!("reboot: {why}"), run.lines));
    }
    Ok(Checked {
        result: Ok(()),
        lines: run.lines,
    })
}

/// `wrong_chip`: the other chip's firmware is refused, and the board stays in BOOTSEL (the
/// next flash finds the drive, without rebooting a running firmware).
fn wrong_chip(cli: &Path, elf: &Path, other: &Path) -> Result<Checked> {
    let mut command = Command::new(cli);
    command.arg("run").arg(other);
    let run = run_cli(command, &["but the board is an"], &[], &["Flash complete"])?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(
            &format!("other chip's ELF: {why}"),
            run.lines,
        ));
    }
    // Then the right one, up to its first line: the board must still be in BOOTSEL, and is
    // left running with its port up, like after any other scenario.
    let mut command = Command::new(cli);
    command.arg("run").arg(elf);
    let run = run_cli(
        command,
        &["Flash complete", "HWTEST boot wrong_chip"],
        &[],
        &["Running firmware found"],
    )?;
    if let Some(why) = run.error {
        return Ok(Checked::failed(
            &format!("the right ELF after the wrong one: {why}"),
            run.lines,
        ));
    }
    Ok(Checked {
        result: Ok(()),
        lines: run.lines,
    })
}

/// The reason plus the last lines of the log, for a failed scenario.
fn with_log(why: &str, lines: &[String]) -> String {
    let mut text = why.to_string();
    for line in lines.iter().rev().take(15).rev() {
        let _ = write!(text, "\n      | {line}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn patterns_match_parts_in_order() {
        assert!(matches(
            "[HARDFAULT] bus fault on core 1",
            "[HARDFAULT]…on core 1"
        ));
        assert!(!matches("on core 1 [HARDFAULT]", "[HARDFAULT]…on core 1"));
        assert!(matches("  └─ PC main @ main.c:12", "└─ PC …main.c:"));
        assert!(matches(
            "[INFO] hwtest long 0000...",
            "hwtest long 000…0..."
        ));
        assert!(!matches("[INFO] hwtest long 0000", "hwtest long 000…0..."));
    }

    #[test]
    fn stack_lines_are_checked() {
        assert!(check_stack(&lines(&["[INFO] hwtest stack: 1200 of 8192 bytes"])).is_ok());
        assert!(check_stack(&lines(&["[INFO] hwtest stack: 0 of 8192 bytes"])).is_err());
        assert!(check_stack(&lines(&["[INFO] hwtest stack: 9000 of 8192 bytes"])).is_err());
        assert!(check_stack(&lines(&["[ERROR] hwtest stack: unknown"])).is_err());
    }

    #[test]
    fn buffer_full_counts_every_flood_line() {
        let long = format!("[INFO] hwtest long {}...", "0".repeat(2020));
        let mut shown = vec![long];
        shown.extend((0..150).map(|i| format!("[INFO] hwtest flood {i}")));
        shown.push("[unprobe] 50 messages dropped (log buffer full)".to_string());
        assert!(check_buffer_full(&shown).is_ok());
        shown.pop();
        shown.push("[unprobe] 49 messages dropped (log buffer full)".to_string());
        assert!(check_buffer_full(&shown).is_err());
    }

    #[test]
    fn bench_is_read() {
        let log = lines(&["[INFO] HWTEST bench ns_per_line=12345"]);
        assert_eq!(bench_ns(&log), Some(12345));
    }
}
