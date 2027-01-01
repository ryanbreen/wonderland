//! How a message is protected and checked (RFC 9810 sections 5.1.3 and 8, and RFC 4211 section
//! 4.4): by a password that both sides have, or by a signature.
use super::{
    message::{directory, general, Head, Infos, Kind, Message},
    Talk, ERROR, INFO, WARNING,
};
use crate::{
    digests::{self, Kind as Digest},
    make::{self, How},
    names, trust,
    trust::Trust,
};
use bu_cipher::{
    der::{self, sequence, value, Der},
    private::Private,
};
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{self, dotted, explain, short, Signed, View};
use std::cell::RefCell;

/// id-PasswordBasedMac.
const PASSWORD: &[u8] = b"\x2a\x86\x48\x86\xf6\x7d\x07\x42\x0d";
const ROUNDS: u32 = 500;
/// More would keep this program busy for someone else.
const MOST_ROUNDS: u32 = 100_000;
/// A nonce, a salt, and the identifier of a transaction each have so many bytes.
const RANDOM: usize = 16;
/// So many certificates of messages, and so many bytes of them, are kept for later ones.
const KEPT: usize = 1 << 10;
pub const ROOM: usize = 1 << 20;

/// A code over a text with a key, by the digest inside of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mac(pub Digest);
/// The HMAC with SHA-1 of RFC 4210, and those of RFC 8018 appendix B.1 from SHA-1 on.
const OLDEST: &[u8] = b"\x2b\x06\x01\x05\x05\x08\x01\x02";
const HMAC: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x02";
impl Mac {
    pub fn named(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        let own = match &name[..] {
            "hmac-sha1" => "sha1",
            own => own.strip_prefix("hmacwith")?,
        };
        let own = digests::named(own).filter(|own| own.is_signed() && own.bits >= 160);
        own.map(Self)
    }
    fn oid(self) -> Vec<u8> {
        let last = match self.0.bits {
            224 => 8,
            256 => 9,
            384 => 10,
            512 => 11,
            _ => return OLDEST.to_vec(),
        };
        [HMAC, &[last]].concat()
    }
    fn of(oid: &[u8]) -> Option<Self> {
        let name = match oid.strip_prefix(HMAC) {
            None if oid == OLDEST => "sha1",
            Some([7]) => "sha1",
            Some([8]) => "sha224",
            Some([9]) => "sha256",
            Some([10]) => "sha384",
            Some([11]) => "sha512",
            _ => return None,
        };
        digests::named(name).map(Self)
    }
}
/// What a password makes of a text, by what stands behind PASSWORD.
fn coded(password: &[u8], mut how: Der, text: &[u8]) -> Option<Vec<u8>> {
    let salt = how.read(4)?;
    let digest = digests::named(&short(how.seq()?.oid()?)).filter(|own| own.is_signed())?;
    let rounds = how.number()?;
    let mac = Mac::of(how.seq()?.oid()?)?;
    how.end()?;
    if rounds == 0 || rounds > MOST_ROUNDS {
        return None;
    }
    let mut key = Secret([password, salt].concat());
    for _ in 0..rounds {
        key = Secret(digest.of(&[&key.0]));
    }
    Some(bu_cipher::hmac(mac.0.bits, &key.0, text))
}

/// One side: what it signs with, and whom it believes.
pub struct Party {
    pub talk: Talk,
    /// A certificate and its key.
    pub hand: Option<(Vec<u8>, Private)>,
    /// What goes along with a signature, with that certificate first, and what goes along always.
    pub chain: Vec<Vec<u8>>,
    pub extra: Vec<Vec<u8>>,
    pub secret: Option<Secret>,
    /// The name of the key where no certificate has one.
    pub reference: Option<Vec<u8>>,
    pub digest: Digest,
    pub mac: Mac,
    /// The authorities, or None without any.
    pub trust: Option<Trust>,
    /// The certificate of the other side, which counts in any case.
    pub pinned: Option<Vec<u8>>,
    /// The name that the other side has to have.
    pub expected: Option<Vec<u8>>,
    /// Do not ask whether a key is for signatures.
    pub lenient: bool,
    /// Keep the certificates of messages for later ones.
    pub keeps: bool,
    /// Those that may lead to an authority.
    pub known: RefCell<Vec<Vec<u8>>>,
    /// The certificate of the other side that passed last.
    pub sure: RefCell<Option<Vec<u8>>>,
}
/// Why a message does not count: the reason in the words of `errstr`, and more about it.
#[derive(Debug, PartialEq, Eq)]
pub struct Doubt(pub &'static str, pub Option<String>);

/// 16 bytes that no one can guess.
pub fn random() -> crate::Result<Vec<u8>> {
    let own = bu_cipher::random::<RANDOM>().map_err(|_| make::no_random())?;
    Ok(own.to_vec())
}
/// Bytes as digits with colons between them.
pub fn digits(raw: &[u8]) -> String {
    let all: Vec<_> = raw.iter().map(|own| format!("{own:02X}")).collect();
    all.join(":")
}
/// A name for a line about it.
pub fn shown(name: &[u8]) -> String {
    String::from_utf8_lossy(&names::SLASHES.show(name, 0)).into_owned()
}
/// The end of what an examination says, if it is not good.
pub fn verdict(trust: &Trust, raw: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let Some(answer) = trust.examine(raw) else {
        return Err("The certificate does not hold".into());
    };
    match answer.events.iter().find(|own| own.0 != 0) {
        None => Ok(answer.chain.into_iter().map(|own| own.0).collect()),
        Some((code, depth)) => Err(format!(
            "Certificate verification at depth = {depth} error = {code} ({})",
            explain(*code)
        )),
    }
}
/// Whether a certificate lets its key sign.
fn signs(own: &View) -> bool {
    let read = |raw| Der(raw).read(3)?.get(1).copied();
    own.extension(15)
        .is_none_or(|raw| read(raw).is_some_and(|bits| bits & 0x80 != 0))
}
impl Party {
    /// A message with what stands ahead of it and with its protection.
    pub fn make(&self, head: Head, kind: Kind, body: Vec<u8>, way: Way) -> crate::Result<Message> {
        let mut own = Message::new(head, kind, body);
        self.protect(&mut own, way)?;
        Ok(own)
    }
    /// Protect a message, which can have had another protection.
    pub fn protect(&self, own: &mut Message, way: Way) -> crate::Result<()> {
        own.protection = None;
        own.head.scheme = None;
        own.extra.clear();
        match way {
            Way::Bare => own.cover(),
            Way::Password => {
                let secret = self.secret.as_ref().map_or(&[][..], |own| &own.0);
                let digest = crate::cms::signed::identifier(self.digest, false)?;
                let how = sequence(&[
                    &value(4, &random()?),
                    &digest,
                    &der::integer(&ROUNDS.to_be_bytes()),
                    &sequence(&[&value(6, &self.mac.oid())]),
                ]);
                own.head.scheme = Some(sequence(&[&value(6, PASSWORD), &how]));
                own.head.from_key = self.reference.clone().or(own.head.from_key.take());
                own.cover();
                let code = Der::sequence(&how).and_then(|how| coded(secret, how, &own.covered));
                own.protection = code;
            }
            Way::Signature => {
                let Some((certificate, key)) = &self.hand else {
                    return crate::fail("");
                };
                let how = How {
                    digest: Some(self.digest),
                    ..How::default()
                };
                own.head.scheme = Some(how.scheme(key)?);
                let view = View::read(certificate);
                let id = view.as_ref().and_then(|own| own.key_id());
                own.head.from_key = id.map(<[u8]>::to_vec).or(self.reference.clone());
                own.cover();
                let algorithm = crate::keys::algorithm(key, &how)?;
                own.protection = Some(crate::keys::sign(key, algorithm, &own.covered)?);
                own.extra = self.chain.clone();
            }
        }
        for more in &self.extra {
            if !own.extra.contains(more) {
                own.extra.push(more.clone());
            }
        }
        Ok(())
    }
    /// How this side protects what it sends.
    pub fn way(&self) -> Way {
        match (&self.secret, &self.hand) {
            (Some(_), _) => Way::Password,
            (None, Some(_)) => Way::Signature,
            (None, None) => Way::Bare,
        }
    }
    /// What stands ahead of a message of this side, apart from its protection.
    pub fn head(&self, from: &[u8], to: &[u8], infos: Infos) -> crate::Result<Head> {
        Ok(Head {
            version: 2,
            from: general(from),
            to: general(to),
            time: Some(make::now()),
            from_key: self.reference.clone(),
            nonce: Some(random()?),
            infos,
            ..Head::default()
        })
    }
    /// Look at the protection of a message, which has some.
    pub fn check(&self, own: &Message) -> Result<(), Doubt> {
        let told = |doubt: Doubt| {
            let more = doubt.1.as_ref().map(|own| format!(":{own}"));
            let line = format!("CMP error: {}{}", doubt.0, more.unwrap_or_default());
            self.talk.say(ERROR, &line);
            if own.protection.is_some() {
                self.talk
                    .say(ERROR, "CMP error: error validating protection");
            }
            Err(doubt)
        };
        self.talk.debug("validating CMP message");
        let found = self.look(own);
        // A stranger's message leaves nothing here, and whoever sends many does not fill the memory.
        if self.keeps && found.is_ok() {
            let mut known = self.known.borrow_mut();
            let mut size: usize = known.iter().map(Vec::len).sum();
            for more in &own.extra {
                let fits = known.len() < KEPT && size + more.len() <= ROOM;
                if fits && !known.contains(more) {
                    size += more.len();
                    known.push(more.clone());
                }
            }
        }
        found.or_else(told)
    }
    fn look(&self, own: &Message) -> Result<(), Doubt> {
        let bare = |text| Err(Doubt(text, None));
        let (Some(scheme), Some(protection)) = (&own.head.scheme, &own.protection) else {
            return bare("missing protection");
        };
        let Some(algorithm) = Der::sequence(scheme) else {
            return bare("unknown algorithm id");
        };
        let mut how = algorithm;
        if how.oid() == Some(PASSWORD) {
            let Some(secret) = &self.secret else {
                let text = "no secret available for verifying PBM-based CMP message protection";
                self.talk.say(INFO, &format!("CMP info: {text}"));
                return bare("missing secret");
            };
            let code = how
                .seq()
                .and_then(|how| coded(&secret.0, how, &own.covered));
            if code.is_some_and(|own| bu_cipher::ct_eq(&own, protection)) {
                *self.sure.borrow_mut() = None;
                self.talk
                    .debug("successfully validated PBM-based CMP message protection");
                return Ok(());
            }
            let text = "verifying PBM-based CMP message protection failed";
            self.talk.say(WARNING, &format!("CMP warning: {text}"));
            return bare("wrong pbm value");
        }
        let signed = Signed {
            text: &own.covered,
            algorithm,
            signature: protection,
            spare: 0,
        };
        let from = directory(&own.head.from).unwrap_or_default();
        let from_key = own.head.from_key.as_deref();
        let fits = |raw: &[u8]| {
            let view = View::read(raw)?;
            let named = view.subject == from;
            let keyed = match (view.key_id(), from_key) {
                (Some(own), Some(told)) => own == told,
                _ => true,
            };
            (named && keyed).then_some(())
        };
        let unfit = |raw: &[u8]| {
            let view = View::read(raw).ok_or("")?;
            match () {
                () if !self.lenient && !signs(&view) => Err("missing key usage digitalsignature"),
                () if signed.made_by(view.info) != Some(true) => Err(""),
                () => Ok(()),
            }
        };
        if let Some(pinned) = &self.pinned {
            return match unfit(pinned) {
                Ok(()) => {
                    *self.sure.borrow_mut() = Some(pinned.clone());
                    let text = "signature-based CMP message protection using pinned server cert";
                    self.talk.debug(&format!("successfully validated {text}"));
                    Ok(())
                }
                Err("") => bare("srvcert does not validate msg"),
                Err(own) => bare(own),
            };
        }
        let mut others = own.extra.clone();
        others.extend(self.known.borrow().iter().cloned());
        let trusted = self.trust.as_ref().map(|own| own.trusted.clone());
        let mut all = others.clone();
        all.extend(trusted.unwrap_or_default());
        let mut missing = None;
        for (at, raw) in all.iter().enumerate() {
            if fits(raw).is_none() || all[..at].contains(raw) {
                continue;
            }
            match unfit(raw) {
                Ok(()) => {}
                Err("") => continue,
                Err(own) => {
                    missing = Some(own);
                    continue;
                }
            }
            let Some(trust) = &self.trust else {
                self.talk.say(WARNING, "CMP warning: no trusted store");
                continue;
            };
            match verdict(&trust.with(&others), raw) {
                Ok(_) => {
                    *self.sure.borrow_mut() = Some(raw.clone());
                    let text = "signature-based CMP message protection using trust store";
                    self.talk.debug(&format!("successfully validated {text}"));
                    return Ok(());
                }
                Err(own) => {
                    let head = "CMP error: certificate verification failed";
                    self.talk.say(ERROR, &format!("{head}:{own}"));
                }
            }
        }
        if let Some(own) = missing {
            return bare(own);
        }
        let key = from_key.map_or("<unavailable>".into(), digits);
        let text = format!(
            "for msg sender name = {} and for msg senderKID = {key}",
            shown(from)
        );
        Err(Doubt("no suitable sender cert", Some(text)))
    }
}
/// The three ways to protect a message, the first of which is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Bare,
    Password,
    Signature,
}
impl Way {
    /// How a message came, for an answer in the same way.
    pub fn of(own: &Message) -> Self {
        let scheme = own.head.scheme.as_deref().and_then(Der::sequence);
        match scheme.and_then(|mut own| own.oid()) {
            Some(PASSWORD) => Self::Password,
            Some(_) => Self::Signature,
            None => Self::Bare,
        }
    }
}

/// The way from a certificate to a root as far as these certificates lead, with it at first.
pub fn way_up(first: &[u8], others: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut chain = vec![first.to_vec()];
    while let Some(view) = chain.last().and_then(|own| View::read(own)) {
        if view.own_issuer() || chain.len() > 16 {
            break;
        }
        let next = others.iter().find(|raw| {
            let own = View::read(raw).filter(|own| own.subject == view.issuer);
            !chain.contains(raw)
                && own.is_some_and(|own| view.signed.made_by(own.info) == Some(true))
        });
        match next {
            Some(own) => chain.push(own.clone()),
            None => break,
        }
    }
    chain
}
/// The same without a root behind it, which the other side knows or does not believe.
pub fn way_up_to_root(first: &[u8], others: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut chain = way_up(first, others);
    let is_root = |own: &Vec<u8>| View::read(own).is_some_and(|own| own.own_issuer());
    if chain.len() > 1 && chain.last().is_some_and(is_root) {
        chain.pop();
    }
    chain
}
/// The digest that a certificate is signed with, which its hash has too (RFC 9810 section 5.3.18).
/// One whose signature names none goes with SHA-512, and the message then says so.
pub fn digest_of(raw: &[u8]) -> Option<(Digest, bool)> {
    let view = View::read(raw)?;
    let bits = x509::algorithm(view.signed.algorithm)?.bits();
    match bits {
        None => digests::named("sha512").map(|own| (own, true)),
        Some(bits) => {
            let mut all = digests::ALL.iter().copied();
            let own = all.find(|own| own.bits == bits && own.is_signed());
            own.map(|own| (own, false))
        }
    }
}
/// What a message about a kind of information calls it.
pub fn named(oid: &[u8]) -> String {
    match &short(oid)[..] {
        "" => dotted(oid),
        own => own.into(),
    }
}
/// The holder of a certificate in a line about it.
pub fn holder(raw: &[u8]) -> String {
    String::from_utf8_lossy(&trust::holder(raw, names::SLASHES)).into_owned()
}

#[test]
fn password_codes() {
    // What another program made of the password abcd, with several digests in both places.
    let names = [
        "pw-q1.der",
        "pw-p1.der",
        "pw2-q1.der",
        "pw2-p1.der",
        "pw3-q1.der",
    ];
    let all = include_str!("../../suite/fixtures/cmpfiles.json");
    let mut seen = Vec::new();
    for raw in crate::damaged::of(all, &names) {
        let own = Message::read(&raw).unwrap();
        let mut how = Der::sequence(own.head.scheme.as_ref().unwrap()).unwrap();
        assert_eq!(how.oid(), Some(PASSWORD));
        let how = how.seq().unwrap();
        assert_eq!(coded(b"abcd", how, &own.covered), own.protection);
        assert_ne!(coded(b"abce", how, &own.covered), own.protection);
        seen.push(own.protection.unwrap().len());
    }
    assert_eq!(seen, [20, 20, 32, 20, 64]);
}
