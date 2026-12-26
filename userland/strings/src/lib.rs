#![forbid(unsafe_code)]
mod arguments;
mod scan;

const HELP: &str = "Usage: strings [OPTION]... [FILE]...
Print the runs of at least 4 printable characters in each FILE, or in standard input.

  -a, -, --all                    Search all of each file, which is the default
  -d, --data                      Search only what a program loads from an ELF file
  -n, --bytes COUNT, -COUNT       Print runs of at least COUNT characters
  -w, --include-all-whitespace    Let every space character, such as a newline, be in a run
  -e, --encoding CODE             A character is s: 7 bits (default), S: 8 bits, b or l:
                                  16 bits, or B or L: 32 bits, b and B with the high byte first
  -U, --unicode HOW               Search for UTF-8 too. HOW to print it is locale: as it is,
                                  hex, escape, or highlight. default and invalid do not search
  -T, --target NAME               The format of the files, for -d
  -t, --radix RADIX               Begin with the place, in base o: 8, d: 10, or x: 16
  -o                              Same as -t o
  -f, --print-file-name           Begin with the name of the file
  -s, --output-separator TEXT     End each run with TEXT, not a newline
  @FILE                           Read more arguments from FILE
  -h, --help                      Print this help
  -v, -V, --version               Print version
";

use bu_diag::Diagnostics;
use bu_elf::Elf;
use bu_opt::{Arg, Spec};
use scan::{Search, Unicode, Unit};
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("data", Some('d'), Arg::Flag),
    Spec::new("bytes", Some('n'), Arg::Required),
    Spec::short_value("count", arguments::COUNT),
    Spec::new("radix", Some('t'), Arg::Required),
    Spec::new("encoding", Some('e'), Arg::Required),
    Spec::new("unicode", Some('U'), Arg::Required),
    Spec::new("target", Some('T'), Arg::Required),
    Spec::new("print-file-name", Some('f'), Arg::Flag),
    Spec::new("include-all-whitespace", Some('w'), Arg::Flag),
    Spec::new("output-separator", Some('s'), Arg::Required),
    Spec::short_only("octal", 'o'),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
    Spec::short_only("version", 'V'),
];

/// The COUNT of -n. The reason why it is none comes before it in the message.
fn count(text: &OsStr) -> Result<usize, &'static str> {
    const INVALID: &str = "invalid integer argument";
    const SMALL: &str = "minimum string length is too small:";
    const BIG: &str = "minimum string length is too big:";
    let text = text.as_encoded_bytes().trim_ascii_start();
    let sign = text.first();
    let digits = &text[usize::from(matches!(sign, Some(b'+' | b'-')))..];
    match bu_intarg::unsigned(digits) {
        None if text.is_empty() => Err(SMALL),
        Some((0, b"")) => Err(SMALL),
        Some((n, b"")) if sign == Some(&b'-') || n > u32::MAX.into() => Err(BIG),
        Some((n, b"")) => Ok(n as usize),
        _ => Err(INVALID),
    }
}

/// Does the original know this format, on ARM64 or x86-64?
fn is_target(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        ["elf32-", "elf64-", "pe-", "pei-"]
            .iter()
            .any(|kind| name.starts_with(kind))
            || matches!(
                name,
                "default" | "srec" | "symbolsrec" | "verilog" | "tekhex" | "ihex" | "plugin"
            )
    })
}

/// Search the sections of an ELF file that a program loads from it. False if it is no such file.
fn sections(search: &Search, bytes: &[u8], name: &[u8], out: &mut impl Write) -> io::Result<bool> {
    let elf = match Elf::parse(bytes) {
        Ok(elf) => elf,
        Err(bu_elf::CLASS) => return Err(io::Error::other(bu_elf::CLASS)),
        Err(_) => return Ok(false),
    };
    const LOADED: u64 = 2;
    const NO_BITS: u32 = 8;
    let loaded = |s: &&bu_elf::Section| s.flags & LOADED != 0 && s.kind != NO_BITS;
    if elf.sections.is_empty() {
        return Ok(false);
    }
    for section in elf.sections.iter().filter(loaded) {
        search.scan(section.data, section.offset, name, out)?;
    }
    Ok(true)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let d = Diagnostics("strings");
    let args = match arguments::read(argv.skip(1).collect()) {
        Ok(args) => args,
        Err(reason) => return d.error(reason, 1),
    };
    let parsed = match bu_opt::getopt_native(OPT, &args) {
        Ok(p) => p,
        Err(e) => return d.usage_os(&e, 1),
    };
    let mut min = OsStr::new("4");
    let mut number = None;
    let mut end = OsStr::new("\n");
    let mut encoding = "s";
    let mut unicode = "default";
    let (mut radix, mut filename, mut space) = (None, false, false);
    let (mut data, mut target) = (false, None);
    for o in parsed.options {
        let v = o.value.unwrap_or_default();
        let one_of = |all: &'static str| {
            let text = v.to_str().filter(|v| v.len() == 1);
            text.and_then(|v| all.find(v)).map(|at| &all[at..=at])
        };
        let bad = |what| {
            let v = bu_quote::locale(v);
            d.usage(format!("invalid {what}: {v}"), 1)
        };
        match o.name {
            "help" => return d.report_help(HELP, 0),
            "version" => return d.report_version(env!("CARGO_PKG_VERSION"), 0),
            "all" => data = false,
            "data" => data = true,
            "target" => target = Some(v),
            "print-file-name" => filename = true,
            "include-all-whitespace" => space = true,
            "output-separator" => end = v,
            "octal" => radix = Some(b'o'),
            "radix" => match one_of("odx") {
                Some(base) => radix = Some(base.as_bytes()[0]),
                None => return bad("radix"),
            },
            "encoding" => match one_of("sSblBL") {
                Some(code) => encoding = code,
                None => return bad("encoding"),
            },
            "unicode" => {
                const HOW: [&str; 6] =
                    ["default", "locale", "invalid", "hex", "escape", "highlight"];
                let letters = ["d", "l", "i", "x", "e", "h"];
                match (0..6).find(|&i| v == HOW[i] || v == letters[i]) {
                    Some(i) => unicode = HOW[i],
                    None => {
                        let v = bu_diag::option_value(v);
                        return d.error(format!("invalid argument to -U/--unicode: {v}"), 1);
                    }
                }
            }
            "bytes" => min = v,
            _ => number = Some(v),
        }
    }
    let min = number.unwrap_or(min);
    let min = match count(min) {
        Ok(min) => min,
        Err(reason) => {
            let min = bu_diag::option_value(min);
            return d.error(format!("{reason} {min}"), 1);
        }
    };
    if !parsed.operands.is_empty() && parsed.operands.iter().all(|&f| f == "-") {
        return d.usage("no file is named, and '-' means --all", 1);
    }
    let graphic = |n: usize| {
        n < 128 && bu_locale::Class::Print.matches(n as u8 as char)
            || n == 9
            || space && (10..=13).contains(&n)
            || encoding == "S" && unicode == "default" && n >= 128
    };
    let highlight = Unicode::Highlight(io::stdout().is_terminal());
    let search = Search {
        min,
        radix,
        filename,
        end: end.as_encoded_bytes(),
        graphic: std::array::from_fn(graphic),
        unit: match (unicode, encoding) {
            ("locale", _) => Unit::Unicode(Unicode::Locale),
            ("hex", _) => Unit::Unicode(Unicode::Hex),
            ("escape", _) => Unit::Unicode(Unicode::Escape),
            ("highlight", _) => Unit::Unicode(highlight),
            ("default", code @ ("b" | "l" | "B" | "L")) => Unit::Wide {
                width: if matches!(code, "b" | "l") { 2 } else { 4 },
                little: matches!(code, "l" | "L"),
            },
            _ => Unit::Byte,
        },
    };
    let data = data && target.is_none_or(is_target);
    let mut status = 0;
    let result = bu_diag::stdout(|out| {
        if parsed.operands.is_empty() {
            return search.scan(io::stdin().lock(), 0, b"{standard input}", out);
        }
        for f in parsed.operands.into_iter().filter(|&f| f != "-") {
            let name = f.as_encoded_bytes();
            let complain = |before: &str, after: &str| {
                let line = [before.as_bytes(), name, after.as_bytes(), b"\n"].concat();
                bu_sys::messages().write_all(&line)
            };
            let result = std::fs::File::open(f).and_then(|file| {
                if file.metadata()?.is_dir() {
                    status = 1;
                    return complain("strings: Warning: '", "' is a directory");
                }
                if data {
                    let mut bytes = Vec::new();
                    io::Read::read_to_end(&mut &file, &mut bytes)?;
                    if !sections(&search, &bytes, name, out)? {
                        search.scan(&bytes[..], 0, name, out)?;
                    }
                    return Ok(());
                }
                search.scan(file, 0, name, out)
            });
            match result {
                Err(e) if bu_diag::is_write_error(&e) => return Err(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    status = 1;
                    complain("strings: '", "': No such file")?;
                }
                Err(e) => {
                    status = 1;
                    complain("strings: ", &format!(": {}", bu_diag::file_error(&e)))?;
                }
                Ok(()) => {}
            }
        }
        Ok(())
    });
    d.finish(result, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As GNU binutils 2.44 reads them.
    #[test]
    fn counts_are_decimal_octal_or_hexadecimal() {
        let count = |text: &str| count(text.as_ref()).ok();
        assert_eq!(count("0x8"), Some(8));
        assert_eq!(count(" +010"), Some(8));
        for bad in ["", "0", "-1", "3 ", "08", "0x", "4294967296", "x"] {
            assert_eq!(count(bad), None, "{bad}");
        }
    }
}
