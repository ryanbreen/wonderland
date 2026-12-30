//! The files that both programs read and write, where a hyphen is standard input or output, and
//! with an option `-&3` is a descriptor.
use crate::{
    options::number,
    say::{shown, Console, Failure, Result},
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// The descriptor that a caller left open under a number.
pub fn descriptor(number: i64) -> io::Result<File> {
    let own = i32::try_from(number).map_err(|_| io::ErrorKind::InvalidInput)?;
    bu_sys::shell::duplicate_number(own).map(File::from)
}
/// The number within `-&3`, where such names count.
fn special(path: &OsStr, counts: bool) -> Option<i64> {
    let own = path.to_str()?.strip_prefix("-&").filter(|_| counts)?;
    let digits = !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| number(OsStr::new(own)))
}
pub fn input(path: &OsStr, counts: bool) -> Result<Box<dyn Read + Send>> {
    if path == "-" {
        return Ok(Box::new(bu_sys::stdin_file()?));
    }
    let file = match special(path, counts) {
        Some(own) => descriptor(own)?,
        None => File::open(path)?,
    };
    if file.metadata()?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
    }
    Ok(Box::new(file))
}
/// A new file, or an old one that begins again. An error is told here.
pub fn output(path: &OsStr, counts: bool, con: &Console) -> Result<Box<dyn Write>> {
    if path == "-" {
        con.flush();
        return Ok(Box::new(bu_sys::Stdout));
    }
    let to = match special(path, counts) {
        Some(own) => descriptor(own),
        None => File::create(path),
    };
    let to = to.map_err(|e| {
        let e = Failure::from(e);
        let name = shown(path.as_encoded_bytes());
        con.error(format_args!("error creating '{name}': {}", e.text));
        e
    })?;
    Ok(Box::new(Named {
        to: io::BufWriter::with_capacity(1 << 16, to),
        name: shown(path.as_encoded_bytes()),
        lost: None,
    }))
}
/// A file that says its name when it takes nothing more.
struct Named {
    to: io::BufWriter<File>,
    name: String,
    lost: Option<io::ErrorKind>,
}
impl Named {
    fn told(&mut self, own: io::Result<()>) -> io::Result<()> {
        own.map_err(|e| {
            self.lost = Some(e.kind());
            let why = bu_diag::file_error(&e);
            Failure::new(format!("error writing to '{}': {why}", self.name), 0).into()
        })
    }
}
impl Write for Named {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        let done = self.to.write_all(raw);
        self.told(done).map(|()| raw.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let done = self.to.flush();
        self.told(done)
    }
}
/// Where the status and the log go, by the options that both programs have for it. An error ends
/// the program.
pub fn channel(option: &str, value: &OsStr, con: &Console) -> std::result::Result<(), String> {
    let by_number = |what: &str| {
        let own = number(value);
        if own < 0 {
            return Ok(None);
        }
        let own = descriptor(own);
        own.map(Some)
            .map_err(|_| format!("Fatal: {what} is invalid: Bad file descriptor"))
    };
    let by_name = || {
        let mut options = File::options();
        let file = options.append(true).create(true).open(value);
        file.map_err(|e| {
            let name = shown(value.as_encoded_bytes());
            format!("error opening '{name}': {}", bu_diag::file_error(&e))
        })
    };
    match option {
        "status-fd" => {
            if let Some(own) = by_number("status-fd")? {
                con.set_status(own);
            }
        }
        "status-file" => con.set_status(by_name()?),
        "logger-fd" => {
            if let Some(own) = by_number("logger-fd")? {
                con.set_log(own, false);
            }
        }
        _ => con.set_log(by_name()?, true),
    }
    Ok(())
}
/// The folder of the user's own.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}
/// A path whose tilde stands for that folder.
pub fn expanded(path: &OsStr) -> PathBuf {
    match Path::new(path).strip_prefix("~") {
        Ok(rest) => home().join(rest),
        Err(_) => path.into(),
    }
}
/// The folder with the keys: the one of the option, or of the environment, or the usual one.
pub fn folder(option: Option<&OsStr>) -> PathBuf {
    let of = |own: &OsStr| (!own.is_empty()).then(|| expanded(own));
    let set = || std::env::var_os("GNUPGHOME").and_then(|own| of(&own));
    let own = option.and_then(of).or_else(set);
    let own = own.unwrap_or_else(|| home().join(".gnupg"));
    match own.is_absolute() {
        true => own,
        false => std::env::current_dir().map_or(own.clone(), |here| here.join(&own)),
    }
}
/// A keyring by its name, which is within the folder unless it has a slash.
pub fn keyring(name: &OsStr, folder: &Path) -> PathBuf {
    match name.as_encoded_bytes().contains(&b'/') {
        true => expanded(name),
        false => folder.join(name),
    }
}
/// The hash that an option takes trust away from.
pub fn weak(name: &OsStr) -> std::result::Result<crate::algorithm::Hash, String> {
    let own = crate::algorithm::Hash::named(name.as_encoded_bytes());
    own.ok_or_else(|| {
        let name = shown(name.as_encoded_bytes());
        format!("unknown weak digest '{name}'")
    })
}
