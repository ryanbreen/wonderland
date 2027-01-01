//! New keys: in one step with --quick-generate-key, from a file with --batch, and with questions.
use crate::{
    agent::{About, Held},
    card::Spot,
    certify::{self, Facts, Likes, Owner},
    stop, Gpg, STOPPED,
};
use bu_pgp::{
    algorithm::{self, Curve, Doing},
    armor::Writer,
    files,
    key::PublicKey,
    keyblock::{merged, Keyblock, Subkey, User, AUTHENTICATES, CERTIFIES, ENCRYPTS, SIGNS},
    packet::{tag, written},
    private::{Holder, Make, Private},
    ring::{Entry, Stored, Who},
    say::{day, now, seconds, shown, unhex, Failure, Result},
    sexp::{atom, Item},
    store::{self, Over},
};
use bu_secret::Secret;
use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    rc::Rc,
};

const DAY: u64 = 86400;
/// How long a key lives unless somebody says it.
const USUAL: u32 = 3 * 365 * DAY as u32;

fn value() -> Failure {
    Failure::new("Invalid value", (2 << 24) + 55)
}
pub fn wrong_use() -> Failure {
    Failure::new("Wrong key usage", (2 << 24) + 125)
}
fn unknown_curve() -> Failure {
    Failure::new("Unknown elliptic curve", (2 << 24) + 188)
}
/// The end of a key that begins at a time, in seconds after it. None in it is a key without end.
pub fn end(text: &str, created: u32) -> Result<Option<u32>> {
    let from = u64::from(created);
    let digits = |own: &str| !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit());
    let number = |own: &str| match digits(own) {
        true => own.parse::<u64>().map_err(|_| value()),
        false => Err(value()),
    };
    let own = match text {
        "" | "0" | "none" | "never" | "-" => return Ok(None),
        own => own,
    };
    let left = if let Some(own) = own.strip_prefix("seconds=") {
        number(own)?
    } else if own.len() == 15 && own.as_bytes()[8] == b'T' {
        let time = seconds(&own[..8], &own[9..]).ok_or_else(value)?;
        time.checked_sub(from).ok_or_else(value)?
    } else if own.len() == 10 && own.as_bytes()[4] == b'-' && own.as_bytes()[7] == b'-' {
        // The middle of the day is that day nearly everywhere.
        let time = seconds(&own.replace('-', ""), "120000").ok_or_else(value)?;
        time.checked_sub(from).ok_or_else(value)?
    } else {
        let (own, unit) = match own.char_indices().next_back() {
            Some((at, 'd')) => (&own[..at], 1),
            Some((at, 'w')) => (&own[..at], 7),
            Some((at, 'm')) => (&own[..at], 30),
            Some((at, 'y')) => (&own[..at], 365),
            _ => (own, 1),
        };
        number(own)?.checked_mul(unit * DAY).ok_or_else(value)?
    };
    // The time of the end has to fit into the packets as well.
    let fits = from
        .checked_add(left)
        .is_some_and(|own| own <= u32::MAX.into());
    match u32::try_from(left) {
        Ok(own) if fits && own > 0 => Ok(Some(own)),
        _ => Err(value()),
    }
}
/// What a list like "sign,cert" says. None for nothing or a word that is none.
pub fn usage(text: &str) -> Option<u8> {
    let mut own = 0;
    for word in text.split([',', ' ', '\t']).filter(|own| !own.is_empty()) {
        own |= match &word.to_ascii_lowercase()[..] {
            "sign" => SIGNS,
            "cert" => CERTIFIES,
            "encr" | "encrypt" => ENCRYPTS,
            "auth" => AUTHENTICATES,
            _ => return None,
        };
    }
    (own != 0).then_some(own)
}
/// Write a file that only its owner can read, whole or not at all.
pub fn private_file(path: &Path, text: &[u8]) -> Result<()> {
    let place = bu_pgp::ring::beside(path)?;
    let (scratch, mut file) = bu_sys::ScratchFile::create(place.clone())?;
    file.write_all(text)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&place, path)?;
    Ok(scratch.keep()?)
}
/// What a kind of key can do.
fn able(make: Make) -> u8 {
    match make {
        Make::Rsa(_) => algorithm::usage(algorithm::RSA),
        Make::Curve(_, true) => ENCRYPTS,
        Make::Curve(..) => algorithm::usage(algorithm::ECDSA),
    }
}
/// A kind of key by its name, like rsa3072 or nistp256, for this use. A curve that only does one
/// thing decides itself.
pub fn kind(text: &str, uses: Option<u8>) -> Result<Make> {
    let lower = text.to_ascii_lowercase();
    if let Some(own) = lower.strip_prefix("rsa") {
        let own = match own {
            "" => 3072,
            own => own.parse().map_err(|_| unknown_curve())?,
        };
        return Ok(Make::Rsa(size(own)));
    }
    if lower.starts_with("dsa") || lower.starts_with("elg") {
        return Err(not_made());
    }
    let curve = Curve::named(match &lower[..] {
        "curve25519" => "cv25519",
        own => own,
    });
    let curve = curve.ok_or_else(unknown_curve)?;
    let encrypts = match curve.does() {
        Doing::X25519 => true,
        Doing::Edwards(_) if curve.bits == 255 => false,
        Doing::Ecdsa(_) => uses.is_some_and(|own| own & ENCRYPTS != 0),
        _ => return Err(not_made()),
    };
    Ok(Make::Curve(curve, encrypts))
}
fn not_made() -> Failure {
    Failure::new(
        "new keys are RSA or on the curves ed25519, cv25519, nistp, and brainpool",
        (2 << 24) + 84,
    )
}
/// The bits of a new RSA key, of which there are neither too few nor too many.
fn size(own: usize) -> usize {
    own.clamp(1024, 4096).next_multiple_of(32)
}

/// Where the private part of a new key comes from.
#[derive(Clone)]
pub enum Source {
    New(Make),
    /// The card makes it, in the place with this number.
    Card(Spot),
    /// A new key that goes into the card, of which a copy stays in a file.
    Copied(Make, Spot),
    /// It is there already, and this program has a key for it already or none.
    There(Box<PublicKey>),
}
/// A subkey with what it is for.
pub type Sub = (Source, u8);
/// What a new key is to be.
pub struct Plan {
    pub make: Source,
    pub usage: u8,
    pub subs: Vec<(Source, u8)>,
    created: u32,
    pub expires: Option<u32>,
    pub sub_expires: Option<u32>,
    pub name: Vec<u8>,
    pub likes: Likes,
    server: Option<String>,
    revoker: Option<(u8, Vec<u8>, bool)>,
    handle: String,
    /// The keygrip of a private key that is there already.
    grip: Option<String>,
    /// Somebody has read the passphrase already. An empty one is none.
    word: Option<Secret>,
}
/// A new key on one of the two usual curves.
fn on(name: &str) -> Make {
    let make = |own: &'static Curve| Make::Curve(own, own.does() == Doing::X25519);
    Curve::named(name).map_or(Make::Rsa(3072), make)
}
impl Plan {
    pub fn new(created: u32) -> Self {
        Self {
            make: Source::New(on("ed25519")),
            usage: SIGNS | CERTIFIES,
            subs: vec![(Source::New(on("cv25519")), ENCRYPTS)],
            created,
            expires: None,
            sub_expires: None,
            name: Vec::new(),
            likes: Likes::default(),
            server: None,
            revoker: None,
            handle: String::new(),
            grip: None,
            word: None,
        }
    }
}
pub fn time() -> u32 {
    u32::try_from(now()).unwrap_or(u32::MAX)
}
/// The kinds and uses that the words of a command name, the second one for a subkey.
fn algorithms(text: &str, uses: &str) -> Result<(Make, u8, Option<(Make, u8)>)> {
    let wanted = match uses {
        "" | "default" | "-" => None,
        own => Some(usage(own).ok_or_else(wrong_use)?),
    };
    if matches!(
        text,
        "" | "default" | "-" | "future-default" | "futuredefault"
    ) {
        let sub = wanted.is_none().then_some((on("cv25519"), ENCRYPTS));
        let own = wanted.unwrap_or(SIGNS) | CERTIFIES;
        return match own & !able(on("ed25519")) {
            0 => Ok((on("ed25519"), own, sub)),
            _ => Err(wrong_use()),
        };
    }
    let one = |text: &str, is_first: bool| -> Result<(Make, u8)> {
        let (name, own) = match text.split_once('/') {
            Some((name, own)) => (name, Some(usage(own).ok_or_else(wrong_use)?)),
            None => (text, wanted.filter(|_| is_first)),
        };
        let make = kind(name, own.or((!is_first).then_some(ENCRYPTS)))?;
        let own = match own {
            Some(own) if is_first => own | CERTIFIES,
            Some(own) => own,
            None if is_first => SIGNS | CERTIFIES,
            None => ENCRYPTS,
        };
        match own & !able(make) {
            0 => Ok((make, own)),
            _ => Err(wrong_use()),
        }
    };
    let (first, second) = match text.split_once('+') {
        Some((first, second)) => (first, Some(second)),
        None => (text, None),
    };
    let (make, own) = one(first, true)?;
    let sub = second.map(|text| one(text, false)).transpose()?;
    Ok((make, own, sub))
}
/// A key on a curve that signs or encrypts, as it is used.
pub fn used(key: PublicKey, usage: u8) -> Result<PublicKey> {
    if key.algorithm != algorithm::ECDSA || usage & ENCRYPTS == 0 {
        return Ok(key);
    }
    if usage & !ENCRYPTS != 0 {
        return Err(wrong_use());
    }
    let own = store::public(&key).map(|own| Item::List(vec![atom("public-key"), Item::List(own)]));
    let own = own.and_then(|own| store::dated(&own, key.created, true));
    own.ok_or_else(wrong_use)
}
/// The kind and the use of a subkey.
pub fn subkey(text: &str, uses: &str) -> Result<(Make, u8)> {
    let wanted = match uses {
        "" | "default" | "-" => None,
        own => Some(usage(own).ok_or_else(wrong_use)?),
    };
    let text = match text {
        "" | "default" | "-" | "future-default" | "futuredefault" => match wanted {
            Some(own) if own & ENCRYPTS == 0 => "ed25519",
            _ => "cv25519",
        },
        own => own,
    };
    let make = kind(text, wanted.or(Some(ENCRYPTS)))?;
    let usual = if able(make) & ENCRYPTS != 0 {
        ENCRYPTS
    } else {
        SIGNS
    };
    let own = wanted.unwrap_or(usual);
    match own & !able(make) & !CERTIFIES {
        0 => Ok((make, own)),
        _ => Err(wrong_use()),
    }
}

impl Gpg {
    /// Put a new private key into its file.
    pub fn keep(&self, own: &Private, word: &[u8]) -> Result<()> {
        let raw = store::guarded(own, word)?;
        match self.store.put(&own.key, &raw, Over::Nothing)? {
            true => Ok(()),
            false => Err(Failure::new("File exists", 33_587_235)),
        }
    }
    pub fn made(&mut self, plan: Plan) -> Result<Keyblock> {
        let mut keys = Vec::new();
        let done = self.built(plan, &mut keys);
        if done.is_err() {
            for own in &keys {
                let _ = self.store.remove(own);
            }
        }
        done
    }
    /// The same, with a list of the private keys that have a file by now.
    fn built(&mut self, mut plan: Plan, keys: &mut Vec<PublicKey>) -> Result<Keyblock> {
        if let Some(grip) = plan.grip.take() {
            plan.make = self.named_key(&plan, &grip)?;
        }
        let Some(at) = self.takes else {
            self.con
                .error("no writable public keyring found: Not found");
            return Err(Failure::new("Not found", 27));
        };
        let name = shown(&plan.name);
        // The agent makes the key itself, and has the passphrase for the next signatures.
        let mut maker = None;
        let mut word = plan.word;
        let mut all = std::iter::once(&plan.make).chain(plan.subs.iter().map(|own| &own.0));
        if all.all(|own| matches!(own, Source::Card(_) | Source::There(_))) {
            word = Some(Secret(Vec::new()));
        } else if word.is_none() && !self.set.dry_run && self.asks_agent() {
            maker = Some(self.key_maker(format!("Passphrase for the key \"{name}\"")));
        } else if word.is_none() {
            word = Some(self.word_for(&format!("the key \"{name}\""))?);
        }
        let mut privates = Vec::new();
        let mut make = |from: &Source, usage: u8, main: Option<&PublicKey>| {
            let make = match from {
                Source::New(own) => *own,
                Source::Copied(own, spot) => {
                    let Some(maker) = &mut maker else {
                        return Err(crate::unlock::no_private());
                    };
                    let own = maker.make(*own, plan.created, &name, main)?;
                    return Ok(self.into_card(own, spot, &name)? as Rc<dyn Holder>);
                }
                Source::Card(spot) => {
                    let encrypts = usage & ENCRYPTS != 0;
                    let key = self.key_of_card(spot, plan.created, encrypts)?;
                    let about = About::new("unlock", &name, &key, main.unwrap_or(&key));
                    return Ok(Rc::new(Held::new(&self.link, &key, about)?) as _);
                }
                Source::There(key) if !self.link.is_there(true) => {
                    let block = Keyblock::new((**key).clone());
                    return Ok(Rc::from(self.private(&block, key)?));
                }
                Source::There(key) => {
                    let about = About::new("unlock", &name, key, main.unwrap_or(key));
                    return Ok(Rc::new(Held::new(&self.link, key, about)?) as _);
                }
            };
            Ok(match &mut maker {
                Some(own) => {
                    let own = own.make(make, plan.created, &name, main)?;
                    keys.push(own.key().clone());
                    Rc::new(own)
                }
                None => {
                    let own = Rc::new(make.key(plan.created)?);
                    privates.push(own.clone());
                    own
                }
            })
        };
        let primary: Rc<dyn Holder> = make(&plan.make, plan.usage, None)?;
        let by = Owner {
            own: &*primary,
            hash: self.set.cert_hash,
        };
        let mut block = Keyblock::new(primary.key().clone());
        if let Some((algorithm, print, secret)) = &plan.revoker {
            let own = certify::revoker(&by, plan.created, print, *algorithm, *secret)?;
            block.direct.push(own);
        }
        let mut user = User {
            is_name: true,
            name: plan.name,
            sigs: Vec::new(),
        };
        let facts = Facts {
            usage: plan.usage,
            expires: plan.expires,
            likes: &plan.likes,
            server: plan.server.as_deref().or(self.set.server.as_deref()),
        };
        let sig = certify::name(&block, &by, &user, plan.created, &facts)?;
        user.sigs.push(sig);
        block.users.push(user);
        for (from, usage) in plan.subs {
            let own = make(&from, usage, Some(primary.key()))?;
            let sig = certify::subkey(&block, &by, &*own, plan.created, usage, plan.sub_expires)?;
            block.subkeys.push(Subkey {
                key: own.key().clone(),
                sigs: vec![sig],
            });
        }
        if self.set.dry_run {
            return Ok(block);
        }
        // The private parts first: without them, the public one is worth nothing.
        for own in &privates {
            self.keep(own, word.as_ref().map_or(&[], |own| own))?;
            keys.push(own.key.clone());
        }
        let ring = &mut self.rings.0[at];
        ring.lock()?;
        // A key that is in a card can be in the ring already. Then it gets another name.
        let print = &block.primary.fingerprint;
        let is_same = |own: &Entry| matches!(own, Entry::Key(own) if own.block.primary.fingerprint == *print);
        let same = ring.entries.iter().position(is_same);
        if let Some(Entry::Key(own)) = same.map(|own| &ring.entries[own]) {
            let mut whole = own.block.clone();
            merged(&mut whole, block);
            block = whole;
        }
        let new = Stored::new(block.clone(), ring.kind);
        let new = Entry::Key(new.inspect_err(|_| ring.unlock())?);
        match same {
            Some(own) => ring.entries[own] = new,
            None => ring.entries.push(new),
        }
        ring.save()?;
        // The questions may have taken some time.
        self.rules.now = now();
        // From here on the key is there, whatever else may fail.
        keys.clear();
        self.trust_owner(&block.primary.fingerprint, bu_pgp::trust::level::ULTIMATE)?;
        let _ = self.folder_for_ways();
        self.checker().look(&block, 0);
        if let Err(e) = self.way_out(&by, &block) {
            self.con.error(format_args!(
                "the revocation certificate could not be stored: {}",
                e.text
            ));
        }
        Ok(block)
    }
    fn folder_for_ways(&self) -> Result<PathBuf> {
        let folder = self.set.home.join("openpgp-revocs.d");
        if !folder.exists() {
            std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
            let name = shown(folder.as_os_str().as_encoded_bytes());
            self.con.info(format_args!("directory '{name}' created"));
        }
        Ok(folder)
    }
    /// The certificate that takes a new key back, for whoever loses the key.
    fn way_out(&self, by: &Owner<'_>, block: &Keyblock) -> Result<()> {
        let folder = self.folder_for_ways()?;
        let sig = certify::end(&block.primary, by, 0, b"")?;
        let mut text = Vec::from(FRONT);
        text.extend(format!("  {}\n", block.primary.hex()).bytes());
        for own in &block.users {
            text.extend(format!("  {}\n", shown(&own.told())).bytes());
        }
        text.extend(BEHIND.bytes());
        text.extend(self.revocation_text(&sig.body));
        let path = folder.join(format!("{}.rev", block.primary.hex()));
        private_file(&path, &text)?;
        let name = shown(path.as_os_str().as_encoded_bytes());
        self.con
            .info(format_args!("revocation certificate stored as '{name}'"));
        Ok(())
    }
    /// A revocation in armor, which is always in armor.
    pub fn revocation_text(&self, body: &[u8]) -> Vec<u8> {
        let mut raw = Vec::new();
        written(tag::SIGNATURE, body, &mut raw);
        self.armored_key(&raw, "Comment: This is a revocation certificate")
    }
    /// Packets in the armor of a public key, with a line about them.
    pub fn armored_key(&self, raw: &[u8], note: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut headers = vec![note.to_owned()];
        headers.extend(self.headers());
        let mut own = Writer::new("PUBLIC KEY BLOCK", &headers, &mut out);
        own.add(raw, &mut out);
        own.finish(&mut out);
        out
    }
    pub fn created(&self, block: &Keyblock, handle: &str) {
        let kind = if block.subkeys.is_empty() { 'P' } else { 'B' };
        let line = format!("KEY_CREATED {kind} {} {handle}", block.primary.hex());
        self.con.status(line.trim_end());
    }
    /// The new key for whoever is at the terminal.
    pub fn presented(&self, block: &Keyblock) {
        if self.con.batch.get() || self.con.quiet.get() {
            return;
        }
        self.con
            .out("The key is made, and it is signed by itself.\n\n");
        self.show_file(block, false);
        self.con.flush();
    }

    pub fn quick_generate(&mut self, operands: &[OsString]) -> Result<()> {
        const FORM: &str = "--quick-generate-key USER-ID [ALGO [USAGE [EXPIRE]]]";
        if operands.is_empty() || operands.len() > 4 {
            return Err(self.usage(FORM));
        }
        let fails = |own: &Self, e: Failure| {
            own.con
                .error(format_args!("Key generation failed: {}", e.text));
            Failure::new("", e.code)
        };
        let word = |at: usize| {
            let own = operands.get(at).map(|own| own.to_string_lossy());
            own.map(|own| own.into_owned())
        };
        let name = operands[0].as_encoded_bytes().trim_ascii();
        if name.is_empty() || name.iter().any(|b| b.is_ascii_control()) {
            let e = Failure::new("Invalid user ID", 37);
            return Err(fails(self, e));
        }
        if self.rings.find(&Who::Name(name.to_vec())).is_some() {
            let own = shown(name);
            let text = format!("A key for \"{own}\" already exists");
            if self.set.yes {
                self.con.log(text);
                self.con.log("creating anyway");
            } else if self.con.batch.get() {
                self.con.error(text);
                self.con.status("ERROR genkey 33554736");
                return Ok(());
            } else {
                self.con.log(text);
                if !self.agrees("quick_keygen.force", "Create another one?")? {
                    return Ok(());
                }
            }
        }
        let mut plan = Plan::new(time());
        plan.name = name.to_vec();
        let algorithm = word(1).filter(|own| !matches!(&own[..], "" | "-" | "default"));
        let algorithm = algorithm.or(self.set.new_algorithm.clone());
        let algorithm = algorithm.unwrap_or_default();
        let uses = word(2).unwrap_or_default().to_ascii_lowercase();
        if algorithm.eq_ignore_ascii_case("card") {
            // The keys that the card has already, in their usual places.
            let first = self.from_card("sign");
            let (make, usage) = first.map_err(|e| fails(self, e))?;
            (plan.make, plan.usage) = (make, usage | CERTIFIES);
            plan.subs = Vec::from_iter(self.from_card("encr").ok());
        } else {
            let own = algorithms(&algorithm, &uses);
            let (make, usage, sub) = own.map_err(|e| fails(self, e))?;
            (plan.make, plan.usage) = (Source::New(make), usage);
            plan.subs = Vec::from_iter(sub.map(|own| (Source::New(own.0), own.1)));
        }
        plan.expires = match word(3) {
            None => Some(USUAL),
            Some(own) => end(&own, plan.created).map_err(|e| fails(self, e))?,
        };
        plan.likes = self.likes()?;
        match self.made(plan) {
            Ok(block) => {
                self.presented(&block);
                self.created(&block, "");
                Ok(())
            }
            Err(e) if e.code == STOPPED => Err(e),
            Err(e) => {
                self.con
                    .error(format_args!("key generation failed: {}", e.text));
                self.con.status(format!("ERROR key_generate {}", e.code));
                self.con.status("KEY_NOT_CREATED ");
                Ok(())
            }
        }
    }
    pub fn likes(&self) -> Result<Likes> {
        match &self.set.likes {
            Some(own) => {
                Likes::read(own).ok_or_else(|| stop(&self.con, "invalid default preferences"))
            }
            None => Ok(Likes::default()),
        }
    }

    /// --generate-key and --full-generate-key: from a file in a batch, and with questions.
    pub fn generate(&mut self, operands: &[OsString]) -> Result<()> {
        if self.con.batch.get() {
            let hyphen = OsString::from("-");
            return self.from_file(operands.first().unwrap_or(&hyphen));
        }
        let full = self.set.command == "full-generate-key";
        let Some(plan) = self.asked(full)? else {
            self.con.log("Key generation canceled.");
            return Ok(());
        };
        let handle = plan.handle.clone();
        match self.made(plan) {
            Ok(block) => {
                self.presented(&block);
                self.created(&block, &handle);
                Ok(())
            }
            Err(e) if e.code == STOPPED => Err(e),
            Err(e) => {
                self.not_created(&e, "");
                Ok(())
            }
        }
    }
    fn not_created(&self, why: &Failure, handle: &str) {
        self.con
            .error(format_args!("key generation failed: {}", why.text));
        self.con.status(format!("ERROR key_generate {}", why.code));
        self.con.status(format!("KEY_NOT_CREATED {handle}"));
    }
    /// The answer to a question as a text. None where there is no more input.
    pub fn line(&self, word: &str, text: &str) -> Result<Option<String>> {
        let own = self.ask("GET_LINE", word, text)?;
        Ok(own.map(|own| own.to_string_lossy().trim().to_owned()))
    }
    fn asked(&mut self, full: bool) -> Result<Option<Plan>> {
        let mut plan = Plan::new(time());
        plan.likes = self.likes()?;
        plan.expires = Some(USUAL);
        if full {
            let Some((make, usage, sub)) = self.ask_kind(false)? else {
                return Ok(None);
            };
            (plan.make, plan.usage) = (make, usage | CERTIFIES);
            plan.subs = Vec::from_iter(sub);
            let Some(end) = self.ask_end(plan.created)? else {
                return Ok(None);
            };
            plan.expires = end;
        } else {
            self.person("There are more questions in \"gpg --full-generate-key\".");
        }
        plan.sub_expires = plan.expires;
        let Some(name) = self.ask_name(full)? else {
            return Ok(None);
        };
        plan.name = name;
        Ok(Some(plan))
    }
    /// What kind of key somebody wants, what it is for, and the subkey that goes with it.
    pub fn ask_kind(&mut self, is_sub: bool) -> Result<Option<(Source, u8, Option<Sub>)>> {
        self.person(match is_sub {
            true => SUBKINDS,
            false => KINDS,
        });
        loop {
            let Some(own) = self.line("keygen.algo", "Your choice? ")? else {
                return Ok(None);
            };
            let own = match &own[..] {
                "" if is_sub => "12",
                "" => "9",
                own => own,
            };
            let both = SIGNS | AUTHENTICATES;
            // The number of the kind, whether it is RSA, what it is for, and whether more is asked.
            let (is_rsa, usage, asks) = match (own, is_sub) {
                ("1", false) | ("4", _) => (true, SIGNS, false),
                ("9", false) | ("10", _) => (false, SIGNS, false),
                ("6", true) => (true, ENCRYPTS, false),
                ("12", true) => (false, ENCRYPTS, false),
                ("8", _) => (true, both | ENCRYPTS, true),
                ("11", _) => (false, both, true),
                ("13", _) => match self.ask_grip()? {
                    None => return Ok(None),
                    Some(key) => {
                        let mut can = algorithm::usage(key.algorithm);
                        if key.algorithm == algorithm::ECDSA {
                            can |= ENCRYPTS;
                        }
                        return self.kind_of(key, can, is_sub);
                    }
                },
                ("14", _) => match self.ask_card_key()? {
                    None => return Ok(None),
                    Some((key, can)) => return self.kind_of(key, can, is_sub),
                },
                ("q" | "Q", _) => return Ok(None),
                _ => {
                    self.person("There is no such choice.");
                    continue;
                }
            };
            let usage = match asks {
                false => usage,
                true => {
                    let front = if is_sub { 0 } else { CERTIFIES };
                    let first = SIGNS | if is_rsa { ENCRYPTS } else { 0 };
                    match self.ask_uses(first | front, usage | front)? {
                        Some(own) => own,
                        None => return Ok(None),
                    }
                }
            };
            let make = |usage: u8| -> Result<Option<(Make, Make)>> {
                if is_rsa {
                    let own = self.ask_bits(3072)?.map(Make::Rsa);
                    return Ok(own.map(|own| (own, own)));
                }
                let Some(name) = self.ask_curve()? else {
                    return Ok(None);
                };
                // Its two forms: one signs, and the other encrypts.
                let own = |usage| match (name, usage & ENCRYPTS) {
                    ("curve25519", 0) => kind("ed25519", Some(usage)),
                    _ => kind(name, Some(usage)),
                };
                Ok(Some((own(usage)?, own(ENCRYPTS)?)))
            };
            let Some((first, second)) = make(usage)? else {
                return Ok(None);
            };
            let has_sub = matches!(own, "1" | "9");
            let sub = has_sub.then_some((Source::New(second), ENCRYPTS));
            return Ok(Some((Source::New(first), usage, sub)));
        }
    }
    /// The same for a key that is there, whose user says what it is for.
    fn kind_of(
        &self,
        key: PublicKey,
        can: u8,
        is_sub: bool,
    ) -> Result<Option<(Source, u8, Option<Sub>)>> {
        let can = match is_sub {
            true => can & !CERTIFIES,
            false => can & !ENCRYPTS,
        };
        if can & (SIGNS | ENCRYPTS | AUTHENTICATES) == 0 {
            return Err(wrong_use());
        }
        let first = match can & SIGNS {
            0 => can,
            _ => can & !AUTHENTICATES & !(if is_sub { ENCRYPTS } else { 0 }),
        };
        let Some(own) = self.ask_uses(first, can)? else {
            return Ok(None);
        };
        Ok(Some((Source::There(Box::new(used(key, own)?)), own, None)))
    }
    /// A private key that has no public one in a keyring yet, by its keygrip.
    fn ask_grip(&self) -> Result<Option<PublicKey>> {
        loop {
            let Some(own) = self.line("keygen.keygrip", "The keygrip of the key: ")? else {
                return Ok(None);
            };
            if own.is_empty() {
                return Ok(None);
            }
            match unhex(own.as_bytes()).filter(|own| own.len() == 20) {
                Some(grip) => match self.by_grip(&grip, time()) {
                    Ok(own) => return Ok(Some(own)),
                    Err(e) => self.person(format_args!("There is no such key: {}", e.text)),
                },
                None => self.person("A keygrip has 40 digits."),
            }
        }
    }
    /// The key that a file names by its keygrip, if it is of the kind that the file wants.
    fn named_key(&self, plan: &Plan, grip: &str) -> Result<Source> {
        let grip = unhex(grip.as_bytes()).filter(|own| own.len() == 20);
        let grip = grip.ok_or_else(|| Failure::new("IPC parameter error", 67_109_144))?;
        let key = self.by_grip(&grip, plan.created).map_err(|e| match e.code {
            17 => Failure::new("No such file or directory", 67_141_713),
            _ => e,
        })?;
        let is_rsa = key.algorithm == algorithm::RSA;
        let fits = match &plan.make {
            Source::New(Make::Rsa(_)) => is_rsa,
            _ => !is_rsa,
        };
        if !fits {
            return Err(Failure::new("Missing item in object", 33_554_500));
        }
        // It gets a time of its own, and with this another fingerprint.
        let own = store::public(&key).map(Item::List);
        let own = own.map(|own| Item::List(vec![atom("public-key"), own]));
        let encrypts = plan.usage & ENCRYPTS != 0 && !is_rsa;
        let own = own.and_then(|own| store::dated(&own, plan.created, encrypts));
        Ok(Source::There(Box::new(own.ok_or_else(wrong_use)?)))
    }
    /// A key by its keygrip, as if it was made at this time.
    fn by_grip(&self, grip: &[u8], created: u32) -> Result<PublicKey> {
        let found = self.rings.keys().flat_map(Keyblock::keys);
        let mut found = found.filter(|own| own.keygrip().as_deref() == Some(grip));
        if let Some(own) = found.next() {
            return Ok(own.clone());
        }
        let none = crate::unlock::no_private;
        if !self.link.is_there(true) {
            return Err(none());
        }
        let own = self.link.ask(format!("READKEY {}", bu_pgp::say::hex(grip)))?;
        let own = Item::read(&own.data).and_then(|own| store::dated(&own, created, false));
        own.ok_or_else(none)
    }
    /// The size that a key gets whose user asked for this one, who hears about it.
    pub fn rounded(&self, own: usize) -> usize {
        let taken = size(own);
        if taken != own {
            self.person(format_args!("A key of {own} bits is rounded up to {taken} bits."));
        }
        taken
    }
    fn ask_bits(&self, usual: usize) -> Result<Option<usize>> {
        let text = format!("How many bits is the key to have, from 1024 to 4096? ({usual}) ");
        loop {
            let Some(own) = self.line("keygen.size", &text)? else {
                return Ok(None);
            };
            match own.parse::<usize>() {
                _ if own.is_empty() => return Ok(Some(usual)),
                Ok(own @ 1024..=4096) => return Ok(Some(self.rounded(own))),
                _ => self.person("RSA keys have 1024 to 4096 bits here."),
            }
        }
    }
    pub fn ask_curve(&self) -> Result<Option<&'static str>> {
        self.person(CURVES);
        loop {
            let Some(own) = self.line("keygen.curve", "Your choice? ")? else {
                return Ok(None);
            };
            return Ok(Some(match &own[..] {
                "" | "1" => "curve25519",
                "3" => "nistp256",
                "4" => "nistp384",
                "5" => "nistp521",
                "6" => "brainpoolP256r1",
                "7" => "brainpoolP384r1",
                "8" => "brainpoolP512r1",
                "q" | "Q" => return Ok(None),
                _ => {
                    self.person("There is no such choice.");
                    continue;
                }
            }));
        }
    }
    /// What a key is for, of what it can do. Each letter turns one use on or off.
    pub fn ask_uses(&self, now: u8, can: u8) -> Result<Option<u8>> {
        let all = [(SIGNS, "S", "sign"), (ENCRYPTS, "E", "encrypt")];
        let all = all.into_iter().chain([(AUTHENTICATES, "A", "log in")]);
        let all: Vec<_> = all.filter(|own| can & own.0 != 0).collect();
        let mut now = now;
        loop {
            self.person("\nWhat is the key for?\n");
            if now & CERTIFIES != 0 {
                self.person("  *     sign other keys, which stays as it is");
            }
            for (one, letter, text) in &all {
                let mark = if now & one != 0 { '*' } else { ' ' };
                self.person(format_args!("  {mark}  {letter}  {text}"));
            }
            self.person("     Q  this is right\n");
            let Some(own) = self.line("keygen.flags", "Your choice? ")? else {
                return Ok(None);
            };
            // A script may say all of it at once.
            if let Some(own) = own.strip_prefix('=') {
                let wanted = |letter: &str| own.to_ascii_uppercase().contains(letter);
                let some = all.iter().filter(|own| wanted(own.1));
                now = some.fold(now & CERTIFIES, |all, own| all | own.0);
                continue;
            }
            match own.to_ascii_uppercase().as_str() {
                "" | "Q" if now != 0 => return Ok(Some(now)),
                "" | "Q" => self.person("A key has to be for something."),
                own => match all.iter().find(|one| one.1 == own) {
                    Some(one) => now ^= one.0,
                    None => self.person("There is no such choice."),
                },
            }
        }
    }
    /// How long a key is to live. The inner None is for a key without an end.
    pub fn ask_end(&self, created: u32) -> Result<Option<Option<u32>>> {
        self.person(ENDS);
        loop {
            let own = self.line("keygen.valid", "How long is the key to live? (0) ")?;
            let Some(own) = own else { return Ok(None) };
            let Ok(own) = end(&own, created) else {
                self.person("This is no time in the form above.");
                continue;
            };
            let told = match own {
                Some(own) => {
                    let own = u64::from(created) + u64::from(own);
                    format!("The key ends on {}.", day(own))
                }
                None => "The key has no end.".into(),
            };
            self.person(told);
            // A script has said it once, which is enough.
            let asks = self.set.commands.is_none();
            if asks && !self.agrees("keygen.valid.okay", "Is this right?")? {
                continue;
            }
            return Ok(Some(own));
        }
    }
    /// The name for a key.
    pub fn ask_name(&self, full: bool) -> Result<Option<Vec<u8>>> {
        self.person("\nWhose key is it? A name, a mail address, or both.\n");
        let bad = |own: &str| own.contains(['<', '>']) || own.chars().any(char::is_control);
        let name = loop {
            let Some(own) = self.line("keygen.name", "Name: ")? else {
                return Ok(None);
            };
            match own {
                own if bad(&own) => self.person("A name has neither < nor > in it."),
                own => break own,
            }
        };
        let mail = loop {
            let Some(own) = self.line("keygen.email", "Mail address: ")? else {
                return Ok(None);
            };
            if own.is_empty() && !name.is_empty() {
                break String::new();
            }
            if bu_pgp::signature::mailbox(own.as_bytes()).is_some() && !bad(&own) {
                break own;
            }
            self.person("This is not a mail address.");
        };
        let mut comment = String::new();
        while full {
            let Some(own) = self.line("keygen.comment", "Comment (none is best): ")? else {
                return Ok(None);
            };
            match own {
                own if bad(&own) || own.contains(['(', ')']) => {
                    self.person("A comment has none of < > ( ) in it.");
                }
                own => {
                    comment = own;
                    break;
                }
            }
        }
        let name = user_id(&name, &comment, &mail);
        self.person(format!("\nThe key will say: {}\n", shown(&name)));
        if self.set.commands.is_none() && !self.agrees("keygen.userid.cmd", "Is this right?")? {
            return Ok(None);
        }
        Ok(Some(name))
    }

    /// The keys that a file describes (the manual, "Unattended key generation").
    fn from_file(&mut self, name: &OsStr) -> Result<()> {
        let told = match name == "-" {
            true => "[stdin]".into(),
            false => shown(name.as_encoded_bytes()),
        };
        let mut raw = Secret(Vec::new());
        let read = files::input(name, self.set.special);
        let read = read.and_then(|mut from| Ok(from.read_to_end(&mut raw.0)?));
        if let Err(e) = read {
            self.con
                .error(format_args!("can't open '{told}': {}", e.text));
            return Ok(());
        }
        let mut block = Block::default();
        for (at, line) in raw.split(|b| *b == b'\n').enumerate() {
            let at = at + 1;
            let line = String::from_utf8_lossy(line.trim_ascii());
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(own) = line.strip_prefix('%') {
                let (word, rest) = own.split_once([' ', '\t']).unwrap_or((own, ""));
                match &word.to_ascii_lowercase()[..] {
                    "echo" => self.con.info(rest.trim()),
                    "dry-run" => block.dry = true,
                    "commit" => {
                        if !self.commit(&mut block, &told)? {
                            return Ok(());
                        }
                    }
                    "no-protection" => block.open = true,
                    "ask-passphrase" | "no-ask-passphrase" | "transient-key" | "pubring"
                    | "secring" => {}
                    own => {
                        let (own, rest) = (shown(own.as_bytes()), shown(rest.as_bytes()));
                        self.con
                            .log(format_args!("skipping control '%{own}' ({rest})"));
                    }
                }
                continue;
            }
            let bad = |own: &Self, why: &str| {
                own.con.error(format_args!("{told}:{at}: {why}"));
                Ok(())
            };
            let Some((name, value)) = line.split_once(':') else {
                return bad(self, "missing colon");
            };
            let name = name.trim().to_ascii_lowercase();
            let Some(name) = KEYWORDS.iter().find(|own| **own == name) else {
                return bad(self, "unknown keyword");
            };
            if value.trim().is_empty() && *name != "passphrase" {
                return bad(self, "missing argument");
            }
            if *name == "key-type" && !block.rows.is_empty() && !self.commit(&mut block, &told)? {
                return Ok(());
            }
            if block.rows.is_empty() && *name != "key-type" {
                return bad(self, "parameter block does not start with \"Key-Type\"");
            }
            if block.rows.iter().any(|own| own.0 == *name) {
                return bad(self, "duplicate keyword");
            }
            block.rows.push((name, Secret(value.trim().into()), at));
        }
        self.commit(&mut block, &told).map(drop)
    }
    /// Make the key of a block. False where the file has a mistake, which ends it.
    fn commit(&mut self, block: &mut Block, file: &str) -> Result<bool> {
        let own = std::mem::take(block);
        block.dry = own.dry;
        block.open = own.open;
        if own.rows.is_empty() {
            return Ok(true);
        }
        let handle = own.text("handle").unwrap_or_default();
        let plan = match own.plan(self) {
            Ok(plan) => plan,
            Err((at, why)) => {
                self.con.error(format_args!("{file}:{at}: {why}"));
                self.con.status(format!("KEY_NOT_CREATED {handle}"));
                return Ok(false);
            }
        };
        if own.dry || self.set.dry_run {
            self.con.log("dry-run mode - key generation skipped");
            return Ok(true);
        }
        match self.made(plan) {
            Ok(block) => self.created(&block, &handle),
            Err(e) if e.code == STOPPED => return Err(e),
            Err(e) => self.not_created(&e, &handle),
        }
        Ok(true)
    }
}
/// The words for a name, a comment, and an address in the usual form.
pub fn user_id(name: &str, comment: &str, mail: &str) -> Vec<u8> {
    let mut own = name.to_owned();
    if !comment.is_empty() {
        own.push_str(&format!(" ({comment})"));
    }
    if !mail.is_empty() {
        own = match own.is_empty() {
            true => mail.to_owned(),
            false => format!("{own} <{mail}>"),
        };
    }
    own.trim().into()
}

/// The words with a value that a file with keys to make may have.
const KEYWORDS: [&str; 19] = [
    "key-type",
    "key-length",
    "key-curve",
    "key-usage",
    "key-grip",
    "subkey-type",
    "subkey-length",
    "subkey-curve",
    "subkey-usage",
    "name-real",
    "name-comment",
    "name-email",
    "expire-date",
    "creation-date",
    "passphrase",
    "preferences",
    "revoker",
    "handle",
    "keyserver",
];
/// One key of such a file.
#[derive(Default)]
struct Block {
    rows: Vec<(&'static str, Secret, usize)>,
    dry: bool,
    open: bool,
}
impl Block {
    fn row(&self, name: &str) -> Option<&(&'static str, Secret, usize)> {
        self.rows.iter().find(|own| own.0 == name)
    }
    fn text(&self, name: &str) -> Option<String> {
        let own = &self.row(name)?.1;
        Some(String::from_utf8_lossy(own).into_owned())
    }
    fn line(&self, name: &str) -> usize {
        self.row(name).map_or(0, |own| own.2)
    }
    /// The kind of the key or of its subkey.
    fn make(&self, gpg: &Gpg, sub: bool) -> std::result::Result<Option<(Make, u8)>, (usize, String)> {
        let name = |own: &str| match sub {
            true => format!("sub{own}"),
            false => own.to_owned(),
        };
        let Some(kind_word) = self.text(&name("key-type")) else {
            return Ok(None);
        };
        let at = self.line(&name("key-type"));
        let wanted = match self.text(&name("key-usage")) {
            Some(own) => match usage(&own) {
                Some(own) => Some(own),
                None => return Err((self.line(&name("key-usage")), "invalid usage list".into())),
            },
            None => None,
        };
        let bits = match self.text(&name("key-length")) {
            Some(own) => match own.parse::<usize>() {
                Ok(own) => {
                    // A size that no key has here becomes the usual one, or the largest.
                    let taken = if own < 1024 { 3072 } else { size(own) };
                    match own {
                        _ if taken == own => {}
                        1024..=4096 => gpg
                            .con
                            .log(format_args!("keysize rounded up to {taken} bits")),
                        _ => gpg
                            .con
                            .log(format_args!("keysize invalid; using {taken} bits")),
                    }
                    taken
                }
                Err(_) => return Err((self.line(&name("key-length")), "invalid value".into())),
            },
            None => 3072,
        };
        let curve = self.text(&name("key-curve"));
        let usual = if sub { "cv25519" } else { "ed25519" };
        let uses = wanted.or(sub.then_some(ENCRYPTS));
        let on_curve = |usual: Option<&str>, uses: Option<u8>| {
            let at = self.line(&name("key-curve")).max(at);
            let own = curve
                .as_deref()
                .or(usual)
                // A key that is there already has its curve.
                .or(self.row("key-grip").filter(|_| !sub).map(|_| "nistp256"))
                .ok_or((at, "missing curve".to_owned()))?;
            kind(own, uses).map_err(|e| (at, e.text))
        };
        let refused = |own: &str| Err((at, format!("{own}: {}", not_made().text)));
        let kind_word = kind_word.to_ascii_lowercase();
        let is_usual = kind_word.ends_with("default");
        let make = match &kind_word[..] {
            "default" | "future-default" => on_curve(Some(usual), uses)?,
            "1" | "rsa" => Make::Rsa(bits),
            "18" | "ecdh" => on_curve(None, Some(ENCRYPTS))?,
            "19" | "ecdsa" => on_curve(None, Some(SIGNS))?,
            "22" | "eddsa" => on_curve(Some("ed25519"), Some(SIGNS))?,
            own @ ("16" | "17" | "dsa" | "elg" | "elg-e") => return refused(own),
            _ => return Err((at, "invalid algorithm".into())),
        };
        let own = match (wanted, sub) {
            (Some(own), true) => own,
            (Some(own), false) => own | CERTIFIES,
            (None, false) if is_usual => SIGNS | CERTIFIES,
            // Whoever names a kind and no use gets a key for all that it can do.
            (None, false) => able(make),
            (None, true) => able(make) & !CERTIFIES,
        };
        match own & !able(make) {
            0 => Ok(Some((make, own))),
            _ => Err((at, "the usage does not fit the algorithm".into())),
        }
    }
    fn plan(&self, gpg: &Gpg) -> std::result::Result<Plan, (usize, String)> {
        let mut plan = Plan::new(time());
        if let Some(own) = self.text("creation-date") {
            let at = self.line("creation-date");
            let time = match own.split_once('T') {
                Some((day, clock)) => seconds(day, clock),
                None => match own.strip_prefix("seconds=") {
                    Some(own) => own.parse().ok(),
                    None => seconds(&own.replace('-', ""), "120000"),
                },
            };
            let time = time.and_then(|own| u32::try_from(own).ok());
            plan.created = time.ok_or((at, "invalid creation date".to_owned()))?;
        }
        let first = self.make(gpg, false)?;
        let (make, own) = first.ok_or((0, "no Key-Type".to_owned()))?;
        (plan.make, plan.usage) = (Source::New(make), own);
        // A private key that is there already.
        plan.grip = self.text("key-grip");
        let sub = self.make(gpg, true)?;
        plan.subs = Vec::from_iter(sub.map(|own| (Source::New(own.0), own.1)));
        if let Some(own) = self.text("expire-date") {
            let own = end(&own, plan.created);
            plan.expires =
                own.map_err(|_| (self.line("expire-date"), "invalid expire date".into()))?;
            plan.sub_expires = plan.expires;
        }
        let part = |name: &str| self.text(name).unwrap_or_default();
        plan.name = user_id(
            &part("name-real"),
            &part("name-comment"),
            &part("name-email"),
        );
        if plan.name.is_empty() {
            return Err((self.line("key-type"), "no User-ID specified".into()));
        }
        plan.likes = match self.text("preferences") {
            Some(own) => {
                let at = self.line("preferences");
                Likes::read(&own).ok_or((at, "invalid preferences".to_owned()))?
            }
            None => gpg.likes().map_err(|e| (0, e.text))?,
        };
        plan.server = self.text("keyserver");
        if let Some(own) = self.text("revoker") {
            let at = self.line("revoker");
            let read = || {
                let (algorithm, rest) = own.split_once(':')?;
                let (print, word) = rest.split_once(' ').unwrap_or((rest, ""));
                let print = unhex(print.as_bytes()).filter(|own| matches!(own.len(), 20 | 32))?;
                let secret = word.trim().eq_ignore_ascii_case("sensitive");
                (secret || word.trim().is_empty()).then_some((
                    algorithm.trim().parse::<u8>().ok()?,
                    print,
                    secret,
                ))
            };
            plan.revoker = Some(read().ok_or((at, "invalid revoker".to_owned()))?);
        }
        plan.handle = part("handle");
        plan.word = match self.row("passphrase") {
            _ if self.open => Some(Secret(Vec::new())),
            Some(own) => Some(Secret(own.1.to_vec())),
            None => None,
        };
        Ok(plan)
    }
}

const KINDS: &str = "\
What kind of key is it to be?

   1  RSA, to sign and to encrypt
   4  RSA, only to sign
   8  RSA, for what you say
   9  on an elliptic curve, to sign and to encrypt (the usual one)
  10  on an elliptic curve, only to sign
  11  on an elliptic curve, for what you say
  13  one that is here already
  14  one that is in a card
   q  none
";
const SUBKINDS: &str = "\
What kind of subkey is it to be?

   4  RSA, to sign
   6  RSA, to encrypt
   8  RSA, for what you say
  10  on an elliptic curve, to sign
  11  on an elliptic curve, for what you say
  12  on an elliptic curve, to encrypt (the usual one)
  13  one that is here already
  14  one that is in a card
   q  none
";
const CURVES: &str = "\
On which curve?

   1  Curve 25519 (the usual one)
   3  NIST P-256
   4  NIST P-384
   5  NIST P-521
   6  Brainpool P-256
   7  Brainpool P-384
   8  Brainpool P-512
   q  none
";
const ENDS: &str = "\
A key can end by itself, and its owner can move the end later.

   0     it has no end
   5     it ends after 5 days
   5w    after 5 weeks, 5m after 5 months, and 5y after 5 years
   2030-12-31
         on this day
";
const FRONT: &str = "\
This file takes an OpenPGP key back. The key is

";
const BEHIND: &str = "
If you lose the private key, or somebody else gets it, tell everybody with this
certificate that the key is not to be used any more: import it, and send your
public key to others again. This cannot be undone. While you still have the
private key, \"gpg --generate-revocation\" makes a better one that says why.

So that nobody does this by mistake, the first line of the certificate has a
colon in front. Take it away before you import this file.

:";

#[test]
fn ends_are_counted_from_the_time_of_a_key() {
    let own = |text| end(text, 1_798_588_800).ok().flatten();
    assert_eq!(own("seconds=77"), Some(77));
    assert_eq!(
        (own("1"), own("2w"), own("1m")),
        (Some(86400), Some(1_209_600), Some(2_592_000))
    );
    assert_eq!(own("1y"), Some(31_536_000));
    assert_eq!(own("2026-12-31"), Some(86400 + 43200));
    assert_eq!(own("20261230T000001"), Some(1));
    assert_eq!(end("never", 5).unwrap(), None);
    for bad in [
        "x",
        "-1",
        "1q",
        "20271231",
        "2026-12-29",
        "2026-13-01",
        "seconds=0",
        "ä",
        "9999999999y",
    ] {
        assert!(end(bad, 1_798_588_800).is_err(), "{bad}");
    }
}
