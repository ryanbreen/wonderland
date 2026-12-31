//! Sessions of TLS in files, and `openssl sess_id` (openssl-sess_id(1ssl)), which shows them.
//!
//! No document describes the file. What is here is what the files of the original have, as
//! `asn1parse` shows it, and what `sess_id` says of one that has a part more or less: a sequence of
//! the number 1, the version, the suite, the number of the session, and its secret, and behind
//! those parts with tags in ascending order.
use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Rest, Row},
    fail,
    files::{visible, Out},
    keys, make, text, tls, Result,
};
use bu_cipher::der::{integer, sequence, value, Der};
use bu_tls::{names, x509::View, Saved, Session, Version};
use std::{
    ffi::{OsStr, OsString},
    time::Duration,
};

const LABEL: &str = "SSL SESSION PARAMETERS";
const LABELS: &[&[u8]] = &[LABEL.as_bytes()];
/// The tags of the parts.
const START: u8 = 1;
const TIMEOUT: u8 = 2;
const PEER: u8 = 3;
const CONTEXT: u8 = 4;
const VERDICT: u8 = 5;
const HINT: u8 = 7;
const IDENTITY: u8 = 8;
const LIFETIME: u8 = 9;
const TICKET: u8 = 10;
const COMPRESSION: u8 = 11;
const LOGIN: u8 = 12;
const FLAGS: u8 = 13;
const MASK: u8 = 14;
const EARLY: u8 = 15;
const PROTOCOL: u8 = 16;
const GROUP: u8 = 19;

/// A session as a file has it.
pub struct Record {
    version: u16,
    suite: u16,
    name: Vec<u8>,
    secret: Vec<u8>,
    /// The parts with tags. Those that nothing here knows stay as they are.
    parts: Vec<(u8, Vec<u8>)>,
}
impl Drop for Record {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.secret);
    }
}
impl Record {
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        (own.number()? == 1).then_some(())?;
        let version = u16::try_from(own.number()?).ok()?;
        let suite = u16::from_be_bytes(own.read(4)?.try_into().ok()?);
        names::suite(suite)?;
        let (name, secret) = (own.read(4)?.to_vec(), own.read(4)?.to_vec());
        (name.len() <= 32 && secret.len() <= 512).then_some(())?;
        let mut parts: Vec<(u8, Vec<u8>)> = Vec::new();
        while let Some(tag) = own.peek() {
            let body = own.read(tag)?;
            let tag = tag.checked_sub(0xa0).filter(|own| *own < 31)?;
            parts.last().is_none_or(|own| own.0 < tag).then_some(())?;
            let mut inside = Der(body);
            let is_good = match tag {
                START | TIMEOUT | VERDICT | LIFETIME | FLAGS | MASK | EARLY | GROUP => {
                    inside.long().is_some()
                }
                PEER => inside
                    .element(48)
                    .is_some_and(|own| View::read(own.0).is_some()),
                _ => inside.element(inside.peek()?).is_some(),
            };
            (is_good && inside.end().is_some()).then_some(())?;
            parts.push((tag, body.to_vec()));
        }
        let mut own = Self {
            version,
            suite,
            name,
            secret,
            parts,
        };
        // What a file always has, also if it was not in the one before.
        let now = u64::try_from(make::now()).unwrap_or_default();
        for (tag, usual) in [(START, now), (TIMEOUT, 3), (GROUP, 0)] {
            if own.part(tag).is_none() {
                own.put_number(tag, usual);
            }
        }
        if own.part(CONTEXT).is_none() {
            own.put(CONTEXT, value(4, &[]));
        }
        Some(own)
    }
    fn der(&self) -> Vec<u8> {
        let parts = self.parts.iter().map(|own| value(0xa0 + own.0, &own.1));
        sequence(&[
            &integer(&[1]),
            &integer(&self.version.to_be_bytes()),
            &value(4, &self.suite.to_be_bytes()),
            &value(4, &self.name),
            &value(4, &self.secret),
            &parts.collect::<Vec<_>>().concat(),
        ])
    }
    fn part(&self, tag: u8) -> Option<Der<'_>> {
        let own = self.parts.iter().find(|own| own.0 == tag);
        own.map(|own| Der(&own.1))
    }
    fn number(&self, tag: u8) -> Option<u64> {
        self.part(tag)?.long()
    }
    fn bytes(&self, tag: u8) -> Option<&[u8]> {
        self.part(tag)?.read(4)
    }
    fn put(&mut self, tag: u8, body: Vec<u8>) {
        let at = self.parts.partition_point(|own| own.0 < tag);
        self.parts.retain(|own| own.0 != tag);
        self.parts.insert(at, (tag, body));
    }
    fn put_number(&mut self, tag: u8, own: u64) {
        self.put(tag, integer(&own.to_be_bytes()));
    }
    fn known(&self) -> Option<Version> {
        match self.version {
            0x301 => Some(Version::Tls10),
            0x302 => Some(Version::Tls11),
            0x303 => Some(Version::Tls12),
            0x304 => Some(Version::Tls13),
            _ => None,
        }
    }
    fn is_modern(&self) -> bool {
        self.known() == Some(Version::Tls13)
    }

    /// What a client keeps of a session, with the result of its look at the certificate.
    pub fn new(session: &Session, verdict: u8) -> Self {
        let own = session.saved();
        let mut out = Self {
            version: match own.version {
                Version::Tls10 => 0x301,
                Version::Tls11 => 0x302,
                Version::Tls12 => 0x303,
                Version::Tls13 => 0x304,
            },
            suite: own.suite,
            name: own.name.clone(),
            secret: own.secret.clone(),
            parts: Vec::new(),
        };
        let start = make::now().saturating_sub_unsigned(own.age.as_secs());
        out.put_number(START, u64::try_from(start).unwrap_or_default());
        out.put_number(TIMEOUT, own.life.as_secs());
        if let Some(raw) = own.chain.first() {
            out.put(PEER, raw.clone());
        }
        out.put(CONTEXT, value(4, &[]));
        if verdict != 0 {
            out.put_number(VERDICT, verdict.into());
        }
        if !own.ticket.is_empty() {
            out.put_number(LIFETIME, own.life.as_secs());
            out.put(TICKET, value(4, &own.ticket));
        }
        let modern = own.version == Version::Tls13;
        if own.extended && !modern {
            out.put_number(FLAGS, 1);
        }
        if modern {
            out.put_number(MASK, own.mask.into());
        }
        if own.early > 0 {
            out.put_number(EARLY, own.early as u64);
        }
        if let Some(own) = &own.protocol {
            out.put(PROTOCOL, value(4, own));
        }
        out.put_number(GROUP, own.group.into());
        out
    }
    /// The session for a connection, and what the look at the certificate found. None for one that
    /// no connection here can go on with.
    pub fn session(&self) -> Option<(Session, u8)> {
        let start = self.number(START).unwrap_or_default();
        let age = u64::try_from(make::now()).ok()?.saturating_sub(start);
        let own = Saved {
            version: self.known()?,
            suite: self.suite,
            group: self.number(GROUP).unwrap_or_default().try_into().ok()?,
            secret: self.secret.clone(),
            name: self.name.clone(),
            ticket: self.bytes(TICKET).unwrap_or_default().to_vec(),
            mask: self.number(MASK).unwrap_or_default().try_into().ok()?,
            life: Duration::from_secs(self.number(TIMEOUT).unwrap_or_default()),
            age: Duration::from_secs(age),
            early: self.number(EARLY).unwrap_or_default().try_into().ok()?,
            extended: self.number(FLAGS).unwrap_or_default() & 1 != 0,
            protocol: self.bytes(PROTOCOL).map(<[u8]>::to_vec),
            chain: self.peer().into_iter().map(<[u8]>::to_vec).collect(),
        };
        let verdict = self.number(VERDICT).unwrap_or_default();
        Some((Session::restored(&own)?, verdict.try_into().unwrap_or(1)))
    }
    fn peer(&self) -> Option<&[u8]> {
        self.part(PEER).map(|own| own.0)
    }
    pub fn save(&self, path: &OsStr) -> Result<()> {
        let mut out = Out::open("", Some(path))?;
        out.secret(bu_cipher::pem::encode(LABEL, &self.der()));
        out.close()
    }
    pub fn load(path: Option<&OsStr>, form: Option<Format>) -> Result<Self> {
        let raw = keys::load(path, "SSL_SESSION")?;
        let mut all = keys::blocks(&raw.0, form, LABELS).into_iter();
        let own = all.next().map(keys::secret);
        own.and_then(|own| Self::read(&own.0))
            .map_or_else(|| fail("unable to load SSL_SESSION"), Ok)
    }

    /// All of it as text, its secret and its ticket too.
    fn text(&self) -> String {
        let shown = self.known().map_or("unknown", tls::version);
        let suite = names::suite(self.suite).unwrap_or_default();
        let capitals = |own: &[u8]| text::capitals(own, "");
        let word = |tag| match self.bytes(tag) {
            Some(own) => String::from_utf8_lossy(&visible(own)).into_owned(),
            None => "None".into(),
        };
        let secret = match self.is_modern() {
            true => "Resumption PSK",
            false => "Master-Key",
        };
        let mut out = format!(
            "SSL-Session:\n    Protocol  : {shown}\n    Cipher    : {suite}\n    Session-ID: {}\n    \
             Session-ID-ctx: {}\n    {secret}: {}\n    PSK identity: {}\n    PSK identity hint: {}\n    \
             SRP username: {}\n",
            capitals(&self.name),
            capitals(self.bytes(CONTEXT).unwrap_or_default()),
            capitals(&self.secret),
            word(IDENTITY),
            word(HINT),
            word(LOGIN),
        );
        if let Some(own) = self.number(LIFETIME).filter(|own| *own > 0) {
            out += &format!("    TLS session ticket lifetime hint: {own} (seconds)\n");
        }
        if let Some(own) = self.bytes(TICKET) {
            let rows = text::dump(own, 16, 4);
            out += &format!("    TLS session ticket:\n{rows}\n");
        }
        match self.bytes(COMPRESSION) {
            Some([1]) => out += "    Compression: 1 (zlib compression)\n",
            Some([own]) if *own != 0 => out += &format!("    Compression: {own}\n"),
            _ => {}
        }
        let start = self.number(START).unwrap_or_default();
        let verdict = self.number(VERDICT).unwrap_or_default();
        let reason = tls::verdict(verdict.try_into().unwrap_or(1));
        let extended = self.number(FLAGS).unwrap_or_default() & 1 != 0;
        out += &format!(
            "    Start Time: {start}\n    Timeout   : {} (sec)\n    Verify return code: {verdict} \
             ({reason})\n    Extended master secret: {}\n",
            self.number(TIMEOUT).unwrap_or_default(),
            if extended { "yes" } else { "no" },
        );
        if self.is_modern() {
            let early = self.number(EARLY).unwrap_or_default();
            out += &format!("    Max Early Data: {early}\n");
        }
        out
    }
}

const OPTIONS: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the session from this file, and not from standard input",
    ),
    (
        "inform",
        Form,
        "the format of that: PEM or DER; any of them without this",
    ),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    (
        "outform",
        Any("FORMAT"),
        "PEM, DER, or NSS, which is a line for a log of keys",
    ),
    ("text", Flag, "show the session as text, with its secret"),
    ("cert", Flag, "write the certificate of the server"),
    ("noout", Flag, "do not write the session"),
    (
        "context",
        Any("TEXT"),
        "write the session with this for its context",
    ),
];
pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS];
    let own = match Args::read("sess_id", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show a session of TLS that s_client -sess_out wrote. Who has its secret \
                         can read\nwhat its connections sent.";
            return super::help("sess_id [OPTION]...", about, tables);
        }
    };
    let form = own.text("outform").unwrap_or("PEM".into());
    let form = form.to_ascii_lowercase();
    if !["pem", "p", "der", "d", "nss", "n"].contains(&&form[..]) {
        let form = own.text("outform").unwrap_or_default();
        let what = format!("Bad format \"{form}\"; must be one of:  pem der nss");
        return Err(own.wrong(&what));
    }
    let mut session = Record::load(own.value("in"), own.told_form("inform"))?;
    if let Some(context) = own.value("context") {
        let context = context.as_encoded_bytes();
        if context.len() > 32 {
            return fail("Context too long");
        }
        session.put(CONTEXT, value(4, context));
    }
    let mut out = Out::open("", own.value("out"))?;
    if own.has("text") {
        out.secret(session.text());
    }
    let peer = session.peer();
    if own.has("cert") {
        match peer {
            Some(raw) if own.has("text") => {
                if let Some(view) = View::read(raw) {
                    out.add(text::certificate(&view, text::Parts::default(), None));
                }
            }
            _ => {}
        }
    }
    // With -cert the certificate goes out, and the session does not.
    match peer.filter(|_| own.has("cert")) {
        _ if own.has("noout") => {}
        Some(raw) => keys::put(&mut out, form.starts_with('d'), "CERTIFICATE", raw),
        None if own.has("cert") => {}
        None if form.starts_with('n') => {
            let [name, secret] =
                [&session.name, &session.secret].map(|own| text::capitals(own, ""));
            out.secret(format!("RSA Session-ID:{name} Master-Key:{secret}\n"));
        }
        None if form.starts_with('d') => out.secret(session.der()),
        None => out.secret(bu_cipher::pem::encode(LABEL, &session.der())),
    }
    out.close()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session comes back from a file as it was, and a damaged file is no session, or one that
    /// can be shown and written again.
    #[test]
    fn damaged_sessions() {
        let ticket = Saved {
            version: Version::Tls13,
            suite: 0x1301,
            group: 29,
            secret: vec![7; 32],
            name: Vec::new(),
            ticket: vec![9; 40],
            mask: 0xfedc_ba98,
            life: Duration::from_secs(7200),
            age: Duration::from_secs(60),
            early: 100,
            extended: true,
            protocol: Some(b"h2".to_vec()),
            chain: Vec::new(),
        };
        let raw = Record::new(&Session::restored(&ticket).unwrap(), 18).der();
        let (session, verdict) = Record::read(&raw).unwrap().session().unwrap();
        let own = session.saved();
        assert_eq!(verdict, 18);
        assert_eq!((own.suite, own.group, own.mask), (0x1301, 29, 0xfedc_ba98));
        assert_eq!((&own.ticket, &own.secret), (&ticket.ticket, &ticket.secret));
        assert_eq!(
            (own.early, own.protocol.as_deref()),
            (100, Some(&b"h2"[..]))
        );
        assert!((60..63).contains(&own.age.as_secs()) && session.fresh());
        bu_damage::run("sessions", 5000, 1 << 20, &[raw], |raw| {
            if let Some(own) = Record::read(raw) {
                assert_eq!(own.der(), Record::read(&own.der()).unwrap().der());
                own.text();
                own.session();
            }
        });
    }
}
