#![forbid(unsafe_code)]
use bu_bytes::{find_byte, ByteSlice};
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, BufReader, Write},
    process::ExitCode,
};
const HELP: &str = r#"Usage: paste [OPTION]... [FILE]...
Combine successive records from each input into a row.
  -d, --delimiters=LIST  Cycle separators (\0 omits one)
  -s, --serial  Make one row per file
  -z, --zero-terminated  Use NUL instead of newline
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("delimiters", Some('d'), Arg::Required),
    Spec::new("serial", Some('s'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// An input that is over at its first end, also where a terminal would give more.
fn open(name: &OsStr) -> io::Result<Box<dyn BufRead>> {
    if name == "-" {
        return Ok(Box::new(bu_io::ToEnd::new(bu_io::stdin()?)));
    }
    let file = BufReader::with_capacity(bu_io::PIECE, File::open(name)?);
    Ok(Box::new(bu_io::ToEnd::new(file)))
}

/// Give the next line to `each`, in parts and without its end, and tell whether there was one.
/// An error of `each` is the outer one, and one of the input the inner one.
fn line(
    input: &mut dyn BufRead,
    end: u8,
    mut each: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<io::Result<bool>> {
    let mut any = false;
    loop {
        let ready = match input.fill_buf() {
            Ok([]) => return Ok(Ok(any)),
            Ok(ready) => ready,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Ok(Err(e)),
        };
        any = true;
        let found = find_byte(ready, end);
        each(&ready[..found.unwrap_or(ready.len())])?;
        let used = found.map_or(ready.len(), |at| at + 1);
        input.consume(used);
        if found.is_some() {
            return Ok(Ok(true));
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("paste");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"))
    }

    let mut serial = false;
    let mut term = b'\n';
    let mut separators: Vec<&[u8]> = vec![b"\t"];
    for opt in parsed.options {
        match opt.name {
            "serial" => serial = true,
            "zero-terminated" => term = 0,
            "delimiters" => {
                separators.clear();
                let list = opt.value.unwrap();
                let bytes = list.as_encoded_bytes();
                let mut chars = bytes.unit_indices().map(|(i, u)| &bytes[i..i + u.width()]);
                while let Some(ch) = chars.next() {
                    separators.push(if ch != b"\\" {
                        ch
                    } else {
                        match chars.next() {
                            Some(b"0") => b"",
                            Some(b"t") => b"\t",
                            Some(b"n") => b"\n",
                            Some(b"b") => b"\x08",
                            Some(b"r") => b"\r",
                            Some(b"f") => b"\x0c",
                            Some(b"v") => b"\x0b",
                            Some(c) => c,
                            None => {
                                let list = bu_diag::option_value(list);
                                let text = format!(
                                    "delimiter list ends with an unescaped backslash: {list}"
                                );
                                return diag.error(text, 1);
                            }
                        }
                    })
                }
                if separators.is_empty() {
                    separators.push(b"")
                }
            }
            _ => {}
        }
    }
    let mut failed = false;
    let mut inputs = Vec::new();
    let mut stdin = None;
    let mut slots = Vec::new();
    for file in files.iter().copied().filter(|_| !serial) {
        let index = inputs.len();
        if file == "-" {
            if let Some(slot) = stdin {
                slots.push(slot);
                continue;
            }
            stdin = Some(index);
        }
        match open(file) {
            Ok(f) => {
                inputs.push(Some(f));
                slots.push(index);
            }
            Err(e) => {
                return diag.error(
                    format!("{}: {}", bu_diag::input_name(file), bu_diag::file_error(&e)),
                    1,
                )
            }
        }
    }
    let result = bu_diag::stdout(|out| {
        let sep = |i: usize| separators[i % separators.len()];
        if serial {
            for file in files {
                let Some(mut input) = diag.input_result(file, open(file), &mut failed) else {
                    continue;
                };
                for i in 0.. {
                    let mut first = i > 0;
                    let read = line(&mut *input, term, |part| {
                        if std::mem::take(&mut first) {
                            out.write_all(sep(i - 1))?;
                        }
                        out.write_all(part)
                    })?;
                    if diag.input_result(file, read, &mut failed) != Some(true) {
                        break;
                    }
                }
                out.write_all(&[term])?
            }
        } else {
            // The separators before a file that still has a line. Without one, there is no row.
            let mut held = Vec::new();
            loop {
                held.clear();
                let mut any = false;
                for (i, &index) in slots.iter().enumerate() {
                    if i > 0 {
                        held.extend_from_slice(sep(i - 1))
                    }
                    let Some(input) = &mut inputs[index] else {
                        continue;
                    };
                    let read = line(&mut **input, term, |part| {
                        if !held.is_empty() {
                            out.write_all(&held)?;
                            held.clear();
                        }
                        out.write_all(part)
                    })?;
                    // A file that cannot be read has ended for the others.
                    match diag.input_result(files[i], read, &mut failed) {
                        Some(true) => any = true,
                        _ => inputs[index] = None,
                    }
                }
                if !any {
                    break;
                }
                out.write_all(&held)?;
                out.write_all(&[term])?
            }
        }
        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
