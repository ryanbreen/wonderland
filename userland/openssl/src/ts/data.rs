//! What goes between a time stamping authority and those who ask it: requests, answers, and the
//! statement about a time that a token holds (RFC 3161, with the change of RFC 5816).
use super::super::{
    cms::signed::{self, Signed, SIGNED},
    digests::Kind,
    names::SLASHES,
    text,
};
use bu_cipher::der::{self, sequence, value, Der};
use bu_tls::x509::{self, Extension, View};

/// The kind of content that a token signs.
pub const STAMP: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x04";

/// The digest of what gets a time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Imprint<'a> {
    /// The object identifier of the digest.
    pub kind: &'a [u8],
    pub hashed: &'a [u8],
}
impl<'a> Imprint<'a> {
    fn read(own: &mut Der<'a>) -> Option<Self> {
        let mut own = own.seq()?;
        let mut algorithm = x509::form::algorithm(&mut own)?;
        let imprint = Self {
            kind: algorithm.oid()?,
            hashed: own.read(4)?,
        };
        // The digests have no parameters, and NULL says the same.
        if algorithm.peek().is_some() {
            algorithm.read(5).filter(|own| own.is_empty())?;
        }
        algorithm.end()?;
        own.end()?;
        Some(imprint)
    }
    pub fn digest(&self) -> Option<Kind> {
        super::super::digests::named(&x509::short(self.kind)).filter(|own| !own.is_long())
    }
    /// Whether the value is as long as those of its digest are, as far as that one is known.
    pub fn fits(&self) -> bool {
        let digest = self.digest();
        digest.is_none_or(|own| own.bits == 8 * self.hashed.len())
    }
    pub fn der(&self) -> Vec<u8> {
        let algorithm = sequence(&[&value(6, self.kind), &[5, 0]]);
        sequence(&[&algorithm, &value(4, self.hashed)])
    }
    fn show(&self, out: &mut String) {
        *out += &format!("Hash Algorithm: {}\n", x509::long(self.kind));
        *out += &format!("Message data:\n{}", text::dump(self.hashed, 16, 4));
    }
}
/// A whole number with this tag that is not below zero.
fn count<'a>(own: &mut Der<'a>, tag: u8) -> Option<Option<&'a [u8]>> {
    if own.peek() != Some(tag) {
        return Some(None);
    }
    let raw = own.read(tag)?;
    let good = x509::form::is_whole(2, raw) && raw[0] < 128;
    good.then_some(Some(raw))
}
fn number(raw: Option<&[u8]>) -> String {
    raw.map_or("unspecified".into(), |raw| {
        format!("0x{}", text::serial(raw))
    })
}
fn extensions<'a>(own: &mut Der<'a>, tag: u8) -> Option<Vec<Extension<'a>>> {
    match own.peek() {
        Some(next) if next == tag => x509::extensions(Der(own.read(tag)?)),
        _ => Some(Vec::new()),
    }
}
fn show_extensions(out: String, all: &[Extension]) -> Vec<u8> {
    let mut out = (out + "Extensions:\n").into_bytes();
    for own in all {
        let mut one = Vec::new();
        text::extensions(&mut one, std::slice::from_ref(own), 0, 0);
        // The first line ends behind the colon here.
        if let Some(at) = one.iter().position(|byte| *byte == b'\n') {
            if one[..at].ends_with(b" ") {
                one.remove(at - 1);
            }
        }
        out.extend(one);
    }
    out
}
/// A GeneralizedTime, which can have a part of a second.
fn time(raw: &[u8]) -> String {
    let digits = Der(raw).read(24).unwrap_or_default();
    let Some(at) = digits.iter().position(|byte| *byte == b'.') else {
        return text::time(raw, false);
    };
    let part = digits[at..].strip_suffix(b"Z").unwrap_or_default();
    let whole = text::time(&value(24, &[&digits[..at], b"Z"].concat()), false);
    // The year and GMT stand behind the seconds.
    let good = part.len() > 1 && part[1..].iter().all(u8::is_ascii_digit);
    match whole.len().checked_sub(9) {
        Some(end) if good && !whole.starts_with("Bad") => {
            let part = String::from_utf8_lossy(part);
            format!("{}{part}{}", &whole[..end], &whole[end..])
        }
        _ => "Bad time value".into(),
    }
}

/// TimeStampReq.
pub struct Request<'a> {
    pub version: u32,
    pub imprint: Imprint<'a>,
    pub policy: Option<&'a [u8]>,
    pub nonce: Option<&'a [u8]>,
    /// Whether the answer should have the certificate of its signer.
    pub certificate: bool,
    pub extensions: Vec<Extension<'a>>,
}
impl<'a> Request<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let request = Self {
            version: own.number()?,
            imprint: Imprint::read(&mut own)?,
            policy: match own.peek() {
                Some(6) => Some(x509::form::oid(&mut own)?),
                _ => None,
            },
            nonce: count(&mut own, 2)?,
            certificate: own.flag()?,
            extensions: extensions(&mut own, 0xa0)?,
        };
        own.end()?;
        Some(request)
    }
    /// The same to write, without extensions.
    pub fn der(&self) -> Vec<u8> {
        let policy = self.policy.map(|own| value(6, own)).unwrap_or_default();
        let nonce = self.nonce.map(der::integer).unwrap_or_default();
        let certificate: &[u8] = if self.certificate { &[1, 1, 255] } else { &[] };
        let version = der::integer(&self.version.to_be_bytes());
        sequence(&[&version, &self.imprint.der(), &policy, &nonce, certificate])
    }
    pub fn show(&self) -> Vec<u8> {
        let mut out = format!("Version: {}\n", self.version);
        self.imprint.show(&mut out);
        let policy = self.policy.map_or("unspecified".into(), x509::long);
        out += &format!("Policy OID: {policy}\nNonce: {}\n", number(self.nonce));
        let certificate = if self.certificate { "yes" } else { "no" };
        out += &format!("Certificate required: {certificate}\n");
        show_extensions(out, &self.extensions)
    }
}

/// How far a time can be off, in seconds, thousandths, and millionths of one.
pub type Accuracy<'a> = [Option<&'a [u8]>; 3];
/// TSTInfo, the statement about a time.
pub struct Stamp<'a> {
    pub version: u32,
    pub policy: &'a [u8],
    pub imprint: Imprint<'a>,
    pub serial: &'a [u8],
    /// The time with its tag and its length.
    pub time: &'a [u8],
    pub accuracy: Option<Accuracy<'a>>,
    pub ordering: bool,
    pub nonce: Option<&'a [u8]>,
    /// The name of the authority, which is a GeneralName.
    pub authority: Option<&'a [u8]>,
    pub extensions: Vec<Extension<'a>>,
}
impl<'a> Stamp<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let stamp = Self {
            version: own.number()?,
            policy: own.oid()?,
            imprint: Imprint::read(&mut own)?,
            serial: count(&mut own, 2)??,
            time: own.element(24)?.0,
            accuracy: match own.peek() {
                Some(48) => {
                    let mut own = own.seq()?;
                    let parts = [
                        count(&mut own, 2)?,
                        count(&mut own, 0x80)?,
                        count(&mut own, 0x81)?,
                    ];
                    own.end()?;
                    Some(parts)
                }
                _ => None,
            },
            ordering: own.flag()?,
            nonce: count(&mut own, 2)?,
            authority: match own.peek() {
                Some(0xa0) => Some(own.read(0xa0)?),
                _ => None,
            },
            extensions: extensions(&mut own, 0xa1)?,
        };
        own.end()?;
        Some(stamp)
    }
    pub fn der(&self) -> Vec<u8> {
        let accuracy = self.accuracy.map(|parts| {
            let part = |at: usize, tag| {
                let raw = parts[at].map(der::integer);
                raw.map(|mut own| {
                    own[0] = tag;
                    own
                })
            };
            let parts = [part(0, 2), part(1, 0x80), part(2, 0x81)];
            value(
                48,
                &parts.into_iter().flatten().collect::<Vec<_>>().concat(),
            )
        });
        let nonce = self.nonce.map(der::integer).unwrap_or_default();
        let authority = self.authority.map(|own| value(0xa0, own));
        let ordering: &[u8] = if self.ordering { &[1, 1, 255] } else { &[] };
        sequence(&[
            &der::integer(&self.version.to_be_bytes()),
            &value(6, self.policy),
            &self.imprint.der(),
            &der::integer(self.serial),
            self.time,
            &accuracy.unwrap_or_default(),
            ordering,
            &nonce,
            &authority.unwrap_or_default(),
        ])
    }
    pub fn show(&self) -> Vec<u8> {
        let mut out = format!("Version: {}\n", self.version);
        out += &format!("Policy OID: {}\n", x509::long(self.policy));
        self.imprint.show(&mut out);
        out += &format!("Serial number: {}\n", number(Some(self.serial)));
        out += &format!("Time stamp: {}\n", time(self.time));
        out += "Accuracy: ";
        out += &match self.accuracy {
            None => "unspecified".into(),
            Some(parts) => {
                let [seconds, millis, micros] = parts.map(number);
                format!("{seconds} seconds, {millis} millis, {micros} micros")
            }
        };
        let ordering = if self.ordering { "yes" } else { "no" };
        out += &format!(
            "\nOrdering: {ordering}\nNonce: {}\nTSA: ",
            number(self.nonce)
        );
        let mut out = out.into_bytes();
        match self.authority {
            None => out.extend(b"unspecified"),
            Some(raw) => match Der(raw).read(0xa4) {
                Some(name) => {
                    out.extend(b"DirName:");
                    out.extend(SLASHES.show(name, 0));
                }
                None => {
                    let own = x509::extension("2.5.29.17", &value(48, raw));
                    out.extend(own.unwrap_or_else(|| b"unspecified".to_vec()));
                }
            },
        }
        out.push(b'\n');
        out.extend(show_extensions(String::new(), &self.extensions));
        out
    }
    /// Whether the authority that it names, if it does, is the holder of this certificate.
    pub fn is_by(&self, signer: &View) -> bool {
        let Some(name) = self.authority else {
            return true;
        };
        if Der(name).read(0xa4) == Some(signer.subject) {
            return true;
        }
        let others = signer.extension(17).and_then(Der::sequence);
        let others = others.and_then(|own| signed::each(own.0));
        others.is_some_and(|all| all.contains(&name))
    }
}

/// The codes of a status, with their names there and what the text of an answer says.
const STATES: [(&str, &str); 6] = [
    ("granted", "Granted."),
    ("grantedWithMods", "Granted with modifications."),
    ("rejection", "Rejected."),
    ("waiting", "Waiting."),
    ("revocationWarning", "Revocation warning."),
    ("revocationNotification", "Revoked."),
];
/// The bits of a failure.
const FAILURES: [(usize, &str, &str); 8] = [
    (
        0,
        "badAlg",
        "unrecognized or unsupported algorithm identifier",
    ),
    (2, "badRequest", "transaction not permitted or supported"),
    (
        5,
        "badDataFormat",
        "the data submitted has the wrong format",
    ),
    (
        14,
        "timeNotAvailable",
        "the TSA's time source is not available",
    ),
    (
        15,
        "unacceptedPolicy",
        "the requested TSA policy is not supported by the TSA",
    ),
    (
        16,
        "unacceptedExtension",
        "the requested extension is not supported by the TSA",
    ),
    (
        17,
        "addInfoNotAvailable",
        "the additional information requested could not be understood or is not available",
    ),
    (
        25,
        "systemFailure",
        "the request cannot be handled due to system failure",
    ),
];
/// PKIStatusInfo.
pub struct Status<'a> {
    pub code: u32,
    texts: Vec<&'a [u8]>,
    /// The bits, behind how many of the last ones do not count.
    failure: &'a [u8],
}
impl<'a> Status<'a> {
    fn read(mut own: Der<'a>) -> Option<Self> {
        let code = own.read(2)?;
        let mut status = Self {
            code: Der(&value(2, code)).number().unwrap_or(u32::MAX),
            texts: Vec::new(),
            failure: &[],
        };
        if own.peek() == Some(48) {
            let mut all = own.seq()?;
            while all.peek().is_some() {
                status.texts.push(all.read(12)?);
            }
        }
        if own.peek().is_some() {
            status.failure = own.read(3).filter(|own| !own.is_empty())?;
        }
        own.end()?;
        Some(status)
    }
    pub fn is_granted(&self) -> bool {
        self.code < 2
    }
    fn failures(&self) -> impl Iterator<Item = &'static (usize, &'static str, &'static str)> + '_ {
        FAILURES.iter().filter(|own| {
            let byte = self.failure.get(1 + own.0 / 8);
            byte.is_some_and(|byte| byte & 128 >> (own.0 % 8) != 0)
        })
    }
    fn show(&self) -> Vec<u8> {
        let or = |own: Vec<u8>| match own.is_empty() {
            true => b"unspecified".to_vec(),
            false => own,
        };
        let state = STATES.get(self.code as usize);
        let state = state.map_or("out of bounds", |own| own.1);
        let failures: Vec<_> = self.failures().map(|own| own.2.as_bytes()).collect();
        [
            format!("Status info:\nStatus: {state}\nStatus description: ").as_bytes(),
            &or(self.texts.join(&b"\n\t"[..])),
            b"\nFailure info: ",
            &or(failures.join(&b", "[..])),
            b"\n\n",
        ]
        .concat()
    }
    /// In one line for messages.
    pub fn line(&self) -> String {
        let or = |own: String| match own.is_empty() {
            true => "unspecified".into(),
            false => own,
        };
        let state = STATES.get(self.code as usize);
        let state = state.map_or("unknown code", |own| own.0);
        let failures: Vec<_> = self.failures().map(|own| own.1).collect();
        let texts = bu_tls::printable(&self.texts.join(&b'/'));
        let texts = or(String::from_utf8_lossy(&texts).into_owned());
        format!(
            "status code: {state}, status text: {texts}, failure codes: {}",
            or(failures.join(","))
        )
    }
}
/// The status of a refusal: its text, and the bit that says the same to a program.
pub fn refusal(text: &str, bit: Option<usize>) -> Vec<u8> {
    let text = sequence(&[&value(12, text.as_bytes())]);
    let failure = bit.map(|bit| {
        let mut own = vec![0; 2 + bit / 8];
        own[0] = 7 - (bit % 8) as u8;
        own[1 + bit / 8] = 128 >> (bit % 8);
        value(3, &own)
    });
    let failure = failure.unwrap_or_default();
    sequence(&[&sequence(&[&der::integer(&[2]), &text, &failure])])
}

/// What a token holds: the signature, and the statement.
pub struct Token<'a> {
    pub raw: &'a [u8],
    pub signed: Signed<'a>,
    pub stamp: Stamp<'a>,
}
impl<'a> Token<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let (kind, inside) = signed::kind(raw)?;
        let signed = Signed::read(inside.filter(|_| kind == SIGNED)?)?;
        let content = signed.content.filter(|_| signed.kind == STAMP)?;
        Some(Self {
            raw,
            stamp: Stamp::read(content)?,
            signed,
        })
    }
    /// An answer around it.
    pub fn granted(&self) -> Vec<u8> {
        sequence(&[&sequence(&[&der::integer(&[0])]), self.raw])
    }
}
/// TimeStampResp.
pub struct Answer<'a> {
    pub status: Status<'a>,
    pub token: Option<Token<'a>>,
}
impl<'a> Answer<'a> {
    /// None as well for one that grants a time and has none, or refuses and has one.
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let answer = Self {
            status: Status::read(own.seq()?)?,
            token: match own.peek() {
                None => None,
                Some(_) => Some(Token::read(own.element(48)?.0)?),
            },
        };
        own.end()?;
        (answer.status.is_granted() == answer.token.is_some()).then_some(answer)
    }
    pub fn show(&self) -> Vec<u8> {
        let stamp = match &self.token {
            Some(own) => own.stamp.show(),
            None => b"Not included.\n".to_vec(),
        };
        [&self.status.show()[..], b"TST info:\n", &stamp].concat()
    }
}
/// The first element of a file, which can have more behind it.
pub fn first(raw: &[u8]) -> Option<&[u8]> {
    Some({ Der(raw) }.element(48)?.0)
}

#[test]
fn lengths_of_digests() {
    use super::super::digests::ALL;
    let mut known = 0;
    for own in ALL.iter().filter(|own| !own.is_long()) {
        let Some(kind) = x509::named(own.name) else {
            continue;
        };
        let raw = [7; 65];
        let fits = |size| {
            let hashed = &raw[..size];
            Imprint {
                kind: &kind,
                hashed,
            }
            .fits()
        };
        let size = own.bits / 8;
        let near = [0, 1, size - 1, size, size + 1].map(fits);
        assert_eq!(near, [false, false, false, true, false], "{}", own.name);
        known += 1;
    }
    assert!(known > 12, "{known}");
}
