//! The agent of ssh(1), with the keys that the user gave to ssh-add(1) or that a file names (RFC
//! 9987). A key stays in its file until the user removes that: this only forgets passphrases.
use crate::{
    ask::{Client, Question, Use},
    cache::Kind,
    keys::Wish,
    Agent, Result,
};
use bu_assuan::fault::{self, Fault, AGENT};
use bu_pgp::{
    algorithm::{self, plain, Doing, Hash},
    key::PublicKey,
    private::Private,
    say::{hex, unhex},
    sexp::{atom, pair, Item},
    store::known,
};
use bu_secret::Secret;
use bu_ssh::{
    agent::{message::*, Limits, SHA_256, SHA_512},
    key::{title, Print},
    wire::{Fields, Put},
    Key,
};
use std::{
    io::{self, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::PoisonError,
};

/// The longest message.
const MOST: usize = 256 * 1024;

/// A line of the file with the keys for ssh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub grip: Vec<u8>,
    /// The seconds that its passphrase is remembered.
    pub life: Option<u32>,
    pub confirm: bool,
    pub is_off: bool,
}
impl Entry {
    /// None for a line without a key.
    fn read(line: &str) -> Option<Self> {
        let line = line.trim();
        let (is_off, line) = match line.strip_prefix('!') {
            Some(own) => (true, own.trim_start()),
            None => (false, line),
        };
        let mut words = line.split_ascii_whitespace();
        let grip = unhex(words.next()?.as_bytes()).filter(|own| own.len() == 20)?;
        let life = words.next().and_then(|own| own.parse().ok());
        Some(Self {
            grip,
            life: life.filter(|own| *own > 0),
            confirm: words.any(|own| own.eq_ignore_ascii_case("confirm")),
            is_off,
        })
    }
    fn line(&self) -> String {
        let off = if self.is_off { "!" } else { "" };
        let confirm = if self.confirm { " confirm" } else { "" };
        let life = self.life.unwrap_or(0);
        format!("{off}{} {life}{confirm}\n", hex(&self.grip))
    }
}
const HEAD: &str = "\
# The keys that ssh may use through gpg-agent, one in each line: the keygrip,
# the seconds that the passphrase is remembered (0 for the usual time), and the
# word confirm where the user has to allow each use. A ! in front turns a key
# off. ssh-add adds lines here.
";

/// A public key in the form of ssh (RFC 4253, 6.6, RFC 5656, 3.1, and RFC 8709, 4).
pub fn blob(key: &PublicKey) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match key.algorithm {
        algorithm::RSA | algorithm::RSA_SIGNS => {
            out.string(b"ssh-rsa");
            out.integer(&key.numbers[1]);
            out.integer(&key.numbers[0]);
        }
        algorithm::EDDSA if key.curve()?.bits == 255 => {
            out.string(b"ssh-ed25519");
            let own = &key.numbers[1];
            out.string(own.strip_prefix(b"\x40").unwrap_or(own));
        }
        algorithm::ECDSA => {
            let own = curve_name(key)?;
            out.string(format!("ecdsa-sha2-{own}").as_bytes());
            out.string(own.as_bytes());
            out.string(&key.numbers[1]);
        }
        _ => return None,
    }
    Some(out)
}
fn curve_name(key: &PublicKey) -> Option<&'static str> {
    let own = key.curve()?.name;
    own.starts_with("nistp").then_some(own)
}
fn list(own: Vec<Item>) -> Option<PublicKey> {
    known(&Item::List(vec![atom("public-key"), Item::List(own)]))
}
/// The key that ssh means.
fn read(raw: &[u8]) -> Option<PublicKey> {
    let mut own = Fields(raw);
    let name = own.string().ok()?;
    let list = match name {
        b"ssh-rsa" => {
            let (e, n) = (own.integer().ok()?, own.integer().ok()?);
            list(vec![atom("rsa"), pair("n", n), pair("e", e)])
        }
        b"ssh-ed25519" => ecc("Ed25519", own.string().ok()?),
        _ => ecc(nist(name, own.string().ok()?)?, own.string().ok()?),
    };
    list.filter(|_| own.0.is_empty())
}
fn ecc(curve: &str, point: &[u8]) -> Option<PublicKey> {
    list(vec![atom("ecc"), pair("curve", curve), pair("q", point)])
}
fn nist(name: &[u8], curve: &[u8]) -> Option<&'static str> {
    let own = ["nistp256", "nistp384", "nistp521"];
    let own = own.into_iter().find(|own| own.as_bytes() == curve)?;
    (name.strip_prefix(b"ecdsa-sha2-") == Some(curve)).then_some(own)
}
/// A private key in the fields of RFC 9987, 3.2, whose comment is next.
fn private(fields: &mut Fields<'_>) -> Option<Private> {
    let mut own = *fields;
    // This looks whether the halves belong together.
    Key::given(fields).ok()??;
    let name = own.string().ok()?;
    let (key, numbers) = match name {
        b"ssh-rsa" => {
            let mut next = || own.integer().ok();
            let (n, e, d, u, p, q) = (next()?, next()?, next()?, next()?, next()?, next()?);
            // The last number is the inverse of the second prime there, and of the first one here.
            let key = list(vec![atom("rsa"), pair("n", n), pair("e", e)])?;
            (key, vec![d, q, p, u])
        }
        b"ssh-ed25519" => {
            let point = own.string().ok()?;
            (ecc("Ed25519", point)?, vec![own.string().ok()?.get(..32)?])
        }
        _ => {
            let curve = nist(name, own.string().ok()?)?;
            let key = ecc(curve, own.string().ok()?)?;
            (key, vec![own.integer().ok()?])
        }
    };
    let numbers = numbers.into_iter().map(|own| Secret(own.to_vec()));
    Private::new(&key, numbers.collect()).ok()
}
/// The signature of a message in the form of ssh.
fn signed(key: &Private, message: &[u8], flags: u32) -> Result<Vec<u8>> {
    let not = || Fault::new(AGENT, fault::NO_ALGORITHM);
    let sign = |hash: Hash, digest: &[u8]| key.sign(hash, digest).map_err(crate::keys::failed);
    let mut out = Vec::new();
    match key.key.algorithm {
        algorithm::RSA | algorithm::RSA_SIGNS => {
            let (name, hash) = match flags {
                own if own & SHA_512 != 0 => ("rsa-sha2-512", Hash::SHA512),
                own if own & SHA_256 != 0 => ("rsa-sha2-256", Hash::SHA256),
                _ => ("ssh-rsa", Hash::SHA1),
            };
            let own = sign(hash, &hash.of(&[message]))?;
            let mut filled = vec![0; plain(&key.key.numbers[0]).len() - own[0].len()];
            filled.extend(&own[0]);
            out.string(name.as_bytes());
            out.string(&filled);
        }
        algorithm::EDDSA => {
            let own = sign(Hash::SHA512, message)?;
            let mut both = Vec::new();
            for own in &own {
                both.extend(vec![0; 32 - own.len()]);
                both.extend(own);
            }
            out.string(b"ssh-ed25519");
            out.string(&both);
        }
        algorithm::ECDSA => {
            let curve = key.key.curve().ok_or_else(not)?;
            let hash = match (curve.does(), curve.bits) {
                (Doing::Ecdsa(_), 256) => Hash::SHA256,
                (Doing::Ecdsa(_), 384) => Hash::SHA384,
                _ => Hash::SHA512,
            };
            let own = sign(hash, &hash.of(&[message]))?;
            let mut both = Vec::new();
            own.iter().for_each(|own| both.integer(own));
            let name = curve_name(&key.key).ok_or_else(not)?;
            out.string(format!("ecdsa-sha2-{name}").as_bytes());
            out.string(&both);
        }
        _ => return Err(not()),
    }
    Ok(out)
}

/// How a key file wants its key to be shown to ssh: the smaller ones come first.
fn rank(own: &[u8]) -> Option<i32> {
    let text = String::from_utf8_lossy(own).to_ascii_lowercase();
    match &text[..] {
        "yes" | "true" => Some(1),
        own => own
            .parse::<i64>()
            .ok()
            .filter(|own| *own != 0)
            .map(|own| own.clamp(-999, 99_999) as i32),
    }
}

impl Agent {
    /// The entries of the file with the keys for ssh.
    pub fn entries(&self) -> Vec<Entry> {
        let own = std::fs::read(self.home.path.join("sshcontrol"));
        let own = String::from_utf8_lossy(&own.unwrap_or_default()).into_owned();
        let mut all: Vec<Entry> = Vec::new();
        for one in own.lines().filter_map(Entry::read) {
            if all.iter().all(|own| own.grip != one.grip) {
                all.push(one);
            }
        }
        all
    }
    /// All keys for ssh in their order, each with its comment.
    fn shown(&self) -> Vec<(Entry, PublicKey, Vec<u8>)> {
        let entries = self.entries();
        let mut all: Vec<(i32, Entry)> = Vec::new();
        for own in &entries {
            if !own.is_off {
                all.push((0, own.clone()));
            }
        }
        for grip in self.store.grips() {
            if entries.iter().any(|own| own.grip == grip) {
                continue;
            }
            let Ok((_, kept)) = self.found(&grip) else {
                continue;
            };
            if let Some(own) = kept.attribute("Use-for-ssh").and_then(rank) {
                let grip = grip.clone();
                all.push((
                    own,
                    Entry {
                        grip,
                        ..Entry::default()
                    },
                ));
            }
        }
        all.sort_by_key(|own| own.0);
        let whole = |(_, own): (i32, Entry)| {
            let (key, kept) = self.found(&own.grip).ok()?;
            blob(&key)?;
            Some((own, key, kept.remark.unwrap_or_else(|| b"(none)".to_vec())))
        };
        all.into_iter().filter_map(whole).collect()
    }
    pub fn print(&self) -> Print {
        let set = self.settings();
        let own = set.text("ssh-fingerprint-digest");
        let own = own.and_then(|own| Print::named(own.as_encoded_bytes()));
        own.unwrap_or(Print::USUAL)
    }
    /// Let ssh use a key, with these limits.
    fn enlist(&self, new: &Entry, public: &[u8]) -> Result<()> {
        let _one = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.home.path.join("sshcontrol");
        let failed = |e: io::Error| Fault::system(AGENT, &e);
        let mut text = match std::fs::read(&path) {
            Ok(own) => own,
            Err(e) if e.kind() == ErrorKind::NotFound => HEAD.into(),
            Err(e) => return Err(failed(e)),
        };
        if !text.is_empty() && !text.ends_with(b"\n") {
            text.push(b'\n');
        }
        let is_it = |line: &[u8]| {
            let own = Entry::read(&String::from_utf8_lossy(line));
            own.filter(|own| own.grip == new.grip)
        };
        let old = text.split(|b| *b == b'\n').find_map(is_it);
        match old {
            // The one that is there says the same, or more than ssh-add did.
            Some(old) if !old.is_off && (old == *new || !new.confirm && new.life.is_none()) => {
                return Ok(());
            }
            Some(_) => {
                let lines = text.split_inclusive(|b| *b == b'\n');
                text = lines
                    .flat_map(|line| match is_it(line) {
                        Some(_) => new.line().into_bytes(),
                        None => line.to_vec(),
                    })
                    .collect();
            }
            None => {
                let [md5, sha] = [Print::named(b"MD5"), Some(Print::USUAL)];
                let of = |own: Option<Print>| own.map(|own| own.text(public)).unwrap_or_default();
                let name = match title(public) {
                    "ED25519" => "Ed25519",
                    own => own,
                };
                text.extend(
                    format!(
                        "# {name} key added on: {}\n# Fingerprints:  {}\n#                {}\n{}",
                        self.time(),
                        of(md5),
                        of(sha),
                        new.line()
                    )
                    .bytes(),
                );
            }
        }
        let place = bu_pgp::ring::beside(&path);
        let _ = std::fs::remove_file(&place);
        let (scratch, mut file) = bu_sys::ScratchFile::create(place).map_err(failed)?;
        let done = file.write_all(&text).and_then(|()| file.sync_all());
        done.and_then(|()| std::fs::rename(scratch.path(), &path))
            .and_then(|()| scratch.keep())
            .map_err(failed)
    }
    /// Take a key from ssh-add, and put it under a passphrase that the user chooses.
    fn add(&self, client: &mut Client, raw: &[u8], has_limits: bool) -> Result<()> {
        let mut fields = Fields(raw);
        let bad = || Fault::new(AGENT, fault::NO_ALGORITHM);
        let key = private(&mut fields).ok_or_else(bad)?;
        let public = blob(&key.key).ok_or_else(bad)?;
        let comment = fields.string().map_err(|_| bad())?;
        let limits = match has_limits {
            true => Limits::read(&mut fields).map_err(|_| bad())?,
            false => Limits::default(),
        };
        // Without the hosts that it is for, a key would be of more use than its owner wants.
        if !limits.routes.is_empty() || limits.provider.is_some() || !fields.0.is_empty() {
            return Err(Fault::new(AGENT, fault::NOT_SUPPORTED));
        }
        let grip = key.key.keygrip().ok_or_else(bad)?;
        let entry = Entry {
            life: limits.life.filter(|own| *own > 0),
            confirm: limits.confirm,
            is_off: false,
            grip,
        };
        let is_new = self.store.raw(&entry.grip).map_err(crate::keys::failed)?;
        if is_new.is_none() {
            let comment = String::from_utf8_lossy(comment);
            let about = format!(
                "Please enter a passphrase to protect the received secret key\n   {}\n   \
                 {comment}\nwithin gpg-agent's key storage",
                self.print().text(&public)
            );
            let question = Question {
                about: &about,
                ..Question::default()
            };
            let word = self.new_word(client, &question, Use::Key)?;
            self.save(&key, &word, Some(comment.as_bytes()), None, false)?;
            let name = hex(&entry.grip);
            self.remember(Kind::Ssh, client.far, &name, &word, entry.life);
        }
        self.enlist(&entry, &public)
    }
    fn sign(&self, client: &mut Client, raw: &[u8]) -> Result<Vec<u8>> {
        let mut fields = Fields(raw);
        let bad = |_| Fault::new(AGENT, fault::BAD_DATA);
        let public = fields.string().map_err(bad)?;
        let message = fields.string().map_err(bad)?;
        let flags = fields.number().map_err(bad)?;
        let none = || Fault::new(AGENT, fault::NO_SECRET);
        let grip = read(public)
            .and_then(|own| own.keygrip())
            .ok_or_else(none)?;
        let mut all = self.shown().into_iter();
        let (entry, _, comment) = all.find(|own| own.0.grip == grip).ok_or_else(none)?;
        let comment = String::from_utf8_lossy(&comment);
        let print = self.print().text(public);
        if entry.confirm {
            let about = format!(
                "An ssh process requested the use of key\n  {print}\n  ({comment})\nDo you want to \
                 allow this?"
            );
            let question = Question {
                about: &about,
                ok: "Allow",
                cancel: "Deny",
                ..Question::default()
            };
            self.agrees(client, &question)?;
        }
        let about =
            format!("Please enter the passphrase for the ssh key\n  {print}\n  ({comment})");
        let own = self.open(
            client,
            &Wish {
                about: &about,
                ssh: Some(entry.life),
                ..Wish::of(&grip)
            },
        )?;
        signed(&own.key, message, flags)
    }
    /// The answer to a message.
    fn answer(&self, client: &mut Client, message: &[u8]) -> Vec<u8> {
        let (kind, rest) = (message[0], &message[1..]);
        let mut lock = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let digest = |salt: &[u8], word: &[u8]| Hash::SHA256.of(&[salt, word]);
        match (&*lock, kind) {
            (Some((salt, own)), UNLOCK) => {
                let word = Fields(rest).string().unwrap_or_default();
                if bu_cipher::ct_eq(&digest(salt, word), own) {
                    *lock = None;
                    return vec![SUCCESS];
                }
                // Guesses take their time, all of them together.
                std::thread::sleep(std::time::Duration::from_millis(200));
                return vec![FAILURE];
            }
            (Some(_), REQUEST_IDENTITIES) => return vec![IDENTITIES_ANSWER, 0, 0, 0, 0],
            (Some(_), _) => return vec![FAILURE],
            (None, LOCK) => {
                let (Ok(word), Ok(salt)) = (Fields(rest).string(), bu_cipher::random::<16>())
                else {
                    return vec![FAILURE];
                };
                *lock = Some((salt.to_vec(), digest(&salt, word)));
                return vec![SUCCESS];
            }
            _ => drop(lock),
        }
        let done = match kind {
            REQUEST_IDENTITIES => {
                let all = self.shown();
                let mut out = vec![IDENTITIES_ANSWER];
                out.number(all.len() as u32);
                for (_, key, comment) in all {
                    out.string(&blob(&key).unwrap_or_default());
                    out.string(&comment);
                }
                Ok(out)
            }
            SIGN_REQUEST => self.sign(client, rest).map(|own| {
                let mut out = vec![SIGN_RESPONSE];
                out.string(&own);
                out
            }),
            ADD_IDENTITY | ADD_ID_CONSTRAINED => self
                .add(client, rest, kind == ADD_ID_CONSTRAINED)
                .map(|()| vec![SUCCESS]),
            REMOVE_IDENTITY => {
                let own = Fields(rest).string().ok().and_then(read);
                match own.and_then(|own| own.keygrip()) {
                    Some(grip) => {
                        self.forget(Kind::Ssh, client.far, &hex(&grip));
                        Ok(vec![SUCCESS])
                    }
                    None => Err(Fault::new(AGENT, fault::NO_SECRET)),
                }
            }
            REMOVE_ALL_IDENTITIES => {
                for (own, _, _) in self.shown() {
                    self.forget(Kind::Ssh, client.far, &hex(&own.grip));
                }
                Ok(vec![SUCCESS])
            }
            _ => Err(Fault::new(AGENT, fault::NOT_IMPLEMENTED)),
        };
        done.unwrap_or_else(|e| {
            let what = match kind {
                SIGN_REQUEST => "sign",
                ADD_IDENTITY | ADD_ID_CONSTRAINED => "add",
                _ => "other",
            };
            self.log(format_args!("ssh {what} request failed: {e}"));
            vec![FAILURE]
        })
    }
    /// Answer an ssh until it goes.
    pub fn ssh(&self, client: &mut Client, socket: &mut UnixStream) -> io::Result<()> {
        loop {
            let mut size = [0; 4];
            socket.read_exact(&mut size)?;
            let size = u32::from_be_bytes(size) as usize;
            if !(1..=MOST).contains(&size) {
                return Ok(());
            }
            let mut message = Secret(vec![0; size]);
            socket.read_exact(&mut message.0)?;
            let _busy = self.busy();
            let own = self.answer(client, &message);
            socket.write_all(&[&(own.len() as u32).to_be_bytes()[..], &own].concat())?;
        }
    }
}

#[test]
fn a_line_names_a_key() {
    let grip = "75B92D346CF94FC1FAD9FFE7BFA2AC55A920F2A2";
    let own = Entry::read(&format!("  !{grip} 77 confirm")).unwrap();
    assert!(own.is_off && own.confirm && own.life == Some(77));
    assert_eq!(own.line(), format!("!{grip} 77 confirm\n"));
    assert_eq!(Entry::read(grip).unwrap().line(), format!("{grip} 0\n"));
    assert!(Entry::read("# x").is_none() && Entry::read("75B9").is_none());
}
/// The key of a line that ssh-keygen wrote for this test.
#[test]
fn a_key_has_two_forms() {
    let own = "AAAAC3NzaC1lZDI1NTE5AAAAIJrlH8SxD0tVoBkSMpXubF33x+WGGCWIclDPmD1ZNywS";
    let raw = bu_ssh::key::line(format!("ssh-ed25519 {own}").as_bytes()).unwrap();
    let key = read(&raw).unwrap();
    let grip = "75B92D346CF94FC1FAD9FFE7BFA2AC55A920F2A2";
    assert_eq!(hex(&key.keygrip().unwrap()), grip);
    assert_eq!(blob(&key).unwrap(), raw);
}
