//! A public key with everything that belongs to it, and what of that can be believed: who may
//! sign with it, until when, and in whose name (RFC 9580, 5.2.3 and 10.1).
use crate::{
    algorithm::{self, Hash},
    key::PublicKey,
    packet::{tag, written},
    say::{hex, Console, Failure},
    signature::{sub, Signature},
};

pub const CERTIFIES: u8 = 1;
pub const SIGNS: u8 = 2;
pub const ENCRYPTS: u8 = 4;
pub const AUTHENTICATES: u8 = 8;
pub const ALL: u8 = 15;
/// A key of somebody else that opens what is encrypted to this key as well.
pub const SHARES: u8 = 16;

#[derive(Clone, Debug)]
pub struct User {
    /// A name, or a picture and the like.
    pub is_name: bool,
    pub name: Vec<u8>,
    pub sigs: Vec<Signature>,
}
#[derive(Clone, Debug)]
pub struct Subkey {
    pub key: PublicKey,
    pub sigs: Vec<Signature>,
}
#[derive(Clone, Debug)]
pub struct Keyblock {
    pub primary: PublicKey,
    /// The signatures over the primary key alone.
    pub direct: Vec<Signature>,
    pub users: Vec<User>,
    pub subkeys: Vec<Subkey>,
}
impl User {
    /// Its packet, without the signatures.
    pub fn write(&self, out: &mut Vec<u8>) {
        let tag = match self.is_name {
            true => tag::USER_ID,
            false => tag::ATTRIBUTE,
        };
        written(tag, &self.name, out);
    }
    /// What a signature covers of it.
    pub fn hashed(&self, version: u8) -> Vec<u8> {
        if version < 4 {
            return self.name.clone();
        }
        let first = if self.is_name { 0xb4 } else { 0xd1 };
        let size = (self.name.len() as u32).to_be_bytes();
        [&[first][..], &size, &self.name].concat()
    }
    /// The name, or a text in its place.
    pub fn told(&self) -> Vec<u8> {
        if self.is_name {
            return self.name.clone();
        }
        match self.picture() {
            Some(size) => format!("[jpeg image of size {size}]").into(),
            None => format!("[unknown attribute of size {}]", self.name.len()).into(),
        }
    }
    /// The bytes of a picture (RFC 9580, 5.12.1).
    fn picture(&self) -> Option<usize> {
        let own = crate::signature::subs(&self.name).next()?;
        // The sixteen bytes in front of it say that it is a JPEG.
        let is_jpeg = own.kind == 1 && own.body.starts_with(&[0x10, 0, 1, 1]);
        is_jpeg.then(|| own.body.len().checked_sub(16)).flatten()
    }
}

/// How far a program goes.
#[derive(Clone, Debug)]
pub struct Rules {
    pub now: u64,
    /// A key whose owner has not signed for its names is taken as well.
    pub unsigned: bool,
    pub weak: Vec<Hash>,
    /// Others may vouch for a key with SHA-1.
    pub weak_vouchers: bool,
    /// Whether a subkey must have signed for its key too.
    pub crossed: bool,
    /// Whether the times of a key and its signature need not fit.
    pub any_time: bool,
    /// The notations that a signature may insist on.
    pub known: Vec<String>,
}
impl Rules {
    pub fn new(unsigned: bool) -> Self {
        Self {
            now: crate::say::now(),
            unsigned,
            weak: vec![Hash::MD5],
            weak_vouchers: false,
            crossed: true,
            any_time: false,
            known: Vec::new(),
        }
    }
}

/// What became of a signature.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Good,
    Bad,
    /// It cannot be told, and here is why.
    Unusable(Why),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    General,
    Hash,
    Algorithm,
    Class,
    Time,
    /// The key may not do that.
    Usage,
}
impl Why {
    pub fn failure(self) -> Failure {
        let (text, code) = match self {
            Self::General => ("General error", 1),
            Self::Hash => ("Invalid digest algorithm", 5),
            Self::Algorithm => ("Invalid public key algorithm", 4),
            Self::Class => ("Invalid signature class", 32),
            Self::Time => ("Time conflict", 39),
            Self::Usage => ("Wrong key usage", 125),
        };
        Failure::new(text, code)
    }
}
/// Tell that a hash counts for nothing.
pub fn reject(hash: Hash, con: &Console) {
    con.once(&format!(
        "Note: signatures using the {} algorithm are rejected",
        hash.name()
    ));
}
/// Whether the times of a key and its signature fit.
pub fn times_fit(key: &PublicKey, created: u32, rules: &Rules, con: &Console) -> bool {
    let told = |seconds: u64| match seconds {
        1 => "1 second".into(),
        own @ 0..=86399 => format!("{own} seconds"),
        own if own / 86400 == 1 => "1 day".into(),
        own => format!("{} days", own / 86400),
    };
    let made = u64::from(key.created);
    let mut fit = true;
    if key.created > created {
        let own = told(u64::from(key.created - created));
        con.log(format_args!(
            "public key {} is {own} newer than the signature",
            key.long_id()
        ));
        fit = rules.any_time;
    }
    if fit && made > rules.now {
        let own = told(made - rules.now);
        con.log(format_args!(
            "key {} was created {own} in the future (time warp or clock problem)",
            key.long_id()
        ));
        fit = rules.any_time;
    }
    fit
}
/// Whether a key made a signature over these parts.
pub fn check(
    key: &PublicKey,
    sig: &Signature,
    parts: &[&[u8]],
    rules: &Rules,
    con: &Console,
) -> Verdict {
    if rules.weak.contains(&sig.hash) {
        reject(sig.hash, con);
        return Verdict::Unusable(Why::Hash);
    }
    let Some(mut digest) = sig.hash.start() else {
        return Verdict::Unusable(Why::Hash);
    };
    if !times_fit(key, sig.created, rules, con) {
        return Verdict::Unusable(Why::Time);
    }
    for part in parts {
        digest.update(part);
    }
    sig.finish(&mut *digest, &[]);
    concluded(key, sig, &digest.finish(), rules, con)
}
/// The same with the digest at hand.
pub fn concluded(
    key: &PublicKey,
    sig: &Signature,
    digest: &[u8],
    rules: &Rules,
    con: &Console,
) -> Verdict {
    if key.algorithm != sig.algorithm {
        return Verdict::Bad;
    }
    match algorithm::holds(key.algorithm, &key.numbers, sig.hash, digest, &sig.numbers) {
        Ok(true) if sig.has_unknown(&rules.known) => {
            con.log(format_args!(
                "assuming bad signature from key {} due to an unknown critical bit",
                sig.long_id()
            ));
            Verdict::Bad
        }
        Ok(true) => Verdict::Good,
        Ok(false) => Verdict::Bad,
        Err(_) => Verdict::Unusable(Why::General),
    }
}

/// Why an owner took a key or a name back.
#[derive(Clone, Debug, PartialEq)]
pub struct Revocation {
    pub created: u32,
    /// The number of the reason, and a text.
    pub reason: Option<(u8, Vec<u8>)>,
    /// Whether another key did it, which may do so.
    pub by_other: bool,
}
impl Revocation {
    fn of(sig: &Signature, by_other: bool) -> Self {
        let own = sig.sub(sub::REASON);
        let reason = own.and_then(|own| own.split_first());
        Self {
            created: sig.created,
            reason: reason.map(|(code, text)| (*code, text.to_vec())),
            by_other,
        }
    }
}
pub fn reason(code: u8) -> String {
    match code {
        0 => "No reason specified".into(),
        1 => "Key is superseded".into(),
        2 => "Key has been compromised".into(),
        3 => "Key is no longer used".into(),
        32 => "User ID is no longer valid".into(),
        own => format!("Unknown reason {own:02x}"),
    }
}
/// Whether a subkey that signs has signed for its key as well.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cross {
    Missing,
    Bad,
    Good,
}
/// What counts of a name.
#[derive(Clone, Debug, Default)]
pub struct UserState {
    /// The signature of the owner that counts, by its place.
    pub own: Option<usize>,
    pub revoked: Option<Revocation>,
    pub expired: bool,
    pub expires: Option<u64>,
    pub created: u32,
}
impl UserState {
    pub fn is_valid(&self) -> bool {
        self.own.is_some() && self.revoked.is_none() && !self.expired
    }
}
/// What counts of the primary key or a subkey.
#[derive(Clone, Debug)]
pub struct KeyState {
    /// Whether the owner signed for it.
    pub valid: bool,
    pub revoked: Option<Revocation>,
    pub expires: Option<u64>,
    pub usage: u8,
    pub cross: Cross,
    /// The binding signature, by its place.
    pub own: Option<usize>,
    /// How many signatures of the primary key over it hold.
    pub signed: usize,
}
impl KeyState {
    pub fn is_expired(&self, now: u64) -> bool {
        self.expires.is_some_and(|own| own <= now)
    }
}
#[derive(Clone, Debug)]
pub struct State {
    pub primary: KeyState,
    pub users: Vec<UserState>,
    pub subkeys: Vec<KeyState>,
    /// The name that comes first.
    pub main: Option<usize>,
    /// Who else may revoke the key: its fingerprint, and whether this is a secret.
    pub revokers: Vec<(Vec<u8>, bool)>,
    /// One of them seems to have done so, but its key is not there.
    pub maybe_revoked: bool,
}
/// The usage that a signature allows. None without a word about it.
fn flags(sig: &Signature) -> Option<u8> {
    let own = sig.sub(sub::FLAGS)?;
    let first = own.first().copied().unwrap_or(0);
    let bit = |mask, own| if first & mask != 0 { own } else { 0 };
    let second = own.get(1).copied().unwrap_or(0);
    let shares = if second & 4 != 0 { SHARES } else { 0 };
    let all = bit(1, CERTIFIES) | bit(2, SIGNS) | bit(12, ENCRYPTS) | bit(32, AUTHENTICATES);
    Some(all | shares)
}
/// What a key of this algorithm can be for.
fn able(algorithm: u8) -> u8 {
    match algorithm::usage(algorithm) {
        own if own & ENCRYPTS != 0 => own | SHARES,
        own => own,
    }
}

/// Something that finds the key of a fingerprint.
pub type Finder<'a> = &'a dyn Fn(&[u8]) -> Option<PublicKey>;

impl State {
    /// Tell a script which key was looked at.
    pub fn tell(&self, block: &Keyblock, rules: &Rules, answer: u8, con: &Console) {
        // Told for each signature of an expired key that had to be checked for this: those of the
        // primary key over its subkeys, and those of the subkeys that sign over the primary key.
        let expired = |own: &KeyState| own.expires.filter(|own| *own <= rules.now);
        for own in &self.subkeys {
            let first = expired(&self.primary).into_iter();
            let first = first.flat_map(|at| std::iter::repeat_n(at, own.signed));
            let second = expired(own).filter(|_| !matches!(own.cross, Cross::Missing));
            for at in first.chain(second) {
                con.status(format!("KEYEXPIRED {at}"));
            }
        }
        let own = block.primary.hex();
        con.status(format!("KEY_CONSIDERED {own} {answer}"));
    }
}
impl Keyblock {
    /// A key from its packets. What belongs to no key is left out.
    pub fn new(primary: PublicKey) -> Self {
        Self {
            primary,
            direct: Vec::new(),
            users: Vec::new(),
            subkeys: Vec::new(),
        }
    }
    /// The signatures of a part.
    pub fn sigs(&mut self, part: Part) -> &mut Vec<Signature> {
        match part {
            Part::Primary => &mut self.direct,
            Part::User(at) => &mut self.users[at].sigs,
            Part::Subkey(at) => &mut self.subkeys[at].sigs,
        }
    }
    pub fn keys(&self) -> impl Iterator<Item = &PublicKey> {
        std::iter::once(&self.primary).chain(self.subkeys.iter().map(|own| &own.key))
    }
    pub fn all_sigs(&self) -> impl Iterator<Item = &Signature> {
        let users = self.users.iter().flat_map(|own| &own.sigs);
        let subkeys = self.subkeys.iter().flat_map(|own| &own.sigs);
        self.direct.iter().chain(users).chain(subkeys)
    }
    pub fn is_own(&self, sig: &Signature) -> bool {
        match sig.issuer() {
            Some(own) => own == self.primary.fingerprint,
            None => sig.issuer_id() == self.primary.id(),
        }
    }
    fn over_primary(
        &self,
        sig: &Signature,
        by: &PublicKey,
        rules: &Rules,
        con: &Console,
    ) -> Verdict {
        check(by, sig, &[&self.primary.hashed()], rules, con)
    }
    /// Whether a signature over a name holds for the key of whoever made it.
    pub fn over_user(
        &self,
        user: &User,
        sig: &Signature,
        by: &PublicKey,
        rules: &Rules,
        con: &Console,
    ) -> Verdict {
        let name = user.hashed(sig.version);
        check(by, sig, &[&self.primary.hashed(), &name], rules, con)
    }
    pub fn over_subkey(
        &self,
        key: &PublicKey,
        sig: &Signature,
        by: &PublicKey,
        rules: &Rules,
        con: &Console,
    ) -> Verdict {
        check(
            by,
            sig,
            &[&self.primary.hashed(), &key.hashed()],
            rules,
            con,
        )
    }
    /// Whether any signature of the owner holds, by the part that it is about.
    pub fn over(
        &self,
        part: Part,
        sig: &Signature,
        by: &PublicKey,
        rules: &Rules,
        con: &Console,
    ) -> Verdict {
        match (part, sig.class) {
            (Part::Primary, 0x1f | 0x20) => self.over_primary(sig, by, rules, con),
            (Part::User(at), 0x10..=0x13 | 0x30) => {
                self.over_user(&self.users[at], sig, by, rules, con)
            }
            (Part::Subkey(at), 0x18 | 0x28) => {
                self.over_subkey(&self.subkeys[at].key, sig, by, rules, con)
            }
            _ => Verdict::Unusable(Why::Class),
        }
    }
    /// What can be believed of all this.
    pub fn state(&self, rules: &Rules, find: Finder<'_>, con: &Console) -> State {
        let primary = &self.primary;
        let mut revokers: Vec<(Vec<u8>, bool)> = Vec::new();
        let mut main_sig: Option<&Signature> = None;
        let mut revoked = None;
        for sig in self.direct.iter().filter(|own| self.is_own(own)) {
            if !matches!(sig.class, 0x1f | 0x20)
                || self.over_primary(sig, primary, rules, con) != Verdict::Good
            {
                continue;
            }
            if sig.class == 0x20 {
                revoked = Some(Revocation::of(sig, false));
                continue;
            }
            // Whoever may revoke may do so for ever, so an old signature counts as well.
            for own in sig.subs().filter(|own| own.kind == sub::REVOKER) {
                if let [class, _, own @ ..] = own.body {
                    if class & 0x80 != 0
                        && own.len() >= 20
                        && !revokers.iter().any(|one| one.0 == own)
                    {
                        revokers.push((own.to_vec(), class & 0x40 != 0));
                    }
                }
            }
            if !sig.is_expired(rules.now) && main_sig.is_none_or(|own| own.created <= sig.created) {
                main_sig = Some(sig);
            }
        }
        let mut maybe_revoked = false;
        let others = self
            .direct
            .iter()
            .filter(|own| own.class == 0x20 && !self.is_own(own));
        for sig in others {
            if revoked.is_some() {
                break;
            }
            let by = revokers.iter().find(|(own, _)| match sig.issuer() {
                Some(issuer) => issuer == own,
                None => own.ends_with(&sig.issuer_id()),
            });
            let Some((by, _)) = by else { continue };
            match find(by) {
                Some(by) => {
                    if self.over_primary(sig, &by, rules, con) == Verdict::Good {
                        revoked = Some(Revocation::of(sig, true));
                    }
                }
                None => maybe_revoked = true,
            }
        }
        // The names, each with the last word of the owner.
        let mut users = Vec::new();
        for user in &self.users {
            let mut own = UserState::default();
            let mut back: Option<&Signature> = None;
            for (at, sig) in user.sigs.iter().enumerate() {
                if !self.is_own(sig) || !matches!(sig.class, 0x10..=0x13 | 0x30) {
                    continue;
                }
                let last = match sig.class {
                    0x30 => back.map_or(0, |own| own.created),
                    _ => own.created,
                };
                if (sig.class == 0x30 && back.is_some() || own.own.is_some() && sig.class != 0x30)
                    && last > sig.created
                {
                    continue;
                }
                if self.over_user(user, sig, primary, rules, con) != Verdict::Good {
                    continue;
                }
                if sig.class == 0x30 {
                    back = Some(sig);
                } else {
                    own.own = Some(at);
                    own.created = sig.created;
                }
            }
            if let Some(at) = own.own {
                own.expired = user.sigs[at].is_expired(rules.now);
                own.expires = user.sigs[at].expires();
            }
            let back = back.filter(|sig| own.own.is_none() || sig.created >= own.created);
            own.revoked = back.map(|sig| Revocation::of(sig, false));
            users.push(own);
        }
        let word = |at: usize| users[at].own.map(|own| &self.users[at].sigs[own]);
        // The one that the owner calls the first, and otherwise the one that was signed last.
        let main = (0..users.len()).filter(|at| users[*at].is_valid() && self.users[*at].is_name);
        let main = main.max_by_key(|at| {
            let first = word(*at).and_then(|own| own.sub(sub::PRIMARY));
            let first = first.is_some_and(|own| own.first().is_some_and(|b| *b != 0));
            let name = &self.users[*at].name;
            (first, users[*at].created, name.len(), name)
        });
        let signed = users.iter().any(|own| own.own.is_some());
        // What the key itself does not say, its names do: the newest one that has a word on it.
        let told = |own: fn(&Signature) -> Option<u32>| {
            let valid = (0..users.len()).filter(|at| users[*at].is_valid());
            let all = valid
                .filter_map(word)
                .filter_map(|sig| Some((sig.created, own(sig)?)));
            let newest = all.rev().max_by_key(|own| own.0).map(|own| own.1);
            main_sig.and_then(own).or(newest)
        };
        let made = u64::from(primary.created);
        let expires = told(Signature::key_expires).map(|own| made + u64::from(own));
        let days = u64::from(primary.days);
        let expires = expires.or((days > 0).then_some(made + days * 86400));
        let usage = told(|own| flags(own).map(u32::from)).map(|own| own as u8 | CERTIFIES);
        let state = KeyState {
            valid: main_sig.is_some() || signed,
            usage: usage.unwrap_or(ALL) & able(primary.algorithm) & !SHARES,
            revoked,
            expires,
            cross: Cross::Good,
            own: None,
            signed: 0,
        };
        let subkeys = self.subkeys.iter();
        let subkeys = subkeys.map(|own| self.bound(own, rules, con)).collect();
        State {
            primary: state,
            users,
            subkeys,
            main,
            revokers,
            maybe_revoked,
        }
    }
    /// What counts of a subkey.
    fn bound(&self, subkey: &Subkey, rules: &Rules, con: &Console) -> KeyState {
        let mut own: Option<usize> = None;
        let mut revoked = None;
        let mut signed = 0;
        for (at, sig) in subkey.sigs.iter().enumerate() {
            let last = own.map_or(0, |own| subkey.sigs[own].created);
            let counts = match sig.class {
                0x18 => last <= sig.created,
                0x28 => true,
                _ => false,
            };
            if !counts || !self.is_own(sig) {
                continue;
            }
            if self.over_subkey(&subkey.key, sig, &self.primary, rules, con) != Verdict::Good {
                continue;
            }
            signed += 1;
            match sig.class {
                0x18 => own = Some(at),
                _ => revoked = Some(Revocation::of(sig, false)),
            }
        }
        let ended = own.is_some_and(|own| subkey.sigs[own].is_expired(rules.now));
        let own = own.filter(|_| !ended);
        let sig = own.map(|own| &subkey.sigs[own]);
        let made = u64::from(subkey.key.created);
        let usage = match ended {
            true => 0,
            false => sig.and_then(flags).unwrap_or(ALL) & able(subkey.key.algorithm),
        };
        KeyState {
            valid: sig.is_some(),
            revoked,
            expires: sig
                .and_then(|own| own.key_expires())
                .map(|own| made + u64::from(own)),
            usage,
            cross: sig.map_or(Cross::Missing, |own| self.crossed(&subkey.key, own, rules)),
            own,
            signed,
        }
    }
    /// The signature of the subkey over its key, within the binding one. Without it, a key could
    /// claim the signing subkey of somebody else, and all that this one has signed.
    fn crossed(&self, key: &PublicKey, sig: &Signature, rules: &Rules) -> Cross {
        let mut found = Cross::Missing;
        let quiet = Console::silent();
        for own in sig.all_subs().filter(|own| own.kind == sub::EMBEDDED) {
            let Ok(own) = Signature::read(own.body) else {
                found = Cross::Bad;
                continue;
            };
            if own.class != 0x19 {
                continue;
            }
            let parts = [&self.primary.hashed()[..], &key.hashed()];
            if check(key, &own, &parts, rules, &quiet) == Verdict::Good {
                return Cross::Good;
            }
            found = Cross::Bad;
        }
        found
    }
    /// All of it as packets.
    pub fn write(&self, out: &mut Vec<u8>) {
        self.write_with(&|own, primary, out| own.write(primary, out), out);
    }
    /// The same where `key` writes the packets of the keys, of which the first one is the primary.
    pub fn write_with(&self, key: &dyn Fn(&PublicKey, bool, &mut Vec<u8>), out: &mut Vec<u8>) {
        let all = |sigs: &[Signature], out: &mut Vec<u8>| {
            for sig in sigs {
                written(tag::SIGNATURE, &sig.body, out);
            }
        };
        key(&self.primary, true, out);
        all(&self.direct, out);
        for own in &self.users {
            own.write(out);
            all(&own.sigs, out);
        }
        for own in &self.subkeys {
            key(&own.key, false, out);
            all(&own.sigs, out);
        }
    }
    /// A name for the key: the first one, or the first that is there.
    pub fn name(&self, state: &State) -> Vec<u8> {
        let own = state.main.or((!self.users.is_empty()).then_some(0));
        own.map_or(b"[?]".to_vec(), |at| self.users[at].told())
    }
}
/// What a key brings that was not there.
#[derive(Default)]
pub struct News {
    pub names: usize,
    pub subkeys: usize,
    pub sigs: usize,
    pub revocations: usize,
}
/// Put the signatures that are not there yet to the others.
pub fn joined(old: &mut Vec<Signature>, new: Vec<Signature>, news: &mut News) {
    for sig in new {
        if !old.iter().any(|own| own.body == sig.body) {
            match sig.class {
                0x20 => news.revocations += 1,
                _ => news.sigs += 1,
            }
            old.push(sig);
        }
    }
}
/// Put what a key has of its own to what is known of it.
pub fn merged(old: &mut Keyblock, new: Keyblock) -> News {
    let mut news = News::default();
    joined(&mut old.direct, new.direct, &mut news);
    for user in new.users {
        let same = |own: &&mut User| own.is_name == user.is_name && own.name == user.name;
        match old.users.iter_mut().find(same) {
            Some(own) => joined(&mut own.sigs, user.sigs, &mut news),
            None => {
                news.names += 1;
                news.sigs += user.sigs.len();
                old.users.push(user);
            }
        }
    }
    for subkey in new.subkeys {
        let same = |own: &&mut Subkey| own.key.fingerprint == subkey.key.fingerprint;
        match old.subkeys.iter_mut().find(same) {
            Some(own) => joined(&mut own.sigs, subkey.sigs, &mut news),
            None => {
                news.subkeys += 1;
                news.sigs += subkey.sigs.len();
                old.subkeys.push(subkey);
            }
        }
    }
    news
}
/// What a signature on a key is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Primary,
    User(usize),
    Subkey(usize),
}
/// A fingerprint in groups, as people compare them. The end of a long one is not shown.
pub fn grouped(fingerprint: &[u8]) -> String {
    let own = hex(fingerprint);
    let (size, half, all) = match fingerprint.len() {
        20 => (4, 5, 40),
        32 => (5, 0, 50),
        _ => (2, 8, own.len()),
    };
    let mut out = String::new();
    for (at, part) in own.as_bytes()[..all].chunks(size).enumerate() {
        let space = [" ", "", "  "][usize::from(at == 0) + 2 * usize::from(at > 0 && at == half)];
        out.push_str(space);
        out.extend(part.iter().map(|b| char::from(*b)));
    }
    out
}
