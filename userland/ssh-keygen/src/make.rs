//! New keys, and what puts a key into its files.
use crate::{
    asked_for, beside, fatal, hard, named,
    options::{Form, Options, Task},
    print, shown, why, Exit, Result, Secret,
};
use bu_cipher::{locked, pem};
use bu_ssh::{
    ask,
    derive::Maker,
    file::Stuck,
    key::{encode, title},
    log, own,
    sealed::{self, Lock},
    wire::Fields,
    Key, Kind,
};
use std::{
    fs, io,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// The rounds of PBKDF2 for a file of PKCS #8. No option changes them, as in the original, which
/// takes 2,048.
const STRETCH: u32 = 100_000;

/// The kind of a new key by -t and -b, and its bits.
fn kind(options: &Options) -> Result<(Kind, usize)> {
    let (kind, name) = match &options.kind {
        Some((kind, name)) => (*kind, &name[..]),
        None => (Kind::Ed25519, ""),
    };
    let Some(bits) = options.bits else {
        return Ok((kind, 3072));
    };
    Ok(match kind {
        Kind::Rsa if bits < 1024 => {
            return Err(fatal("Invalid RSA key length: minimum is 1024 bits"));
        }
        Kind::Rsa if bits > 8192 => {
            return Err(fatal("Invalid RSA key length: maximum is 8192 bits"));
        }
        Kind::Rsa | Kind::Ed25519 | Kind::SkEd25519 | Kind::SkP256 => (kind, bits),
        // The name of one curve says how long the key is.
        _ if !name.eq_ignore_ascii_case("ecdsa") => (kind, bits),
        _ => match bits {
            256 => (Kind::P256, bits),
            384 => (Kind::P384, bits),
            521 => (Kind::P521, bits),
            _ => {
                return Err(fatal(
                    "Invalid ECDSA key length: valid lengths are 256, 384 or 521 bits",
                ));
            }
        },
    })
}
fn made((kind, bits): (Kind, usize)) -> Result<Key> {
    Key::make(kind, bits).map_err(|error| fatal(&format!("cannot make a key: {}", why(&error))))
}
fn comment(options: &Options) -> Vec<u8> {
    let own = || [&options.who.user[..], b"@", &options.who.machine].concat();
    options.comment.clone().unwrap_or_else(own)
}

/// Make a key, and put it into two files.
pub fn one(options: &Options) -> Result<()> {
    let kind = kind(options)?;
    if !options.quiet {
        let name = options.kind.as_ref().map_or("ed25519", |(_, name)| name);
        print(&format!("Generating public/private {name} key pair.\n"))?;
    }
    if kind.0.is_hard() {
        return hard::make(options, kind.0);
    }
    let place = place(options)?;
    keep(options, &place, &made(kind)?)
}
/// Where a new key goes, and what locks it there.
pub struct Place {
    file: PathBuf,
    /// Whether that is a new file.
    fresh: bool,
    secret: Secret,
}
impl Place {
    /// Whether one of its two files is this one, by whatever name.
    pub fn takes(&self, file: &Path) -> bool {
        let file = real(file);
        [&self.file, &beside(&self.file, ".pub")]
            .map(|own| real(own))
            .contains(&file)
    }
}
/// The path of a file without links, though the file need not be there.
fn real(file: &Path) -> PathBuf {
    /// The links that a name can go through.
    const LINKS: usize = 40;
    let mut file = file.to_path_buf();
    for _ in 0..LINKS {
        let folder = match file.parent() {
            Some(folder) if folder != Path::new("") => folder,
            _ => Path::new("."),
        };
        let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.into());
        file = folder.join(file.file_name().unwrap_or_default());
        match fs::read_link(&file) {
            Ok(to) => file = folder.join(to),
            Err(_) => break,
        }
    }
    match cfg!(target_os = "macos") {
        // Most disks there take capitals for small letters.
        true => file.as_os_str().to_ascii_lowercase().into(),
        false => file,
    }
}
/// Ask for all of that, and whether files that are there may be lost.
pub fn place(options: &Options) -> Result<Place> {
    let file = match &options.file {
        Some(file) => file.clone(),
        None => named(options, "Enter file in which to save the key")?,
    };
    match options.who.ready(&file) {
        Ok(false) => {}
        Ok(true) if options.quiet => {}
        Ok(true) => {
            let folder = options.who.folder();
            log::info(&format!("Created directory '{}'.", folder.display()));
        }
        Err(error) => {
            let folder = options.who.folder();
            let why = why(&error);
            let text = format!("Could not create directory '{}': {why}", folder.display());
            log::error(&text);
        }
    }
    let public = beside(&file, ".pub");
    let fresh = !there(&file);
    // The private half of a FILE.pub alone can be in an agent, or on another computer.
    let lost = [(&file, !fresh), (&public, fresh && there(&public))];
    for (file, _) in lost.into_iter().filter(|(_, there)| *there) {
        if !overwrite(file)? {
            return Err(Exit(1));
        }
    }
    let secret = match (&options.new, &options.old) {
        (Some(given), _) | (None, Some(given)) => Secret(given.to_vec()),
        (None, None) => asked_for(&file)?,
    };
    Ok(Place {
        file,
        fresh,
        secret,
    })
}
/// Do all that can go wrong with the files of a new key with one that nobody needs.
pub fn rehearse(options: &Options, place: &Place) -> Result<()> {
    let other = made((Kind::Ed25519, 256))?;
    let file = || match target(&place.file, 0o600)? {
        Some((file, _)) => own::probe(&file),
        None => Ok(()),
    };
    text(options, options.form, &other, b"", &place.secret)
        .and_then(|_| file().map_err(|error| why(&error)))
        .map_err(|why| unsaved(&place.file, &why))
}
/// Put a new key into its files.
pub fn keep(options: &Options, place: &Place, key: &Key) -> Result<()> {
    let (file, secret) = (&place.file, &place.secret);
    let public = beside(file, ".pub");
    let comment = comment(options);
    let saved = save(
        options,
        options.form,
        key,
        &comment,
        secret,
        file,
        place.fresh,
    );
    if saved.is_err() && key.hard().is_some() {
        // The security key can have given up another key for this one.
        let names = (0..100).map(|n| match n {
            0 => beside(file, ".new"),
            n => beside(file, &format!(".new{n}")),
        });
        for new in names.filter(|new| !there(new)).take(1) {
            save(options, options.form, key, &comment, secret, &new, true)?;
            let (new, file) = (new.display(), file.display());
            log::error(&format!(
                "The security key has made the key. It is in {new} and not in {file}"
            ));
        }
    }
    saved?;
    write_public(key.public(), &comment, &public, true)?;
    if options.quiet {
        return Ok(());
    }
    print(&format!(
        "Your identification has been saved in {}\nYour public key has been saved in {}\nThe key \
         fingerprint is:\n{} {}\nThe key's randomart image is:\n{}",
        file.display(),
        public.display(),
        options.print.text(key.public()),
        shown(&comment),
        options.print.art(key.public()),
    ))
}
/// Whether something has this name.
pub fn there(file: &Path) -> bool {
    file.symlink_metadata().is_ok()
}
/// Ask whether a file that is there may be lost. No answer is no.
pub fn overwrite(file: &Path) -> Result<bool> {
    let name = file.display();
    print(&format!("{name} already exists.\nOverwrite (y/n)? "))?;
    let answer = ask::read_line().unwrap_or_default();
    let first = answer.first();
    Ok(first.is_some_and(|b| b.eq_ignore_ascii_case(&b'y')))
}
/// Put a private key into its file. A `fresh` one is not there yet, and if it is by now, it stays:
/// nobody was asked about that one.
pub fn save(
    options: &Options,
    form: Form,
    key: &Key,
    note: &[u8],
    secret: &[u8],
    file: &Path,
    fresh: bool,
) -> Result<()> {
    let put = |text: Secret| match fresh {
        true => own::create(file, &text, 0o600),
        false => {
            let takes = matches!(options.task, Task::Make | Task::Download);
            write(file, &text, 0o600, takes)
        }
    };
    let done = text(options, form, key, note, secret)
        .and_then(|text| put(text).map_err(|error| why(&error)));
    done.map_err(|why| unsaved(file, &why))
}
fn unsaved(file: &Path, why: &str) -> Exit {
    log::error(&format!("Saving key \"{}\" failed: {why}", file.display()));
    Exit(1)
}
fn text(
    options: &Options,
    form: Form,
    key: &Key,
    note: &[u8],
    secret: &[u8],
) -> std::result::Result<Secret, String> {
    let none = || "it has no such form".to_owned();
    let said = |error: io::Error| why(&error);
    // PEM never had a place for a key of Ed25519 in the original, nor for one in a security key.
    let form = match key.kind() {
        Kind::Ed25519 | Kind::SkEd25519 | Kind::SkP256 => Form::Usual,
        _ => form,
    };
    let text = match form {
        Form::Usual if secret.is_empty() => sealed::write(key, note, None).map_err(said)?,
        Form::Usual => {
            let lock = Lock::new(&options.cipher, options.rounds).map_err(said)?;
            let lock = lock.ok_or_else(none)?;
            let maker = Maker::new(lock.wants()).map_err(|why| Stuck::Never(why).to_string())?;
            let made = Secret(maker.make(lock.wants(), secret)?);
            sealed::write(key, note, Some((&lock, &made))).map_err(said)?
        }
        // This form tells by the padding alone whether the passphrase is right.
        _ if (1..5).contains(&secret.len()) => {
            return Err("passphrase is too short (minimum five characters)".into());
        }
        Form::Pkcs8 => {
            let raw = key.private().and_then(|own| own.info());
            let raw = Secret(raw.ok_or_else(none)?);
            Some(match secret.is_empty() {
                true => pem::encode("PRIVATE KEY", &raw),
                false => {
                    let raw = locked::seal(&raw, secret, STRETCH).map_err(said)?;
                    pem::encode("ENCRYPTED PRIVATE KEY", &raw)
                }
            })
        }
        Form::Pem => {
            let own = key.private().and_then(|own| own.older());
            let (label, raw) = own.ok_or_else(none)?;
            let raw = Secret(raw);
            Some(match secret.is_empty() {
                true => pem::encode(label, &raw),
                false => locked::seal_older(label, &raw, secret).map_err(said)?,
            })
        }
    };
    text.map(|text| Secret(text.into_bytes())).ok_or_else(none)
}
/// Put a file that others can read where none is, or where the user gave one up.
pub fn put(file: &Path, text: &[u8], fresh: bool) -> io::Result<()> {
    match fresh {
        true => own::create(file, text, new_mode(0o644)),
        false => write(file, text, 0o644, false),
    }
}
/// Write a file. One that is there keeps its mode, as far as `most` allows that, and is lost only
/// once the new one is whole. A name that is a link stays one. `takes` gives it to whoever runs this,
/// and without that it stays with its owner.
fn write(file: &Path, text: &[u8], most: u32, takes: bool) -> io::Result<()> {
    let Some((file, mode)) = target(file, most)? else {
        let mut open = fs::OpenOptions::new().write(true).open(file)?;
        return open.write_all(text);
    };
    match takes {
        true => own::renew(&file, text, mode),
        false => own::replace(&file, text, mode, || Ok(())),
    }
}
/// The file that a new one takes the place of, and its mode. None is for a device, or a pipe.
fn target(file: &Path, most: u32) -> io::Result<Option<(PathBuf, u32)>> {
    Ok(match file.metadata() {
        Ok(status) if status.is_file() => {
            let mode = status.permissions().mode() & most;
            let mode = if mode & 0o400 == 0 { most } else { mode };
            Some((fs::canonicalize(file)?, mode))
        }
        Ok(status) if status.is_dir() => return Err(io::ErrorKind::IsADirectory.into()),
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mode = if most == 0o600 { most } else { new_mode(most) };
            Some((file.into(), mode))
        }
        Err(error) => return Err(error),
    })
}
/// The mode of a new file, for which the umask can take rights away.
fn new_mode(most: u32) -> u32 {
    let mask = bu_sys::replace_umask(0o77);
    bu_sys::replace_umask(mask);
    most & !mask
}
/// Put a public key into its file.
pub fn write_public(key: &[u8], note: &[u8], file: &Path, takes: bool) -> Result<()> {
    let line = [&line(key, note)[..], b"\n"].concat();
    write(file, &line, 0o644, takes).map_err(|error| {
        let why = why(&error);
        let text = format!("Unable to save public key to {}: {why}", file.display());
        log::error(&text);
        Exit(1)
    })
}
/// The line of a public key in a file, where a space stands even before an empty comment.
fn line(key: &[u8], note: &[u8]) -> Vec<u8> {
    let name = Fields(key).string().unwrap_or_default();
    [name, b" ", &encode(key), b" ", note].concat()
}

/// Whether the file of a host's key is there. Some images of systems have empty ones.
fn has_key(file: &Path) -> bool {
    file.metadata().is_ok_and(|status| status.len() > 0)
}
/// Put the key of a host into its file, unless it got another one since this program looked: a
/// server can have that one already. The answer is whether it has this one.
fn install(folder: &Path, file: &Path, text: &[u8]) -> io::Result<bool> {
    // A file that is empty can be replaced, and two runs of this must not both do it.
    let _lock = match own::locked(folder, fs::File::options().read(true)) {
        Err(error) if error.kind() == io::ErrorKind::ResourceBusy => return Err(error),
        lock => lock.ok(),
    };
    if has_key(file) {
        return Ok(false);
    }
    if file.symlink_metadata().is_ok() {
        return write(file, text, 0o600, false).map(|()| true);
    }
    match own::create(file, text, 0o600) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        done => done.map(|()| true),
    }
}
/// Make each of the three keys of a host that has none.
pub fn missing(options: &Options) -> Result<()> {
    let folder = options.file.clone().unwrap_or_else(|| "/".into());
    let folder = folder.join("etc/ssh");
    let mut begun = false;
    let mut fine = true;
    for kind in [Kind::Rsa, Kind::P256, Kind::Ed25519] {
        let key = |name: &str| folder.join(format!("ssh_host_{name}_key"));
        let file = key(match kind {
            Kind::Rsa => "rsa",
            Kind::P256 => "ecdsa",
            _ => "ed25519",
        });
        if has_key(&file) {
            continue;
        }
        if !begun {
            print("ssh-keygen: generating new host keys: ")?;
            begun = true;
        }
        let key = made((kind, 3072))?;
        print(&format!("{} ", title(key.public())))?;
        let comment = comment(options);
        let done = text(options, options.form, &key, &comment, b"")
            .and_then(|text| install(&folder, &file, &text).map_err(|error| why(&error)));
        match done {
            Ok(true) => {}
            Ok(false) => continue,
            Err(why) => {
                let file = file.display();
                log::error(&format!("Could not save your private key in {file}: {why}"));
                fine = false;
                continue;
            }
        }
        fine &= write_public(key.public(), &comment, &beside(&file, ".pub"), false).is_ok();
    }
    if begun {
        print("\n")?;
    }
    fine.then_some(()).ok_or(Exit(255))
}
