#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_terminfo::{expand, parameters, unpadded, Capability, Entry, Parameter};
use std::{
    env,
    io::{self, BufRead, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: tput [-xv] [-T TYPE] CAPABILITY [PARAMETER ...]
       tput [-xv] [-T TYPE] -S
Query a terminal or emit control bytes. Each capability of terminfo(5) has a
name, such as cols, colors, bold, sgr0, setaf N, or cup ROW COL. Others are
clear, init, reset, and longname. A true or false one gives the status.
  -S      Read one request per line
  -T TYPE Override TERM and ignore LINES and COLUMNS
  -x      Retain scrollback when clearing
  -v      Accepted, and has no effect
  -V, --version  Print the release
  --help  Print usage
";
const OPTIONS: &[Spec] = &[
    Spec::new("terminal", Some('T'), Arg::Required),
    Spec::new("script", Some('S'), Arg::Flag),
    Spec::new("keep", Some('x'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
];

struct Terminal {
    entry: Entry,
    explicit: bool,
    keep: bool,
}
/// A number as strtol(3) reads it with base 0, in the width of an int.
fn number(word: &[u8]) -> Option<i32> {
    let text = std::str::from_utf8(word).ok()?.trim_ascii_start();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, radix) = match digits.as_bytes() {
        [b'0', b'x' | b'X', _, ..] => (&digits[2..], 16),
        [b'0', _, ..] => (&digits[1..], 8),
        _ => (digits, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    // A long that is too large is the largest one.
    let n = i64::from_str_radix(digits, radix).unwrap_or(i64::MAX);
    Some(if negative { n.wrapping_neg() } else { n } as i32)
}
impl Terminal {
    fn size(&self, width: bool) -> Option<i32> {
        let from_env = if self.explicit {
            None
        } else {
            let value = env::var(if width { "COLUMNS" } else { "LINES" });
            value.ok().and_then(|v| v.parse().ok())
        };
        from_env
            .filter(|v| *v > 0)
            .or_else(|| {
                reset::dimensions()
                    .map(|(w, h)| i32::from(if width { w } else { h }))
                    .filter(|v| *v > 0)
            })
            .or_else(|| self.entry.number(if width { "cols" } else { "lines" }))
    }
    /// Returns the status of the first request that fails, which ends the line.
    fn request(&self, words: &[&[u8]], out: &mut impl Write) -> io::Result<u8> {
        let mut words = words;
        while let [code, rest @ ..] = words {
            words = rest;
            match *code {
                b"cols" | b"lines" => {
                    let number = self.size(*code == b"cols");
                    writeln!(out, "{}", number.unwrap_or(-1))?;
                    continue;
                }
                b"longname" => {
                    out.write_all(self.entry.description())?;
                    continue;
                }
                b"init" | b"reset" => {
                    let reset = *code == b"reset";
                    if let Err((status, message)) = reset::initialize(reset) {
                        eprintln!("tput: {message}");
                        return Ok(status);
                    }
                    out.write_all(&self.entry.initialization(reset))?;
                    continue;
                }
                b"clear" => {
                    let Some(bytes) = self.entry.clear(self.keep) else {
                        return Ok(2);
                    };
                    out.write_all(&bytes)?;
                    continue;
                }
                _ => (),
            }
            match self.entry.capability(code) {
                Some(Capability::Flag(true)) => (),
                Some(Capability::Flag(false) | Capability::Text(None)) => return Ok(1),
                Some(Capability::Number(n)) => writeln!(out, "{}", n.unwrap_or(-1))?,
                Some(Capability::Text(Some(template))) if words.is_empty() => {
                    out.write_all(&unpadded(template))?
                }
                Some(Capability::Text(Some(template))) => {
                    let mut given = Vec::new();
                    let mut texts = 0;
                    for (at, text) in parameters(template).into_iter().flatten().enumerate() {
                        let word = words.get(at).copied().unwrap_or_default();
                        given.push(if text {
                            texts = at + 1;
                            Parameter::Text(word.to_vec())
                        } else {
                            Parameter::Number(number(word).unwrap_or(0))
                        });
                    }
                    let Some(bytes) = expand(&unpadded(template), &given) else {
                        let _ = io::stderr().lock().write_all(
                            &[b"tput: cannot expand '", *code, b"'\n"].concat(),
                        );
                        return Ok(4);
                    };
                    out.write_all(&bytes)?;
                    // Every number after the name belongs to it.
                    let numbers = words.iter().take_while(|word| number(word).is_some());
                    let taken = numbers.count().max(texts).min(words.len());
                    words = &words[taken..];
                }
                None => {
                    let text = [b"tput: unknown terminfo capability '", *code, b"'\n"];
                    let _ = io::stderr().lock().write_all(&text.concat());
                    return Ok(4);
                }
            }
        }
        Ok(0)
    }
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("tput");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 2),
    };
    let has = |name| p.options.iter().any(|o| o.name == name);
    if has("help") {
        return diag.report_help(HELP, 0);
    }
    if has("version") {
        return diag.report_version(env!("CARGO_PKG_VERSION"), 0);
    }
    let script = has("script");
    let name = p
        .options
        .iter()
        .rev()
        .find_map(|o| o.value)
        .map(ToOwned::to_owned)
        .or_else(|| env::var_os("TERM"))
        .unwrap_or_default();
    if name.is_empty() {
        return diag.error("No value for $TERM and no -T specified", 2);
    }
    if !script && p.operands.is_empty() {
        return diag.usage("name a capability, or use -S", 2);
    }
    let entry = match Entry::load(&name) {
        Ok(entry) => entry,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let text = [b"tput: unknown terminal \"", name.as_encoded_bytes(), b"\"\n"];
            let _ = io::stderr().lock().write_all(&text.concat());
            return 3.into();
        }
        Err(e) => return diag.error(bu_diag::file_error(&e), 3),
    };
    let terminal = Terminal {
        entry,
        explicit: has("terminal"),
        keep: has("keep"),
    };
    let mut status = 0u8;
    let result = bu_diag::stdout(|out| {
        let mut run = |words: &[&[u8]]| -> io::Result<bool> {
            let code = terminal.request(words, out)?;
            // With -S, each line that fails adds one to 4, and an unknown name
            // ends the run.
            status = match code {
                0 => status,
                1..=3 if script => status.max(4).saturating_add(1),
                code => code,
            };
            Ok(code < 4)
        };
        if script {
            for line in io::stdin().lock().split(b'\n') {
                if !run(&line?
                    .split(u8::is_ascii_whitespace)
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>())?
                {
                    break;
                }
            }
        } else {
            run(&p
                .operands
                .iter()
                .map(|o| o.as_encoded_bytes())
                .collect::<Vec<_>>())?;
        }
        Ok(())
    });
    diag.finish(result, status)
}
