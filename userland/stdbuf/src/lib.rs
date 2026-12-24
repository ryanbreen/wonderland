//! stdbuf(1). Pass canonical byte counts to both standard stream runtimes.
#![forbid(unsafe_code)]
use bu_run::*;
use std::ffi::OsStr;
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
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    const HELP:&str="[-i MODE] [-o MODE] [-e MODE] COMMAND [ARG]...\nSet input, output or error buffering. Use 0 for immediate I/O, L for output lines or a size in bytes (K, KB, KiB and larger units accepted).";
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
    cmd.envs(modes);
    exec("stdbuf", cmd)
}
