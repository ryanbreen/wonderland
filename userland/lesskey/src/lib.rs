//! lesskey(1). Wire identifiers and framing observed through bcapture
//! --linux with less 668, using one binding per documented action.
#![forbid(unsafe_code)]
mod source;
pub use source::{parse, Entry, Fault, Key, Section};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::ExitCode,
};
const COMMAND: &[(&str, u8)] = &[
    ("goto-end", 16),
    ("goto-line", 17),
    ("forw-line", 12),
    ("back-line", 2),
    ("forw-screen", 13),
    ("back-screen", 3),
    ("forw-scroll", 14),
    ("back-scroll", 4),
    ("left-scroll", 41),
    ("right-scroll", 42),
    ("forw-search", 15),
    ("back-search", 5),
    ("repeat-search", 43),
    ("reverse-search", 45),
    ("next-file", 20),
    ("prev-file", 23),
    ("examine", 9),
    ("status", 28),
    ("quit", 24),
    ("forw-forever", 50),
    ("repaint", 25),
    ("set-mark", 26),
    ("goto-mark", 18),
    ("help", 19),
    ("noaction", 101),
    ("invalid", 102),
    ("goto-end-buffered", 57),
    ("forw-line-force", 29),
    ("forw-screen-force", 40),
    ("forw-window", 33),
    ("back-window", 34),
    ("next-tag", 53),
    ("prev-tag", 54),
    ("repaint-flush", 11),
    ("flush-repaint", 11),
    ("debug", 8),
    ("clear-search", 70),
    ("back-line-force", 30),
    ("forw-until-hilite", 56),
    ("undo-hilite", 39),
    ("percent", 21),
    ("no-scroll", 58),
    ("end-scroll", 59),
    ("forw-bracket", 35),
    ("back-bracket", 36),
    ("repeat-search-all", 44),
    ("reverse-search-all", 46),
    ("osc8-forw-search", 71),
    ("osc8-back-search", 72),
    ("osc8-open", 73),
    ("filter", 55),
    ("set-mark-bottom", 63),
    ("clear-mark", 62),
    ("index-file", 38),
    ("remove-file", 52),
    ("toggle-option", 47),
    ("toggle-flag", 47),
    ("display-option", 7),
    ("display-flag", 7),
    ("pipe", 37),
    ("visual", 32),
    ("shell", 27),
    ("pshell", 69),
    ("firstcmd", 10),
    ("first-cmd", 10),
    ("version", 31),
    ("digit", 6),
];
const EDIT: &[(&str, u8)] = &[
    ("left", 4),
    ("right", 3),
    ("home", 9),
    ("end", 10),
    ("up", 13),
    ("down", 14),
    ("delete", 8),
    ("kill-line", 2),
    ("backspace", 1),
    ("abort", 20),
    ("invalid", 102),
    ("forw-complete", 17),
    ("back-complete", 18),
    ("expand", 15),
    ("literal", 19),
    ("word-left", 5),
    ("word-right", 6),
    ("insert", 7),
    ("word-delete", 12),
    ("word-backspace", 11),
];
const SPECIAL: &[u8] = b" rludUDhexiLRX1tBb";
/// The code of a line that says `#stop`, and the mark of an extra string.
const STOP: u8 = 103;
const EXTRA: u8 = 128;
const HEAD: &[u8] = b"\0M+G";
const TAIL: &[u8] = b"xEnd";
/// What each section starts with. Its size has two digits to the base of 64.
const TAGS: &[u8] = b"cev";
const LIMIT: usize = 4096;
fn bad() -> io::Error {
    io::Error::other("not a lesskey file")
}

/// The compiled form of a source, or the size of a section that is too long.
fn compile(entries: &[Entry]) -> Result<Vec<u8>, usize> {
    let mut sections = [Vec::new(), Vec::new(), Vec::new()];
    let mut variables: Vec<(&[u8], Vec<u8>)> = Vec::new();
    for entry in entries {
        match entry {
            Entry::Stop(section) => sections[*section as usize].extend([0, STOP]),
            Entry::Variable {
                name,
                append,
                value,
            } => {
                let earlier = variables.iter_mut().rev().find(|(known, _)| known == name);
                match earlier.filter(|_| *append) {
                    Some((_, text)) => text.extend(value),
                    None => variables.push((name, value.clone())),
                }
            }
            Entry::Binding {
                section,
                keys,
                action,
                extra,
            } => {
                let actions = if *section == Section::Edit {
                    EDIT
                } else {
                    COMMAND
                };
                let action = actions.iter().find(|(name, _)| name == action);
                let action = action.map_or(0, |&(_, code)| code);
                let out = &mut sections[*section as usize];
                for key in keys {
                    match key {
                        // The keys are a string, which ends here.
                        Key::Byte(0) => break,
                        Key::Byte(c) => out.push(*c),
                        Key::Special(name) => {
                            let code = SPECIAL.iter().position(|c| c == name).unwrap_or(0);
                            out.extend([11, code as u8, 6, 1, 1, 1])
                        }
                    }
                }
                out.push(0);
                match extra {
                    None => out.push(action),
                    Some(extra) => {
                        out.push(action | EXTRA);
                        out.extend(extra);
                        out.push(0)
                    }
                }
            }
        }
    }
    for (name, value) in variables {
        let out = &mut sections[Section::Env as usize];
        out.extend(name);
        out.extend([0, 1 | EXTRA]);
        out.extend(value);
        out.push(0)
    }
    let mut bytes = HEAD.to_vec();
    for (&tag, data) in TAGS.iter().zip(sections) {
        if data.len() >= LIMIT {
            return Err(data.len());
        }
        bytes.extend([tag, (data.len() % 64) as u8, (data.len() / 64) as u8]);
        bytes.extend(data)
    }
    bytes.extend(TAIL);
    Ok(bytes)
}
fn terminated<'a>(bytes: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let n = bytes.iter().position(|&b| b == 0).ok_or_else(bad)?;
    let value = &bytes[..n];
    *bytes = &bytes[n + 1..];
    Ok(value)
}
/// What a compiled file says.
pub fn decode(bytes: &[u8]) -> io::Result<Vec<Entry>> {
    let mut bytes = bytes.strip_prefix(HEAD).ok_or_else(bad)?;
    let mut entries = Vec::new();
    let sections = [Section::Command, Section::Edit, Section::Env];
    for (section, &expected) in sections.into_iter().zip(TAGS) {
        let [tag, lo, hi, rest @ ..] = bytes else {
            return Err(bad());
        };
        if *tag != expected || *lo >= 64 || *hi >= 64 {
            return Err(bad());
        }
        let (mut data, tail) = rest
            .split_at_checked(usize::from(*lo) + 64 * usize::from(*hi))
            .ok_or_else(bad)?;
        bytes = tail;
        while !data.is_empty() {
            let mut name = terminated(&mut data)?;
            let (&code, rest) = data.split_first().ok_or_else(bad)?;
            data = rest;
            let extra = if code & EXTRA != 0 {
                Some(terminated(&mut data)?.to_vec())
            } else {
                None
            };
            if name.is_empty() && code == STOP {
                entries.push(Entry::Stop(section));
                continue;
            }
            if section == Section::Env {
                let value = extra.filter(|_| code == 1 | EXTRA && !name.is_empty());
                entries.push(Entry::Variable {
                    name: name.to_vec(),
                    append: false,
                    value: value.ok_or_else(bad)?,
                });
                continue;
            }
            let mut keys = Vec::new();
            while let Some((&c, rest)) = name.split_first() {
                if let [11, code, 6, 1, 1, 1, rest @ ..] = name {
                    let name_of = SPECIAL.get(usize::from(*code)).ok_or_else(bad)?;
                    keys.push(Key::Special(*name_of));
                    name = rest
                } else {
                    keys.push(Key::Byte(c));
                    name = rest
                }
            }
            let actions = if section == Section::Edit {
                EDIT
            } else {
                COMMAND
            };
            let action = actions.iter().find(|(_, known)| *known == code & !EXTRA);
            entries.push(Entry::Binding {
                section,
                keys,
                action: action.ok_or_else(bad)?.0,
                extra,
            })
        }
    }
    if bytes != TAIL {
        return Err(bad());
    }
    Ok(entries)
}
fn home(name: &str) -> io::Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("HOME").ok_or_else(bad)?).join(name))
}
const USAGE: &str = "usage: lesskey [-o output] [input]";
/// How run failed, so main can print each the way the reference does.
enum Failure {
    /// An option or operand the command line cannot take: the usage line.
    Usage,
    /// The source file could not be opened, which the reference counts as -1 errors.
    Input,
    /// Lines of the source were refused.
    Source(PathBuf, Vec<Fault>),
    /// A section has more bytes than a compiled file can hold.
    Size(usize),
    /// The compiled file could not be written.
    Output(PathBuf, io::Error),
    Other(io::Error),
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Other(e)
    }
}
fn run(argv: impl Iterator<Item = OsString>) -> Result<(), Failure> {
    let (mut input, mut output) = (None, None);
    let mut opts = true;
    let mut args = argv.skip(1);
    while let Some(arg) = args.next() {
        if opts {
            match arg.as_bytes() {
                b"--help" => {
                    bu_sys::println!("Usage: lesskey [-o FILE | --output=FILE] [--] [SOURCE]\nCompile pager bindings from SOURCE or ~/.lesskey. Use - for stdin. Output defaults to ~/.less.");
                    return Ok(());
                }
                b"--version" | b"-V" => {
                    bu_sys::println!(
                        "{}",
                        bu_diag::version_line("lesskey", env!("CARGO_PKG_VERSION"))
                    );
                    return Ok(());
                }
                b"--" => {
                    opts = false;
                    continue;
                }
                b"-o" | b"--output" => {
                    output = Some(PathBuf::from(args.next().ok_or(Failure::Usage)?));
                    continue;
                }
                b"--output=" => return Err(Failure::Usage),
                s if s.starts_with(b"--output=") || s.starts_with(b"-o") => {
                    output = Some(PathBuf::from(OsStr::from_bytes(if s.starts_with(b"-o") {
                        &s[2..]
                    } else {
                        &s[9..]
                    })));
                    continue;
                }
                [b'-', _, ..] => return Err(Failure::Usage),
                _ => (),
            }
        }
        if input.replace(PathBuf::from(arg)).is_some() {
            return Err(Failure::Usage);
        }
    }
    let path = match input {
        Some(path) => path,
        None => home(".lesskey")?,
    };
    let data = if path.as_os_str() == "-" {
        let mut v = Vec::new();
        io::stdin().read_to_end(&mut v)?;
        v
    } else {
        let mut v = Vec::new();
        std::fs::File::open(&path)
            .map_err(|_| Failure::Input)?
            .read_to_end(&mut v)?;
        v
    };
    let entries = parse(&data).map_err(|faults| Failure::Source(path, faults))?;
    let path = match output.or_else(|| std::env::var_os("LESSKEY").map(PathBuf::from)) {
        Some(p) => p,
        None => home(".less")?,
    };
    // The reference prints its notice before it opens the output.
    bu_sys::eprintln!("NOTE: lesskey is deprecated.\n      It is no longer necessary to run lesskey,\n      when using less version 582 and later.");
    let result = compile(&entries).map_err(Failure::Size)?;
    std::fs::write(&path, result).map_err(|e| Failure::Output(path, e))?;
    Ok(())
}
/// A text with its control characters as numbers.
fn shown(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &c in text {
        if c.is_ascii_control() {
            out.extend(format!("\\x{c:02x}").bytes())
        } else {
            out.push(c)
        }
    }
    out
}
/// Write diagnostic pieces to stderr, keeping file names as bytes.
fn report(pieces: &[&[u8]]) {
    use io::Write;
    let mut err = io::stderr().lock();
    let _ = pieces
        .iter()
        .try_for_each(|p| err.write_all(p))
        .and_then(|_| err.write_all(b"\n"));
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(argv) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Failure::Usage) => report(&[USAGE.as_bytes()]),
        Err(Failure::Input) => report(&[b"-1 errors; no output produced"]),
        Err(Failure::Size(size)) => {
            report(&[format!("error: cannot write {size}, max {LIMIT}").as_bytes()])
        }
        Err(Failure::Source(path, faults)) => {
            for Fault { line, what } in &faults {
                let line = line.to_string();
                report(&[
                    path.as_os_str().as_bytes(),
                    b": line ",
                    line.as_bytes(),
                    b": ",
                    shown(what).as_slice(),
                ]);
            }
            report(&[format!("{} errors; no output produced", faults.len()).as_bytes()]);
        }
        Err(Failure::Output(path, e)) => report(&[
            path.as_os_str().as_bytes(),
            b": ",
            bu_diag::file_error(&e).as_bytes(),
        ]),
        Err(Failure::Other(e)) => report(&[b"lesskey: ", bu_diag::file_error(&e).as_bytes()]),
    }
    ExitCode::FAILURE
}
#[cfg(test)]
mod tests;
