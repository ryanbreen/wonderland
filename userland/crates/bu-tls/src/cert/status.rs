//! The status of a certificate, which its issuer signs and the server passes
//! on (OCSP, RFC 6960, and RFC 6066 section 8), and the question about it.
use super::{signature_algorithm, Certificate, Der};
use bu_cipher::der::{sequence, value};

/// What a server's answer about the status of its certificate comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The server sent none.
    Missing,
    /// It is not an answer at all.
    Broken,
    /// The issuer's service gave no answer, for this reason (RFC 6960 section
    /// 4.2.1).
    Refused(u8),
    /// No one with the right to do so signed it.
    Unsigned,
    /// The server did not send the certificate of the issuer.
    NoIssuer,
    /// It is about other certificates.
    Other,
    /// It is too old, or not valid yet.
    Stale,
    Good,
    /// With the reason (RFC 5280 section 5.3.1), if there is one.
    Revoked(Option<u8>),
    Unknown,
}
/// How far the clocks can be apart.
const SKEW: i64 = 300;
const SHA1: &[u8] = b"\x2b\x0e\x03\x02\x1a";

fn sha1(text: &[u8]) -> Vec<u8> {
    let mut hash = bu_hash::new("sha1", None).expect("it exists");
    hash.update(text);
    hash.finish()
}

/// A certificate and that of its issuer, for a question to a responder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inquiry {
    pair: [Vec<u8>; 2],
}
/// What a responder says, and until when that holds, in seconds since 1970, if it says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: Status,
    pub until: Option<i64>,
}
impl Inquiry {
    /// One about a certificate, if that of its issuer is among the others.
    pub fn new(certificate: &[u8], others: &[Vec<u8>]) -> Option<Self> {
        let own = Certificate::parse(certificate)?;
        let issued = |raw: &&Vec<u8>| {
            let other = Certificate::parse(raw);
            other.is_some_and(|other| other.subject == own.issuer && own.signed_by(&other))
        };
        let issuer = others.iter().find(issued)?;
        Some(Self {
            pair: [certificate.to_vec(), issuer.clone()],
        })
    }
    /// The questions about each certificate of a path but the last one, whose issuer is behind it.
    pub(crate) fn along(path: &[Vec<u8>]) -> Vec<Self> {
        let pairs = path.windows(2);
        pairs
            .map(|pair| Self {
                pair: [pair[0].clone(), pair[1].clone()],
            })
            .collect()
    }
    /// What tells it from all others.
    pub fn id(&self) -> Vec<u8> {
        self.pair.concat()
    }
    /// The URL of the responder that the certificate names (RFC 5280 section 4.2.2.1).
    pub fn responder(&self) -> Option<&[u8]> {
        Certificate::parse(&self.pair[0])?.responder
    }
    /// CertID (section 4.1.1), which every responder knows with SHA-1.
    fn name(&self) -> Option<Vec<u8>> {
        let (own, issuer) = (
            Certificate::parse(&self.pair[0])?,
            Certificate::parse(&self.pair[1])?,
        );
        Some(sequence(&[
            &sequence(&[&value(6, SHA1), &value(5, &[])]),
            &value(4, &sha1(own.issuer)),
            &value(4, &sha1(issuer.point)),
            &value(2, own.serial),
        ]))
    }
    /// OCSPRequest (section 4.1.1), without a nonce (RFC 8954): most responders sign their answers
    /// ahead of the questions, and leave it out.
    pub fn request(&self) -> Vec<u8> {
        let name = self.name().unwrap_or_default();
        sequence(&[&sequence(&[&sequence(&[&sequence(&[&name])])])])
    }
    /// Read an answer. Without IS_CHECKED, nobody looks at who signed it.
    pub fn answer(&self, raw: &[u8], is_checked: bool) -> Answer {
        let now = super::now().unwrap_or(0);
        answer(raw, &self.pair, now, is_checked)
    }
}

/// Read an answer about the first certificate of a chain that is trusted.
/// `chain` is what the server sent.
pub(crate) fn status(raw: &[u8], chain: &[Vec<u8>], now: i64) -> Status {
    answer(raw, chain, now, true).status
}
pub(super) fn answer(raw: &[u8], chain: &[Vec<u8>], now: i64, is_checked: bool) -> Answer {
    let mut until = None;
    let mut read = || {
        let mut seq = Der::sequence(raw)?;
        match seq.read(10)? {
            [0] => read(seq, chain, now, is_checked, &mut until),
            [why] => Some(Status::Refused(*why)),
            _ => None,
        }
    };
    Answer {
        status: read().unwrap_or(Status::Broken),
        until,
    }
}
/// ResponseBytes (section 4.2.1), or None if it has another form.
fn read(
    mut seq: Der,
    chain: &[Vec<u8>],
    now: i64,
    is_checked: bool,
    end: &mut Option<i64>,
) -> Option<Status> {
    let mut bytes = Der::sequence(seq.read(0xa0)?)?;
    if bytes.oid()? != b"\x2b\x06\x01\x05\x05\x07\x30\x01\x01" {
        return None;
    }
    let mut basic = Der::sequence(bytes.read(4)?)?;
    let (signed, data) = basic.element(48)?;
    let algorithm = signature_algorithm(basic.seq()?);
    let signature = basic.aligned_bits()?;
    let mut own = Vec::new();
    if basic.peek() == Some(0xa0) {
        let mut list = Der::sequence(basic.read(0xa0)?)?;
        while let Some((raw, _)) = list.element(48) {
            own.push(raw);
        }
    }

    let mut data = Der(data);
    if data.peek() == Some(0xa0) {
        data.read(0xa0)?;
    }
    let (named, responder) = match data.peek()? {
        0xa1 => (true, data.read(0xa1)?),
        _ => (false, Der(data.read(0xa2)?).read(4)?),
    };
    data.time()?;
    let mut answers = data.seq()?;

    // Section 4.2.2.2: the issuer itself, or someone with a certificate from
    // the issuer for this. The key that signed the server's certificate is what
    // makes another one of the chain its issuer.
    let leaf = Certificate::parse(chain.first()?)?;
    let sent: Vec<_> = chain
        .iter()
        .filter_map(|raw| Certificate::parse(raw))
        .collect();
    let fits = |c: &&Certificate| c.subject == leaf.issuer && leaf.signed_by(c);
    let issuer = sent.iter().find(fits);
    let is = |c: &Certificate| match named {
        true => c.subject == responder,
        false => sha1(c.point).as_slice() == responder,
    };
    let own: Vec<_> = own
        .into_iter()
        .take(8)
        .filter_map(Certificate::parse)
        .collect();
    let parties = own.iter().chain(&sent);
    let signer = parties
        .into_iter()
        .find(|c| algorithm.is_some_and(|alg| is(c) && c.key.verifies(alg, signed, signature)));
    let issuer = match (signer, issuer) {
        (_, Some(issuer)) if !is_checked => issuer,
        (None, _) => return Some(Status::Unsigned),
        (Some(signer), issuer) => {
            // Without the issuer, nothing tells whether the signer may do this. Its
            // name alone decides which of the two answers fits.
            let delegate = signer.responds && signer.issuer == leaf.issuer;
            let current = signer.start <= now && now <= signer.end;
            let Some(issuer) = issuer else {
                let may = current && (signer.subject == leaf.issuer || delegate);
                return Some(if may {
                    Status::NoIssuer
                } else {
                    Status::Unsigned
                });
            };
            let itself = signer.info == issuer.info;
            if !current || !(itself || delegate && signer.signed_by(issuer)) {
                return Some(Status::Unsigned);
            }
            issuer
        }
    };

    let (name, key) = (sha1(leaf.issuer), sha1(issuer.point));
    while answers.peek().is_some() {
        let mut answer = answers.seq()?;
        let mut id = answer.seq()?;
        let hash = id.seq()?.oid()?;
        let same = (id.read(4)?, id.read(4)?) == (&name, &key);
        if hash != SHA1 || !same || id.read(2)? != leaf.serial {
            continue;
        }
        let state = match answer.peek()? {
            0x80 => {
                answer.read(0x80)?;
                Status::Good
            }
            0xa1 => {
                let mut why = Der(answer.read(0xa1)?);
                why.time()?;
                let why = why.read(0xa0).and_then(|why| Der(why).read(10));
                Status::Revoked(why.and_then(|why| why.first().copied()))
            }
            _ => {
                answer.read(0x82)?;
                Status::Unknown
            }
        };
        let from = answer.time()?;
        let until = match answer.peek() {
            Some(0xa0) => Some(Der(answer.read(0xa0)?).time()?),
            _ => None,
        };
        *end = until;
        let late = until.is_some_and(|until| until < now - SKEW || until < from);
        return Some(if from > now + SKEW || late {
            Status::Stale
        } else {
            state
        });
    }
    Some(Status::Other)
}
