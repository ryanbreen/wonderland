//! The signatures of an owner over the own key: for its names, for its subkeys, and for the end of
//! either (RFC 9580, 5.2.1 and 5.2.3).
use bu_pgp::{
    algorithm::Hash,
    cipher::Cipher,
    key::PublicKey,
    keyblock::{Keyblock, Subkey, User, AUTHENTICATES, CERTIFIES, ENCRYPTS, SIGNS},
    private::Holder,
    say::{now, Result},
    sign::{fits, Draft, Subs},
    signature::{sub, Signature},
};

const CIPHERS: u8 = 11;
const HASHES: u8 = 21;
const PACKINGS: u8 = 22;
const SERVER: u8 = 23;
const FEATURES: u8 = 30;

/// What the owner of a key likes others to use, in this order.
#[derive(Clone, Debug, PartialEq)]
pub struct Likes {
    ciphers: Vec<u8>,
    hashes: Vec<u8>,
    packings: Vec<u8>,
    /// Data with a digest at their end.
    digest: bool,
}
impl Default for Likes {
    fn default() -> Self {
        Self {
            ciphers: vec![9, 8, 7, 2],
            hashes: vec![10, 9, 8, 11, 2],
            packings: vec![2, 3, 1],
            digest: true,
        }
    }
}
impl Likes {
    /// A list like "AES256 SHA512 ZLIB". None if a word in it stands for nothing.
    pub fn read(text: &str) -> Option<Self> {
        let mut own = Self {
            ciphers: Vec::new(),
            hashes: Vec::new(),
            packings: Vec::new(),
            digest: true,
        };
        let words = text.split([',', ' ']).filter(|own| !own.is_empty());
        for word in words {
            let lower = word.to_ascii_lowercase();
            let add = |all: &mut Vec<u8>, one: u8| {
                if !all.contains(&one) {
                    all.push(one);
                }
            };
            match &lower[..] {
                "default" => return Some(Self::default()),
                "none" => {}
                "mdc" => own.digest = true,
                "no-mdc" => own.digest = false,
                "ks-modify" | "no-ks-modify" => {}
                _ => {
                    if let Some(one) = Cipher::named(word.as_bytes()) {
                        add(&mut own.ciphers, one.0);
                    } else if let Some(one) = Hash::named(word.as_bytes()) {
                        add(&mut own.hashes, one.0);
                    } else {
                        add(&mut own.packings, crate::options::packing(word)?);
                    }
                }
            }
        }
        Some(own)
    }
    fn write(&self, to: &mut Subs) {
        let lists = [
            (CIPHERS, &self.ciphers),
            (HASHES, &self.hashes),
            (PACKINGS, &self.packings),
        ];
        for (kind, own) in lists.into_iter().filter(|own| !own.1.is_empty()) {
            to.add(kind, own);
        }
        if self.digest {
            to.add(FEATURES, &[1]);
        }
        // Only the owner changes the key on a server.
        to.add(SERVER, &[0x80]);
    }
}
/// The private part that signs for a key, and the hash that somebody asked for.
pub struct Owner<'a> {
    pub own: &'a dyn Holder,
    pub hash: Option<Hash>,
}
impl Owner<'_> {
    fn draft(&self, class: u8, created: u32) -> Draft<'_> {
        let mut draft = Draft::new(self.own, class, created);
        if let Some(own) = self.hash.filter(|own| fits(&self.own.key(), *own)) {
            draft.hash = own;
        }
        draft
    }
}
/// What the first signature over a name says of a new key.
pub struct Facts<'a> {
    pub usage: u8,
    pub expires: Option<u32>,
    pub likes: &'a Likes,
    pub server: Option<&'a str>,
}
fn flags(usage: u8) -> u8 {
    let all = [
        (CERTIFIES, 1),
        (SIGNS, 2),
        (ENCRYPTS, 12),
        (AUTHENTICATES, 32),
    ];
    let all = all.iter().filter(|own| usage & own.0 != 0);
    all.fold(0, |all, own| all | own.1)
}
/// The time of a signature that takes the place of another one, so that it is the later one.
fn after(old: Option<&Signature>) -> u32 {
    let own = u32::try_from(now()).unwrap_or(u32::MAX);
    old.map_or(own, |old| own.max(old.created.saturating_add(1)))
}
fn user(block: &Keyblock, name: &User, draft: &Draft<'_>) -> Result<Signature> {
    draft.over(&[&block.primary.hashed(), &name.hashed(4)])
}

/// The first signature over a name of a new key.
pub fn name(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &User,
    created: u32,
    facts: &Facts<'_>,
) -> Result<Signature> {
    let mut draft = by.draft(0x13, created);
    draft.subs.add(sub::FLAGS, &[flags(facts.usage)]);
    if let Some(own) = facts.expires {
        draft.subs.word(sub::KEY_EXPIRES, own);
    }
    facts.likes.write(&mut draft.subs);
    if let Some(own) = facts.server {
        draft.subs.add(sub::KEYSERVER, own.as_bytes());
    }
    user(block, own, &draft)
}
/// The signature over one more name, which says of the key what the old one says.
pub fn another(block: &Keyblock, by: &Owner<'_>, own: &User, old: &Signature) -> Result<Signature> {
    let mut draft = by.draft(0x13, after(None));
    let but = [
        sub::CREATED,
        sub::FINGERPRINT,
        sub::ISSUER,
        sub::PRIMARY,
        sub::EXPIRES,
    ];
    draft.subs.copied(&old.hashed, &but);
    user(block, own, &draft)
}
/// What changes in a signature that is made again.
#[derive(Clone, Copy)]
pub enum Change<'a> {
    /// The end of the key, counted from its time. None for a key without an end.
    Ends(Option<u32>),
    /// Whether the name comes first.
    First(bool),
    /// What the owner likes others to use.
    Likes(&'a Likes),
}
/// The same signature again, with another word on one thing.
fn again<'a>(by: &'a Owner<'a>, old: &Signature, change: Change<'_>) -> Draft<'a> {
    let mut draft = by.draft(old.class, after(Some(old)));
    let kinds: &[u8] = match change {
        Change::Ends(_) => &[sub::KEY_EXPIRES],
        Change::First(_) => &[sub::PRIMARY],
        Change::Likes(_) => &[CIPHERS, HASHES, PACKINGS, FEATURES, SERVER],
    };
    let mut but = vec![sub::CREATED, sub::FINGERPRINT, sub::ISSUER];
    but.extend(kinds);
    draft.subs.copied(&old.hashed, &but);
    match change {
        Change::Ends(Some(own)) => draft.subs.word(sub::KEY_EXPIRES, own),
        Change::First(true) => draft.subs.add(sub::PRIMARY, &[1]),
        Change::Likes(own) => own.write(&mut draft.subs),
        _ => {}
    }
    draft
}
pub fn name_again(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &User,
    old: &Signature,
    change: Change<'_>,
) -> Result<Signature> {
    user(block, own, &again(by, old, change))
}
pub fn key_again(
    block: &Keyblock,
    by: &Owner<'_>,
    old: &Signature,
    change: Change<'_>,
) -> Result<Signature> {
    again(by, old, change).over(&[&block.primary.hashed()])
}
pub fn subkey_again(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &Subkey,
    old: &Signature,
    change: Change<'_>,
) -> Result<Signature> {
    let mut draft = again(by, old, change);
    // What the subkey itself signed stays, wherever it stands.
    let embedded = bu_pgp::signature::subs(&old.unhashed).filter(|own| own.kind == sub::EMBEDDED);
    embedded.for_each(|own| draft.loose.add(own.kind, own.body));
    draft.over(&[&block.primary.hashed(), &own.key.hashed()])
}
/// The signature that binds a subkey to its key.
pub fn subkey(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &dyn Holder,
    created: u32,
    usage: u8,
    expires: Option<u32>,
) -> Result<Signature> {
    let mut draft = by.draft(0x18, created);
    let parts = [block.primary.hashed(), own.key().hashed()];
    let parts = [&parts[0][..], &parts[1]];
    draft.subs.add(sub::FLAGS, &[flags(usage)]);
    if let Some(own) = expires {
        draft.subs.word(sub::KEY_EXPIRES, own);
    }
    if usage & SIGNS != 0 {
        // Without it, anybody could claim this subkey and all that it signs.
        let back = Draft::new(own, 0x19, created).over(&parts)?;
        draft.loose.add(sub::EMBEDDED, &back.body);
    }
    draft.over(&parts)
}
/// The word that a key is not to be used any more, with the number of the reason and a text.
pub fn end(key: &PublicKey, by: &Owner<'_>, reason: u8, text: &[u8]) -> Result<Signature> {
    let mut draft = by.draft(0x20, after(None));
    draft.subs.add(sub::REASON, &[&[reason], text].concat());
    draft.over(&[&key.hashed()])
}
/// The same for a name, whose last signature this has to follow.
pub fn end_name(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &User,
    last: Option<&Signature>,
) -> Result<Signature> {
    let mut draft = by.draft(0x30, after(last));
    draft.subs.add(sub::REASON, &[32]);
    user(block, own, &draft)
}
/// The word of another key that a name belongs to this one. It follows the `last` one, and `local`
/// is for one that stays with whoever made it.
pub fn vouched(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &User,
    class: u8,
    last: Option<&Signature>,
    subs: Subs,
    local: bool,
) -> Result<Signature> {
    let mut draft = by.draft(class, after(last));
    draft.subs = subs;
    if local {
        draft.subs.add(sub::EXPORTABLE, &[0]);
    }
    user(block, own, &draft)
}
/// The word that takes this back.
pub fn taken_back(
    block: &Keyblock,
    by: &Owner<'_>,
    own: &User,
    last: &Signature,
    local: bool,
) -> Result<Signature> {
    let mut draft = by.draft(0x30, after(Some(last)));
    if local {
        draft.subs.add(sub::EXPORTABLE, &[0]);
    }
    draft.subs.add(sub::REASON, &[0]);
    user(block, own, &draft)
}
/// Whether another key may take this one back.
pub fn revoker(
    by: &Owner<'_>,
    created: u32,
    own: &[u8],
    algorithm: u8,
    secret: bool,
) -> Result<Signature> {
    let mut draft = by.draft(0x1f, created);
    let class = if secret { 0xc0 } else { 0x80 };
    let body = [&[class, algorithm][..], own].concat();
    draft.subs.add(sub::REVOKER, &body);
    draft.subs.add(sub::REVOCABLE, &[0]);
    draft.over(&[&by.own.key().hashed()])
}
