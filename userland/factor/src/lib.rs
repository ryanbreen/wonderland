//! factor(1) — print prime factors.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = r#"Usage: factor [OPTION] [NUMBER]...
Read decimal integers from arguments or from whitespace-separated input.
Each result starts with the number and lists its factors in increasing order.
  -h, --exponents  Group repeated factors as powers.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("exponents", Some('h'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// How many bytes of results wait, as in the original. A message about a wrong number comes
/// before those that wait, where both go to one file.
const WAITING: usize = 4096;

/// The longest number, in bytes.
const LIMIT: usize = 64 * 1024;

/// The value of a number of up to 19 digits, which one word holds.
fn short(digits: &[u8]) -> Option<u64> {
    let all = (1..20).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit);
    all.then(|| digits.iter().fold(0, |n, &b| n * 10 + u64::from(b - b'0')))
}

/// Write a number and its factors. With `powers`, those that are equal are one power.
fn show<T: PartialEq + Display>(
    line: &mut Vec<u8>,
    n: &T,
    factors: &[T],
    powers: bool,
) -> io::Result<()> {
    write!(line, "{n}:")?;
    for group in factors.chunk_by(|a, b| powers && a == b) {
        write!(line, " {}", group[0])?;
        if group.len() > 1 {
            write!(line, "^{}", group.len())?;
        }
    }
    writeln!(line)
}

/// Pass on each word of the input. Keep one byte more than the limit from a
/// longer word, and only part of a longer run of leading zeroes.
fn tokens(
    mut input: impl BufRead,
    mut print: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut token = Vec::new();
    let mut zeroes = true;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            if !token.is_empty() {
                print(&token)?;
            }
            return Ok(());
        }
        for &byte in buf {
            if !byte.is_ascii_whitespace() {
                zeroes &= byte == b'0' || token.is_empty() && byte == b'+';
                // Leave room for the digits that can follow the zeroes.
                if token.len() <= if zeroes { LIMIT / 2 } else { LIMIT } {
                    token.push(byte);
                }
            } else if !token.is_empty() {
                print(&token)?;
                token.clear();
                zeroes = true;
            }
        }
        let used = buf.len();
        input.consume(used);
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("factor");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    let powers = !parsed.options.is_empty();
    let mut failed = false;
    let (mut line, mut words) = (Vec::new(), Vec::new());
    let waiting = match std::io::stdout().is_terminal() {
        true => 0,
        false => WAITING,
    };
    let mut held = Vec::new();
    let result = bu_diag::stdout(|out| {
        let mut print = |token: &[u8]| -> io::Result<()> {
            if token.len() > LIMIT {
                failed = true;
                diag.error(format_args!("a number is longer than {LIMIT} bytes"), 1);
                return Ok(());
            }
            // An operand can start with spaces.
            let digits = &token[token.iter().take_while(|&&b| b == b' ').count()..];
            let digits = digits.strip_prefix(b"+").unwrap_or(digits);
            line.clear();
            if let Some(n) = short(digits) {
                words.clear();
                bu_num::word_factors(n, &mut words);
                show(&mut line, &n, &words, powers)?;
                return keep(&line, &mut held, waiting, out);
            }
            let number = std::str::from_utf8(digits)
                .ok()
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<bu_num::Number>().ok());
            let Some(n) = number else {
                failed = true;
                diag.error(
                    format_args!(
                        "{} is not a valid positive integer",
                        bu_quote::locale(OsStr::from_bytes(token))
                    ),
                    1,
                );
                return Ok(());
            };
            let factors = n
                .factors()
                .map_err(|_| io::Error::other("invalid integer"))?;
            show(&mut line, &n, &factors, powers)?;
            keep(&line, &mut held, waiting, out)
        };
        if parsed.operands.is_empty() {
            let reading = |e| bu_diag::labeled("error reading input", e);
            let input = bu_io::stdin().map_err(reading)?;
            tokens(bu_diag::Labeled::new("error reading input", input), print)?;
        } else {
            for n in parsed.operands {
                print(n.as_bytes())?;
            }
        }
        out.write_all(&held)
    });
    diag.finish(result, failed.into())
}
use std::{
    ffi::OsStr,
    fmt::Display,
    io::{self, BufRead, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
};

/// Hold a line back, and write the whole lines of each full part.
fn keep(line: &[u8], held: &mut Vec<u8>, most: usize, out: &mut impl Write) -> io::Result<()> {
    held.extend_from_slice(line);
    if held.len() <= most {
        return Ok(());
    }
    let end = held[..most].iter().rposition(|&b| b == b'\n');
    // A longer line goes out whole.
    let end = end.map_or(held.len(), |end| end + 1);
    out.write_all(&held[..end])?;
    held.drain(..end);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};

    #[test]
    fn a_long_token_is_not_kept_whole() {
        const LONG: u64 = 65 * 1024 * 1024;
        let zeroes = io::repeat(b'0').take(LONG).chain(&b"21 "[..]);
        let digits = io::repeat(b'7').take(LONG).chain(&b"\n00015 6x"[..]);
        let mut sizes = Vec::new();
        let mut short = Vec::new();
        tokens(BufReader::new(zeroes.chain(digits)), |token| {
            sizes.push(token.len());
            if token.len() < 10 {
                short.push(token.to_vec());
            } else {
                let value = token.iter().skip_while(|&&b| b == b'0');
                short.push(value.take(3).copied().collect());
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(short, [&b"21"[..], b"777", b"00015", b"6x"]);
        assert!(sizes.iter().all(|&n| n <= LIMIT + 1), "{sizes:?}");
    }
}
