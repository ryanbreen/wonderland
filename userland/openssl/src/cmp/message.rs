//! Messages of the Certificate Management Protocol (RFC 9810 section 5 and appendix F), and the
//! requests for certificates in them (RFC 4211).
use super::super::ca;
use bu_cipher::der::{self, sequence, value, Der};
use bu_tls::x509::{Signed, View};

/// The bodies in the order of their numbers, by the names that messages about them have.
const KINDS: [&str; 27] = [
    "IR", "IP", "CR", "CP", "P10CR", "POPDECC", "POPDECR", "KUR", "KUP", "KRR", "KRP", "RR", "RP",
    "CCR", "CCP", "CKUANN", "CANN", "RANN", "CRLANN", "PKICONF", "NESTED", "GENM", "GENP", "ERROR",
    "CERTCONF", "POLLREQ", "POLLREP",
];
/// The number of a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind(pub u8);
impl Kind {
    pub const IR: Self = Self(0);
    pub const CR: Self = Self(2);
    pub const P10CR: Self = Self(4);
    pub const KUR: Self = Self(7);
    pub const RR: Self = Self(11);
    pub const CONFIRMED: Self = Self(19);
    pub const GENM: Self = Self(21);
    pub const ERROR: Self = Self(23);
    pub const CONFIRM: Self = Self(24);
    pub const POLL: Self = Self(25);
    pub const POLLED: Self = Self(26);
    pub fn name(self) -> &'static str {
        KINDS[usize::from(self.0)]
    }
    /// What answers it.
    pub fn answer(self) -> Self {
        match self {
            Self::P10CR => Self(3),
            Self::CONFIRM => Self::CONFIRMED,
            own => Self(own.0 + 1),
        }
    }
    /// Whether it begins something, and goes on with nothing.
    pub fn begins(self) -> bool {
        matches!(
            self,
            Self::IR | Self::CR | Self::P10CR | Self::KUR | Self::RR | Self::GENM | Self::ERROR
        )
    }
}

/// id-it, with the last number of each kind of information (section 5.3.19).
const INFO: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x04";
pub fn info(last: u8) -> Vec<u8> {
    [INFO, &[last]].concat()
}
pub const IMPLICIT: u8 = 13;
pub const CA_CERTIFICATES: u8 = 17;
pub const ROOT_UPDATE: u8 = 18;
pub const TEMPLATE: u8 = 19;
pub const ROOT: u8 = 20;
pub const PROFILE: u8 = 21;
pub const LIST_STATUS: u8 = 22;
pub const LISTS: u8 = 23;
/// id-regCtrl-oldCertID (RFC 4211 section 6.5).
pub const OLD: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x05\x01\x05";
/// Each InfoTypeAndValue: what it is, and its value as it is encoded, or nothing.
pub type Infos = Vec<(Vec<u8>, Vec<u8>)>;

/// What stands ahead of the body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub version: u32,
    /// Two names of the kind GeneralName.
    pub from: Vec<u8>,
    pub to: Vec<u8>,
    pub time: Option<i64>,
    /// An AlgorithmIdentifier.
    pub scheme: Option<Vec<u8>>,
    /// The identifiers of the keys of the two.
    pub from_key: Option<Vec<u8>>,
    pub to_key: Option<Vec<u8>>,
    pub transaction: Option<Vec<u8>>,
    pub nonce: Option<Vec<u8>>,
    /// The nonce of the message that this one answers.
    pub answers: Option<Vec<u8>>,
    /// Text for people, as it is encoded.
    pub text: Option<Vec<u8>>,
    pub infos: Infos,
}
/// A name of a directory as a GeneralName.
pub fn general(name: &[u8]) -> Vec<u8> {
    value(0xa4, name)
}
/// The other way.
pub fn directory(raw: &[u8]) -> Option<&[u8]> {
    Der(raw).read(0xa4)
}
fn any<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    let tag = own.peek()?;
    Some(own.element(tag)?.0)
}
/// What stands inside of this tag, if that comes next.
fn within<'a>(own: &mut Der<'a>, tag: u8) -> Option<Option<Der<'a>>> {
    match own.peek() {
        Some(next) if next == tag => own.read(tag).map(|own| Some(Der(own))),
        _ => Some(None),
    }
}
/// Each element of a sequence.
fn each<'a, T>(mut own: Der<'a>, read: impl Fn(Der<'a>) -> Option<T>) -> Option<Vec<T>> {
    let mut all = Vec::new();
    while own.peek().is_some() {
        all.push(read(own.seq()?)?);
    }
    Some(all)
}
fn pair(mut own: Der) -> Option<(Vec<u8>, Vec<u8>)> {
    let kind = own.oid()?.to_vec();
    let more = match own.peek() {
        None => Vec::new(),
        Some(_) => any(&mut own)?.to_vec(),
    };
    own.end()?;
    Some((kind, more))
}
pub fn infos(all: &Infos) -> Vec<u8> {
    let one = |own: &(Vec<u8>, Vec<u8>)| sequence(&[&value(6, &own.0), &own.1]);
    value(48, &all.iter().map(one).collect::<Vec<_>>().concat())
}
impl Head {
    fn read(mut own: Der) -> Option<Self> {
        let mut head = Self {
            version: own.number()?,
            from: any(&mut own)?.to_vec(),
            to: any(&mut own)?.to_vec(),
            ..Self::default()
        };
        if let Some(mut own) = within(&mut own, 0xa0)? {
            head.time = Some(own.time()?);
        }
        if let Some(mut own) = within(&mut own, 0xa1)? {
            head.scheme = Some(own.element(48)?.0.to_vec());
        }
        let strings = [
            &mut head.from_key,
            &mut head.to_key,
            &mut head.transaction,
            &mut head.nonce,
            &mut head.answers,
        ];
        for (tag, place) in (0xa2..).zip(strings) {
            if let Some(mut own) = within(&mut own, tag)? {
                *place = Some(own.read(4)?.to_vec());
            }
        }
        if let Some(own) = within(&mut own, 0xa7)? {
            head.text = Some(own.0.to_vec());
        }
        if let Some(mut inner) = within(&mut own, 0xa8)? {
            head.infos = each(inner.seq()?, pair)?;
        }
        own.end()?;
        Some(head)
    }
    fn der(&self) -> Vec<u8> {
        let mut parts = vec![
            der::integer(&self.version.to_be_bytes()),
            self.from.clone(),
            self.to.clone(),
        ];
        parts.extend(self.time.map(|own| value(0xa0, &ca::long_time(own))));
        parts.extend(self.scheme.as_ref().map(|own| value(0xa1, own)));
        let strings = [
            &self.from_key,
            &self.to_key,
            &self.transaction,
            &self.nonce,
            &self.answers,
        ];
        for (tag, own) in (0xa2..).zip(strings) {
            parts.extend(own.as_ref().map(|own| value(tag, &value(4, own))));
        }
        parts.extend(self.text.as_ref().map(|own| value(0xa7, own)));
        if !self.infos.is_empty() {
            parts.push(value(0xa8, &infos(&self.infos)));
        }
        value(48, &parts.concat())
    }
    pub fn has(&self, last: u8) -> bool {
        self.infos.iter().any(|own| own.0 == info(last))
    }
}

/// PKIMessage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub head: Head,
    pub kind: Kind,
    /// What is inside of the tag of the body.
    pub body: Vec<u8>,
    /// What is protected, as it came.
    pub covered: Vec<u8>,
    pub protection: Option<Vec<u8>>,
    /// Certificates that may help to check it.
    pub extra: Vec<Vec<u8>>,
}
impl Message {
    pub fn new(head: Head, kind: Kind, body: Vec<u8>) -> Self {
        let mut own = Self {
            head,
            kind,
            body,
            covered: Vec::new(),
            protection: None,
            extra: Vec::new(),
        };
        own.cover();
        own
    }
    /// Take what is protected from the parts, after one of them changed.
    pub fn cover(&mut self) {
        let body = value(0xa0 | self.kind.0, &self.body);
        self.covered = sequence(&[&self.head.der(), &body]);
    }
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let (head_raw, head) = own.element(48)?;
        let tag = own.peek()?;
        let kind = tag.checked_sub(0xa0).filter(|own| *own < 27)?;
        let (body_raw, body) = own.element(tag)?;
        let mut inside = Der(body);
        any(&mut inside)?;
        inside.end()?;
        let protection = match within(&mut own, 0xa0)? {
            Some(mut inner) => Some(inner.aligned_bits()?.to_vec()),
            None => None,
        };
        let mut extra = Vec::new();
        if let Some(mut inner) = within(&mut own, 0xa1)? {
            let mut list = inner.seq()?;
            while list.peek().is_some() {
                let own = any(&mut list)?;
                // Another kind of certificate has a tag of its own (RFC 9810 appendix F).
                if own[0] == 48 {
                    View::read(own)?;
                    extra.push(own.to_vec());
                }
            }
        }
        own.end()?;
        Some(Self {
            head: Head::read(Der(head))?,
            kind: Kind(kind),
            body: body.to_vec(),
            covered: sequence(&[head_raw, body_raw]),
            protection,
            extra,
        })
    }
    pub fn der(&self) -> Vec<u8> {
        let mut parts = Der(&self.covered).read(48).unwrap_or_default().to_vec();
        if let Some(own) = &self.protection {
            parts.extend(value(0xa0, &value(3, &[&[0], &own[..]].concat())));
        }
        if !self.extra.is_empty() {
            parts.extend(value(0xa1, &value(48, &self.extra.concat())));
        }
        value(48, &parts)
    }
}

/// PKIFreeText.
pub fn text(all: &[&str]) -> Vec<u8> {
    let all: Vec<_> = all.iter().map(|own| value(12, own.as_bytes())).collect();
    value(48, &all.concat())
}
/// Lines that came from someone else, without what a terminal takes for a command.
fn free(mut own: Der) -> Option<Vec<String>> {
    let mut all = Vec::new();
    while own.peek().is_some() {
        let line = bu_tls::printable(own.read(12)?);
        all.push(String::from_utf8_lossy(&line).into_owned());
    }
    Some(all)
}

/// PKIStatusInfo (section 5.2.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub code: u32,
    pub texts: Vec<String>,
    /// PKIFailureInfo, whose first bit is the lowest one here.
    pub failure: Option<u32>,
}
pub const ACCEPTED: u32 = 0;
pub const WITH_CHANGES: u32 = 1;
pub const REJECTION: u32 = 2;
pub const WAITING: u32 = 3;
pub const REVOCATION_SOON: u32 = 4;
pub const REVOKED: u32 = 5;
pub const KEY_UPDATED: u32 = 6;
/// The names of the bits.
const FAILURES: [&str; 27] = [
    "badAlg",
    "badMessageCheck",
    "badRequest",
    "badTime",
    "badCertId",
    "badDataFormat",
    "wrongAuthority",
    "incorrectData",
    "missingTimeStamp",
    "badPOP",
    "certRevoked",
    "certConfirmed",
    "wrongIntegrity",
    "badRecipientNonce",
    "timeNotAvailable",
    "unacceptedPolicy",
    "unacceptedExtension",
    "addInfoNotAvailable",
    "badSenderNonce",
    "badCertTemplate",
    "signerNotTrusted",
    "transactionIdInUse",
    "unsupportedVersion",
    "notAuthorized",
    "systemUnavail",
    "systemFailure",
    "duplicateCertReq",
];
pub const BAD_REQUEST: u32 = 1 << 2;
pub const INCORRECT: u32 = 1 << 7;
pub const BAD_PROOF: u32 = 1 << 9;
/// How many bits have a name.
pub const BITS: usize = FAILURES.len();
impl Status {
    pub fn new(code: u32) -> Self {
        Self {
            code,
            ..Self::default()
        }
    }
    pub fn rejection(failure: u32, text: &str) -> Self {
        Self {
            code: REJECTION,
            texts: vec![text.into()],
            failure: Some(failure),
        }
    }
    /// From what is inside of the sequence.
    fn read(mut own: Der) -> Option<Self> {
        let mut status = Self::new(own.number()?);
        if own.peek() == Some(48) {
            status.texts = free(own.seq()?)?;
        }
        if own.peek().is_some() {
            let (unused, bits) = own.read(3)?.split_first()?;
            if *unused > 7 || (*unused > 0 && bits.is_empty()) {
                return None;
            }
            let bit = |at: usize| {
                bits.get(at / 8)
                    .is_some_and(|own| own & 128 >> (at % 8) != 0)
            };
            let set = (0..32).filter(|at| bit(*at));
            status.failure = Some(set.fold(0, |all, at| all | 1 << at));
        }
        own.end()?;
        Some(status)
    }
    pub fn der(&self) -> Vec<u8> {
        let mut parts = der::integer(&self.code.to_be_bytes());
        if !self.texts.is_empty() {
            let texts: Vec<_> = self.texts.iter().map(|own| &own[..]).collect();
            parts.extend(text(&texts));
        }
        if let Some(failure) = self.failure {
            // The zeros at the end do not count (X.690 section 11.2.2).
            let size = 32 - failure.leading_zeros() as usize;
            let mut bits = vec![(size.div_ceil(8) * 8 - size) as u8];
            bits.resize(1 + size.div_ceil(8), 0);
            for at in (0..size).filter(|at| failure >> at & 1 != 0) {
                bits[1 + at / 8] |= 128 >> (at % 8);
            }
            parts.extend(value(3, &bits));
        }
        value(48, &parts)
    }
    /// The status in words, if it is one.
    fn word(&self) -> Option<&'static str> {
        let words = [
            "accepted",
            "granted with modifications",
            "rejection",
            "waiting",
            "revocation warning - a revocation of the cert is imminent",
            "revocation notification - a revocation of the cert has occurred",
            "key update warning - update already done for the cert",
        ];
        words.get(self.code as usize).copied()
    }
    /// Whether RFC 9810 knows it.
    pub fn is_known(&self) -> bool {
        self.word().is_some()
    }
    /// All of it for a line about it.
    pub fn show(&self) -> String {
        let Some(word) = self.word() else {
            return format!("PKIStatus: invalid={}", self.code);
        };
        let mut out = format!("PKIStatus: {word}");
        match self.failure.filter(|own| *own != 0) {
            Some(failure) => {
                let set = (0..32).filter(|at| failure >> at & 1 != 0);
                let names = set.map(|at| match FAILURES.get(at) {
                    Some(own) => own.to_string(),
                    None => format!("bit {at}"),
                });
                out += &format!("; PKIFailureInfo: {}", names.collect::<Vec<_>>().join(", "));
            }
            None if self.code > WITH_CHANGES => out += "; <no failure info>",
            None => {}
        }
        let texts: Vec<_> = self.texts.iter().map(|own| format!("\"{own}\"")).collect();
        if !texts.is_empty() {
            let end = if texts.len() > 1 { "s" } else { "" };
            out += &format!("; StatusString{end}: {}", texts.join(", "));
        }
        out
    }
}
/// ErrorMsgContent (section 5.3.21): the status, a number, and lines about it.
pub fn failure(status: &Status, code: u64, details: &[&str]) -> Vec<u8> {
    let details = match details {
        [] => Vec::new(),
        own => text(own),
    };
    sequence(&[&status.der(), &der::integer(&code.to_be_bytes()), &details])
}
pub fn read_failure(raw: &[u8]) -> Option<(Status, Option<Vec<u8>>, Vec<String>)> {
    let mut own = Der::sequence(raw)?;
    let status = Status::read(own.seq()?)?;
    let code = match own.peek() {
        Some(2) => Some(own.read(2)?.to_vec()),
        _ => None,
    };
    let details = match own.peek() {
        Some(_) => free(own.seq()?)?,
        None => Vec::new(),
    };
    own.end()?;
    Some((status, code, details))
}

/// CertResponse (section 5.3.4). Its parts are as they are encoded.
#[derive(Clone, Debug, Default)]
pub struct Response {
    /// What an INTEGER with the number of the request holds.
    pub id: Vec<u8>,
    pub status: Status,
    /// CertOrEncCert.
    pub certificate: Option<Vec<u8>>,
    /// EncryptedKey.
    pub key: Option<Vec<u8>>,
}
/// CertRepMessage: certificates of authorities, and the answers.
pub fn responses(raw: &[u8]) -> Option<(Vec<Vec<u8>>, Vec<Response>)> {
    let mut own = Der::sequence(raw)?;
    let mut authorities = Vec::new();
    if let Some(mut inner) = within(&mut own, 0xa1)? {
        authorities = certificates(&mut inner)?;
    }
    let all = each(own.seq()?, |mut own| {
        let mut one = Response {
            id: own.read(2)?.to_vec(),
            status: Status::read(own.seq()?)?,
            ..Response::default()
        };
        if own.peek() == Some(48) {
            let mut both = own.seq()?;
            one.certificate = Some(any(&mut both)?.to_vec());
            if let Some(own) = within(&mut both, 0xa0)? {
                one.key = Some(own.0.to_vec());
            }
        }
        Some(one)
    })?;
    own.end()?;
    Some((authorities, all))
}
/// A sequence of certificates.
pub fn certificates(own: &mut Der) -> Option<Vec<Vec<u8>>> {
    let mut list = own.seq()?;
    let mut all = Vec::new();
    while list.peek().is_some() {
        let own = list.element(48)?.0;
        View::read(own)?;
        all.push(own.to_vec());
    }
    Some(all)
}
pub fn response(authorities: &[Vec<u8>], one: &Response) -> Vec<u8> {
    let authorities = match authorities {
        [] => Vec::new(),
        own => value(0xa1, &value(48, &own.concat())),
    };
    let both = one.certificate.as_ref().map(|own| {
        let key = one.key.as_ref().map(|own| value(0xa0, own));
        sequence(&[own, &key.unwrap_or_default()])
    });
    let id = value(2, &one.id);
    let one = sequence(&[&id, &one.status.der(), &both.unwrap_or_default()]);
    sequence(&[&authorities, &sequence(&[&one])])
}

/// CertTemplate (RFC 4211 section 5), whose fields all may be missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Template<'a> {
    pub serial: Option<&'a [u8]>,
    pub issuer: Option<&'a [u8]>,
    pub subject: Option<&'a [u8]>,
    /// What is inside of a SubjectPublicKeyInfo.
    pub key: Option<&'a [u8]>,
    /// From what is inside of Extensions.
    pub extensions: &'a [u8],
}
impl<'a> Template<'a> {
    pub fn read(mut own: Der<'a>) -> Option<Self> {
        let mut all = Self::default();
        let mut last = None;
        while let Some(tag) = own.peek() {
            let inside = own.read(tag)?;
            let at = tag & 31;
            if tag & 0xc0 != 0x80 || at > 9 || last.is_some_and(|own| own >= at) {
                return None;
            }
            last = Some(at);
            match tag {
                0x81 => all.serial = Some(inside),
                0xa3 => all.issuer = Some(inside),
                0xa5 => all.subject = Some(inside),
                0xa6 => all.key = Some(inside),
                0xa9 => all.extensions = inside,
                _ => {}
            }
        }
        Some(all)
    }
    /// All of it, with the times from and until, if there are any.
    pub fn der(&self, times: Option<(i64, i64)>) -> Vec<u8> {
        let mut parts = Vec::new();
        parts.extend(self.serial.map(|own| value(0x81, own)));
        parts.extend(self.issuer.map(|own| value(0xa3, own)));
        parts.extend(times.map(|(from, until)| {
            let [from, until] = [from, until].map(super::super::make::time);
            let both = [value(0xa0, &from), value(0xa1, &until)].concat();
            value(0xa4, &both)
        }));
        parts.extend(self.subject.map(|own| value(0xa5, own)));
        parts.extend(self.key.map(|own| value(0xa6, own)));
        if !self.extensions.is_empty() {
            parts.push(value(0xa9, self.extensions));
        }
        value(48, &parts.concat())
    }
}
/// How someone shows to have the key (RFC 4211 section 4).
#[derive(Clone, Copy)]
pub enum Proof<'a> {
    /// Whoever sends the request looked at it.
    Verified,
    /// A signature of the request.
    Signed(Signed<'a>),
    Other,
}
/// CertReqMsg.
pub struct Wanted<'a> {
    pub id: &'a [u8],
    pub template: Template<'a>,
    pub proof: Option<Proof<'a>>,
}
/// The first request of CertReqMessages, which has no other one (RFC 9483 section 4.1.1).
pub fn wanted(raw: &[u8]) -> Option<Wanted<'_>> {
    let mut all = Der::sequence(raw)?;
    let mut own = all.seq()?;
    all.end()?;
    let (text, inside) = own.element(48)?;
    let mut request = Der(inside);
    let (id, template) = (request.read(2)?, Template::read(request.seq()?)?);
    let proof = match own.peek() {
        Some(tag) if tag & 0xc0 == 0x80 => {
            let mut inside = Der(own.read(tag)?);
            Some(match tag {
                0x80 => Proof::Verified,
                0xa1 if inside.peek() == Some(48) => Proof::Signed(Signed {
                    text,
                    algorithm: inside.seq()?,
                    signature: inside.aligned_bits()?,
                    spare: 0,
                }),
                _ => Proof::Other,
            })
        }
        _ => None,
    };
    Some(Wanted {
        id,
        template,
        proof,
    })
}

/// CertStatus (RFC 9810 section 5.3.18): the hash, the number, and the status of a certificate that
/// came. `digest` tells which hash it is where the signature of the certificate does not.
pub fn confirmation(hash: &[u8], id: &[u8], status: &Status, digest: Option<Vec<u8>>) -> Vec<u8> {
    let digest = digest.map(|own| value(0xa0, &own)).unwrap_or_default();
    let one = [&value(4, hash), &value(2, id), &status.der(), &digest];
    sequence(&[&sequence(&one.map(|own| &own[..]))])
}
/// The hash, the status, and the digest if it is named.
pub fn read_confirmation(raw: &[u8]) -> Option<(Vec<u8>, Status, Option<Vec<u8>>)> {
    let mut own = Der::sequence(raw)?.seq()?;
    let hash = own.read(4)?.to_vec();
    own.read(2)?;
    let status = match own.peek() {
        Some(48) => Status::read(own.seq()?)?,
        _ => Status::new(ACCEPTED),
    };
    let digest = match within(&mut own, 0xa0)? {
        Some(mut own) => Some(own.seq()?.oid()?.to_vec()),
        None => None,
    };
    Some((hash, status, digest))
}
/// PollReqContent, and with a time PollRepContent (section 5.3.22).
pub fn poll(id: &[u8], after: Option<u32>) -> Vec<u8> {
    let after = after.map(|own| der::integer(&own.to_be_bytes()));
    sequence(&[&sequence(&[&value(2, id), &after.unwrap_or_default()])])
}
/// The number of a request, and how many seconds to wait.
pub fn read_poll(raw: &[u8]) -> Option<(Vec<u8>, Option<u64>)> {
    let mut own = Der::sequence(raw)?.seq()?;
    let id = own.read(2)?.to_vec();
    let after = match own.peek() {
        Some(2) => Some(own.long()?),
        _ => None,
    };
    Some((id, after))
}
/// RevRepContent (section 5.3.10): the first status, and which certificate it is about, by the
/// issuer as a GeneralName and the serial number.
pub type Revoked = (Status, Option<(Vec<u8>, Vec<u8>)>);
pub fn read_revoked(raw: &[u8]) -> Option<Revoked> {
    let mut own = Der::sequence(raw)?;
    let all = each(own.seq()?, Status::read)?;
    let mut which = None;
    if let Some(mut inner) = within(&mut own, 0xa0)? {
        let mut one = inner.seq()?.seq()?;
        which = Some((any(&mut one)?.to_vec(), one.read(2)?.to_vec()));
    }
    Some((all.into_iter().next()?, which))
}
pub fn revoked(status: &Status, which: Option<(&[u8], &[u8])>) -> Vec<u8> {
    let which = which.map(|(issuer, serial)| {
        let id = sequence(&[&general(issuer), &value(2, serial)]);
        value(0xa0, &sequence(&[&id]))
    });
    sequence(&[&sequence(&[&status.der()]), &which.unwrap_or_default()])
}
/// GenMsgContent and GenRepContent.
pub fn read_infos(raw: &[u8]) -> Option<Infos> {
    each(Der::sequence(raw)?, pair)
}
