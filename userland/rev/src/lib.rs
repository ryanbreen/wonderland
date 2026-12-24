#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{io::Write, process::ExitCode};
const HELP: &str = r#"Usage: rev [OPTION]... [FILE]...
Reverse the characters on each line of the files, or of standard input.
  -0, --zero  Records end with a zero byte
  -h  Show usage    -V  Show release
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("zero", Some('0'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    os::unix::ffi::OsStrExt,
};
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("rev");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    let mut end = '\n';
    for o in &parsed.options {
        match o.name {
            "zero" => end = '\0',
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    // Standard input has no name of its own, and a dash is a file like any other.
    let mut files: Vec<_> = parsed.operands.into_iter().map(Some).collect();
    if files.is_empty() {
        files.push(None)
    }
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            // Input that does not read or decode ends the whole run.
            let refuse = |reason: &str| io::Error::other(format!("fgetwc() failed: {reason}"));
            let input: Box<dyn Read> = match file.map(File::open) {
                None => Box::new(bu_sys::stdin().map_err(|e| refuse(&bu_diag::file_error(&e)))?),
                Some(Ok(input)) => Box::new(input),
                Some(Err(error)) => {
                    failed = true;
                    let mut err = io::stderr().lock();
                    // rev prints the native name verbatim, including spaces.
                    err.write_all(b"rev: cannot open ")?;
                    err.write_all(file.unwrap_or_default().as_bytes())?;
                    writeln!(err, ": {}", bu_diag::file_error(&error))?;
                    continue;
                }
            };
            let mut input = BufReader::new(input);
            let (mut line, mut reversed) = (Vec::new(), Vec::new());
            while input
                .read_until(end as u8, &mut line)
                .map_err(|e| refuse(&bu_diag::file_error(&e)))?
                > 0
            {
                let record = std::str::from_utf8(&line)
                    .map_err(|_| refuse("Invalid or incomplete multibyte or wide character"))?;
                let text = record.strip_suffix(end).unwrap_or(record);
                reversed.clear();
                if text.is_ascii() {
                    reversed.extend(text.bytes().rev())
                } else {
                    for ch in text.chars().rev() {
                        reversed.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes())
                    }
                }
                out.write_all(&reversed)?;
                if text.len() != line.len() {
                    write!(out, "{end}")?
                }
                line.clear()
            }
        }

        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
