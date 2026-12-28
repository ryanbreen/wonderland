//! look(1) — find dictionary entries by prefix.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = r#"Usage: look [OPTION]... STRING [FILE]
Print matching lines from a sorted file. Without FILE use WORDLIST or
/usr/share/dict/words, enabling dictionary order and case folding.
Exit with status 1 for no match or a file error.
  -d, --alphanum  Compare letters, numbers, and blanks.
  -f, --ignore-case  Ignore letter case.
  -a, --alternative  Select /usr/share/dict/web2.
  -t, --terminate CHAR  End the key just after the first CHAR.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("alphanum", Some('d'), Arg::Flag),
    Spec::new("ignore-case", Some('f'), Arg::Flag),
    Spec::new("alternative", Some('a'), Arg::Flag),
    Spec::new("terminate", Some('t'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("look");
    bu_sys::quiet_sigpipe();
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

    let [key, rest @ ..] = parsed.operands.as_slice() else {
        return diag.usage("missing search string", 2);
    };
    if rest.len() > 1 {
        return diag.usage("too many arguments", 2);
    }
    let mut dictionary = rest.is_empty();
    let mut fold = dictionary;
    let mut alt = false;
    let mut end = None;
    for o in parsed.options {
        match o.name {
            "alphanum" => dictionary = true,
            "ignore-case" => fold = true,
            "alternative" => alt = true,
            "terminate" => end = o.value.unwrap().as_bytes().units().next(),
            _ => {}
        }
    }
    let default = if alt {
        "/usr/share/dict/web2".into()
    } else {
        std::env::var_os("WORDLIST").unwrap_or_else(|| "/usr/share/dict/words".into())
    };
    let file = rest.first().copied().unwrap_or(&default);
    let input = match File::open(file) {
        Ok(f) => f,
        // The reference names the file by its exact bytes and exits 1
        // (bcapture, util-linux 2.41.5).
        Err(e) => {
            use std::io::Write;
            use std::os::unix::ffi::OsStrExt;
            let mut err = std::io::stderr().lock();
            let _ = err
                .write_all(b"look: ")
                .and_then(|_| err.write_all(file.as_bytes()))
                .and_then(|_| writeln!(err, ": {}", bu_diag::file_error(&e)));
            return ExitCode::from(1);
        }
    };
    let accept = |u: &Unit| {
        !dictionary
            || u.scalar()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, ' ' | '\t'))
    };
    let mut raw = key.as_bytes();
    if let Some((i, u)) = raw.unit_indices().find(|(_, u)| Some(*u) == end) {
        raw = &raw[..i + u.width()];
    }
    let prefix: Vec<_> = raw.units().filter(accept).collect();
    let bare = !dictionary && !fold;
    // Where a line stands beside those that begin with the prefix.
    let order = |line: &[u8]| {
        if bare {
            return line[..line.len().min(raw.len())].cmp(raw);
        }
        let mut chars = line.units().filter(accept);
        let mut places = prefix.iter().map(|&wanted| {
            let found = chars.next();
            found.map_or(Ordering::Less, |found| compared(found, wanted, fold))
        });
        places
            .find(|place| place.is_ne())
            .unwrap_or(Ordering::Equal)
    };
    let mut found = false;
    let result = bu_diag::stdout(|out| {
        let label = |e| bu_diag::labeled(bu_diag::input_name(file), e);
        let start = first(&input, &order).map_err(label)?;
        for sorted in [true, false] {
            if !sorted && start == 0 || found {
                break;
            }
            if start > 0 {
                let start = if sorted { start } else { 0 };
                (&input).seek(SeekFrom::Start(start)).map_err(label)?;
            }
            let (mut lines, mut line) = (BufReader::with_capacity(BLOCK, &input), Vec::new());
            while lines.read_until(b'\n', &mut line).map_err(label)? != 0 {
                let text = line.strip_suffix(b"\n").unwrap_or(&line);
                let place = order(text);
                if place.is_eq() {
                    found = true;
                    out.write_all(text)?;
                    out.write_all(b"\n")?;
                } else if found || sorted && start > 0 && place.is_gt() {
                    break;
                }
                line.clear();
            }
        }
        Ok(())
    });
    diag.finish(result, u8::from(!found))
}

const BLOCK: usize = 64 * 1024;

/// A line of a sorted file that stands before all that the caller looks for, and so near them
/// that reading from there is quick. In a file that is not sorted, it may be any line. A pipe
/// or a device is read from its start, and is left as it is here.
fn first(file: &File, order: impl Fn(&[u8]) -> Ordering) -> io::Result<u64> {
    let about = file.metadata()?;
    if !about.is_file() {
        return Ok(0);
    }
    let (mut low, mut high) = (0, about.len());
    let mut input = BufReader::with_capacity(4096, file);
    let mut line = Vec::new();
    while low + (BLOCK as u64) < high {
        let middle = low + (high - low) / 2;
        input.seek(SeekFrom::Start(middle))?;
        let start = middle + input.skip_until(b'\n')? as u64;
        line.clear();
        let length = input.read_until(b'\n', &mut line)? as u64;
        if start < high && order(line.strip_suffix(b"\n").unwrap_or(&line)).is_lt() {
            low = start + length;
        } else {
            high = middle;
        }
    }
    input.seek(SeekFrom::Start(0))?;
    Ok(low)
}

/// How two characters stand. The small form of one can be several, as that of İ is, and all of
/// them count.
fn compared(a: Unit, b: Unit, fold: bool) -> Ordering {
    let place = |unit| match unit {
        Unit::Scalar(c) => u32::from(c),
        Unit::Invalid(b) => u32::from(char::MAX) + u32::from(b),
    };
    match (a, b) {
        (Unit::Scalar(a), Unit::Scalar(b)) if fold && a != b => {
            a.to_lowercase().cmp(b.to_lowercase())
        }
        _ => place(a).cmp(&place(b)),
    }
}

use bu_bytes::{ByteSlice, Unit};
use std::{
    cmp::Ordering,
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom, Write},
    os::unix::ffi::OsStrExt,
};
