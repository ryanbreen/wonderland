//! setkeycodes(8), with KDSETKEYCODE (ioctl_console(2)). The words and the exit
//! statuses are those of kbd's setkeycodes.
#![forbid(unsafe_code)]
use bu_keyboard::front::{last, Front, CONSOLE, HELP, VERSION};
use bu_opt::Spec;
use bu_sys::console;
use std::{
    ffi::{OsStr, OsString},
    process::ExitCode,
};

const FRONT: Front = Front {
    name: "setkeycodes",
    version: env!("CARGO_PKG_VERSION"),
    help: "Usage: setkeycodes [-C DEVICE] SCANCODE KEYCODE ...
Give the key with each SCANCODE the KEYCODE that follows it. A scancode is
hexadecimal, as showkey -s prints it: xx, or e0xx for a key that sends e0
first. A keycode is decimal, as showkey -k prints it.

  -C, --console=DEVICE  use this console
  -h, --help            show this help
  -V, --version         show the version",
};
const OPTIONS: &[Spec] = &[CONSOLE, HELP, VERSION];

/// sysexits(3)'s EX_DATAERR.
const DATA: u8 = 65;

/// Where the console's table has the scancodes that follow e0.
const ESCAPED: u32 = 128;

/// A number in `base`, or, for 0, in the base that its prefix says.
fn number(word: &OsStr, base: u32) -> Result<u32, String> {
    let bad = || "error reading scancode".to_owned();
    let text = word.to_str().ok_or_else(bad)?.trim_ascii_start();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let hex = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"));
    let (digits, base) = match hex {
        Some(hex) if base != 10 => (hex, 16),
        _ if base == 0 && digits.len() > 1 && digits.starts_with('0') => (digits, 8),
        _ if base == 0 => (digits, 10),
        _ => (digits, base),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(base)) {
        return Err(bad());
    }
    if negative {
        return Err(format!("Argument must be positive: {text}"));
    }
    u32::from_str_radix(digits, base).map_err(|_| format!("Argument is too big: {text}"))
}

/// The scancode, as it is written, and the keycode of each pair.
fn pairs(words: &[&OsStr]) -> Result<Vec<[u32; 2]>, String> {
    if words.len() % 2 != 0 {
        return Err("Not enough arguments.".to_owned());
    }
    let pair = |pair: &[&OsStr]| {
        let scan = number(pair[0], 16)?;
        Ok([scan, number(pair[1], 0)?])
    };
    words.chunks_exact(2).map(pair).collect()
}

/// The place of a scancode in the console's table.
fn index(scan: u32) -> u32 {
    match scan.checked_sub(0xe000) {
        Some(second) => second + ESCAPED,
        None => scan,
    }
}

/// Whether Breenix's console takes a pair. Its keys up to 58 (hexadecimal) are
/// fixed, and 80 to ff are no scancodes: they are the places of e000 to e07f.
fn taken([scan, code]: [u32; 2]) -> Result<(), &'static str> {
    match scan {
        1..=0x58 => Err("fixed scancode"),
        0x59..=0x7f | 0xe000..=0xe07f if code <= 0xff => Ok(()),
        0x59..=0x7f | 0xe000..=0xe07f => Err("invalid keycode"),
        _ => Err("invalid scancode"),
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let run = || {
        let parsed = FRONT.options(OPTIONS, &args)?;
        if parsed.operands.is_empty() {
            FRONT.error("Not enough arguments.", DATA);
            return Err(FRONT.usage());
        }
        let screen = FRONT.console(last(&parsed, "console"))?;
        // Every number is read before the first key changes.
        let pairs = pairs(&parsed.operands).map_err(|e| FRONT.error(e, DATA))?;
        if cfg!(target_os = "breenix") {
            for pair in &pairs {
                taken(*pair).map_err(|e| FRONT.error(e, 1))?;
            }
        }
        for [scan, code] in pairs {
            let scan = index(scan);
            console::set_keycode(&screen.0, scan, code).map_err(|e| {
                let reason = bu_diag::file_error(&e);
                let message = format!(
                    "failed to set scancode {scan:x} to keycode {code}: \
                     ioctl KDSETKEYCODE: {reason}"
                );
                FRONT.error(message, 1)
            })?;
        }
        Ok(ExitCode::SUCCESS)
    };
    run().unwrap_or_else(|status| status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &[&str]) -> Result<Vec<[u32; 2]>, String> {
        let words: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
        pairs(&words)
    }

    #[test]
    fn a_scancode_is_hexadecimal_and_a_keycode_is_not() {
        let same = [
            "59", "89", "e06f", "112", "0xE05B", "0x7d", "7df9e", "060", " +1e", "0",
        ];
        let found = read(&same).unwrap().into_iter();
        let found: Vec<_> = found.map(|[scan, code]| [index(scan), code]).collect();
        assert_eq!(
            found,
            [
                [0x59, 89],
                [0xef, 112],
                [0xdb, 125],
                [0x7001e, 48],
                [0x1e, 0]
            ]
        );
        for (words, error) in [
            (&["59"][..], "Not enough arguments."),
            (&["zz", "1"], "error reading scancode"),
            (&["59", "x"], "error reading scancode"),
            (&["59", "08"], "error reading scancode"),
            (&["59", ""], "error reading scancode"),
            (&["-5", "1"], "Argument must be positive: -5"),
            (&["100000000", "1"], "Argument is too big: 100000000"),
        ] {
            assert_eq!(read(words).unwrap_err(), error, "{words:?}");
        }
    }
    #[test]
    fn breenix_has_fixed_keys_and_codes_up_to_255() {
        let pairs = read(&["59", "255", "7f", "0", "e000", "1", "e07f", "0x70"]).unwrap();
        assert!(pairs.iter().all(|pair| taken(*pair).is_ok()));
        for (scan, code, reason) in [
            ("1e", "43", "fixed scancode"),
            ("58", "1", "fixed scancode"),
            ("59", "256", "invalid keycode"),
            ("0", "1", "invalid scancode"),
            ("80", "1", "invalid scancode"),
            ("ff", "1", "invalid scancode"),
            ("e080", "1", "invalid scancode"),
        ] {
            assert_eq!(taken(read(&[scan, code]).unwrap()[0]), Err(reason));
        }
    }
}
