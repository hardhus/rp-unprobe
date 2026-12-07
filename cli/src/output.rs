//! Writes the log to the screen line by line: optional host timestamps, and source locations
//! for the addresses in crash reports (looked up in the ELF's debug info). Rust panics carry
//! their location in the text; C panics from the Pico SDK's `panic()` or `abort()` carry the
//! calling address instead.

use std::fs::{File, OpenOptions};
use std::io::{Stdout, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Local};

pub const DEFAULT_TIME_FORMAT: &str = "%H:%M:%S%.3f";
/// `--log-per-run`: the start time in front of the file name.
pub const DEFAULT_FILE_TIME_FORMAT: &str = "%Y%m%d-%H%M%S";

/// How the firmware (Rust and C) starts a crash report line: a panic, or a HardFault (with a
/// stack overflow, on the RP2350). Their `PC=`/`LR=` addresses get source locations.
const CRASH_REPORTS: [&[u8]; 2] = [b"[PANIC]", b"[HARDFAULT]"];

/// Checks a strftime format up front, so a typo is an error instead of a panic later.
pub fn parse_time_format(s: &str) -> Result<String, String> {
    if StrftimeItems::new(s).any(|i| matches!(i, Item::Error)) {
        return Err(format!(
            "invalid time format `{s}` (strftime syntax, e.g. \"{DEFAULT_TIME_FORMAT}\")"
        ));
    }
    Ok(s.to_string())
}

/// `--log-per-run`: `logs/night.log` -> `logs/20261120-031245-night.log`, a new file for
/// each run, named by its start time.
pub fn per_run_path(path: &Path, time_format: &str, start: DateTime<Local>) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "unprobe.log".into(), |n| n.to_string_lossy());
    path.with_file_name(format!("{}-{name}", start.format(time_format)))
}

/// The log as it is shown: on `screen` (stdout), and in the `--log-file` if there is one.
pub struct Output<W: Write = Stdout> {
    screen: W,
    timestamp: Option<String>,
    /// `--log-file`: a copy of everything shown, plus connects/disconnects.
    file: Option<File>,
    elf: Option<PathBuf>,
    /// The ELF's debug info, loaded at the first crash report.
    symbols: Option<addr2line::Loader>,
    /// `--lib-dir`s.
    lib_dirs: Vec<LibDir>,
    line: Vec<u8>,
    /// When the first byte of the current line arrived.
    started: Option<DateTime<Local>>,
}

/// A `--lib-dir`: source files under it are library code, not the user's.
struct LibDir {
    /// Absolute, with `/` separators and no trailing one (like paths in the debug info,
    /// after [`slashes`]).
    dir: String,
    /// Its last component, shown in front of the path inside it: `pico-sdk/src/...`.
    name: String,
}

impl LibDir {
    fn new(dir: &Path) -> Self {
        let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let dir = slashes(&absolute.to_string_lossy())
            .trim_end_matches('/')
            .to_string();
        let name = dir.rsplit('/').next().unwrap_or_default().to_string();
        Self { dir, name }
    }

    /// `file`'s path inside this directory, if it is in it. Windows paths ignore case.
    fn inside<'a>(&self, file: &'a str) -> Option<&'a str> {
        let head = file.get(..self.dir.len())?;
        let same = if cfg!(windows) {
            head.eq_ignore_ascii_case(&self.dir)
        } else {
            head == self.dir
        };
        if same {
            file[self.dir.len()..].strip_prefix('/')
        } else {
            None
        }
    }
}

/// `\` -> `/`: paths in the debug info can have either, even mixed.
fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

impl<W: Write> Output<W> {
    pub fn new(
        screen: W,
        timestamp: Option<String>,
        log_file: Option<&Path>,
        elf: Option<PathBuf>,
        lib_dirs: &[PathBuf],
    ) -> Result<Self> {
        // Appended to, never overwritten: an earlier run (e.g. overnight) is never lost.
        let file = match log_file {
            Some(path) => {
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("can't open the log file {}", path.display()))?;
                let now = Local::now().format("%Y-%m-%d %H:%M:%S");
                write!(file, "--- unprobe started {now} ---\r\n")?;
                Some(file)
            }
            None => None,
        };
        Ok(Self {
            screen,
            timestamp,
            file,
            elf,
            symbols: None,
            lib_dirs: lib_dirs.iter().map(|d| LibDir::new(d)).collect(),
            line: Vec::new(),
            started: None,
        })
    }

    /// A message from the CLI itself (already shown on stderr): goes to the log file only.
    pub fn note(&mut self, text: &str) -> Result<()> {
        if let Some(file) = &mut self.file {
            if let Some(fmt) = &self.timestamp {
                write!(file, "{} ", Local::now().format(fmt))?;
            }
            write!(file, "{text}\r\n")?;
            file.flush()?;
        }
        Ok(())
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        for &b in data {
            if self.started.is_none() {
                self.started = Some(Local::now());
            }
            self.line.push(b);
            if b == b'\n' {
                self.end_line()?;
            }
        }
        Ok(())
    }

    /// Writes out a partial line (e.g. when the device disconnects).
    pub fn flush(&mut self) -> Result<()> {
        if !self.line.is_empty() {
            self.line.extend_from_slice(b"\r\n");
            self.end_line()?;
        }
        Ok(())
    }

    fn end_line(&mut self) -> Result<()> {
        let mut out = Vec::with_capacity(self.line.len() + 32);
        if let (Some(fmt), Some(t)) = (&self.timestamp, self.started) {
            write!(out, "{} ", t.format(fmt))?;
        }
        out.extend_from_slice(&self.line);
        if CRASH_REPORTS.iter().any(|tag| self.line.starts_with(tag)) {
            let text = String::from_utf8_lossy(&self.line).into_owned();
            self.resolve(&mut out, &text)?;
        }
        self.screen.write_all(&out)?;
        self.screen.flush()?;
        // Flushed line by line, so the file is complete whenever the run ends.
        if let Some(file) = &mut self.file {
            file.write_all(&out)?;
            file.flush()?;
        }
        self.line.clear();
        self.started = None;
        Ok(())
    }

    fn resolve(&mut self, out: &mut impl Write, report: &str) -> Result<()> {
        let Some(elf) = &self.elf else {
            return Ok(());
        };
        let addresses = addresses(report);
        if addresses.is_empty() {
            return Ok(());
        }
        let symbols = match &mut self.symbols {
            Some(symbols) => symbols,
            empty @ None => match addr2line::Loader::new(elf) {
                Ok(loaded) => empty.insert(loaded),
                Err(e) => {
                    writeln!(out, "  (can't read debug info from {}: {e})", elf.display())?;
                    // Don't try again at every report.
                    self.elf = None;
                    return Ok(());
                }
            },
        };
        for (name, addr) in addresses {
            // LR is a return address with the Thumb bit set: look up the call itself.
            let probe = if name == "LR" {
                (addr & !1).wrapping_sub(2)
            } else {
                addr
            };
            let note = if name == "LR" {
                " (return address, can be stale)"
            } else {
                ""
            };
            let Ok(frames) = locate(symbols, probe, &self.lib_dirs) else {
                // No line info (e.g. a precompiled C/C++ library): at least the function.
                if let Some(sym) = symbols.find_symbol(probe) {
                    let sym = addr2line::demangle_auto(sym.into(), None);
                    writeln!(out, "  └─ {name} {}{note}", strip_hash(&sym))?;
                }
                continue;
            };
            writeln!(out, "  └─ {name} {}{note}", frames[0].text)?;
            // Inside a library function (often inlined): also show where your code called it.
            if frames[0].library {
                if let Some(own) = frames.iter().find(|f| !f.library) {
                    writeln!(out, "        in {}", own.text)?;
                }
            }
        }
        Ok(())
    }
}

/// `PC=0x...` and `LR=0x...` in a report line. `EXC_RETURN` values (0xFxxxxxxx) and addresses
/// the report marks as `is not code` (a jump to nowhere) are skipped.
fn addresses(report: &str) -> Vec<(&'static str, u64)> {
    let mut found = Vec::new();
    for name in ["PC", "LR"] {
        let key = format!("{name}=0x");
        if let Some(pos) = report.find(&key) {
            let rest = &report[pos + key.len()..];
            let hex: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
            if rest[hex.len()..].starts_with(" is not code") {
                continue;
            }
            if let Ok(a) = u64::from_str_radix(&hex, 16) {
                if a < 0xf000_0000 {
                    found.push((name, a));
                }
            }
        }
    }
    found
}

struct Frame {
    /// `function @ file:line`
    text: String,
    /// Library code: the standard library, a dependency, the Pico SDK or a `--lib-dir`.
    library: bool,
}

/// The frames at the address, innermost (inlined) first.
fn locate(symbols: &addr2line::Loader, addr: u64, lib_dirs: &[LibDir]) -> Result<Vec<Frame>> {
    let err = |e: addr2line::gimli::Error| anyhow::anyhow!("{e}");
    let mut iter = symbols
        .find_frames(addr)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut frames = Vec::new();
    while let Some(frame) = iter.next().map_err(err)? {
        let func = frame
            .function
            .as_ref()
            .and_then(|f| f.demangle().ok().map(std::borrow::Cow::into_owned))
            .or_else(|| {
                symbols
                    .find_symbol(addr)
                    .map(|sym| addr2line::demangle_auto(sym.into(), None).into_owned())
            })
            .unwrap_or_else(|| "?".to_string());
        let func = task_name(strip_hash(&func));
        let (text, library) = match frame.location.and_then(|l| Some((l.file?, l.line?))) {
            Some((file, line)) => {
                let (path, library) = short_path(file, lib_dirs);
                (format!("{func} @ {path}:{line}"), library)
            }
            None => (func, true),
        };
        frames.push(Frame { text, library });
    }
    if frames.is_empty() {
        bail!("no debug info");
    }
    Ok(frames)
}

/// The body of an embassy task: `app::__blink_task::__blink_task_inner_function::{closure#0}`
/// -> `app::blink` (`main` for `#[embassy_executor::main]`).
fn task_name(name: &str) -> String {
    const INNER: &str = "_task_inner_function::{closure#0}";
    let Some(end) = name.find(INNER) else {
        return name.to_string();
    };
    let head = &name[..end];
    // head = "app::__blink_task::__blink"
    let Some((prefix, inner)) = head.rsplit_once("::") else {
        return name.to_string();
    };
    let prefix = prefix.rsplit_once("::").map_or("", |(p, _)| p);
    let task = inner.trim_start_matches('_');
    let task = if task == "embassy_main" { "main" } else { task };
    let rest = &name[end + INNER.len()..];
    match prefix {
        "" => format!("{task}{rest}"),
        _ => format!("{prefix}::{task}{rest}"),
    }
}

/// `blinky::main::h1234abcd...` -> `blinky::main`
fn strip_hash(name: &str) -> &str {
    match name.rsplit_once("::h") {
        Some((head, hash)) if hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) => {
            head
        }
        _ => name,
    }
}

/// Shortens paths, and tells library code (true) from the user's: `<name>/...` inside a
/// `--lib-dir`; else relative to the current directory; `core/src/...` for the standard
/// library, `crate-1.2.3/src/...` for crates.io dependencies, `repo/src/...` for git
/// dependencies, `pico-sdk/src/...` for the Pico SDK.
fn short_path(file: &str, lib_dirs: &[LibDir]) -> (String, bool) {
    // First, so that a library inside the project (e.g. vendored) still counts as one.
    let absolute = slashes(file);
    for lib in lib_dirs {
        if let Some(rest) = lib.inside(&absolute) {
            return (format!("{}/{rest}", lib.name), true);
        }
    }
    let rel = std::env::current_dir().ok().and_then(|cwd| {
        Path::new(file)
            .strip_prefix(cwd)
            .ok()
            .map(|p| p.display().to_string())
    });
    let path = slashes(&rel.unwrap_or_else(|| file.to_string()));
    // Without --lib-dir, the Pico SDK by its usual folder name: its own checkout
    // (`.../pico-sdk/src/...`) or fetched by CMake (`_deps/pico_sdk-src/src/...`).
    for marker in ["/pico-sdk/", "/pico_sdk-src/"] {
        if let Some(pos) = path.find(marker) {
            return (format!("pico-sdk/{}", &path[pos + marker.len()..]), true);
        }
    }
    for marker in [
        "/rustlib/src/rust/library/",
        "/registry/src/",
        "/git/checkouts/",
    ] {
        if let Some(pos) = path.find(marker) {
            let rest = &path[pos + marker.len()..];
            let short = match marker {
                // One more level: the index directory.
                "/registry/src/" => rest.split_once('/').map_or(rest, |(_, r)| r).to_string(),
                // `repo-<hash>/<rev>/src/...` -> `repo/src/...`
                "/git/checkouts/" => match rest.splitn(3, '/').collect::<Vec<_>>()[..] {
                    [repo, _rev, file] => {
                        let name = repo.rsplit_once('-').map_or(repo, |(n, _)| n);
                        format!("{name}/{file}")
                    }
                    _ => rest.to_string(),
                },
                _ => rest.to_string(),
            };
            return (short, true);
        }
    }
    (path, false)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn time_format_is_checked() {
        assert_eq!(parse_time_format("%H:%M").as_deref(), Ok("%H:%M"));
        assert!(parse_time_format(DEFAULT_TIME_FORMAT).is_ok());
        assert!(parse_time_format("%Q").is_err());
    }

    #[test]
    fn addresses_of_a_hardfault_report() {
        let r = "[HARDFAULT] PC=0x10001234 LR=0x10000ff1 xPSR=0x61000000";
        assert_eq!(addresses(r), [("PC", 0x1000_1234), ("LR", 0x1000_0ff1)]);
    }

    #[test]
    fn addresses_skip_exc_return_and_non_code() {
        let r = "[HARDFAULT] PC=0x10001234 LR=0xfffffff9";
        assert_eq!(addresses(r), [("PC", 0x1000_1234)]);
        let r = "[HARDFAULT] PC=0x00000000 is not code LR=0x10000ff1";
        assert_eq!(addresses(r), [("LR", 0x1000_0ff1)]);
        assert_eq!(addresses("[PANIC] at src/main.rs:12:5"), []);
    }

    #[test]
    fn hash_is_stripped() {
        assert_eq!(
            strip_hash("blinky::main::h0123456789abcdef"),
            "blinky::main"
        );
        // Not a 16-digit hex hash: kept.
        assert_eq!(strip_hash("blinky::helper"), "blinky::helper");
        assert_eq!(strip_hash("a::h0123"), "a::h0123");
    }

    #[test]
    fn embassy_task_names() {
        assert_eq!(
            task_name("app::__blink_task::__blink_task_inner_function::{closure#0}"),
            "app::blink"
        );
        assert_eq!(
            task_name("app::__embassy_main_task::__embassy_main_task_inner_function::{closure#0}"),
            "app::main"
        );
        assert_eq!(task_name("app::helper"), "app::helper");
    }

    #[test]
    fn library_paths_are_shortened() {
        let cases = [
            (
                r"C:\Users\u\.rustup\toolchains\stable\lib\rustlib\src\rust\library\core\src\panicking.rs",
                "core/src/panicking.rs",
            ),
            (
                "/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-rp-0.10.0/src/lib.rs",
                "embassy-rp-0.10.0/src/lib.rs",
            ),
            (
                "/home/u/.cargo/git/checkouts/embassy-1a2b3c4d/5e6f7a8/embassy-rp/src/lib.rs",
                "embassy/embassy-rp/src/lib.rs",
            ),
            (
                "/opt/pico-sdk/src/rp2_common/pico_platform_panic/panic.c",
                "pico-sdk/src/rp2_common/pico_platform_panic/panic.c",
            ),
            (
                "/w/build/_deps/pico_sdk-src/src/common/pico_sync/mutex.c",
                "pico-sdk/src/common/pico_sync/mutex.c",
            ),
        ];
        for (file, short) in cases {
            assert_eq!(short_path(file, &[]), (short.to_string(), true), "{file}");
        }
    }

    #[test]
    fn own_paths_are_not_library() {
        let (path, library) = short_path("/nowhere/app/src/main.rs", &[]);
        assert_eq!(path, "/nowhere/app/src/main.rs");
        assert!(!library);
    }

    /// A `--lib-dir` as it is after `LibDir::new` (which also makes it absolute).
    fn lib_dir(dir: &str) -> LibDir {
        LibDir {
            dir: dir.to_string(),
            name: dir.rsplit('/').next().unwrap().to_string(),
        }
    }

    #[test]
    fn lib_dirs_are_library_under_any_name() {
        let libs = [lib_dir("/opt/sdk-2.1"), lib_dir("/w/FreeRTOS-Kernel")];
        assert_eq!(
            short_path("/opt/sdk-2.1/src/rp2_common/hardware_irq/irq.c", &libs),
            (
                "sdk-2.1/src/rp2_common/hardware_irq/irq.c".to_string(),
                true
            )
        );
        assert_eq!(
            short_path(r"\w\FreeRTOS-Kernel\tasks.c", &libs),
            ("FreeRTOS-Kernel/tasks.c".to_string(), true)
        );
        // Only whole directory names: /opt/sdk-2.10 is not inside /opt/sdk-2.1.
        assert!(!short_path("/opt/sdk-2.10/x.c", &libs).1);
        assert!(!short_path("/w/app/main.c", &libs).1);
    }

    #[cfg(windows)]
    #[test]
    fn lib_dirs_ignore_case_on_windows() {
        let libs = [LibDir::new(Path::new(r"C:\Pico\pico-sdk\"))];
        assert_eq!(libs[0].dir, "C:/Pico/pico-sdk");
        assert_eq!(
            short_path(r"c:\pico\PICO-SDK\src\common\x.c", &libs),
            ("pico-sdk/src/common/x.c".to_string(), true)
        );
    }

    #[test]
    fn lines_are_shown_when_complete() {
        let mut out = Output::new(Vec::new(), None, None, None, &[]).unwrap();
        out.write(b"partial").unwrap();
        assert_eq!(out.screen, b"");
        out.write(b" line\r\nnext").unwrap();
        assert_eq!(out.screen, b"partial line\r\n");
        // A disconnect ends the partial line.
        out.flush().unwrap();
        assert_eq!(out.screen, b"partial line\r\nnext\r\n");
    }

    #[test]
    fn timestamps_prefix_each_line() {
        let mut out = Output::new(Vec::new(), Some("<%Y>".to_string()), None, None, &[]).unwrap();
        out.write(b"a\r\nb\r\n").unwrap();
        let year = Local::now().format("%Y").to_string();
        assert_eq!(
            String::from_utf8(out.screen).unwrap(),
            format!("<{year}> a\r\n<{year}> b\r\n")
        );
    }

    #[test]
    fn crash_report_without_elf_is_shown_as_is() {
        let mut out = Output::new(Vec::new(), None, None, None, &[]).unwrap();
        out.write(b"[HARDFAULT] PC=0x10001234\r\n").unwrap();
        assert_eq!(out.screen, b"[HARDFAULT] PC=0x10001234\r\n");
    }

    #[test]
    fn unreadable_elf_is_reported_once() {
        let elf = PathBuf::from("does-not-exist.elf");
        let mut out = Output::new(Vec::new(), None, None, Some(elf), &[]).unwrap();
        out.write(b"[PANIC] PC=0x10001234\r\n[PANIC] PC=0x10001234\r\n")
            .unwrap();
        let text = String::from_utf8(out.screen).unwrap();
        assert_eq!(text.matches("can't read debug info").count(), 1, "{text}");
    }

    /// A log file path in the temp directory, unique to this test.
    fn temp_log(test: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("unprobe-{test}-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn log_file_gets_lines_and_notes() {
        let path = temp_log("lines");
        let mut out = Output::new(Vec::new(), None, Some(&path), None, &[]).unwrap();
        out.note("--- connected ---").unwrap();
        out.write(b"[INFO] hello\r\n").unwrap();
        // Notes go to the file only (they are already on stderr).
        assert_eq!(out.screen, b"[INFO] hello\r\n");
        drop(out);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let lines: Vec<_> = text.split_terminator("\r\n").collect();
        assert!(lines[0].starts_with("--- unprobe started "), "{text}");
        assert_eq!(lines[1..], ["--- connected ---", "[INFO] hello"]);
    }

    #[test]
    fn log_file_is_appended_to() {
        let path = temp_log("append");
        for run in ["first", "second"] {
            let mut out = Output::new(Vec::new(), None, Some(&path), None, &[]).unwrap();
            out.write(format!("{run}\r\n").as_bytes()).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(text.matches("--- unprobe started ").count(), 2, "{text}");
        assert!(
            text.contains("first\r\n") && text.contains("second\r\n"),
            "{text}"
        );
    }

    #[test]
    fn per_run_file_names() {
        let start = Local.with_ymd_and_hms(2026, 11, 20, 3, 12, 45).unwrap();
        assert_eq!(
            per_run_path(Path::new("logs/night.log"), DEFAULT_FILE_TIME_FORMAT, start),
            Path::new("logs/20261120-031245-night.log")
        );
        assert_eq!(
            per_run_path(Path::new("night.log"), "%H%M", start),
            Path::new("0312-night.log")
        );
    }
}
