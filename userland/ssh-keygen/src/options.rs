//! The command line.
use crate::{
    certify::{self, Wish},
    fatal, moduli, sign, Exit, Result, Secret,
};
use bu_ssh::{derive, key::Print, letters, log, own::Who, sealed::Lock, Kind};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

/// What is to be done.
pub enum Task {
    Help,
    Version,
    /// Make a key.
    Make,
    /// Save the keys that a security key keeps.
    Download,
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
    /// Make certificates.
    Certify,
    /// Print the public keys of a smart card.
    Cards,
    /// Print what is in certificates.
    Show,
    /// Make a list of revoked keys, or add to one.
    Revoke,
    /// Tell whether keys are on one.
    Ask,
    /// Make or check the signature of a file.
    Signature(sign::Task),
    /// Look for groups of a key exchange, or test them.
    Moduli(moduli::Task),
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
    /// What -O says: the one hash of a record, what a certificate allows, or how to sign.
    pub extras: Vec<Vec<u8>>,
    pub wish: Wish,
    /// The file of revoked keys, and whether a list of them gets more.
    pub revoked: Option<PathBuf>,
    pub adds: bool,
    pub generic: bool,
    /// Where security keys are.
    pub provider: Option<Vec<u8>>,
    /// The reader of smart cards.
    pub card: Option<Vec<u8>>,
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
       ssh-keygen -I certificate_identity -s ca_key [-hU] [-D reader]
                  [-n principals] [-O option] [-t algorithm] [-V validity_interval]
                  [-z serial_number] file ...
       ssh-keygen -L [-f input_keyfile]
       ssh-keygen -D reader [-l]
       ssh-keygen -A [-a rounds] [-f prefix_path]
       ssh-keygen -M generate [-b bits] [-O start=number] groups_file
       ssh-keygen -M screen [-f candidates_file] [-O generator=number] groups_file
       ssh-keygen -k -f krl_file [-u] [-C comment] [-s ca_public]
                  [-z version_number] file ...
       ssh-keygen -Q [-l] -f krl_file [file ...]
       ssh-keygen -Y find-principals -s signature_file -f allowed_signers_file
                  [-O option]
       ssh-keygen -Y match-principals -I signer_identity -f allowed_signers_file
       ssh-keygen -Y check-novalidate -n namespace -s signature_file [-O option]
       ssh-keygen -Y sign -f key_file -n namespace [-U] [-P passphrase]
                  [-O option] [file ...]
       ssh-keygen -Y verify -f allowed_signers_file -I signer_identity
                  -n namespace -s signature_file [-r revocation_file] [-O option]
";
fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(1)
}

const VALUED: &[u8] = b"CDEFIMNOPRVYZabfmnrstwz";
const PLAIN: &[u8] = b"ABHKLQUXceghiklopquvy";

/// The kind of a new key by its name, and by its bits where they choose it.
fn kind(name: &[u8]) -> Result<Kind> {
    let text = bu_ssh::config::shown(name);
    let name = name.to_ascii_lowercase();
    Ok(match &name[..] {
        b"ed25519" => Kind::Ed25519,
        b"ecdsa" => Kind::P256,
        b"rsa" | b"rsa-sha2-256" | b"rsa-sha2-512" => Kind::Rsa,
        b"ed25519-sk" => Kind::SkEd25519,
        b"ecdsa-sk" => Kind::SkP256,
        name => match Kind::named(name) {
            Some(kind) => kind,
            None => return Err(fatal(&format!("unknown key type {text}"))),
        },
    })
}
/// A whole number from 1 to `most`, or what is wrong with it.
pub fn number(text: &[u8], most: u64) -> std::result::Result<u64, &'static str> {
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
        extras: Vec::new(),
        wish: Wish::default(),
        revoked: None,
        adds: false,
        generic: false,
        provider: None,
        card: None,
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
    let (mut signature, mut groups) = (None, None);
    for one in &given {
        let text = || bu_ssh::config::shown(one.value);
        let own = one.value.to_vec();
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
            b'D' => {
                options.card = Some(own);
                tasks[usize::from(b'D')] = true;
            }
            b'E' => {
                options.print = Print::named(one.value)
                    .ok_or_else(|| fatal(&format!("Invalid hash algorithm \"{}\"", text())))?;
            }
            b'f' => options.file = Some(bu_sys::os_str(one.value).into()),
            b'F' | b'R' | b'r' => {
                host = Some(String::from_utf8_lossy(one.value).into_owned());
                options.revoked = Some(bu_sys::os_str(one.value).into());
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
            b'M' => {
                groups = Some(match one.value {
                    b"generate" => moduli::Task::Generate,
                    b"screen" => moduli::Task::Screen,
                    _ => return Err(fatal(&format!("Unsupported moduli option {}", text()))),
                });
            }
            b'N' => options.new = Some(Secret(own)),
            b'O' => options.extras.push(own),
            b'P' => options.old = Some(Secret(own)),
            b'q' => options.quiet = true,
            b's' => {
                options.wish.authority = bu_sys::os_str(one.value).into();
                tasks[usize::from(b's')] = true;
            }
            b'I' => options.wish.id = Some(own),
            b'h' => options.wish.host = true,
            b'n' => options.wish.names = Some(own),
            b'U' => options.wish.kept = true,
            b'V' => options.wish.times = Some(certify::times(one.value)?),
            b'z' => {
                let digits = one.value.strip_prefix(b"+");
                options.wish.counts = digits.is_some();
                let digits = digits.unwrap_or(one.value);
                let text = std::str::from_utf8(digits).unwrap_or_default();
                let plain = text.bytes().all(|digit| digit.is_ascii_digit());
                let serial = text.parse().ok().filter(|_| plain);
                options.wish.serial = serial.ok_or_else(|| {
                    let text = bu_ssh::config::shown(digits);
                    fatal(&format!("Invalid serial number \"{text}\""))
                })?;
            }
            b't' => options.kind = Some((kind(one.value)?, text())),
            b'v' => level += 1,
            b'w' => options.provider = Some(own),
            b'Y' => signature = Some(one.value),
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
    let lists = b"kQ".iter().any(|own| tasks[usize::from(*own)]);
    if tasks[usize::from(b's')] || lists || signature.is_some() || groups.is_some() {
        let files = words[rest..].iter();
        options.wish.files = files.map(|name| bu_sys::os_str(name).into()).collect();
        if options.wish.files.is_empty() && signature.is_none() && groups.is_none() && !lists {
            log::error("Too few arguments.");
            return Err(usage());
        }
    } else if rest < words.len() {
        log::error("Too many arguments.");
        return Err(usage());
    }
    let has = |letter: u8| tasks[usize::from(letter)];
    if has(b'p') && has(b'c') {
        log::error("Can only have one of -p and -c.");
        return Err(usage());
    }
    if let Some(name) = signature {
        let task = sign::Task::named(name).ok_or_else(|| {
            let name = bu_ssh::config::shown(name);
            log::error(&format!("Unsupported operation for -Y: \"{name}\""));
            usage()
        })?;
        if options.wish.kept && !matches!(task, sign::Task::Sign) {
            return Err(fatal("-U is not supported without -s or -Y sign"));
        }
        options.task = Task::Signature(task);
        return Ok(options);
    }
    if let Some(task) = groups {
        options.task = Task::Moduli(task);
        return Ok(options);
    }
    options.prints = has(b'l');
    options.hashes = has(b'H');
    let host = host.unwrap_or_default();
    options.adds = has(b'u');
    options.task = match () {
        () if has(b'k') => Task::Revoke,
        () if has(b'Q') => Task::Ask,
        () if has(b's') => Task::Certify,
        () if has(b'L') => Task::Show,
        () if has(b'F') => Task::Find(host),
        () if has(b'R') => Task::Remove(host),
        () if has(b'H') => Task::Hash,
        () if has(b'l') => Task::Print,
        () if has(b'B') => Task::Babble,
        () if has(b'D') => Task::Cards,
        () if has(b'e') => Task::Export,
        () if has(b'i') => Task::Import,
        () if has(b'y') => Task::Public,
        () if has(b'p') => Task::Password,
        () if has(b'c') => Task::Comment,
        () if has(b'r') => Task::Records(host),
        () if has(b'A') => Task::Hosts,
        () if has(b'K') => Task::Download,
        () => Task::Make,
    };
    let hard = options
        .kind
        .as_ref()
        .is_some_and(|(kind, _)| kind.is_hard());
    let extras = match options.task {
        Task::Records(_) | Task::Certify => true,
        Task::Make => hard,
        _ => false,
    };
    if !extras && !options.extras.is_empty() {
        let text = "-O is not supported without -r, -s, -Y, or a key of a security key";
        return Err(fatal(text));
    }
    if options.adds && !has(b'k') {
        return Err(fatal("-u is not supported without -k"));
    }
    if options.wish.kept && !has(b's') {
        return Err(fatal("-U is not supported without -s or -Y sign"));
    }
    Ok(options)
}
