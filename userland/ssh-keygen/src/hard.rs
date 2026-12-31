//! Keys that a security key makes, and those that it keeps.
use crate::{
    asked_for, beside, fatal,
    make::{self, overwrite, save, there, write_public},
    options::Options,
    print, shown, why, Exit, Result,
};
use bu_ssh::{
    ask,
    config::shown as plain,
    hard::{self, Person, Place, Problem, User, Wish, KEPT, TOUCH, TRIES, VERIFY},
    key::title,
    log, own, Kind,
};
use std::{fs, path::PathBuf};

/// What -O says of a new key.
struct Extras {
    application: String,
    user: Vec<u8>,
    challenge: Option<Vec<u8>>,
    device: Option<Vec<u8>>,
    statement: Option<PathBuf>,
    flags: u8,
}
impl Extras {
    fn read(options: &Options) -> Result<Self> {
        let mut own = Self {
            application: hard::APPLICATION.into(),
            user: Vec::new(),
            challenge: None,
            device: None,
            statement: None,
            flags: TOUCH,
        };
        for option in &options.extras {
            let at = option.iter().position(|b| *b == b'=');
            let (name, value) = option.split_at(at.unwrap_or(option.len()));
            let value = value.strip_prefix(b"=");
            match (&name.to_ascii_lowercase()[..], value) {
                (b"application", Some(value)) => {
                    let text = std::str::from_utf8(value).unwrap_or_default();
                    if !text.starts_with(hard::APPLICATION) {
                        let text = "FIDO application string must begin with \"ssh:\"";
                        return Err(fatal(text));
                    }
                    own.application = text.into();
                }
                (b"user", Some(value)) => own.user = value.to_vec(),
                (b"challenge", Some(value)) => {
                    let text = fs::read(bu_sys::os_str(value)).map_err(|error| {
                        let (name, why) = (plain(value), why(&error));
                        let what = "Unable to load FIDO enrollment challenge";
                        fatal(&format!("{what} \"{name}\": {why}"))
                    })?;
                    own.challenge = Some(text);
                }
                (b"device", Some(value)) => own.device = Some(value.to_vec()),
                (b"write-attestation", Some(value)) => {
                    own.statement = Some(bu_sys::os_str(value).into());
                }
                (b"no-touch-required", None) => own.flags &= !TOUCH,
                (b"resident", None) => own.flags |= KEPT,
                (b"verify-required", None) => own.flags |= VERIFY,
                _ => {
                    return Err(fatal(&format!(
                        "Option \"{}\" is unsupported for FIDO authenticator enrollment",
                        plain(option)
                    )));
                }
            }
        }
        Ok(own)
    }
}
/// Where the security key is, by -w or by the environment.
pub fn place(options: &Options) -> std::result::Result<Place, Problem> {
    match &options.provider {
        Some(own) => Place::named(own),
        None => Place::usual(),
    }
}
/// Someone who can see the terminal of this program.
struct Maker(Person);
impl User for Maker {
    fn pin(&mut self, again: bool) -> Option<Vec<u8>> {
        self.0.pin(again)
    }
    fn replace(&mut self) -> bool {
        let text = "The security key keeps a key for this application and user already.\n\
                    Overwrite (y/n)? ";
        print(text).is_ok() && ask::read_line().is_ok_and(|own| own.first().is_some_and(yes))
    }
}
fn yes(first: &u8) -> bool {
    first.eq_ignore_ascii_case(&b'y')
}
fn person() -> Person {
    Person::new("Enter PIN for authenticator: ".into(), None)
}
fn failed(what: &str, why: &Problem) -> Exit {
    if matches!(why, Problem::Pin) {
        log::error("Too many incorrect PINs");
        return Exit(255);
    }
    fatal(&format!("{what}: {why}"))
}

/// Make a key, and put it and what its maker says of it into files. A new key can take the place of
/// one that the security key has, so all questions about the files come first, and so does what can
/// go wrong with them.
pub fn make(options: &Options, kind: Kind) -> Result<()> {
    let extras = Extras::read(options)?;
    let files = make::place(options)?;
    let mut fresh = true;
    if let Some(file) = &extras.statement {
        if files.takes(file) {
            let name = file.display();
            return Err(fatal(&format!(
                "The attestation cannot be in {name}, where the key goes"
            )));
        }
        fresh = !there(file);
        if !fresh && !overwrite(file)? {
            return Err(Exit(1));
        }
    }
    make::rehearse(options, &files)?;
    if !options.quiet {
        print("You may need to touch your authenticator to authorize key generation.\n")?;
    }
    let place = match &extras.device {
        Some(device) => Place::named(device),
        None => place(options),
    };
    let wish = Wish {
        kind,
        application: &extras.application,
        user: &extras.user,
        challenge: extras.challenge.as_deref(),
        flags: extras.flags,
    };
    let made = place.and_then(|place| hard::make(&place, &wish, &mut Maker(person())));
    let (key, said) = made.map_err(|why| match why {
        // The user knows that, having said no.
        Problem::There => Exit(1),
        why => failed("Key enrollment failed", &why),
    })?;
    make::keep(options, &files, &key)?;
    let Some(file) = extras.statement else {
        return Ok(());
    };
    let name = file.display();
    // Nobody was asked about one that is there only now.
    let write = if fresh { own::create } else { own::renew };
    write(&file, &said, 0o600)
        .map_err(|error| fatal(&format!("Unable to write \"{name}\": {}", why(&error))))?;
    if !options.quiet {
        print(&format!(
            "Your FIDO attestation certificate has been saved in {name}\n"
        ))?;
    }
    Ok(())
}

/// Save the keys that the security key keeps into files here.
pub fn download(options: &Options) -> Result<()> {
    if !options.quiet {
        print("You may need to touch your authenticator to authorize key download.\n")?;
    }
    let all = place(options).and_then(|place| hard::kept(&place, TRIES, &mut person()));
    let all = all.map_err(|why| failed("Unable to load resident keys", &why))?;
    if all.is_empty() {
        log::info("No keys to download");
        return Ok(());
    }
    for own in all {
        let kind = match own.key.kind() {
            Kind::SkP256 => "ecdsa",
            _ => "ed25519",
        };
        let mut name = format!("id_{kind}_sk_rk");
        // Others can have chosen these names, and none is a way out of this folder.
        let mut add = |text: &str| {
            let fits = |c: char| c == '/' || c.is_control() || c.is_whitespace();
            name = format!("{name}_{}", text.replace(fits, "_"));
        };
        let application = &own.application[hard::APPLICATION.len()..];
        if !application.is_empty() {
            add(application);
        }
        if !own.user.is_empty() {
            add(&String::from_utf8_lossy(&own.user));
        }
        let file = PathBuf::from(name);
        let fresh = !there(&file);
        if !fresh && !overwrite(&file)? {
            return Err(Exit(1));
        }
        let asked;
        let secret: &[u8] = match &options.new {
            Some(given) => given,
            None => {
                asked = asked_for(&file)?;
                &asked
            }
        };
        let note = shown(own.application.as_bytes());
        save(
            options,
            options.form,
            &own.key,
            note.as_bytes(),
            secret,
            &file,
            fresh,
        )?;
        write_public(
            own.key.public(),
            note.as_bytes(),
            &beside(&file, ".pub"),
            true,
        )?;
        if !options.quiet {
            let more = match application.is_empty() {
                true => String::new(),
                false => format!(" {note}"),
            };
            let kind = title(own.key.public());
            print(&format!("Saved {kind} key{more} to {}\n", file.display()))?;
        }
    }
    Ok(())
}
