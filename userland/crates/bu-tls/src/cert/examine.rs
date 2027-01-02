//! All that is wrong with a certificate and the way from it to an authority, step by step, for a
//! person who asks. This is the way of verify(1ssl), as openssl-verification-options(1ssl) tells
//! it. The way is built first, from the names and from what the certificates say about the keys of
//! their issuers, and only then is it judged. What clients of TLS decide by is in `path`.
use super::form::are_whole;
use super::revoked::Revocations;
use super::view::{key, View};
use super::{signature_algorithm, Algorithm, Certificate, Der, Key};
use bu_cipher::{
    field,
    pss::{self, Terms},
};
use std::net::IpAddr;

/// What a certificate can be for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Client,
    Server,
    /// A server for old programs, which need its key to encrypt.
    OldServer,
    SignMail,
    SealMail,
    SignLists,
    Any,
    SignStatus,
    Stamp,
    SignCode,
}
impl Purpose {
    /// Each with the name that an option gives it, and that of a list of them.
    pub const ALL: [(Self, &'static str, &'static str); 10] = [
        (Self::Client, "sslclient", "SSL client"),
        (Self::Server, "sslserver", "SSL server"),
        (Self::OldServer, "nssslserver", "Netscape SSL server"),
        (Self::SignMail, "smimesign", "S/MIME signing"),
        (Self::SealMail, "smimeencrypt", "S/MIME encryption"),
        (Self::SignLists, "crlsign", "CRL signing"),
        (Self::Any, "any", "Any Purpose"),
        (Self::SignStatus, "ocsphelper", "OCSP helper"),
        (Self::Stamp, "timestampsign", "Time Stamp signing"),
        (Self::SignCode, "codesign", "Code signing"),
    ];
}

/// The bits of the extension for the use of a key, or all when it has none.
fn usage(own: &View) -> u16 {
    let bits = own.extension(15).and_then(|raw| Der(raw).read(3));
    bits.map_or(u16::MAX, |bits| {
        // The last bits of the last byte are none, as the first byte says.
        let unused = bits.first().map_or(0, |own| own & 7);
        let last = bits.len().saturating_sub(1);
        let byte = |at: usize| {
            let own = u16::from(bits.get(at).copied().unwrap_or_default());
            if at == last {
                own >> unused << unused
            } else {
                own
            }
        };
        byte(1) << 8 | byte(2)
    })
}
const SIGN: u16 = 1 << 15;
const REPUDIATE: u16 = 1 << 14;
const SEAL: u16 = 1 << 13;
const AGREE: u16 = 1 << 11;
const VOUCH: u16 = 1 << 10;
const LIST: u16 = 1 << 9;

/// Whether what a key is for has one of these, the last byte of 1.3.6.1.5.5.7.3.X, or whether the
/// certificate does not say.
fn extended(own: &View, last: &[u8]) -> bool {
    let Some(raw) = own.extension(37) else {
        return true;
    };
    let mut list = Der::sequence(raw).unwrap_or(Der(&[]));
    std::iter::from_fn(|| list.oid()).any(|oid| {
        let kind = oid.strip_prefix(b"\x2b\x06\x01\x05\x05\x07\x03");
        kind.is_some_and(|kind| kind.len() == 1 && last.contains(&kind[0]))
    })
}
/// Whether it is that of an authority, and how many may stand below it.
fn authority(own: &View) -> (bool, Option<u32>) {
    match own.extension(19) {
        Some(raw) => {
            let vouches = usage(own) & VOUCH != 0;
            let read = || {
                let mut own = Der::sequence(raw)?;
                let ca = own.flag()?;
                let limit = own.peek().map(|_| own.number().unwrap_or_default());
                Some((ca && vouches, limit))
            };
            read().unwrap_or_default()
        }
        // The first version had no way to say so.
        None => (own.version == 0 && own.own_issuer(), None),
    }
}
impl View<'_> {
    /// Whether it can be for this, as the certificate of an authority or as another one.
    pub fn is_for(&self, purpose: Purpose, ca: bool) -> bool {
        let uses = usage(self);
        let kinds: &[u8] = match purpose {
            Purpose::Client => &[2],
            Purpose::Server | Purpose::OldServer => &[1],
            Purpose::SignMail | Purpose::SealMail => &[4],
            Purpose::Stamp => &[8],
            Purpose::SignCode => &[3],
            Purpose::SignLists | Purpose::Any | Purpose::SignStatus => &[],
        };
        let named = kinds.is_empty() || extended(self, kinds);
        if ca {
            // Whoever answers for the status of others does so by other rules.
            return purpose == Purpose::Any || authority(self).0 && named;
        }
        named
            && match purpose {
                Purpose::Client => uses & (SIGN | AGREE) != 0,
                Purpose::Server => uses & (SIGN | SEAL | AGREE) != 0,
                Purpose::OldServer | Purpose::SealMail => uses & SEAL != 0,
                Purpose::SignMail => uses & (SIGN | REPUDIATE) != 0,
                Purpose::SignLists => uses & LIST != 0,
                Purpose::Any | Purpose::SignStatus => true,
                // Such a certificate says so, is for nothing else, and says it in a way that no
                // one may overlook (RFC 3161 section 2.3).
                Purpose::Stamp => {
                    let whole = self.extensions.iter().find(|own| own.oid == [85, 29, 37]);
                    let one = whole.is_some_and(|own| own.critical && own.value.len() == 12);
                    let signs = self.extension(15).is_none()
                        || uses & (SIGN | REPUDIATE) != 0 && uses & !(SIGN | REPUDIATE) == 0;
                    one && signs
                }
                Purpose::SignCode => {
                    let said = self.extension(37).is_some() && self.extension(15).is_some();
                    said && uses & SIGN != 0 && uses & (VOUCH | LIST) == 0
                }
            }
    }
    /// Whether it has the name of a host, as `Client::named` judges it.
    pub fn is_host(&self, host: &[u8]) -> bool {
        let raw = self.extension(17);
        let names = raw.and_then(|raw| Some(Der::sequence(raw)?.0));
        super::name::naming(names, self.subject, host).fits()
    }
    fn has_name(&self, tag: u8, fits: impl Fn(&[u8]) -> bool) -> bool {
        let raw = self.extension(17).unwrap_or_default();
        let mut names = Der::sequence(raw).unwrap_or(Der(&[]));
        while let Some(own) = names.peek() {
            match names.read(own) {
                Some(value) if own == tag && fits(value) => return true,
                Some(_) => {}
                None => return false,
            }
        }
        false
    }
    pub fn is_address(&self, address: IpAddr) -> bool {
        self.has_name(0x87, |own| match address {
            IpAddr::V4(address) => own == address.octets(),
            IpAddr::V6(address) => own == address.octets(),
        })
    }
    /// The addresses for mail, in the name and then in the other names.
    pub fn mails(&self) -> Vec<Vec<u8>> {
        let mut all: Vec<Vec<u8>> = Vec::new();
        let mut names = Der::sequence(self.subject).unwrap_or(Der(&[]));
        while let Some(mut set) = names.read(49).map(Der) {
            while let Some(mut pair) = set.seq() {
                if pair.oid() == Some(b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x01") {
                    all.extend(pair.peek().and_then(|tag| Some(pair.read(tag)?.to_vec())));
                }
            }
        }
        let mut more = Vec::new();
        let others = std::cell::RefCell::new(&mut more);
        self.has_name(0x81, |own| {
            others.borrow_mut().push(own.to_vec());
            false
        });
        for own in more {
            if !all.contains(&own) {
                all.push(own);
            }
        }
        all
    }
    /// Whether it has this address for mail, whose host has no case (RFC 5280 section 4.2.1.6).
    pub fn is_mail(&self, mail: &[u8]) -> bool {
        self.mails().iter().any(|own| {
            let at = mail.iter().rposition(|b| *b == b'@').unwrap_or_default();
            own.len() == mail.len()
                && own[..at] == mail[..at]
                && own[at..].eq_ignore_ascii_case(&mail[at..])
        })
    }
    /// Whether that one can be the issuer, by its name, by the kind of its key, and by what each says
    /// about the key. None can where an extension that counts is damaged.
    fn issued_by(&self, other: &Self) -> bool {
        if self.issuer != other.subject
            || !can_sign(other.info, self.algorithm)
            || ![self, other].iter().all(|own| are_whole(&own.extensions))
        {
            return false;
        }
        let read = || {
            let mut own = Der::sequence(self.extension(35)?)?;
            let id = match own.peek() {
                Some(0x80) => own.read(0x80),
                _ => None,
            };
            let mut same = id.zip(other.key_id()).is_none_or(|(own, other)| own == other);
            if own.peek() == Some(0xa1) {
                own.read(0xa1)?;
                same &= own.read(0x82)? == other.serial;
            }
            Some(same)
        };
        read().unwrap_or(true)
    }
}

/// Whether a key of this kind makes signatures of that algorithm.
fn can_sign(info: &[u8], algorithm: Der) -> bool {
    let key = || Der::sequence(info)?.seq()?.oid();
    let (Some(key), Some(signed)) = (key(), { algorithm }.oid()) else {
        return false;
    };
    match key {
        // rsaEncryption: PKCS #1 with MD2 to SHA-224, RSASSA-PSS, SHA-3, and three older names.
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01" => match signed {
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, last] => matches!(last, 2..=5 | 10..=14),
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, last] => matches!(last, 13..=16),
            [0x2b, 14, 3, 2, 15 | 29] | [0x2b, 0x24, 3, 3, 1, 2] => true,
            _ => false,
        },
        // id-ecPublicKey: ECDSA with SHA-1, a hash of its own, SHA-2, and SHA-3, and SM2.
        b"\x2a\x86\x48\xce\x3d\x02\x01" => match signed {
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, rest @ ..] => matches!(rest, [1 | 3] | [3, 1..=4]),
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, last] => matches!(last, 9..=12),
            [0x2a, 0x81, 0x1c, 0xcf, 0x55, 1, 0x83, 0x75] => true,
            _ => false,
        },
        // id-dsa: DSA with SHA-1, SHA-224, and SHA-256.
        b"\x2a\x86\x48\xce\x38\x04\x01" => match signed {
            [0x2a, 0x86, 0x48, 0xce, 0x38, 4, 3] => true,
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, last] => matches!(last, 1 | 2),
            _ => false,
        },
        // The others have one name for both.
        _ => key == signed,
    }
}

/// How a certificate is signed, with the hashes that no one should use any more.
pub fn algorithm(own: Der) -> Option<Algorithm> {
    signature_algorithm(own).or_else(|| match { own }.oid()? {
        pss::OID => {
            let mut own = own;
            own.oid()?;
            Terms::read(own.seq()?).map(Algorithm::Pss)
        }
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x05" => Some(Algorithm::Pkcs1(160)),
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x04" => Some(Algorithm::Pkcs1(128)),
        b"\x2a\x86\x48\xce\x3d\x04\x01" => Some(Algorithm::Ec(160)),
        // SM2 with SM3, by the identifiers of the Chinese standards.
        b"\x2a\x81\x1c\xcf\x55\x01\x83\x75" => Some(Algorithm::Sm2),
        // DSA (RFC 3279 section 2.2.2 and RFC 5758 section 3.1).
        b"\x2a\x86\x48\xce\x38\x04\x03" => Some(Algorithm::Dsa(160)),
        [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 3, last @ 1..=4] => {
            Some(Algorithm::Dsa([224, 256, 384, 512][usize::from(*last) - 1]))
        }
        _ => None,
    })
}
/// The strength of a key in bits, or None for one that signs nothing.
fn strength(info: &[u8]) -> Option<usize> {
    Some(match key(info)? {
        Key::Rsa(n, _) | Key::Pss(n, ..) => {
            field::strength(field::bits(n))
        }
        Key::Ec(curve, _) => 4 * curve.size(),
        Key::Sm2(_) => 128,
        Key::Dsa(own) => field::strength(field::bits(own.p)).min(field::bits(own.q) / 2),
        Key::Edwards(curve, _) => if curve.size() == 32 { 128 } else { 224 },
        Key::Quantum(set, _) => set.strength(),
    })
}

/// Which certificates need a list that does not have them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lists {
    #[default]
    None,
    /// The first one.
    First,
    All,
}
/// What someone asks about a certificate.
#[derive(Clone, Copy, Default)]
pub struct Question<'a> {
    pub trusted: &'a [Vec<u8>],
    pub others: &'a [Vec<u8>],
    pub revoked: Option<&'a Revocations>,
    pub lists: Lists,
    /// In seconds since 1970, or None to leave the dates alone.
    pub now: Option<i64>,
    /// Any certificate that is trusted ends the way, and not only one that vouches for itself.
    pub partial: bool,
    /// Look at the signature of a certificate that vouches for itself too, which proves nothing.
    pub whole: bool,
    /// How many may stand between the first one and the last one.
    pub depth: Option<usize>,
    /// The strength of keys and signatures: 0 takes each, and 2 needs 112 bits.
    pub level: usize,
    pub purpose: Option<Purpose>,
    /// Pass over an extension that no one may overlook and that is unknown here.
    pub lenient: bool,
    /// One of these has to fit, if there are any.
    pub hosts: &'a [Vec<u8>],
    pub mail: Option<&'a [u8]>,
    pub address: Option<IpAddr>,
}
/// What is found.
pub struct Answer {
    /// The way from the first one on, and whether each is trusted.
    pub chain: Vec<(Vec<u8>, bool)>,
    /// What came up, in the order in which it is looked at: a number that `explain` tells the meaning of, or 0 for
    /// a certificate that passed, and the place of the certificate.
    pub events: Vec<(u8, usize)>,
}
/// What the numbers of an answer say.
pub fn explain(code: u8) -> &'static str {
    match code {
        6 => "unable to decode issuer public key",
        47 => "permitted subtree violation",
        48 => "excluded subtree violation",
        51 => "unsupported name constraint type",
        62 => "hostname mismatch",
        63 => "email address mismatch",
        64 => "IP address mismatch",
        68 => "CA signature digest algorithm too weak",
        code => super::path::text(code),
    }
}

/// More than any way that makes sense has.
const DEPTH: usize = 100;
/// How many signatures are looked at to find the issuers.
const TRIES: usize = 48;

/// Examine a certificate. None when it is none.
pub fn examine(raw: &[u8], question: &Question) -> Option<Answer> {
    let trusted: Vec<View> = question.trusted.iter().filter_map(|raw| View::read(raw)).collect();
    let others: Vec<View> = question.others.iter().filter_map(|raw| View::read(raw)).collect();
    let first = View::read(raw)?;
    let mut events = Vec::new();
    let known = trusted.iter().any(|own| own.raw == raw);
    let mut chain = vec![(&first, known)];
    let missing = climb(&mut chain, &trusted, &others, question);
    let last = chain.len() - 1;
    events.extend(missing.map(|code| (code, last)));
    let most = question.depth.unwrap_or(DEPTH);
    if chain.len() > most.saturating_add(2) {
        events.push((22, most + 1));
    }
    uses(&chain, question, &mut events);
    names(&chain, question, &mut events);
    levels(&chain, question, &mut events);
    revocations(&chain, question, &mut events);
    limits(&chain, &mut events);
    signatures(&chain, missing.is_some(), question, &mut events);
    let chain = chain.iter().map(|(own, known)| (own.raw.to_vec(), *known));
    Some(Answer {
        chain: chain.collect(),
        events,
    })
}
type Chain<'a, 'b> = Vec<(&'b View<'a>, bool)>;

/// Add the issuers, and tell what is wrong if the way ends too early.
fn climb<'a, 'b>(
    chain: &mut Chain<'a, 'b>,
    trusted: &'b [View<'a>],
    others: &'b [View<'a>],
    question: &Question,
) -> Option<u8> {
    let mut tries = TRIES;
    loop {
        let (last, known) = chain[chain.len() - 1];
        let own = last.own_issuer() && last.issued_by(last);
        if known && (own || question.partial) {
            return None;
        }
        // Those that can be the issuer. One whose dates are right is better.
        let find = |all: &'b [View<'a>], known: bool| {
            let fits = |own: &&'b View<'a>| {
                last.issued_by(own) && !chain.iter().any(|(had, _)| had.raw == own.raw)
            };
            let dates = |own: &&'b View<'a>| {
                let (start, end) = (Der(own.start).time()?, Der(own.end).time()?);
                question.now.is_none_or(|now| start <= now && now <= end).then_some(())
            };
            let (good, bad): (Vec<_>, Vec<_>) =
                all.iter().filter(fits).partition(|own| dates(own).is_some());
            good.into_iter().chain(bad).map(move |own| (own, known))
        };
        if chain.len() <= DEPTH && !own {
            let mut all: Vec<_> = find(trusted, true).collect();
            // Whoever is trusted without vouching for itself needs an issuer that is trusted too.
            if !known {
                all.extend(find(others, false));
            }
            // Several can have one name, and then the signature tells whose it is. When it fits
            // none of them, the first one shows what is wrong.
            let mut signer = None;
            if all.len() > 1 {
                let most = all.len().min(tries);
                signer = all[..most]
                    .iter()
                    .position(|(own, _)| last.signed.made_by(own.info) == Some(true));
                tries -= signer.map_or(most, |at| at + 1);
            }
            if let Some(next) = all.get(signer.unwrap_or(0)) {
                chain.push(*next);
                continue;
            }
        }
        return Some(match (own, chain.len()) {
            (true, 1) => 18,
            (true, _) => 19,
            _ if known => 2,
            _ => 20,
        });
    }
}
/// The extensions that are looked at here or elsewhere, by the last part of 2.5.29.X. Nothing here
/// follows policies through a chain, so 36, which can ask for that, is not among them.
const KNOWN: [u8; 10] = [14, 15, 17, 18, 19, 30, 31, 32, 35, 37];
fn uses(chain: &Chain, question: &Question, events: &mut Vec<(u8, usize)>) {
    let mut below = 0;
    for (at, (own, _)) in chain.iter().enumerate() {
        let strange = own.extensions.iter().any(|own| {
            let known = matches!(own.oid, [85, 29, last] if KNOWN.contains(last));
            own.critical && !known
        });
        if strange && !question.lenient {
            events.push((34, at));
        }
        let (ca, limit) = authority(own);
        if at > 0 && !ca {
            events.push((79, at));
        } else if question.purpose.is_some_and(|purpose| !own.is_for(purpose, at > 0)) {
            events.push((26, at));
        }
        if at > 1 && limit.is_some_and(|limit| below > limit) {
            events.push((25, at));
        }
        if at > 0 && !own.own_issuer() {
            below += 1;
        }
    }
}
fn names(chain: &Chain, question: &Question, events: &mut Vec<(u8, usize)>) {
    let own = chain[0].0;
    let hosts = question.hosts;
    if !hosts.is_empty() && !hosts.iter().any(|host| own.is_host(host)) {
        events.push((62, 0));
    }
    if question.mail.is_some_and(|mail| !own.is_mail(mail)) {
        events.push((63, 0));
    }
    if question.address.is_some_and(|address| !own.is_address(address)) {
        events.push((64, 0));
    }
}
fn levels(chain: &Chain, question: &Question, events: &mut Vec<(u8, usize)>) {
    let need = [0, 80, 112, 128, 192, 256][question.level.min(5)];
    if need == 0 {
        return;
    }
    for (at, (own, _)) in chain.iter().enumerate() {
        if strength(own.info).unwrap_or_default() < need {
            events.push((if at == 0 { 66 } else { 67 }, at));
        }
        // What the last one says about itself vouches for nothing.
        if at + 1 < chain.len() || at == 0 && !own.own_issuer() {
            let own = match algorithm(own.signed.algorithm) {
                Some(Algorithm::Edwards(_) | Algorithm::Sm2) => 128,
                Some(Algorithm::Quantum(set)) => set.strength(),
                // Two texts with one hash are found sooner than by chance for the older ones.
                Some(own) => match own.bits().unwrap_or_default() {
                    128 => 39,
                    160 => 63,
                    bits => bits / 2,
                },
                None => 0,
            };
            if own < need {
                events.push((68, at));
            }
        }
    }
}
fn revocations(chain: &Chain, question: &Question, events: &mut Vec<(u8, usize)>) {
    let many = match question.lists {
        Lists::None => 0,
        Lists::First => 1,
        Lists::All => chain.len(),
    };
    for (at, (own, _)) in chain.iter().enumerate().take(many) {
        let issuer = chain.get(at + 1).map_or(own, |(own, _)| own);
        let pair = Certificate::parse(own.raw).zip(Certificate::parse(issuer.raw));
        let found = question.revoked.zip(pair).map(|(lists, (own, issuer))| {
            // Without a date, one at which each list counts is not to be found either.
            lists.check(&own, &issuer, question.now.unwrap_or_default())
        });
        if let Err(code) = found.unwrap_or(Err(3)) {
            events.push((code, at));
        }
    }
}

/// The limits that authorities set on names (RFC 5280 section 4.2.1.10).
fn limits(chain: &Chain, events: &mut Vec<(u8, usize)>) {
    for (at, (own, _)) in chain.iter().enumerate().skip(1) {
        let Some(raw) = own.extension(30) else {
            continue;
        };
        for (below, (other, _)) in chain[..at].iter().enumerate() {
            // An authority between them can go by its own name, but the first one cannot.
            if below > 0 && other.own_issuer() {
                continue;
            }
            if let Some(code) = Der::sequence(raw).map_or(Some(51), |own| outside(own, other)) {
                events.push((code, below));
            }
        }
    }
}
/// Whether a name is outside of what is permitted, or inside of what is not.
fn outside(mut limits: Der, own: &View) -> Option<u8> {
    let mut names: Vec<(u8, &[u8])> = Vec::new();
    // The names of the holder count as a directory's name does.
    if own.subject.len() > 2 {
        names.push((0xa4, own.subject));
    }
    let mut more = own.extension(17).and_then(Der::sequence).unwrap_or(Der(&[]));
    while let Some(tag) = more.peek() {
        names.push((tag, more.read(tag)?));
    }
    let mails = own.mails();
    names.extend(mails.iter().map(|mail| (0x81, &mail[..])));
    for (side, code) in [(0xa0, 47), (0xa1, 48)] {
        if limits.peek() != Some(side) {
            continue;
        }
        let mut trees = Vec::new();
        let mut list = Der(limits.read(side)?);
        while let Some(mut tree) = list.seq() {
            let tag = tree.peek()?;
            trees.push((tag, tree.read(tag)?));
        }
        for (tag, name) in &names {
            let mut same = trees.iter().filter(|(own, _)| own == tag).peekable();
            if same.peek().is_none() {
                continue;
            }
            if !matches!(tag, 0x81 | 0x82 | 0x86 | 0x87 | 0xa4) {
                return Some(51);
            }
            let inside = same.any(|(_, tree)| below(*tag, tree, name));
            if inside != (side == 0xa0) {
                return Some(code);
            }
        }
    }
    None
}
fn below(tag: u8, tree: &[u8], name: &[u8]) -> bool {
    let ends = |name: &[u8], end: &[u8]| {
        name.len() >= end.len() && name[name.len() - end.len()..].eq_ignore_ascii_case(end)
    };
    // Whether a host is that one, or below it. A period in front leaves out the host itself.
    let host = |name: &[u8], whole: bool| match tree {
        [] => true,
        [b'.', ..] => ends(name, tree) && name.len() > tree.len(),
        _ if name.eq_ignore_ascii_case(tree) => true,
        _ => whole && ends(name, &[b".", tree].concat()),
    };
    match tag {
        0x82 => host(name, true),
        0x81 if tree.contains(&b'@') => name.eq_ignore_ascii_case(tree),
        0x81 => name.rsplit(|b| *b == b'@').next().is_some_and(|name| host(name, false)),
        0x86 => {
            let text = String::from_utf8_lossy(name);
            let rest = text.split_once("://").map_or("", |(_, rest)| rest);
            let own = rest.split(['/', '?', '#']).next().unwrap_or_default();
            let own = own.rsplit('@').next().unwrap_or_default();
            host(own.split(':').next().unwrap_or_default().as_bytes(), false)
        }
        0x87 => {
            let (net, mask) = tree.split_at(tree.len() / 2);
            let mut parts = name.iter().zip(net).zip(mask);
            net.len() == name.len() && parts.all(|((own, net), mask)| own & mask == net & mask)
        }
        // A name below another one begins with all of it.
        _ => {
            let inside = |raw| Der::sequence(raw).map_or(&[][..], |own| own.0);
            inside(name).starts_with(inside(tree))
        }
    }
}

/// The signatures and the dates, from the last one down.
fn signatures(chain: &Chain, open: bool, question: &Question, events: &mut Vec<(u8, usize)>) {
    let last = chain.len() - 1;
    let (own, known) = chain[last];
    // Of the last one, no one can tell who signed it.
    let unsigned = !(own.own_issuer() || known && question.partial);
    if unsigned && last == 0 && !question.partial {
        events.push((21, 0));
    }
    let skipped = unsigned && last > 0 && open;
    for at in (0..chain.len() - usize::from(skipped)).rev() {
        let own = chain[at].0;
        let itself = (question.whole && own.own_issuer()).then_some(&chain[at]);
        if let Some((issuer, _)) = chain.get(at + 1).or(itself) {
            match own.signed.made_by(issuer.info) {
                Some(true) if own.algorithm.0 == own.signed.algorithm.0 => {}
                None if key(issuer.info).is_none() => events.push((6, at)),
                _ => events.push((7, at)),
            }
        }
        if let Some(now) = question.now {
            let [start, end] = [own.start, own.end].map(|raw| Der(raw).time());
            match (start, end) {
                (Some(start), _) if now < start => events.push((9, at)),
                (_, Some(end)) if now > end => events.push((10, at)),
                (Some(_), Some(_)) => {}
                (None, _) => events.push((13, at)),
                _ => events.push((14, at)),
            }
        }
        events.push((0, at));
    }
}
