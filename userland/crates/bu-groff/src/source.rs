//! Input files, and the options that the formatter's front ends share.
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use bu_opt::OptionValue;
use bu_roff::{Reach, Settings};

/// Whether documents may run commands and write files: the last of -S and -U says so.
pub fn is_unsafer(options: &[OptionValue<'_>]) -> bool {
    let mut names = options.iter().rev().map(|o| o.name);
    names.find(|name| matches!(*name, "S" | "U")) == Some("U")
}

/// What an address begins with, such as `https`, as a browser reads it.
pub fn scheme(address: &str) -> Option<String> {
    let read = |c: &char| !c.is_whitespace() && !c.is_control();
    let address: String = address.chars().filter(read).collect();
    let end = address.find([':', '/', '?', '#'])?;
    address[end..]
        .starts_with(':')
        .then(|| address[..end].to_ascii_lowercase())
}

/// `NAME=VALUE`, or a one-letter name with its value after it.
pub fn assignment(text: &str) -> (String, String) {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => (name.into(), value.into()),
        _ => {
            let mut chars = text.chars();
            let name = chars.next().map(String::from).unwrap_or_default();
            (name, chars.as_str().into())
        }
    }
}

/// A page list such as `1,4-6,9-`.
pub fn pages(list: &str) -> Option<Vec<(i64, i64)>> {
    list.split(',')
        .map(|part| {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            let number = |text: &str, default| {
                if text.is_empty() {
                    Some(default)
                } else {
                    text.parse().ok()
                }
            };
            Some((number(from, 1)?, number(to, i64::MAX)?))
        })
        .collect()
}

/// A document's characters. Each byte is a Latin-1 one, and those that Latin-1 has
/// no character for are left out, as the reference does.
pub fn latin1(text: &[u8]) -> String {
    text.iter()
        .filter(|b| !matches!(b, 0x80..=0x9f))
        .map(|&b| char::from(b))
        .collect()
}

/// A document's bytes, each as the character with its number, and back.
pub fn characters(text: &[u8]) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.utf8_chunks() {
        for piece in part.valid().split_inclusive(|c: char| !c.is_ascii()) {
            let plain = piece.trim_end_matches(|c: char| !c.is_ascii());
            out.push_str(plain);
            out.extend(piece[plain.len()..].bytes().map(char::from));
        }
        out.extend(part.invalid().iter().map(|&b| char::from(b)));
    }
    out
}

pub fn bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for piece in text.split_inclusive(|c: char| !c.is_ascii()) {
        let plain = piece.trim_end_matches(|c: char| !c.is_ascii());
        out.extend_from_slice(plain.as_bytes());
        let other = piece[plain.len()..].chars();
        out.extend(other.map(|c| u8::try_from(c).unwrap_or(b'?')));
    }
    out
}

/// Read a file, or standard input for `-`. A relative name is sought in `folders`
/// too, before the current one.
pub fn read(file: &OsStr, folders: &[PathBuf]) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    if file == "-" {
        io::stdin().lock().read_to_end(&mut text)?;
        return Ok(text);
    }
    let path = Reach::Any.find(Path::new(file), folders);
    File::open(path)?.read_to_end(&mut text)?;
    Ok(text)
}

/// What a `.lf` request says of the next line: its number, and the name of its file.
pub fn place(arguments: &str) -> Option<(usize, Option<&str>)> {
    let mut words = arguments.split_whitespace();
    Some((words.next()?.parse().ok()?, words.next()))
}

/// What a file is called in messages.
pub fn name_of(file: &OsStr) -> String {
    if file == "-" {
        "<standard input>".into()
    } else {
        file.to_string_lossy().into_owned()
    }
}

/// An error that stops the formatter, in the formatter's own name.
pub fn fatal(reason: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "troff: fatal error: {reason}");
    bu_diag::FAILURE.into()
}

/// Report an option error in the words of a front end.
pub fn option_error(name: &str, synopsis: &str, error: &OsStr) {
    let text = error.to_string_lossy();
    let _ = write!(io::stderr(), "{name}: {text}\n{synopsis}");
}

/// Load the macro package of `-m NAME`: one of ours, or a file of the user's in
/// `folders`. The error is the reason.
pub fn package(settings: &mut Settings, name: &str, folders: &[PathBuf]) -> Result<(), String> {
    match name {
        "an" | "man" => settings.man = true,
        "doc" | "mdoc" => settings.mandoc = true,
        "andoc" | "mandoc" => (settings.man, settings.mandoc) = (true, true),
        // What these define is there anyway.
        "tty" | "tty-char" | "ps" | "pdf" | "color" | "papersize" => (),
        language if bu_roff::has_locale(language) => settings.locales.push(name.to_owned()),
        _ => {
            let file = [format!("{name}.tmac"), format!("tmac.{name}")]
                .into_iter()
                .flat_map(|file| folders.iter().map(move |folder| folder.join(&file)))
                .find(|path| path.is_file());
            let Some(path) = file else {
                return Err(format!(
                    "unable to open macro file for -m argument '{name}'"
                ));
            };
            let text = read(path.as_os_str(), &[]).map_err(|e| bu_diag::file_error(&e))?;
            let name = path.to_string_lossy().into_owned();
            settings.macros.push((name, latin1(&text)));
        }
    }
    Ok(())
}

/// The folders of macro files: those given, then those of GROFF_TMAC_PATH.
pub fn macro_folders(given: Vec<PathBuf>) -> Vec<PathBuf> {
    let more = std::env::var_os("GROFF_TMAC_PATH").unwrap_or_default();
    given
        .into_iter()
        .chain(std::env::split_paths(&more).filter(|p| !p.as_os_str().is_empty()))
        .collect()
}
