//! ssh-keygen(1): makes keys for SSH, shows, changes, and converts them, and signs certificates and
//! files.
//! It also looks after the files of known hosts.
#![forbid(unsafe_code)]

mod certify;
mod change;
mod convert;
mod hard;
mod hosts;
mod make;
mod moduli;
mod options;
mod revoke;
mod show;
mod sign;

use bu_ssh::{
    ask::{self, Secret, Silence},
    file::{self, beside},
    log, Key, Kind,
};
use bu_sys::shell::{self, Limit};
use options::{Options, Task};
use std::{
    ffi::OsString,
    fs, io,
    io::{Read, Write},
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
/// Text of others, without what a terminal could act on, and in one line: the next one could look
/// like a key of its own to whoever reads it.
fn shown(text: &[u8]) -> String {
    log::shown(&String::from_utf8_lossy(text)).replace('\n', "\\012")
}

/// Ask twice for a new passphrase. None is for two answers that are not the same. No answer is not
/// an empty one, or the key would be without a lock that its owner wants. `bare` allows one
/// exception: a new key gets no passphrase when standard input ends before both answers.
fn new_passphrase(prompt: &str, bare: bool) -> Result<Option<Secret>> {
    let none = || {
        log::error("No passphrase was given. Nothing is saved.");
        Err(Exit(1))
    };
    let one = ask::ask_or_read(prompt);
    if matches!(one, Err(Silence::Refused)) {
        return none();
    }
    let two = ask::ask_or_read("Enter same passphrase again: ");
    match (one, two) {
        (Ok(one), Ok(two)) => Ok((*one == *two).then_some(one)),
        (Err(Silence::End), Err(Silence::End)) if bare => Ok(Some(Secret(Vec::new()))),
        _ => none(),
    }
}

/// Ask twice for the passphrase of a new key, until both answers are the same.
fn asked_for(file: &Path) -> Result<Secret> {
    let prompt = format!(
        "Enter passphrase for \"{}\" (empty for no passphrase): ",
        file.display()
    );
    let mut bare = true;
    loop {
        if let Some(secret) = new_passphrase(&prompt, bare)? {
            return Ok(secret);
        }
        bare = false;
        print("Passphrases do not match.  Try again.\n")?;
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
        Some(Kind::SkEd25519) => "id_ed25519_sk",
        Some(Kind::SkP256) => "id_ecdsa_sk",
    };
    let usual = options.who.folder().join(name);
    print(&format!("{prompt} ({}): ", usual.display()))?;
    let answer = ask::read_line().map_err(|_| Exit(1))?;
    Ok(match answer.is_empty() {
        true => usual,
        false => bu_sys::os_str(&answer).into(),
    })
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
        // No answer is none that fits.
        None => ask::ask_or_read(prompt).unwrap_or(Secret(Vec::new())),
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
    // No copy of the memory, which can have a key, gets into a file.
    let _ = shell::set_limit(Limit::Core, [Some(0); 2]);
    let options = options::read(argv)?;
    match &options.task {
        Task::Help => print(HELP),
        Task::Version => print(&format!(
            "{}\n",
            bu_diag::version_line("ssh-keygen", env!("CARGO_PKG_VERSION"))
        )),
        Task::Make => make::one(&options),
        Task::Download => hard::download(&options),
        Task::Hosts => make::missing(&options),
        Task::Certify => certify::sign(&options),
        Task::Show => certify::show(&options),
        Task::Revoke => revoke::make(&options),
        Task::Ask => revoke::ask(&options),
        Task::Signature(what) => sign::run(&options, *what),
        Task::Moduli(task) => moduli::run(&options, *task),
        Task::Find(name) => hosts::find(&options, name),
        Task::Remove(name) => hosts::remove(&options, name),
        Task::Hash => hosts::hash(&options),
        Task::Print => show::prints(&options),
        Task::Cards => show::cards(&options),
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
