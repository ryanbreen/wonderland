//! stdbuf(1). Pass canonical byte counts to both standard stream runtimes.
#![forbid(unsafe_code)]
use bu_run::*;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Linux has a loader that takes a library from LD_PRELOAD, which is made for
/// these two processors.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
mod preload;
#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
mod preload {
    pub fn setting(_: Option<&std::ffi::OsStr>) -> Option<std::ffi::OsString> {
        None
    }
}

/// The mode for the environment, or why there is none.
fn mode(value: &OsStr) -> Result<String, &'static str> {
    let s = value.to_str().ok_or("")?;
    if s == "L" {
        return Ok(s.into());
    }
    let s = s.trim_start();
    if s.starts_with('-') {
        return Err(": No such file or directory");
    }
    let s = s.strip_prefix('+').unwrap_or(s);
    let i = s.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, unit) = s.split_at(i);
    let (power, base) = match unit.as_bytes() {
        [] if i > 0 => (0, 1),
        [] => return Err(""),
        [c, tail @ ..] => {
            let c = if *c == b'k' { b'K' } else { *c };
            let power = b"KMGTPEZYRQ".iter().position(|&u| u == c).ok_or("")? + 1;
            match tail {
                b"" | b"iB" => (power, 1024),
                b"B" => (power, 1000),
                _ => return Err(""),
            }
        }
    };
    // A unit alone stands for one of it.
    let mut count = if i == 0 {
        Some(1)
    } else {
        digits.parse::<usize>().ok()
    };
    for _ in 0..power {
        count = count.and_then(|n| n.checked_mul(base));
    }
    count
        .filter(|&n| n <= isize::MAX as usize)
        .map(|n| n.to_string())
        .ok_or(": Value too large for defined data type")
}

/// Whether the program is sure to ignore the settings. Wonderland's programs
/// and Breenix's C library hold one of two names, a program that names Breenix's
/// loader has that library loaded, and a script is judged by its interpreter.
/// What cannot be read or started, such as a pipe, is left to exec.
fn ignores(command: &OsStr) -> bool {
    let Some(path) = locate(command) else {
        return false;
    };
    let mut program = contents(&path);
    // An interpreter can itself be a script, but not without end.
    for _ in 0..4 {
        let Some(line) = program.strip_prefix(b"#!") else {
            break;
        };
        let line = line.split(|&b| b == b'\n').next().unwrap_or_default();
        let mut words = line.split(|b| b" \t".contains(b)).filter(|w| !w.is_empty());
        let interpreter = OsString::from_vec(words.next().unwrap_or_default().to_vec());
        program = contents(Path::new(&interpreter));
    }
    let holds = |name: &[u8]| program.windows(name.len()).any(|part| part == name);
    let reads = [&b"(Wonderland)"[..], b"_STDBUF_", b"/lib/ld-breenix.so"];
    !program.is_empty() && !reads.into_iter().any(holds)
}

/// The file that exec would run.
fn locate(command: &OsStr) -> Option<PathBuf> {
    if command.as_bytes().contains(&b'/') {
        return Some(command.into());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(command))
        .find(|file| executable(file))
}

fn executable(file: &Path) -> bool {
    file.is_file()
        && bu_sys::check_access(file.as_os_str().as_bytes(), bu_sys::Access::EXECUTE).is_ok()
}

fn contents(program: &Path) -> Vec<u8> {
    let runs = executable(program);
    runs.then(|| std::fs::read(program).ok())
        .flatten()
        .unwrap_or_default()
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    const HELP: &str = "OPTION... COMMAND [ARG]...
Run COMMAND with other buffers for its standard streams.

  -i, --input=MODE     set the buffer of standard input
  -o, --output=MODE    set the buffer of standard output
  -e, --error=MODE     set the buffer of standard error
      --help           show this help and exit
      --version        show the version and exit

MODE is 0 for no buffer, L to write at the end of each line (not for input), or
the size of the buffer in bytes. A size can have a unit: K, M, G, T, P, E, Z, Y, R,
and Q are powers of 1024, as KiB and so on are, and KB and so on are powers of 1000.
A program that sets its own buffers, as tee does, or that uses none, as cat does,
is not changed.

The exit status is that of COMMAND, 125 if stdbuf fails, 126 if COMMAND cannot be
run, and 127 if it is not found.";
    let p = options(
        "stdbuf",
        env!("CARGO_PKG_VERSION"),
        &args,
        [
            Spec::new("input", Some('i'), Required),
            Spec::new("output", Some('o'), Required),
            Spec::new("error", Some('e'), Required),
        ],
        HELP,
    );
    let mut modes = Vec::new();
    for opt in p.options {
        let value = opt.value.unwrap();
        // The reference quotes the mode for the locale, escaping bytes that
        // are not printable characters as octal (‘a\377b’).
        let m = mode(value).unwrap_or_else(|reason| {
            let mode = bu_quote::locale(value);
            fail("stdbuf", format!("invalid mode {mode}{reason}"), 125)
        });
        let name = match opt.name {
            "input" if m == "L" => usage("stdbuf", "line buffering stdin is meaningless"),
            "input" => "_STDBUF_I",
            "output" => "_STDBUF_O",
            _ => "_STDBUF_E",
        };
        modes.push((name, m));
    }
    let mut cmd = command("stdbuf", &p.operands);
    if modes.is_empty() {
        usage("stdbuf", "you must specify a buffering mode option")
    }
    if let Some(library) = preload::setting(std::env::var_os("LD_PRELOAD").as_deref()) {
        cmd.env("LD_PRELOAD", library);
    } else if ignores(cmd.get_program()) {
        // A program that it starts may read them.
        let program = bu_quote::locale(cmd.get_program());
        let _ = writeln!(
            std::io::stderr(),
            "stdbuf: warning: {program} does not read the settings, and buffers as it always does"
        );
    }
    cmd.envs(modes);
    exec("stdbuf", cmd)
}
