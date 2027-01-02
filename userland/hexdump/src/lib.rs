#![forbid(unsafe_code)]
mod color;
mod format;
use bu_color::When;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use format::{Format, Unit};
use std::{
    ffi::OsStr,
    fs,
    io::{self, IsTerminal, Read, Seek, SeekFrom, Write},
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("one-byte-octal", Some('b'), Arg::Flag),
    Spec::new("one-byte-hex", Some('X'), Arg::Flag),
    Spec::new("one-byte-char", Some('c'), Arg::Flag),
    Spec::new("canonical", Some('C'), Arg::Flag),
    Spec::new("two-bytes-decimal", Some('d'), Arg::Flag),
    Spec::new("two-bytes-octal", Some('o'), Arg::Flag),
    Spec::new("two-bytes-hex", Some('x'), Arg::Flag),
    Spec::new("color", Some('L'), Arg::Optional),
    Spec::new("format", Some('e'), Arg::Required),
    Spec::new("format-file", Some('f'), Arg::Required),
    Spec::new("length", Some('n'), Arg::Required),
    Spec::new("skip", Some('s'), Arg::Required),
    Spec::new("no-squeezing", Some('v'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// A number of bytes, with the unit that can follow it. `what` is its name in an error.
fn number(value: &OsStr, what: &str) -> io::Result<u64> {
    bu_intarg::size(value).map_err(|bad| {
        let text = bu_intarg::message(&format!("failed to parse {what}"), value, bad);
        let reason = if bad == bu_intarg::Bad::Invalid {
            ": Invalid argument"
        } else {
            ""
        };
        io::Error::other(text + reason)
    })
}
/// Whether to color without a word about it: on a terminal that has colors.
fn colorful() -> bool {
    let plain = |term: std::ffi::OsString| {
        term.is_empty() || term == "dumb" || term.as_encoded_bytes().starts_with(b"vt")
    };
    io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && !std::env::var_os("TERM").is_none_or(plain)
}

fn canonical(out: &mut impl Write, offset: u64, data: &[u8]) -> io::Result<()> {
    write!(out, "{offset:08x}  ")?;
    for i in 0..16 {
        if i == 8 {
            write!(out, " ")?
        }
        if let Some(b) = data.get(i) {
            write!(out, "{b:02x} ")?
        } else {
            write!(out, "   ")?
        }
    }
    write!(out, " |")?;
    for &b in data.iter().take(16) {
        out.write_all(&[if (32..127).contains(&b) { b } else { b'.' }])?
    }
    writeln!(out, "|")
}

enum View {
    Canonical,
    Custom(Format),
}
/// How the offset of the end is shown.
enum End<'a> {
    Digits(usize),
    Unit(&'a Unit),
}

/// A format of an option of its own: rows with an offset, and the offset of the end.
fn standard(units: &str) -> io::Result<View> {
    let text = format!(r#""%07_ax " {units} "\n" "%07_Ax\n""#);
    Ok(View::Custom(Format::parse(text, false)?))
}

fn dump(
    status: &std::cell::Cell<u8>,
    name: &str,
    p: bu_opt::Parsed<'_>,
    out: &mut impl Write,
) -> io::Result<()> {
    let mut views = Vec::new();
    let mut length = u64::MAX;
    let mut skip = 0;
    let mut verbose = false;
    let mut when = When::Auto;
    for o in p.options.iter().filter(|o| o.name == "color") {
        let word = o.value.map_or("auto".into(), OsStr::to_string_lossy);
        // The short option takes its word with an equals sign as well.
        let word = word.strip_prefix('=').unwrap_or(&word);
        when = When::parse(word)
            .ok_or_else(|| io::Error::other(format!("unsupported color mode: '{word}'")))?;
    }
    let color = when.enabled(when == When::Auto && colorful());
    for o in p.options {
        let v = o.value.unwrap_or_default();
        match o.name {
            "color" => {}
            "length" => length = number(v, "length")?,
            "skip" => skip = number(v, "offset")?,
            "no-squeezing" => verbose = true,
            "format" => views.push(View::Custom(Format::parse(v.as_encoded_bytes(), color)?)),
            "format-file" => {
                let text = fs::read(v).map_err(|e| {
                    let reason = bu_diag::file_error(&e);
                    io::Error::other(format!("can't read {}: {reason}", v.to_string_lossy()))
                })?;
                for line in text
                    .split(|&b| b == b'\n')
                    .map(<[u8]>::trim_ascii)
                    .filter(|s| !s.is_empty() && !s.starts_with(b"#"))
                {
                    views.push(View::Custom(Format::parse(line, color)?))
                }
            }
            "canonical" => views.push(View::Canonical),
            kind => {
                let units = match kind {
                    "one-byte-octal" => r#"16/1 "%03o ""#,
                    "one-byte-hex" => r#"16/1 " %02x ""#,
                    "one-byte-char" => r#"16/1 "%3_c ""#,
                    "two-bytes-decimal" => r#"8/2 "  %05u ""#,
                    "two-bytes-octal" => r#"8/2 " %06o ""#,
                    _ => r#"8/2 "   %04x ""#,
                };
                views.push(standard(units)?)
            }
        }
    }
    if views.is_empty() {
        if name == "hd" {
            views.push(View::Canonical);
        } else {
            views.push(standard(r#"8/2 "%04x ""#)?);
        }
    }
    let size = views
        .iter()
        .map(|v| match v {
            View::Canonical => 16,
            View::Custom(f) => f.size(),
        })
        .max()
        .unwrap();
    if size == 0 {
        // No format takes a byte.
        length = 0;
    }
    if size > 16 * 1024 * 1024 {
        return Err(io::Error::other("invalid block size"));
    }
    let mut offset = 0;
    let mut prev = Vec::new();
    let mut block = vec![0; size];
    let mut filled = 0;
    let mut repeated = false;
    let mut paths = p.operands;
    if paths.is_empty() {
        paths.push(OsStr::new("-"))
    }
    let mut opened = false;
    let mut emit = |data: &[u8], offset: &mut u64| -> io::Result<()> {
        if !verbose && prev == data {
            if !repeated {
                writeln!(out, "*")?
            }
            repeated = true
        } else {
            for view in &views {
                match view {
                    View::Canonical => canonical(out, *offset, data)?,
                    View::Custom(f) => f.print(out, *offset, data, size)?,
                }
            }
            prev.clear();
            prev.extend_from_slice(data);
            repeated = false
        }
        *offset = offset.wrapping_add(data.len() as u64);
        Ok(())
    };
    let mut paths = paths.into_iter().peekable();
    while let Some(path) = paths.next() {
        let report = |e: io::Error| -> io::Result<()> {
            // A directory gets a message, and leaves the status as it is.
            if e.kind() != io::ErrorKind::IsADirectory {
                status.set(1);
            }
            let mut err = bu_sys::messages().lock();
            write!(err, "{name}: ")?;
            err.write_all(path.as_encoded_bytes())?;
            writeln!(err, ": {}", bu_diag::file_error(&e))
        };
        let mut skipped = 0;
        let mut input: Box<dyn Read + '_> = if path == "-" {
            Box::new(io::stdin().lock())
        } else {
            match fs::File::open(path) {
                Ok(mut f) => {
                    // A file need not be read up to where the dump begins.
                    if let Some(m) = f.metadata().ok().filter(|m| skip > 0 && m.is_file()) {
                        skipped = f.seek(SeekFrom::Start(skip.min(m.len()))).unwrap_or(0);
                    }
                    Box::new(f)
                }
                Err(e) => {
                    report(e)?;
                    continue;
                }
            }
        };
        opened = true;
        match io::copy(&mut input.by_ref().take(skip - skipped), &mut io::sink()) {
            Ok(n) => skipped += n,
            Err(e) => {
                report(e)?;
                continue;
            }
        };
        // What is no pipe on standard input can be skipped past its end, if nothing follows it.
        let place = || bu_sys::stdin_file().and_then(|mut f| f.stream_position());
        if path == "-" && paths.peek().is_none() && skipped < skip && place().is_ok() {
            skipped = skip;
        }
        offset += skipped;
        skip -= skipped;
        // With a length, nothing behind it is read: what comes next may want it.
        let held = if length == u64::MAX { 1 << 16 } else { 0 };
        let mut input = io::BufReader::with_capacity(held, input);
        loop {
            let want = length.min((size - filled) as u64) as usize;
            let n = if want == 0 {
                0
            } else {
                match input.read(&mut block[filled..filled + want]) {
                    Ok(n) => n,
                    Err(e) => {
                        report(e)?;
                        break;
                    }
                }
            };
            length -= n as u64;
            filled += n;
            if n > 0 && filled == size {
                emit(&block, &mut offset)?;
                filled = 0;
            }
            if n == 0 || length == 0 {
                break;
            }
        }
        if length == 0 && size > 0 {
            break;
        }
    }
    if !opened {
        return Err(io::Error::other("all input file arguments failed"));
    }
    if filled > 0 {
        emit(&block[..filled], &mut offset)?;
    }
    if offset > 0 && size > 0 {
        // The last one asked for is the one that is shown.
        let ends = views.iter().flat_map(|view| {
            let (digits, format) = match view {
                View::Canonical => (Some(End::Digits(8)), None),
                View::Custom(format) => (None, Some(format)),
            };
            let units = format.into_iter().flat_map(Format::units);
            digits
                .into_iter()
                .chain(units.filter(|u| u.has_end()).map(End::Unit))
        });
        match ends.last() {
            Some(End::Digits(width)) => writeln!(out, "{offset:0width$x}")?,
            Some(End::Unit(unit)) => unit.finish(out, offset)?,
            None => {}
        }
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("hexdump", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let d = Diagnostics(name);
    let args = argv.skip(1).collect::<Vec<_>>();
    let p = match bu_opt::getopt_long(OPT, &args) {
        Ok(p) => p,
        Err(e) => return d.usage(e, 1),
    };
    let help = format!(
        "Usage: {name} [-bXcCdoxv] [-s SKIP] [-n LENGTH] [-e FORMAT] [-f FILE] [-L[WHEN]] [INPUT]...
Show byte or word values. -C pairs hex with text. -v keeps repeated rows.
Formats consist of repeated [count/size] quoted printf fields. -L colors the
fields that name a color, as in %x_L[red]: auto, always, or never.
"
    );
    for o in &p.options {
        match o.name {
            "help" => return d.help(&help, 0),
            "version" => return d.version(version, 0),
            _ => (),
        }
    }
    let status = std::cell::Cell::new(0);
    d.finish(
        bu_diag::stdout(|out| dump(&status, name, p, out)),
        status.get(),
    )
}
