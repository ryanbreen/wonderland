//! The command line.
use crate::{fatal, Exit, Result, Secret};
use bu_ssh::{derive, key::Print, letters, log, own::Who, sealed::Lock, Kind};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

/// What is to be done.
pub enum Task {
    Help,
    Version,
    /// Make a key.
    Make,
    /// Make the keys of a host that are missing.
    Hosts,
    Find(String),
    Remove(String),
    Hash,
    Print,
    Babble,
    /// The records of DNS for the keys of a host.
    Records(String),
    Password,
    Comment,
    Public,
    Export,
    Import,
}
/// The form of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The one of OpenSSH for a private key, and RFC 4716 for a public one.
    Usual,
    Pkcs8,
    Pem,
}

pub struct Options {
    pub task: Task,
    pub who: Who,
    pub file: Option<PathBuf>,
    /// The kind of a new key, and what the user calls it.
    pub kind: Option<(Kind, String)>,
    pub bits: Option<usize>,
    pub comment: Option<Vec<u8>>,
    pub new: Option<Secret>,
    pub old: Option<Secret>,
    pub form: Form,
    pub cipher: Vec<u8>,
    pub rounds: u32,
    pub print: Print,
    /// The hash of a record, when only one is wanted.
    pub record: Vec<Vec<u8>>,
    pub generic: bool,
    pub quiet: bool,
    pub loud: bool,
    /// -l and -H beside another task.
    pub prints: bool,
    pub hashes: bool,
}

const USAGE: &str = "\
usage: ssh-keygen [-q] [-a rounds] [-b bits] [-C comment] [-f output_keyfile]
                  [-m format] [-N new_passphrase] [-t ecdsa | ed25519 | rsa]
                  [-Z cipher]
       ssh-keygen -p [-a rounds] [-f keyfile] [-m format] [-N new_passphrase]
                   [-P old_passphrase] [-Z cipher]
       ssh-keygen -i [-f input_keyfile] [-m key_format]
       ssh-keygen -e [-f input_keyfile] [-m key_format]
       ssh-keygen -y [-f input_keyfile] [-P passphrase]
       ssh-keygen -c [-a rounds] [-C comment] [-f keyfile] [-P passphrase]
       ssh-keygen -l [-v] [-E fingerprint_hash] [-f input_keyfile]
       ssh-keygen -B [-f input_keyfile]
       ssh-keygen -F hostname [-lv] [-f known_hosts_file]
       ssh-keygen -H [-f known_hosts_file]
       ssh-keygen -R hostname [-f known_hosts_file]
       ssh-keygen -r hostname [-g] [-f input_keyfile] [-O hashalg=algorithm]
       ssh-keygen -A [-a rounds] [-f prefix_path]
";
fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(1)
}

const VALUED: &[u8] = b"CDEFIMNOPRVYZabfmnrstwz";
const PLAIN: &[u8] = b"ABHKLQUXceghiklopquvy";
/// Options of the original that are missing here, and what they are for.
const MISSING: [(&[u8], &str); 7] = [
    (b"DKw", "keys in hardware"),
    (b"U", "certificates and signatures by a key in ssh-agent"),
    (b"M", "primes for a key exchange"),
    (b"IVhnsz", "making certificates"),
    (b"L", "showing certificates"),
    (b"Qku", "lists of revoked keys"),
    (b"Y", "signatures of files"),
];

/// The kind of a new key by its name, and by its bits where they choose it.
fn kind(name: &[u8]) -> Result<Kind> {
    let text = bu_ssh::config::shown(name);
    let name = name.to_ascii_lowercase();
    Ok(match &name[..] {
        b"ed25519" => Kind::Ed25519,
        b"ecdsa" => Kind::P256,
        b"rsa" | b"rsa-sha2-256" | b"rsa-sha2-512" => Kind::Rsa,
        name if name.windows(3).any(|part| part == b"-sk" || part == b"sk-") => {
            return Err(fatal(&format!(
                "keys in hardware are not supported: {text}"
            )));
        }
        name => match Kind::named(name) {
            Some(kind) => kind,
            None => return Err(fatal(&format!("unknown key type {text}"))),
        },
    })
}
/// A whole number from 1 to `most`, or what is wrong with it.
fn number(text: &[u8], most: u64) -> std::result::Result<u64, &'static str> {
    let text = std::str::from_utf8(text).map_err(|_| "invalid")?;
    let (minus, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err("invalid");
    }
    match digits.parse() {
        _ if minus => Err("too small"),
        Ok(0) => Err("too small"),
        Ok(number) if number <= most => Ok(number),
        _ => Err("too large"),
    }
}

pub fn read(argv: impl Iterator<Item = OsString>) -> Result<Options> {
    let mut words: Vec<Vec<u8>> = argv.map(OsStringExt::into_vec).collect();
    let options = parse(&words);
    words.iter_mut().for_each(|word| bu_sys::wipe(word));
    options
}
fn parse(words: &[Vec<u8>]) -> Result<Options> {
    let mut options = Options {
        task: Task::Make,
        who: Who::new(),
        file: None,
        kind: None,
        bits: None,
        comment: None,
        new: None,
        old: None,
        form: Form::Usual,
        cipher: b"aes256-ctr".to_vec(),
        // The manual of the original says 16, and the program does this.
        rounds: 24,
        print: Print::USUAL,
        record: Vec::new(),
        generic: false,
        quiet: false,
        loud: false,
        prints: false,
        hashes: false,
    };
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => options.task = Task::Help,
        Some(b"--version") => options.task = Task::Version,
        _ => {}
    }
    if !matches!(options.task, Task::Make) {
        return Ok(options);
    }
    let (given, rest) = letters::read(words, PLAIN, VALUED).ok_or_else(usage)?;
    // Whoever lists the processes sees no passphrase, from as early on as can be.
    for one in given.iter().filter(|one| b"NP".contains(&one.letter)) {
        bu_sys::conceal(words.len() - one.at, one.value);
    }
    let mut level = 0;
    let mut tasks = [false; 256];
    let mut host = None;
    for one in &given {
        let text = || bu_ssh::config::shown(one.value);
        let own = one.value.to_vec();
        for (letters, what) in MISSING {
            if letters.contains(&one.letter) {
                let letter = char::from(one.letter);
                return Err(fatal(&format!("-{letter} is not supported: {what}")));
            }
        }
        match one.letter {
            b'a' => {
                let most = i32::MAX as u64;
                let rounds = number(one.value, most);
                let rounds = rounds
                    .map_err(|what| fatal(&format!("Invalid number: {} ({what})", text())))?;
                options.rounds = match u32::try_from(rounds) {
                    Ok(rounds) if rounds <= derive::MOST => rounds,
                    // Nobody here could open that file again.
                    _ => {
                        let most = derive::MOST;
                        let text = format!("-a takes no more than {most} rounds here");
                        return Err(fatal(&text));
                    }
                };
            }
            b'b' => {
                let bits = number(one.value, i32::MAX as u64);
                let bits =
                    bits.map_err(|what| fatal(&format!("Bits has bad value {} ({what})", text())))?;
                options.bits = Some(bits as usize);
            }
            b'C' => {
                // A second line in the .pub file could be another key.
                if own.iter().any(|b| b"\r\n\0".contains(b)) {
                    return Err(fatal("a comment has only one line"));
                }
                options.comment = Some(own);
            }
            b'E' => {
                options.print = Print::named(one.value)
                    .ok_or_else(|| fatal(&format!("Invalid hash algorithm \"{}\"", text())))?;
            }
            b'f' => options.file = Some(bu_sys::os_str(one.value).into()),
            b'F' | b'R' | b'r' => {
                host = Some(String::from_utf8_lossy(one.value).into_owned());
                tasks[usize::from(one.letter)] = true;
            }
            b'g' => options.generic = true,
            b'm' => {
                options.form = match &one.value.to_ascii_uppercase()[..] {
                    b"RFC4716" => Form::Usual,
                    b"PKCS8" => Form::Pkcs8,
                    b"PEM" => Form::Pem,
                    _ => {
                        let text = format!("Unsupported conversion format \"{}\"", text());
                        return Err(fatal(&text));
                    }
                };
            }
            b'N' => options.new = Some(Secret(own)),
            b'O' => options.record.push(own),
            b'P' => options.old = Some(Secret(own)),
            b'q' => options.quiet = true,
            b't' => options.kind = Some((kind(one.value)?, text())),
            b'v' => level += 1,
            b'Z' => {
                // A file without a cipher would hold the key as it is.
                if !matches!(Lock::new(one.value, 1), Ok(Some(_))) {
                    let text = format!("Invalid OpenSSH-format cipher '{}'", text());
                    return Err(fatal(&text));
                }
                options.cipher = own;
            }
            // What it asks for has long been usual.
            b'o' => {}
            b'X' => tasks[usize::from(b'i')] = true,
            letter => tasks[usize::from(letter)] = true,
        }
    }
    log::set(match level {
        0 => log::Level::Info,
        1 => log::Level::Debug,
        2 => log::Level::Debug2,
        _ => log::Level::Debug3,
    });
    options.loud = level > 0;
    if rest < words.len() {
        log::error("Too many arguments.");
        return Err(usage());
    }
    let has = |letter: u8| tasks[usize::from(letter)];
    if has(b'p') && has(b'c') {
        log::error("Can only have one of -p and -c.");
        return Err(usage());
    }
    options.prints = has(b'l');
    options.hashes = has(b'H');
    let host = host.unwrap_or_default();
    options.task = match () {
        () if has(b'F') => Task::Find(host),
        () if has(b'R') => Task::Remove(host),
        () if has(b'H') => Task::Hash,
        () if has(b'l') => Task::Print,
        () if has(b'B') => Task::Babble,
        () if has(b'e') => Task::Export,
        () if has(b'i') => Task::Import,
        () if has(b'y') => Task::Public,
        () if has(b'p') => Task::Password,
        () if has(b'c') => Task::Comment,
        () if has(b'r') => Task::Records(host),
        () if has(b'A') => Task::Hosts,
        () => Task::Make,
    };
    if !matches!(options.task, Task::Records(_)) && !options.record.is_empty() {
        return Err(fatal("-O is not supported without -r"));
    }
    Ok(options)
}
