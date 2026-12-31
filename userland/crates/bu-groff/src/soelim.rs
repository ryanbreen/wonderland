//! soelim(1): put the files that `.so` requests name in the place of the requests, so
//! that the preprocessors see them.
use crate::{
    filters::{Context, Document},
    output, source,
};
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Arg::*, Spec};
use bu_roff::{Messages, Reach};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const NAME: &str = "soelim";
const SYNOPSIS: &str = "\
usage: soelim [-Crt] [-I FOLDER] [FILE...]
usage: soelim {-v | --version}
usage: soelim --help
";
const HELP: &str = "
Write each FILE, or standard input, with the files that its '.so FILE' lines name in the
place of those lines.

  -C              know .so whatever follows the name of the request
  -I FOLDER       look for files in FOLDER before the current one; can be repeated
  -r              do not say in requests which file and line the text comes from
  -t              say it in comments of TeX instead
  -v, --version   show the version and exit
      --help      show this help and exit
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("C", 'C'),
    Spec::short_only("r", 'r'),
    Spec::short_only("t", 't'),
    Spec::short_value("I", 'I'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
];

/// How deep files may name each other, and how much text they may make.
const DEPTH: usize = 100;
const MOST: usize = 64 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Marks {
    Requests,
    Comments,
    None,
}

struct Soelim<'a> {
    folders: &'a [PathBuf],
    reach: &'a Reach,
    old: bool,
    marks: Marks,
    out: Vec<u8>,
    err: &'a mut dyn Write,
    /// The text has no end, or is too long.
    stopped: bool,
}

/// The name of the file after `.so`, without the escapes that stand for a space or a
/// backslash. None has another one.
fn target(argument: &[u8]) -> Option<Vec<u8>> {
    let argument = argument.trim_ascii_start();
    let mut name = Vec::new();
    let mut bytes = argument.iter();
    while let Some(&byte) = bytes.next() {
        match byte {
            b' ' => break,
            b'\\' => match bytes.next()? {
                b' ' => name.push(b' '),
                b'\\' | b'e' => name.push(b'\\'),
                _ => return None,
            },
            _ => name.push(byte),
        }
    }
    (!name.is_empty()).then_some(name)
}

impl Soelim<'_> {
    fn mark(&mut self, line: usize, name: &[u8]) {
        let (before, between) = match self.marks {
            Marks::Requests => (format!(".lf {line} "), ""),
            Marks::Comments => ("% file ".to_owned(), "line"),
            Marks::None => return,
        };
        self.out.extend_from_slice(before.as_bytes());
        self.out.extend_from_slice(name);
        if !between.is_empty() {
            self.out
                .extend_from_slice(format!(", {between} {line}").as_bytes());
        }
        self.out.push(b'\n');
    }

    fn error(&mut self, name: &[u8], line: usize, text: &str) {
        let place = String::from_utf8_lossy(name);
        let _ = writeln!(self.err, "{NAME}:{place}:{line}: error: {text}");
    }

    /// Read a file, and say what its name is with its folder.
    fn open(&self, name: &OsStr) -> io::Result<(Vec<u8>, Vec<u8>)> {
        let path = Path::new(name);
        if path.is_absolute() {
            return Ok((name.as_bytes().to_owned(), self.reach.read(path, &[])?));
        }
        let folders = self.folders.iter().map(PathBuf::as_path);
        let mut problem = None;
        for folder in folders.chain([Path::new(".")]) {
            let found = folder.join(path);
            match self.reach.read(&found, &[]) {
                Ok(text) => return Ok((found.into_os_string().into_vec(), text)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => problem = problem.or(Some(e)),
                Err(e) => return Err(e),
            }
        }
        Err(problem.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
    }

    fn file(&mut self, name: &[u8], text: &[u8], depth: usize) {
        let mut name = name.to_owned();
        self.mark(1, &name);
        let mut number = 0;
        for row in text.split_inclusive(|&b| b == b'\n') {
            if self.stopped {
                return;
            }
            number += 1;
            let line = row.strip_suffix(b"\n").unwrap_or(row);
            if let Some(argument) = line.strip_prefix(b".so") {
                let apart = self.old || argument.starts_with(b" ");
                if let Some(target) = target(argument).filter(|_| apart) {
                    if self.include(&name, number, &target, depth) {
                        self.mark(number + 1, &name);
                        continue;
                    }
                }
            } else if let Some(argument) = line.strip_prefix(b".lf ") {
                let argument = argument.trim_ascii_start();
                let mut words = argument.splitn(2, |&b| b == b' ');
                let first = words.next().and_then(|w| std::str::from_utf8(w).ok());
                if let Some(new) = first.and_then(|w| w.parse::<u32>().ok()) {
                    number = (new as usize).saturating_sub(1);
                    if let Some(new) = words.next().map(<[u8]>::trim_ascii) {
                        if !new.is_empty() {
                            name = new.to_owned();
                        }
                    }
                }
            }
            if self.out.len() + line.len() > MOST {
                self.error(
                    &name,
                    number,
                    "the files that .so names make too long a text",
                );
                self.stopped = true;
                return;
            }
            self.out.extend_from_slice(line);
            self.out.push(b'\n');
        }
    }

    /// Put a file in place. False leaves the request as it is.
    fn include(&mut self, name: &[u8], number: usize, target: &[u8], depth: usize) -> bool {
        if depth == DEPTH {
            self.error(name, number, "too many files are open inside one another");
            self.stopped = true;
            return false;
        }
        let target = OsStr::from_bytes(target);
        match self.open(target) {
            Ok((found, text)) => {
                self.file(&found, &text, depth + 1);
                true
            }
            Err(e) => {
                let (file, reason) = (target.to_string_lossy(), bu_diag::file_error(&e));
                self.error(name, number, &format!("can't open '{file}': {reason}"));
                false
            }
        }
    }
}

pub fn filter(context: &Context, documents: &mut Vec<Document>, err: &mut dyn Write) -> bool {
    let mut fine = true;
    for document in documents {
        let requests = document.text.split(|&b| b == b'\n');
        if !requests.into_iter().any(|line| line.starts_with(b".so")) {
            continue;
        }
        let mut soelim = Soelim {
            folders: &context.folders,
            reach: &context.reach,
            old: context.old,
            marks: Marks::Requests,
            out: Vec::new(),
            err: &mut *err,
            stopped: false,
        };
        soelim.file(document.name.as_bytes(), &document.text, 0);
        fine &= !soelim.stopped;
        document.text = soelim.out;
    }
    fine
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(NAME);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, &args);
    let (mut old, mut marks, mut folders) = (false, Marks::Requests, Vec::new());
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{SYNOPSIS}{HELP}"), 0),
            "version" => return diag.version(version, 0),
            "C" => old = true,
            "r" => marks = Marks::None,
            "t" if marks != Marks::None => marks = Marks::Comments,
            "t" => (),
            _ => folders.extend(option.value.map(PathBuf::from)),
        }
    }
    if let Err(error) = result {
        source::option_error(NAME, SYNOPSIS, &error);
        return FAILURE.into();
    }
    let input = [OsStr::new("-")];
    let files = match &parsed.operands[..] {
        [] => &input,
        files => files,
    };
    let mut err = io::stderr();
    let mut err = Messages(&mut err);
    let mut soelim = Soelim {
        folders: &folders,
        reach: &Reach::Any,
        old,
        marks,
        out: Vec::new(),
        err: &mut err,
        stopped: false,
    };
    let mut status = 0;
    for file in files {
        let read = if *file == "-" {
            source::read(file, &[]).map(|text| (b"stdin".to_vec(), text))
        } else {
            soelim.open(file)
        };
        match read {
            Ok((name, text)) => soelim.file(&name, &text, 0),
            Err(e) => {
                let (file, reason) = (file.to_string_lossy(), bu_diag::file_error(&e));
                let _ = writeln!(soelim.err, "{NAME}: error: can't open '{file}': {reason}");
                status = FAILURE;
            }
        }
    }
    if soelim.stopped {
        status = FAILURE;
    }
    diag.finish(output::send(&soelim.out), status)
}
