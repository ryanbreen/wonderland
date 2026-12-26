//! loadkeys(1): read the text of a keymap, all of it before the keyboard
//! changes, and load it or write it in another form. linux.rs has the keymaps
//! of Linux's consoles, breenix.rs the ones of Breenix's.
#![forbid(unsafe_code)]
use bu_keyboard::front::{last, Front, CONSOLE, HELP, VERSION};
use bu_keymap::{
    convert, files,
    parse::{Builtin, Fault, Reader},
    Keymap,
};
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

#[cfg(any(target_os = "breenix", test))]
mod builtin;

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "breenix")]
use breenix as console;
#[cfg(not(target_os = "breenix"))]
mod linux;
#[cfg(not(target_os = "breenix"))]
use linux as console;

const FRONT: Front = Front {
    name: "loadkeys",
    version: env!("CARGO_PKG_VERSION"),
    help: console::HELP,
};
const OPTIONS: &[Spec] = &[
    Spec::new("ascii", Some('a'), Arg::Flag),
    Spec::new("bkeymap", Some('b'), Arg::Flag),
    Spec::new("clearcompose", Some('c'), Arg::Flag),
    Spec::new("clearstrings", Some('s'), Arg::Flag),
    Spec::new("default", Some('d'), Arg::Flag),
    Spec::new("mktable", Some('m'), Arg::Flag),
    Spec::new("parse", Some('p'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("unicode", Some('u'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    #[cfg(target_os = "breenix")]
    Spec::new("tkeymap", Some('t'), Arg::Flag),
    CONSOLE,
    HELP,
    VERSION,
];

/// What the command line asks for.
struct Request<'a> {
    device: Option<&'a OsStr>,
    maps: Vec<&'a OsStr>,
    flags: Vec<&'static str>,
    /// The keymaps that need no file.
    builtin: Builtin,
}

impl Request<'_> {
    fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }

    /// Whether -v asks for each change. The last of -q and -v counts.
    fn verbose(&self) -> bool {
        let mut flags = self.flags.iter().rev();
        flags.find(|f| ["quiet", "verbose"].contains(f)) == Some(&"verbose")
    }
}

/// An error line, as bytes since it may name a file.
type Failure = Vec<u8>;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match FRONT.options(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    let request = Request {
        device: last(&parsed, "console"),
        flags: parsed.options.iter().map(|o| o.name).collect(),
        maps: parsed.operands,
        builtin: console::BUILTIN,
    };
    let result = if request.has("unicode") && request.has("ascii") {
        Err(b"-u (--unicode) and -a (--ascii) exclude each other".to_vec())
    } else if request.has("bkeymap") || request.has("mktable") {
        convert(&request)
    } else {
        match console::run(&request) {
            Ok(result) => result,
            Err(status) => return status,
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ =
                io::stderr().write_all(&[b"loadkeys: ", &visible(&message)[..], b"\n"].concat());
            ExitCode::FAILURE
        }
    }
}

/// -b and -m: write the keymap for something other than a console.
fn convert(request: &Request<'_>) -> Result<(), Failure> {
    let out = converted(request)?;
    bu_diag::stdout(|stdout| stdout.write_all(&out)).map_err(|e| bu_diag::file_error(&e).into())
}

fn converted(request: &Request<'_>) -> Result<Vec<u8>, Failure> {
    let unicode = request.has("unicode");
    let keymap = read(request, unicode)?;
    Ok(match request.has("bkeymap") {
        true => convert::binary(&keymap),
        false => convert::c_source(&keymap, unicode).into_bytes(),
    })
}

fn named(path: &Path, message: impl std::fmt::Display) -> Failure {
    [
        path.as_os_str().as_encoded_bytes(),
        format!(": {message}").as_bytes(),
    ]
    .concat()
}

/// Text whose bytes cannot control the terminal, since a keymap that somebody
/// else wrote can be quoted in it.
fn visible(text: &[u8]) -> Vec<u8> {
    let mut out = String::new();
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c.is_control() {
                true => out.extend(c.escape_default()),
                false => out.push(c),
            }
        }
        out.push_str(&chunk.invalid().escape_ascii().to_string());
    }
    out.into_bytes()
}

fn note(verbose: bool, before: &str, name: &[u8]) {
    if verbose {
        let _ = io::stderr().write_all(&[before.as_bytes(), &visible(name), b"\n"].concat());
    }
}

/// The keymap that all the files add up to, or the one on standard input.
fn read(request: &Request<'_>, unicode: bool) -> Result<Keymap, Failure> {
    let verbose = request.verbose();
    let opened = |path: &Path| {
        note(
            verbose,
            "switching to ",
            path.as_os_str().as_encoded_bytes(),
        )
    };
    let mut reader = Reader::new(unicode, &opened);
    reader.builtin = request.builtin;
    let mut read = |text: &[u8], file: Option<&Path>| {
        reader.read(text, file).map_err(|fault: Fault| {
            let file = fault.file.as_deref().unwrap_or(Path::new("<stdin>"));
            let start = named(file, format!("{}: ", fault.line));
            [start, fault.message].concat()
        })
    };
    let mut names = request.maps.clone();
    if !request.has("default") {
        if names.is_empty() {
            names.push(OsStr::new("-"));
        }
    } else if let Some(text) = (request.builtin)(b"us", unicode) {
        // Where keymaps are built in, this is the default one.
        read(&text, None)?;
    } else {
        // The maps named come after it. Nobody named this file, so one in the
        // current folder is not it. Debian ships it as defkeymap.kmap.gz.
        let mut found = ["defkeymap.map", "defkeymap"].iter().map(Path::new);
        let path = found.find_map(files::installed).ok_or_else(|| {
            named(
                Path::new("defkeymap"),
                "no keymap of that name in /usr/share/keymaps",
            )
        })?;
        note(verbose, "Loading ", path.as_os_str().as_encoded_bytes());
        let text = files::read_found(&path);
        read(
            &text.map_err(|e| named(&path, bu_diag::file_error(&e)))?,
            Some(&path),
        )?;
    }
    for name in names {
        if name == "-" {
            note(verbose, "Loading ", b"<stdin>");
            let text = files::expand(io::stdin().lock());
            read(
                &text.map_err(|e| named(Path::new("<stdin>"), bu_diag::file_error(&e)))?,
                None,
            )?;
            continue;
        }
        if let Some(text) = (request.builtin)(name.as_encoded_bytes(), unicode) {
            note(verbose, "Loading ", name.as_encoded_bytes());
            read(&text, None)?;
            continue;
        }
        let path = files::keymap(name).ok_or_else(|| {
            named(
                Path::new(name),
                "no such file, and no keymap of that name in /usr/share/keymaps",
            )
        })?;
        note(verbose, "Loading ", path.as_os_str().as_encoded_bytes());
        let text = match path == Path::new(name) {
            true => files::read(&path),
            false => files::read_found(&path),
        };
        let text = text.map_err(|e| named(&path, bu_diag::file_error(&e)))?;
        read(&text, Some(&path))?;
    }
    Ok(reader.finish())
}
