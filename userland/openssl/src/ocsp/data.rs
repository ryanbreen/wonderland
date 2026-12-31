//! What a request and a response hold (RFC 6960 section 4), to read, to make, and as text.
use crate::{
    digests::Kind,
    ext,
    make::How,
    names::Look,
    text::{self, broken, Parts},
    Result,
};
use bu_cipher::{
    der::{sequence, value, Der},
    pem,
    private::Private,
};
use bu_tls::x509::{self, integer, long, Extension, Signed, View};
use std::fmt::Write as _;

/// The response that every client knows, and the extension that ties a response to its request.
const BASIC: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x30\x01\x01";
pub const NONCE: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x30\x01\x02";

/// How names stand in this text.
fn look() -> Look {
    Look::read("oneline").unwrap_or(crate::names::USUAL)
}
/// All that stands in a sequence, each part with its tag and length.
fn parts<'a>(mut own: Der<'a>, tag: u8) -> Option<Vec<&'a [u8]>> {
    let mut all = Vec::new();
    while own.peek().is_some() {
        all.push(own.element(tag)?.0);
    }
    Some(all)
}
/// What is inside a field that has its own number, if it is there.
fn field<'a>(own: &mut Der<'a>, tag: u8) -> Option<Option<&'a [u8]>> {
    match own.peek() {
        Some(next) if next == tag => Some(Some(own.read(tag)?)),
        _ => Some(None),
    }
}
fn extensions<'a>(own: &mut Der<'a>, tag: u8) -> Option<Vec<Extension<'a>>> {
    match field(own, tag)? {
        Some(raw) => x509::extensions(Der::sequence(raw)?),
        None => Some(Vec::new()),
    }
}
fn version(own: &mut Der) -> Option<u32> {
    match field(own, 0xa0)? {
        Some(raw) => Der(raw).number(),
        None => Some(0),
    }
}
fn certificates<'a>(own: &mut Der<'a>) -> Option<Vec<&'a [u8]>> {
    match field(own, 0xa0)? {
        Some(raw) => parts(Der::sequence(raw)?, 48),
        None => Some(Vec::new()),
    }
}

/// A certificate, which its number and the digests of the name and of the key of its issuer name.
#[derive(Clone, Copy)]
pub struct Id<'a> {
    pub raw: &'a [u8],
    pub digest: &'a [u8],
    pub name: &'a [u8],
    pub key: &'a [u8],
    pub serial: &'a [u8],
}
impl PartialEq for Id<'_> {
    /// Nobody has to say that a digest takes no parameters, and some do.
    fn eq(&self, other: &Self) -> bool {
        let all = |own: &Self| [own.digest, own.name, own.key, own.serial].map(<[u8]>::to_vec);
        all(self) == all(other)
    }
}
impl<'a> Id<'a> {
    /// One that was made or read before.
    pub fn of(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let digest = own.seq()?.oid()?;
        let (name, key) = (own.read(4)?, own.read(4)?);
        let serial = own.read(2).filter(|own| !own.is_empty())?;
        own.end()?;
        Some(Self {
            raw,
            digest,
            name,
            key,
            serial,
        })
    }
    pub fn make(kind: Kind, issuer: &View, serial: &[u8]) -> Option<Vec<u8>> {
        let digest = value(6, &x509::named(kind.name)?);
        let [name, key] = named(kind, issuer);
        Some(sequence(&[
            &sequence(&[&digest, &[5, 0]]),
            &value(4, &name),
            &value(4, &key),
            &value(2, serial),
        ]))
    }
    /// The digest that it uses, if that is one of those here.
    pub fn kind(&self) -> Option<Kind> {
        crate::digests::named(&x509::short(self.digest))
    }
    /// Whether this one issues what it names.
    pub fn is_by(&self, issuer: &View) -> bool {
        self.kind()
            .is_some_and(|kind| named(kind, issuer) == [self.name, self.key])
    }
    fn text(&self, out: &mut Vec<u8>, indent: usize) {
        let spaces = " ".repeat(indent);
        let (negative, number) = integer(self.serial);
        let serial = format!("{}{}", if negative { "-" } else { "" }, broken(&number));
        for (title, own) in [
            ("Hash Algorithm", long(self.digest)),
            ("Issuer Name Hash", broken(self.name)),
            ("Issuer Key Hash", broken(self.key)),
            ("Serial Number", serial),
        ] {
            out.extend(format!("{spaces}  {title}: {own}\n").bytes());
        }
    }
}
/// The digests of the name and of the key of an issuer.
fn named(kind: Kind, issuer: &View) -> [Vec<u8>; 2] {
    let mut info = Der::sequence(issuer.info).unwrap_or(Der(&[]));
    info.seq();
    let key = info.aligned_bits().unwrap_or_default();
    [kind.of(&[issuer.subject]), kind.of(&[key])]
}
/// Extensions below a title. A nonce is shown as it is, whatever it is.
fn listed(out: &mut Vec<u8>, title: &str, all: &[Extension], indent: usize) {
    if all.is_empty() {
        return;
    }
    let spaces = " ".repeat(indent);
    out.extend(format!("{spaces}{title}:\n").bytes());
    text::extensions(out, all, indent + 4, 0);
}
/// The signature, and the certificates that are with it.
fn signature(out: &mut Vec<u8>, signed: &Signed, certificates: &[&[u8]]) {
    text::signature(out, signed);
    for raw in certificates {
        if let Some(own) = View::read(raw) {
            out.extend(text::certificate(&own, Parts::default(), None));
        }
        out.extend(pem::encode("CERTIFICATE", raw).bytes());
    }
}
/// The nonce among extensions, with all that is in the extension.
fn nonce<'a>(all: &[Extension<'a>]) -> Option<&'a [u8]> {
    all.iter().find(|own| own.oid == NONCE).map(|own| own.value)
}

/// OCSPRequest (section 4.1.1).
pub struct Request<'a> {
    version: u32,
    requestor: Option<&'a [u8]>,
    /// All of its questions as they are, and what is inside.
    pub list: &'a [u8],
    pub ids: Vec<(Id<'a>, Vec<Extension<'a>>)>,
    pub extensions: Vec<Extension<'a>>,
    signed: Option<(Signed<'a>, Vec<&'a [u8]>)>,
}
impl<'a> Request<'a> {
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut whole = Der::sequence(raw)?;
        let (text, inside) = whole.element(48)?;
        let signed = match field(&mut whole, 0xa0)? {
            None => None,
            Some(raw) => {
                let mut own = Der::sequence(raw)?;
                let signed = Signed {
                    text,
                    algorithm: own.seq()?,
                    signature: own.read(3)?.split_first()?.1,
                };
                let certificates = certificates(&mut own)?;
                own.end()?;
                Some((signed, certificates))
            }
        };
        whole.end()?;
        let mut own = Der(inside);
        let version = version(&mut own)?;
        let requestor = field(&mut own, 0xa1)?;
        let (list, inside) = own.element(48)?;
        let (mut all, mut ids) = (Der(inside), Vec::new());
        while all.peek().is_some() {
            let mut one = all.seq()?;
            ids.push((Id::of(one.element(48)?.0)?, extensions(&mut one, 0xa0)?));
            one.end()?;
        }
        let extensions = extensions(&mut own, 0xa2)?;
        own.end()?;
        Some(Self {
            version,
            requestor,
            list,
            ids,
            extensions,
            signed,
        })
    }
    /// The questions about these.
    pub fn questions(ids: &[Vec<u8>]) -> Vec<u8> {
        let ids: Vec<_> = ids.iter().map(|own| sequence(&[own])).collect();
        value(48, &ids.concat())
    }
    /// One that nobody signs.
    pub fn make(list: &[u8], extensions: &[ext::Own]) -> Vec<u8> {
        sequence(&[&sequence(&[list, &numbered(0xa2, extensions)])])
    }
    /// One that the holder of a certificate signs.
    pub fn signed(
        list: &[u8],
        extensions: &[ext::Own],
        (signer, key, how): (&View, &Private, How),
        certificates: &[Vec<u8>],
    ) -> Result<Vec<u8>> {
        let name = value(0xa1, &value(0xa4, signer.subject));
        let text = sequence(&[&name, list, &numbered(0xa2, extensions)]);
        let signed = with_certificates(&how.sign(key, text.clone())?, certificates);
        // The signature stands in a part of its own there.
        let mut own = Der::sequence(&signed).unwrap_or(Der(&[]));
        own.seq();
        Ok(sequence(&[&text, &value(0xa0, &sequence(&[own.0]))]))
    }
    pub fn nonce(&self) -> Option<&'a [u8]> {
        nonce(&self.extensions)
    }
    pub fn show(&self) -> Vec<u8> {
        let mut out = b"OCSP Request Data:\n".to_vec();
        let shown = u64::from(self.version) + 1;
        out.extend(format!("    Version: {shown} (0x{:x})\n", self.version).bytes());
        if let Some(raw) = self.requestor {
            out.extend(b"    Requestor Name: ");
            match Der(raw).read(0xa4) {
                Some(own) => {
                    out.extend(b"DirName:");
                    out.extend(look().show(own, 0));
                }
                None => {
                    let own = x509::extension("2.5.29.17", &value(48, raw));
                    out.extend(own.unwrap_or_default());
                }
            }
            out.push(b'\n');
        }
        out.extend(b"    Requestor List:\n");
        for (id, more) in &self.ids {
            out.extend(b"        Certificate ID:\n");
            id.text(&mut out, 8);
            listed(&mut out, "Request Single Extensions", more, 8);
        }
        listed(&mut out, "Request Extensions", &self.extensions, 4);
        if let Some((signed, certificates)) = &self.signed {
            signature(&mut out, signed, certificates);
        }
        out
    }
}
fn numbered(tag: u8, extensions: &[ext::Own]) -> Vec<u8> {
    match extensions.is_empty() {
        true => Vec::new(),
        false => value(tag, &ext::der(extensions)),
    }
}

/// What a response says about one certificate (section 4.2.1).
#[derive(Clone, Copy)]
pub enum State<'a> {
    Good,
    /// The time with its tag and length, and the reason.
    Revoked(&'a [u8], Option<u8>),
    Unknown,
}
impl State<'_> {
    pub fn word(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Revoked(..) => "revoked",
            Self::Unknown => "unknown",
        }
    }
}
/// The reasons of RFC 5280 section 5.3.1 by their names there.
pub fn reason(code: u8) -> &'static str {
    match code {
        0 => "unspecified",
        1 => "keyCompromise",
        2 => "cACompromise",
        3 => "affiliationChanged",
        4 => "superseded",
        5 => "cessationOfOperation",
        6 => "certificateHold",
        8 => "removeFromCRL",
        9 => "privilegeWithdrawn",
        10 => "aACompromise",
        _ => "(UNKNOWN)",
    }
}
pub struct Single<'a> {
    pub id: Id<'a>,
    pub state: State<'a>,
    /// Times with their tags and lengths.
    pub from: &'a [u8],
    pub until: Option<&'a [u8]>,
    extensions: Vec<Extension<'a>>,
}
impl<'a> Single<'a> {
    fn read(mut own: Der<'a>) -> Option<Self> {
        let id = Id::of(own.element(48)?.0)?;
        let state = match own.peek()? {
            0x80 => own.read(0x80).map(|_| State::Good)?,
            0x82 => own.read(0x82).map(|_| State::Unknown)?,
            _ => {
                let mut own = Der(own.read(0xa1)?);
                let time = own.element(24)?.0;
                let reason = match field(&mut own, 0xa0)? {
                    Some(raw) => Some(*Der(raw).read(10)?.last()?),
                    None => None,
                };
                own.end()?;
                State::Revoked(time, reason)
            }
        };
        let from = own.element(24)?.0;
        let until = match field(&mut own, 0xa0)? {
            Some(raw) => Some(Der(raw).element(24)?.0),
            None => None,
        };
        let extensions = extensions(&mut own, 0xa1)?;
        own.end()?;
        Some(Self {
            id,
            state,
            from,
            until,
            extensions,
        })
    }
    fn text(&self, out: &mut Vec<u8>) {
        out.extend(b"    Certificate ID:\n");
        self.id.text(out, 4);
        out.extend(format!("    Cert Status: {}\n", self.state.word()).bytes());
        let mut time = |title: &str, own: &[u8]| {
            out.extend(format!("    {title}: {}\n", text::time(own, false)).bytes());
        };
        if let State::Revoked(own, _) = self.state {
            time("Revocation Time", own);
        }
        if let State::Revoked(_, Some(code)) = self.state {
            let own = format!("    Revocation Reason: {} (0x{code:x})\n", reason(code));
            out.extend(own.bytes());
        }
        let mut time = |title: &str, own: &[u8]| {
            out.extend(format!("    {title}: {}\n", text::time(own, false)).bytes());
        };
        time("This Update", self.from);
        if let Some(own) = self.until {
            time("Next Update", own);
        }
        listed(out, "Response Single Extensions", &self.extensions, 8);
        out.push(b'\n');
    }
}
/// What is said about one certificate, for a response that is being made.
pub struct Told {
    pub id: Vec<u8>,
    /// None for one that nobody knows here, and otherwise when and why it was revoked, if it was.
    pub known: Option<Option<(Vec<u8>, Option<u8>)>>,
    pub extensions: Vec<ext::Own>,
}

/// Who signs: by name, or by the digest of the key.
#[derive(Clone, Copy)]
pub enum Who<'a> {
    Name(&'a [u8]),
    Key(&'a [u8]),
}
impl Who<'_> {
    pub fn is(self, own: &View) -> bool {
        match self {
            Self::Name(name) => own.subject == name,
            Self::Key(key) => crate::keys::identifier(own.info) == key,
        }
    }
}
/// BasicOCSPResponse (section 4.2.1).
pub struct Basic<'a> {
    version: u32,
    pub signed: Signed<'a>,
    pub who: Who<'a>,
    produced: &'a [u8],
    pub answers: Vec<Single<'a>>,
    extensions: Vec<Extension<'a>>,
    pub certificates: Vec<&'a [u8]>,
}
impl<'a> Basic<'a> {
    fn read(raw: &'a [u8]) -> Option<Self> {
        let mut whole = Der::sequence(raw)?;
        let (text, inside) = whole.element(48)?;
        let signed = Signed {
            text,
            algorithm: whole.seq()?,
            signature: whole.read(3)?.split_first()?.1,
        };
        let certificates = certificates(&mut whole)?;
        whole.end()?;
        let mut own = Der(inside);
        let version = version(&mut own)?;
        let who = match own.peek()? {
            0xa1 => Who::Name(own.read(0xa1)?),
            _ => Who::Key(Der(own.read(0xa2)?).read(4)?),
        };
        let produced = own.element(24)?.0;
        let (mut list, mut answers) = (own.seq()?, Vec::new());
        while list.peek().is_some() {
            answers.push(Single::read(list.seq()?)?);
        }
        let extensions = extensions(&mut own, 0xa1)?;
        own.end()?;
        Some(Self {
            version,
            signed,
            who,
            produced,
            answers,
            extensions,
            certificates,
        })
    }
    pub fn nonce(&self) -> Option<&'a [u8]> {
        nonce(&self.extensions)
    }
}
/// OCSPResponse (section 4.2.1).
pub struct Response<'a> {
    /// 0 for one that answers.
    pub status: u8,
    pub basic: Option<Basic<'a>>,
}
impl<'a> Response<'a> {
    /// None for what is no response at all.
    pub fn read(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        let [status] = *own.read(10)? else {
            return None;
        };
        let basic = match field(&mut own, 0xa0)? {
            None => None,
            Some(raw) => {
                let mut own = Der::sequence(raw)?;
                let (kind, inside) = (own.oid()?, own.read(4)?);
                own.end()?;
                Basic::read(inside).filter(|_| kind == BASIC)
            }
        };
        own.end()?;
        Some(Self { status, basic })
    }
    /// The name of the status.
    pub fn word(&self) -> &'static str {
        match self.status {
            0 => "successful",
            1 => "malformedrequest",
            2 => "internalerror",
            3 => "trylater",
            5 => "sigrequired",
            6 => "unauthorized",
            _ => "(UNKNOWN)",
        }
    }
    /// One that says no more than that there is no answer.
    pub fn failure(status: u8) -> Vec<u8> {
        sequence(&[&value(10, &[status])])
    }
    /// What a responder signs. Times have their tags and lengths.
    pub fn text(
        who: Who,
        now: &[u8],
        until: Option<&[u8]>,
        told: &[Told],
        more: &[ext::Own],
    ) -> Vec<u8> {
        let who = match who {
            Who::Name(own) => value(0xa1, own),
            Who::Key(own) => value(0xa2, &value(4, own)),
        };
        let one = |own: &Told| {
            let state = match &own.known {
                None => value(0x82, &[]),
                Some(None) => value(0x80, &[]),
                Some(Some((time, reason))) => {
                    let reason = reason.map(|own| value(0xa0, &value(10, &[own])));
                    value(0xa1, &[&time[..], &reason.unwrap_or_default()].concat())
                }
            };
            let until = until.map(|own| value(0xa0, own));
            let extensions = numbered(0xa1, &own.extensions);
            sequence(&[
                &own.id,
                &state,
                now,
                &until.unwrap_or_default(),
                &extensions,
            ])
        };
        let all: Vec<_> = told.iter().map(one).collect();
        let more = numbered(0xa1, more);
        sequence(&[&who, now, &value(48, &all.concat()), &more])
    }
    /// The whole response around what was signed.
    pub fn whole(basic: &[u8]) -> Vec<u8> {
        let bytes = sequence(&[&value(6, BASIC), &value(4, basic)]);
        sequence(&[&value(10, &[0]), &value(0xa0, &bytes)])
    }
    pub fn show(&self) -> Vec<u8> {
        let mut out = String::from("OCSP Response Data:\n");
        let _ = writeln!(
            out,
            "    OCSP Response Status: {} (0x{:x})",
            self.word(),
            self.status
        );
        let mut out = out.into_bytes();
        let Some(own) = &self.basic else {
            return out;
        };
        out.extend(b"    Response Type: Basic OCSP Response\n");
        let shown = u64::from(own.version) + 1;
        out.extend(
            format!(
                "    Version: {shown} (0x{:x})\n    Responder Id: ",
                own.version
            )
            .bytes(),
        );
        match own.who {
            Who::Name(name) => out.extend(look().show(name, 0)),
            Who::Key(key) => out.extend(broken(key).bytes()),
        }
        let produced = text::time(own.produced, false);
        out.extend(format!("\n    Produced At: {produced}\n    Responses:\n").bytes());
        for one in &own.answers {
            one.text(&mut out);
        }
        listed(&mut out, "Response Extensions", &own.extensions, 4);
        signature(&mut out, &own.signed, &own.certificates);
        out
    }
}
/// Put certificates behind a signature, as both a request and a response have them.
pub fn with_certificates(signed: &[u8], certificates: &[Vec<u8>]) -> Vec<u8> {
    let own = Der::sequence(signed).map_or(&[][..], |own| own.0);
    let more = match certificates.is_empty() {
        true => Vec::new(),
        false => value(0xa0, &value(48, &certificates.concat())),
    };
    sequence(&[own, &more])
}
