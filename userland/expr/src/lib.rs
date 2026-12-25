//! Parse even skipped operands so short circuiting suppresses only evaluation errors.
#![forbid(unsafe_code)]
use bu_bytes::{ByteString, Charset};
use bu_collate::Collation;
use bu_diag::Diagnostics;
use bu_num::Number;
use bu_quote::Style::Locale;
use bu_regex::{Options, Regex};
use std::{cmp::Ordering, io::Write, os::unix::ffi::OsStrExt, process::ExitCode};

/// The characters of TEXT, which are those of the locale.
fn units(text: &[u8]) -> bu_bytes::Units<'_> {
    Charset::of_locale().units(text)
}
fn quote(s: &[u8]) -> String {
    String::from_utf8(Locale.quote_bytes(s)).expect("locale quoting escapes malformed bytes")
}

fn integer(s: &[u8]) -> Option<Number> {
    let s = std::str::from_utf8(s).ok()?;
    if s.starts_with('+') || s.contains('.') {
        None
    } else {
        s.parse().ok()
    }
}
fn truth(s: &[u8]) -> bool {
    !s.is_empty() && !integer(s).is_some_and(|n| n.is_zero())
}
fn matches(text: &[u8], pattern: &[u8]) -> Result<Vec<u8>, String> {
    let re = Regex::new_bytes(
        pattern,
        Options {
            extended: false,
            charset: Charset::of_locale(),
            places: bu_nls::own_places,
            empty_ranges: true,
            ..Default::default()
        },
    )
    .map_err(|e| e.regcomp(pattern))?;
    let spans = re
        .gnu_captures_at_bytes(text, 0)
        .map_err(|_| "regular expression too large")?
        .filter(|v| v[0].as_ref().is_some_and(|s| s.start == 0));
    if re.group_count() > 0 {
        Ok(spans
            .and_then(|s| s[1].clone())
            .map_or_else(Vec::new, |r| text[r].into()))
    } else {
        Ok(spans
            .and_then(|s| s[0].clone())
            .map_or(0, |r| units(&text[r]).count())
            .to_string()
            .into_bytes())
    }
}
/// How two operands compare: as numbers if both are, or else by the order of the
/// locale, where texts that it does not tell apart are equal.
fn compare(a: &[u8], b: &[u8]) -> Ordering {
    match integer(a).zip(integer(b)) {
        Some((x, y)) => x.cmp(&y),
        None if a == b => Ordering::Equal,
        None => Collation::current().compare(a, b),
    }
}
fn apply(op: &str, a: Vec<u8>, b: Vec<u8>) -> Result<Vec<u8>, String> {
    Ok(match op {
        "|" => {
            if truth(&a) {
                a
            } else if truth(&b) {
                b
            } else {
                b"0".to_vec()
            }
        }
        "&" => {
            if truth(&a) && truth(&b) {
                a
            } else {
                b"0".to_vec()
            }
        }
        ":" => matches(&a, &b)?,
        "+" | "-" | "*" | "/" | "%" => {
            let (a, b) = integer(&a).zip(integer(&b)).ok_or("non-integer argument")?;
            match op {
                "+" => a.add(&b),
                "-" => a.sub(&b),
                "*" => a.mul(&b, 0),
                "/" => a.div(&b, 0).map_err(|_| "division by zero")?,
                _ => a.rem(&b, 0).map_err(|_| "division by zero")?,
            }
            .to_string()
            .into_bytes()
        }
        _ => {
            let c = compare(&a, &b);
            u8::from(match op {
                "=" | "==" => c.is_eq(),
                "!=" => c.is_ne(),
                "<" => c.is_lt(),
                "<=" => c.is_le(),
                ">" => c.is_gt(),
                _ => c.is_ge(),
            })
            .to_string()
            .into_bytes()
        }
    })
}
struct Parser<'a> {
    args: &'a [Vec<u8>],
    pos: usize,
}
impl<'a> Parser<'a> {
    fn take(&mut self) -> Result<&'a [u8], String> {
        let word = self.args.get(self.pos).ok_or_else(|| {
            format!(
                "syntax error: missing argument after {}",
                quote(&self.args[self.pos - 1])
            )
        })?;
        self.pos += 1;
        Ok(word)
    }
    fn atom(&mut self, run: bool) -> Result<Vec<u8>, String> {
        let word = self.take()?;
        let Ok(op) = std::str::from_utf8(word) else {
            return Ok(word.to_vec());
        };
        Ok(match op {
            ")" => return Err("syntax error: unexpected ')'".into()),
            "+" => self.take()?.into(),
            "(" => {
                let v = self.expr(1, run)?;
                let after = quote(&self.args[self.pos - 1]);
                match self.args.get(self.pos) {
                    Some(word) if word == b")" => {}
                    Some(word) => {
                        let word = quote(word);
                        return Err(format!("syntax error: expecting ')' instead of {word}"));
                    }
                    None => return Err(format!("syntax error: expecting ')' after {after}")),
                }
                self.pos += 1;
                v
            }
            "length" => units(&self.atom(run)?).count().to_string().into_bytes(),
            "match" | "index" | "substr" => {
                let a = self.atom(run)?;
                let b = self.atom(run)?;
                match op {
                    "match" if run => matches(&a, &b)?,
                    "match" => Vec::new(),
                    "index" => units(&a)
                        .position(|c| units(&b).any(|u| u == c))
                        .map_or(0, |i| i + 1)
                        .to_string()
                        .into_bytes(),
                    _ => {
                        let count = self.atom(run)?;
                        let positive = |s: &[u8]| {
                            if !s.is_empty() && s.iter().all(u8::is_ascii_digit) {
                                std::str::from_utf8(s)
                                    .unwrap()
                                    .parse()
                                    .unwrap_or(usize::MAX)
                            } else {
                                0
                            }
                        };
                        match positive(&b).checked_sub(1) {
                            Some(i) => {
                                units(&a)
                                    .skip(i)
                                    .take(positive(&count))
                                    .collect::<ByteString>()
                                    .0
                            }
                            None => Vec::new(),
                        }
                    }
                }
            }
            _ => word.to_vec(),
        })
    }
    fn expr(&mut self, min: u8, run: bool) -> Result<Vec<u8>, String> {
        let mut x = self.atom(run)?;
        while let Some(op) = self
            .args
            .get(self.pos)
            .and_then(|s| std::str::from_utf8(s).ok())
        {
            let p = match op {
                "|" => 1,
                "&" => 2,
                "=" | "==" | "!=" | "<" | ">" | "<=" | ">=" => 3,
                "+" | "-" => 4,
                "*" | "/" | "%" => 5,
                ":" => 6,
                _ => break,
            };
            if p < min {
                break;
            }
            self.pos += 1;
            let y = self.expr(
                p + 1,
                run && match op {
                    "|" => !truth(&x),
                    "&" => truth(&x),
                    _ => true,
                },
            )?;
            if run {
                x = apply(op, x, y)?
            }
        }
        Ok(x)
    }
}
const HELP: &str = "Usage: expr EXPRESSION
Separate each operand and operator with spaces. Use + TOKEN to quote a keyword.
Operators include | & = != < <= > >= + - * / % and : (anchored BRE).
String functions are length, match, index and substr.
";
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let d = Diagnostics("expr");
    if let Err(e) = bu_sys::default_sigpipe() {
        return d.error(e, 3);
    }
    let args: Vec<_> = argv.skip(1).collect();
    match bu_opt::information(args.iter().cloned()) {
        Some(bu_opt::Info::Help) => return d.help(HELP, 0),
        Some(bu_opt::Info::Version) => return d.version(env!("CARGO_PKG_VERSION"), 0),
        None => (),
    }
    let args: Vec<_> = args.into_iter().map(|s| s.as_bytes().to_vec()).collect();
    let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(&args);
    if args.is_empty() {
        return d.usage("missing operand", 2);
    }
    let mut p = Parser { args, pos: 0 };
    match p.expr(1, true) {
        Err(e) => d.error(e, 2),
        Ok(_) if p.pos < args.len() => d.error(
            format!("syntax error: unexpected argument {}", quote(&args[p.pos])),
            2,
        ),
        Ok(v) => match bu_diag::stdout(|w| {
            w.write_all(&v)?;
            writeln!(w)
        }) {
            Ok(()) => u8::from(!truth(&v)).into(),
            Err(e) => d.error(e, 3),
        },
    }
}
