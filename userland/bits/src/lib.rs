//! bits(1).
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use bu_opt::{Arg::*, Spec};
use std::{
    collections::BTreeSet,
    io::{self, BufRead, Write},
};
use std::{ffi::OsString, process::ExitCode};
const NAME: &str = "bits";
const HELP: &str = "Usage: bits [option]... [SET]...
Combine sets of bits, and print the result as a mask or a list.
A set is a list, such as 1,4-7,10-20:2, or a hexadecimal mask, such as 0xeec2
or ,ff,00000000. It adds its bits to the result. With & before it, only bits
that both have stay; with ^, its bits change; with ~, its bits go; | adds too.
Without a set, read one from each line of standard input.

  -m, --mask           a hexadecimal mask (the default)
  -g, --grouped-mask   a hexadecimal mask in groups of 32 bits
  -b, --binary         a binary mask
  -l, --list           a list
  -w, --width N        leave out bits from N up (8192, or up to 131072)
  -h, --help           print this help
  -V, --version        print the version";
fn fail(msg: impl AsRef<std::ffi::OsStr>) -> ! {
    bu_run::fail(NAME, msg, 1)
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = bu_opt::parse_native(
        &[
            Spec::new("binary", Some('b'), Flag),
            Spec::new("grouped-mask", Some('g'), Flag),
            Spec::new("list", Some('l'), Flag),
            Spec::new("mask", Some('m'), Flag),
            Spec::new("width", Some('w'), Required),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
        false,
        |_| false,
    )
    .unwrap_or_else(|mut e| {
        e.push(format!("\nTry '{NAME} --help' for more information."));
        fail(e)
    });
    for o in &p.options {
        match o.name {
            "help" => {
                bu_sys::println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "version" => {
                return bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
            }
            _ => (),
        }
    }

    let mut mode = None;
    let mut width = 8192;
    for o in p.options {
        match o.name {
            "width" => {
                let text = o.value.map(|v| v.to_string_lossy().into_owned());
                width = read_width(&text.unwrap_or_default()).unwrap_or_else(|e| fail(e));
            }
            _ => mode = Some(o.name),
        }
    }
    let mut result = BTreeSet::new();
    let mut apply = |word: &[u8]| {
        let word = word.trim_ascii();
        let op = word.first().copied();
        let input = match op {
            Some(b'&' | b'^' | b'~' | b'|') => &word[1..],
            _ => word,
        };
        let s = String::from_utf8_lossy(input);
        let mask = s.starts_with(',') || s.starts_with("0x") || s.starts_with("0X");
        let group = if mask {
            parse_mask(&s[1..], width)
        } else {
            parse_list(&s, width)
        };
        let group = group.unwrap_or_else(|| {
            let what = if mask { "mask" } else { "list" };
            fail(format!("error: invalid bit {what}: {}", input.diagnostic()))
        });
        match op {
            Some(b'&') => result.retain(|n| group.contains(n)),
            Some(b'~') => result.retain(|n| !group.contains(n)),
            Some(b'^') => result = &result ^ &group,
            _ => result.extend(group),
        }
    };
    if p.operands.is_empty() {
        for line in io::stdin().lock().split(b'\n') {
            let line = line.unwrap_or_else(|e| fail(bu_diag::file_error(&e)));
            if !line.is_empty() {
                apply(&line)
            }
        }
    } else {
        for word in p.operands {
            apply(word.as_encoded_bytes())
        }
    }
    let mut out = io::BufWriter::new(bu_sys::stdout());
    if render(&mut out, &result, mode.unwrap_or("mask"))
        .and_then(|_| out.flush())
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
fn read_width(text: &str) -> Result<usize, String> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let number = !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit());
    let n = text.parse::<usize>().ok();
    match n.filter(|n| *n <= 131072) {
        Some(n) if n > 0 && number => Ok(n),
        None if number => Err(format!(
            "invalid --width: '{text}': Numerical result out of range"
        )),
        _ => Err(format!("invalid --width: '{text}'")),
    }
}
/// The bits of a hexadecimal mask, without its first character. Commas between
/// the digits have no meaning.
fn parse_mask(text: &str, width: usize) -> Option<BTreeSet<usize>> {
    let digits = text.strip_prefix(['x', 'X']).unwrap_or(text);
    let mut bits = BTreeSet::new();
    let digits = digits.chars().rev().filter(|&c| c != ',');
    for (i, digit) in digits.enumerate() {
        let value = digit.to_digit(16)?;
        let set = (0..4).filter(|b| value & (1 << b) != 0);
        bits.extend(set.map(|b| i * 4 + b).filter(|&n| n < width));
    }
    Some(bits)
}
/// The bits of a list of numbers and ranges. A range can have a step.
fn parse_list(text: &str, width: usize) -> Option<BTreeSet<usize>> {
    let mut bits = BTreeSet::new();
    let list = text.strip_suffix(',').unwrap_or(text);
    if text.is_empty() {
        return Some(bits);
    }
    // A number too long for the machine is above every width.
    let number = |s: &str| {
        let digits = !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        digits.then(|| s.parse().unwrap_or(usize::MAX))
    };
    for item in list.split(',') {
        let (range, step) = item.split_once(':').unwrap_or((item, "1"));
        let (a, b) = range.split_once('-').unwrap_or((range, range));
        let (a, b, step) = (number(a)?, number(b)?, number(step)?);
        if b < a || step == 0 {
            return None;
        }
        bits.extend((a..=b.min(width - 1)).step_by(step));
    }
    Some(bits)
}
fn render(out: &mut impl Write, set: &BTreeSet<usize>, mode: &str) -> io::Result<()> {
    if mode == "list" {
        if set.is_empty() {
            return Ok(());
        }
        let mut it = set.iter().copied().peekable();
        let mut sep = "";
        while let Some(a) = it.next() {
            let mut b = a;
            while it.peek() == Some(&(b + 1)) {
                b = it.next().unwrap()
            }
            write!(out, "{sep}{a}")?;
            if b == a + 1 {
                write!(out, ",{b}")?
            } else if b > a {
                write!(out, "-{b}")?
            }
            sep = ",";
        }
    } else {
        let (prefix, step, group, sep) = match mode {
            "binary" => ("0b", 1, 4, "_"),
            "grouped-mask" => ("", 4, 8, ","),
            _ => ("0x", 4, 0, ""),
        };
        write!(out, "{prefix}")?;
        let high = set.last().copied().unwrap_or(0) / step;
        for i in (0..=high).rev() {
            let mut d = 0;
            for b in 0..step {
                if set.contains(&(i * step + b)) {
                    d |= 1 << b
                }
            }
            write!(out, "{d:x}")?;
            if group != 0 && i > 0 && i % group == 0 {
                write!(out, "{sep}")?
            }
        }
    }
    writeln!(out)
}
