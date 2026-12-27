//! ssh-keygen(1): makes keys for SSH, and shows, changes, and converts them. It also looks after
//! the files of known hosts.
#![forbid(unsafe_code)]

mod change;
mod convert;
mod hosts;
mod make;
mod options;
mod show;

use bu_ssh::{ask, file, log, Key, Kind};
use options::{Options, Task};
use std::{
    ffi::OsString,
    fs, io,
    io::{Read, Write},
    ops::Deref,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// The end of the program with this status, after it said why.
pub struct Exit(pub u8);
type Result<T> = std::result::Result<T, Exit>;

/// Say why nothing can go on.
fn fatal(text: &str) -> Exit {
    log::error(text);
    Exit(255)
}
/// The words of an error of the system.
fn why(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
/// Write to standard output, now.
fn print(text: &str) -> Result<()> {
    let mut out = io::stdout();
    let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    done.map_err(|error| fatal(&format!("ssh-keygen: standard output: {}", why(&error))))
}
/// Text of others, without what a terminal could act on.
fn shown(text: &[u8]) -> String {
    log::shown(&String::from_utf8_lossy(text))
}

/// A passphrase, which does not stay in memory after this.
pub struct Secret(Vec<u8>);
impl Drop for Secret {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}
impl Deref for Secret {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
/// Ask for a passphrase. None is for the end of the input.
fn passphrase(prompt: &str) -> Option<Secret> {
    ask::ask_or_read(prompt).map(Secret)
}
/// Ask twice for a new passphrase. None is for two answers that are not the same. Where the input
/// ends counts as empty, but only without an answer before, and where nothing is lost with that:
/// `bare` says that the key may be left without a passphrase so.
fn new_passphrase(prompt: &str, bare: bool) -> Result<Option<Secret>> {
    let one = passphrase(prompt);
    let two = passphrase("Enter same passphrase again: ");
    match (one, two) {
        (Some(one), Some(two)) => Ok((*one == *two).then_some(one)),
        (None, None) if bare => Ok(Some(Secret(Vec::new()))),
        _ => Err(Exit(1)),
    }
}

/// The private key's file that a task is about, which is there.
fn there(options: &Options) -> Result<PathBuf> {
    let file = wanted(options)?;
    match file.metadata() {
        Ok(_) => Ok(file),
        Err(error) => Err(fatal(&format!("{}: {}", file.display(), why(&error)))),
    }
}
/// The file that a task is about, which the user may still have to name.
fn wanted(options: &Options) -> Result<PathBuf> {
    match &options.file {
        Some(file) => Ok(file.clone()),
        None => named(options, "Enter file in which the key is"),
    }
}
/// Ask for the name of a file, where an empty line stands for the usual one.
fn named(options: &Options, prompt: &str) -> Result<PathBuf> {
    let name = match options.kind.as_ref().map(|(kind, _)| *kind) {
        Some(Kind::Rsa) => "id_rsa",
        Some(Kind::P256 | Kind::P384 | Kind::P521) => "id_ecdsa",
        Some(Kind::Ed25519) | None => "id_ed25519",
    };
    let usual = options.who.folder().join(name);
    print(&format!("{prompt} ({}): ", usual.display()))?;
    let answer = ask::read_line().ok_or(Exit(1))?;
    Ok(match answer.is_empty() {
        true => usual,
        false => bu_sys::os_str(&answer).into(),
    })
}
/// The name of a file with something behind it.
fn beside(file: &Path, more: &str) -> PathBuf {
    let mut name = OsString::from(file);
    name.push(more);
    name.into()
}

/// The private key in a file, and the passphrase that opened it. `old` is the one of the command
/// line, `prompt` asks for another one, and `failed` begins what is said about a file without a key.
fn load(
    file: &Path,
    old: Option<&[u8]>,
    prompt: &str,
    failed: &str,
) -> Result<(Key, Option<Secret>)> {
    let name = file.display().to_string();
    let stop = |why: &dyn std::fmt::Display| fatal(&format!("{failed}: {why}"));
    let mut text = Vec::new();
    let found = fs::File::open(file).and_then(|mut open| {
        let status = open.metadata()?;
        if !status.is_dir() {
            open.read_to_end(&mut text)?;
        }
        Ok(status)
    });
    let status = found.map_err(|error| stop(&why(&error)))?;
    let mut own = file::File::new(text);
    if let Some(lines) = file::open_to_others(&status, &name) {
        lines.iter().for_each(|line| log::error(line));
        return Err(stop(&"bad permissions"));
    }
    match own.key() {
        Ok(key) => return Ok((key, None)),
        Err(file::Stuck::Passphrase) => {}
        Err(why) => return Err(stop(&why)),
    }
    own.ready().map_err(|why| stop(&why))?;
    let secret = match old {
        Some(old) => Secret(old.to_vec()),
        // The end of the input is no answer, and so none that fits.
        None => passphrase(prompt).unwrap_or(Secret(Vec::new())),
    };
    let key = own.open(&secret).map_err(|why| stop(&why))?;
    Ok((key, Some(secret)))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    match run(argv.skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit(status)) => ExitCode::from(status),
    }
}
fn run(argv: impl Iterator<Item = OsString>) -> Result<()> {
    let options = options::read(argv)?;
    match &options.task {
        Task::Help => print(HELP),
        Task::Version => print(&format!(
            "{}\n",
            bu_diag::version_line("ssh-keygen", env!("CARGO_PKG_VERSION"))
        )),
        Task::Make => make::one(&options),
        Task::Hosts => make::missing(&options),
        Task::Find(name) => hosts::find(&options, name),
        Task::Remove(name) => hosts::remove(&options, name),
        Task::Hash => hosts::hash(&options),
        Task::Print => show::prints(&options),
        Task::Babble => show::babble(&options),
        Task::Records(name) => show::records(&options, name),
        Task::Password => change::password(&options),
        Task::Comment => change::comment(&options),
        Task::Public => convert::public(&options),
        Task::Export => convert::export(&options),
        Task::Import => convert::import(&options),
    }
}
const HELP: &str = include_str!("help.txt");
