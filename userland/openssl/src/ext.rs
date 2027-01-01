//! Extensions from settings (x509v3_config(5ssl)), such as "critical,CA:TRUE" for
//! basicConstraints. The forms of the values are those of RFC 5280.
use super::{
    config::Config,
    generate::{self, bit_string, flag, hex, integer, number},
    keys,
    names::{self, field, Strings},
};
use bu_cipher::der::{sequence, value, Der};
use bu_tls::x509::{dotted, named, Extension, View};
use std::net::IpAddr;

/// An extension that is being made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    pub oid: Vec<u8>,
    pub critical: bool,
    pub value: Vec<u8>,
}
impl Own {
    pub fn new(oid: &[u8], critical: bool, value: Vec<u8>) -> Self {
        let oid = oid.to_vec();
        Self {
            oid,
            critical,
            value,
        }
    }
    pub fn of(own: &Extension) -> Self {
        Self::new(own.oid, own.critical, own.value.to_vec())
    }
}
/// All of them as Extensions, with the tag and the length of the sequence.
pub fn der(all: &[Own]) -> Vec<u8> {
    let one = |own: &Own| {
        let critical: &[u8] = if own.critical { &[1, 1, 255] } else { &[] };
        sequence(&[&value(6, &own.oid), critical, &value(4, &own.value)])
    };
    value(48, &all.iter().map(one).collect::<Vec<_>>().concat())
}
/// 2.5.29.X
pub const fn oid(last: u8) -> [u8; 3] {
    [85, 29, last]
}

/// The certificate that signs, as the new one speaks of it.
pub struct Issuer<'a> {
    /// The issuer and the number of the one that signs, which two name it.
    pub name: &'a [u8],
    pub serial: &'a [u8],
    /// What its own extension calls its key.
    pub key_id: Option<Vec<u8>>,
    /// Its other names.
    pub others: Option<&'a [u8]>,
    /// The key that signs, as SubjectPublicKeyInfo.
    pub info: &'a [u8],
    /// The certificate signs itself.
    pub own: bool,
}
impl<'a> Issuer<'a> {
    pub fn of(view: &View<'a>) -> Self {
        Self {
            name: view.issuer,
            serial: view.serial,
            key_id: view.key_id().map(<[u8]>::to_vec),
            others: view.extension(17),
            info: view.info,
            own: false,
        }
    }
}
/// What the values are made for.
pub struct Context<'a> {
    pub config: &'a Config,
    pub subject: &'a [u8],
    /// The key of the new certificate, as SubjectPublicKeyInfo.
    pub info: &'a [u8],
    /// None in a request.
    pub issuer: Option<Issuer<'a>>,
}
type Made<T> = Result<T, String>;
fn wrong<T>(what: &str, value: &str) -> Made<T> {
    Err(format!("{what}: {value}"))
}

/// A list of names and values with commas between them.
fn list(text: &str) -> Made<Vec<(String, Option<String>)>> {
    let mut out = Vec::new();
    for part in text.split(',') {
        let (name, value) = match part.split_once(':') {
            Some((name, value)) => (name, Some(value.trim_start())),
            None => (part, None),
        };
        let name = name.trim();
        if name.is_empty() {
            return wrong("A name is empty in", text);
        }
        if value.is_some_and(str::is_empty) {
            return wrong("A value is empty in", text);
        }
        out.push((name.into(), value.map(String::from)));
    }
    Ok(out)
}
impl<'a> Context<'a> {
    /// The list of a value, or of the section that it names after an @.
    fn list(&self, text: &str) -> Made<Vec<(String, Option<String>)>> {
        let Some(section) = text.strip_prefix('@') else {
            return list(text);
        };
        let Some(own) = self.config.all(section) else {
            return wrong("There is no section", section);
        };
        let own = own.iter();
        Ok(own
            .map(|(name, value)| (name.clone(), Some(value.clone())))
            .collect())
    }
    /// One extension from its name and its value. None for one that is not to be there.
    pub fn make(&self, name: &str, text: &str) -> Made<Option<Own>> {
        let text = text.trim();
        let (critical, text) = match text.strip_prefix("critical,") {
            Some(own) => (true, own.trim_start()),
            None => (false, text),
        };
        let Some(oid) = named(name) else {
            return wrong("Unknown extension name", name);
        };
        if let Some(own) = text.strip_prefix("DER:") {
            return match hex(own.trim()) {
                Some(value) => Ok(Some(Own::new(&oid, critical, value))),
                None => wrong("These are no hexadecimal digits", own),
            };
        }
        if let Some(own) = text.strip_prefix("ASN1:") {
            return match generate::value_of(own, self.config) {
                Some(value) => Ok(Some(Own::new(&oid, critical, value))),
                None => wrong("There is no ASN.1 for", own),
            };
        }
        let made = match &dotted(&oid)[..] {
            "2.5.29.14" => self.key_id(text)?,
            "2.5.29.35" => self.issuer_id(text)?,
            kind => Some(self.value(kind, text)?),
        };
        Ok(made.map(|own| Own::new(&oid, critical, own)))
    }
    fn key_id(&self, text: &str) -> Made<Option<Vec<u8>>> {
        match text {
            "none" => Ok(Some(Vec::new())),
            "hash" => Ok(Some(value(4, &keys::identifier(self.info)))),
            "" => wrong("A name is empty in", text),
            text => match hex(text) {
                Some(own) => Ok(Some(value(4, &own))),
                None => wrong("These are no hexadecimal digits", text),
            },
        }
    }
    /// Section 4.2.1.1: which key signed, by its identifier, or by the certificate it is in.
    fn issuer_id(&self, text: &str) -> Made<Option<Vec<u8>>> {
        if text == "none" {
            return Ok(Some(Vec::new()));
        }
        let (mut key, mut names) = (None, None);
        for (name, option) in self.list(text)? {
            let always = match option.as_deref() {
                None => false,
                Some("always") => true,
                Some(other) => return wrong("Unknown option", other),
            };
            match &name[..] {
                "keyid" => key = Some(always),
                "issuer" => names = Some(always),
                _ => return wrong("Unknown value", &name),
            }
        }
        let Some(issuer) = &self.issuer else {
            return Err("A request has no issuer yet".into());
        };
        if issuer.own && key != Some(true) && names != Some(true) {
            return Ok(None);
        }
        let own = key.filter(|always| *always || !issuer.own);
        let own = own.and_then(|_| issuer.key_id.clone());
        if key == Some(true) && own.is_none() {
            return Err("The issuer has no identifier of its key".into());
        }
        let mut out = own.map_or(Vec::new(), |own| value(0x80, &own));
        if names == Some(true) || names.is_some() && out.is_empty() {
            out.extend(value(0xa1, &value(0xa4, issuer.name)));
            out.extend(value(0x82, issuer.serial));
        }
        Ok(Some(if out.is_empty() { out } else { value(48, &out) }))
    }
    fn value(&self, kind: &str, text: &str) -> Made<Vec<u8>> {
        let last = kind.strip_prefix("2.5.29.").unwrap_or(kind);
        Ok(match last {
            "19" => self.authority(text)?,
            "15" => self.bits(text, &USES)?,
            "2.16.840.1.113730.1.1" => self.bits(text, &KINDS)?,
            "17" | "18" => {
                let mut out = Vec::new();
                for (name, text) in self.list(text)? {
                    out.extend(match (base(&name), text.as_deref()) {
                        ("email", Some("copy")) if last == "17" => self.mails(),
                        ("email", Some("move")) => return Err("email:move is not built".into()),
                        ("issuer", Some("copy")) if last == "18" => {
                            let others = self.issuer.as_ref().and_then(|own| own.others);
                            let own = others.and_then(|own| Some(Der::sequence(own)?.0));
                            own.unwrap_or_default().to_vec()
                        }
                        (_, text) => self.general(&name, text, false)?,
                    });
                }
                value(48, &out)
            }
            "37" => {
                let mut out = Vec::new();
                for (name, text) in self.list(text)? {
                    // A section can have each one under a name of its own.
                    out.extend(value(6, &identifier(&text.unwrap_or(name))?));
                }
                value(48, &out)
            }
            "30" => self.limits(text)?,
            "31" => self.points(text)?,
            "32" => self.policies(text)?,
            "36" => {
                let (mut first, mut second) = (Vec::new(), Vec::new());
                for (name, text) in self.list(text)? {
                    let own = whole(text.as_deref().unwrap_or_default())?;
                    match &name[..] {
                        "requireExplicitPolicy" => first = value(0x80, &own),
                        "inhibitPolicyMapping" => second = value(0x81, &own),
                        _ => return wrong("Unknown value", &name),
                    }
                }
                sequence(&[&first, &second])
            }
            "54" => value(2, &whole(text)?),
            "1.3.6.1.5.5.7.1.1" | "1.3.6.1.5.5.7.1.11" => {
                let mut out = Vec::new();
                for (name, text) in self.list(text)? {
                    let Some((how, name)) = name.split_once(';') else {
                        return wrong("There is no ; in", &name);
                    };
                    let how = value(6, &identifier(how)?);
                    out.extend(sequence(&[
                        &how,
                        &self.general(name, text.as_deref(), false)?,
                    ]));
                }
                value(48, &out)
            }
            // RFC 7633 section 4.
            "1.3.6.1.5.5.7.1.24" => {
                let mut out = Vec::new();
                for (name, text) in self.list(text)? {
                    let own = match &text.unwrap_or(name)[..] {
                        "status_request" => 5,
                        "status_request_v2" => 17,
                        own => match own.parse::<u16>() {
                            Ok(own) => own,
                            Err(_) => return wrong("Unknown extension of TLS", own),
                        },
                    };
                    let own = (false, own.to_be_bytes().to_vec());
                    out.extend(value(2, &integer(&own)));
                }
                value(48, &out)
            }
            "1.3.6.1.5.5.7.48.1.5" => vec![5, 0],
            _ if (2..=13).any(|own| kind == format!("2.16.840.1.113730.1.{own}")) => {
                match text.is_ascii() {
                    true => value(22, text.as_bytes()),
                    false => return wrong("This is not ASCII", text),
                }
            }
            _ => return wrong("An extension of this kind needs DER or ASN1", kind),
        })
    }
    fn authority(&self, text: &str) -> Made<Vec<u8>> {
        let (mut ca, mut limit): (&[u8], _) = (&[], Vec::new());
        for (name, text) in self.list(text)? {
            let text = text.unwrap_or_default();
            match &name[..] {
                "CA" => match flag(&text) {
                    Some(own) => ca = if own { &[1, 1, 255] } else { &[] },
                    None => return wrong("CA needs TRUE or FALSE, and not", &text),
                },
                "pathlen" => match number(&text) {
                    Some(own) => limit = value(2, &integer(&own)),
                    None => return wrong("This is no number", &text),
                },
                _ => return wrong("Unknown name", &name),
            }
        }
        Ok(sequence(&[ca, &limit]))
    }
    fn bits(&self, text: &str, known: &[(&str, &str)]) -> Made<Vec<u8>> {
        let mut all = Vec::new();
        for (name, _) in self.list(text)? {
            match known.iter().position(|own| own.0 == name || own.1 == name) {
                Some(at) => all.push(at),
                None => return wrong("Unknown use", &name),
            }
        }
        Ok(value(3, &bit_string(&all)))
    }
    /// The addresses for mail in the subject, as other names.
    fn mails(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut own = Der::sequence(self.subject).unwrap_or(Der(&[]));
        while let Some(mut set) = own.read(49).map(Der) {
            while let Some(mut pair) = set.seq() {
                if pair.oid() == Some(b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x01") {
                    out.extend(value(0x81, pair.read(22).unwrap_or_default()));
                }
            }
        }
        out
    }
    /// A GeneralName (section 4.2.1.6). Limits on names have masks behind their addresses.
    fn general(&self, name: &str, text: Option<&str>, limit: bool) -> Made<Vec<u8>> {
        let Some(text) = text else {
            return wrong("There is no value for", name);
        };
        Ok(match base(name) {
            "email" => value(0x81, text.as_bytes()),
            "DNS" => value(0x82, text.as_bytes()),
            "URI" => value(0x86, text.as_bytes()),
            "RID" => value(0x88, &identifier(text)?),
            "IP" => {
                let one = |text: &str| match text.parse() {
                    Ok(IpAddr::V4(own)) => Ok(own.octets().to_vec()),
                    Ok(IpAddr::V6(own)) => Ok(own.octets().to_vec()),
                    Err(_) => wrong("This is no IP address", text),
                };
                let own = match text.split_once('/').filter(|_| limit) {
                    Some((address, mask)) => {
                        let (own, mask) = (one(address)?, one(mask)?);
                        if own.len() != mask.len() {
                            return wrong("The mask is one of another kind", text);
                        }
                        [own, mask].concat()
                    }
                    None if limit => return wrong("There is no mask", text),
                    None => one(text)?,
                };
                value(0x87, &own)
            }
            "dirName" => value(0xa4, &self.name(text)?),
            "otherName" => {
                let own = text.split_once(';').and_then(|(kind, text)| {
                    let own = generate::value_of(text, self.config)?;
                    Some([value(6, &named(kind)?), value(0xa0, &own)].concat())
                });
                match own {
                    Some(own) => value(0xa0, &own),
                    None => return wrong("This is no other name", text),
                }
            }
            _ => return wrong("Unknown kind of name", name),
        })
    }
    /// A Name from a section.
    fn name(&self, section: &str) -> Made<Vec<u8>> {
        let Some(all) = self.config.all(section) else {
            return wrong("There is no section", section);
        };
        let mut out = names::Name::default();
        for (kind, text) in all {
            let (kind, joined) = field(kind);
            let known = named(kind);
            let added = known
                .is_some_and(|oid| out.add(&oid, &names::text(text, false), Strings::Utf8, joined));
            if !added {
                return wrong("A name cannot have", &format!("{kind}={text}"));
            }
        }
        Ok(out.der())
    }
    /// Section 4.2.1.10.
    fn limits(&self, text: &str) -> Made<Vec<u8>> {
        let (mut permitted, mut excluded) = (Vec::new(), Vec::new());
        for (name, text) in self.list(text)? {
            let (out, name) = match name.split_once(';') {
                Some(("permitted", name)) => (&mut permitted, name),
                Some(("excluded", name)) => (&mut excluded, name),
                _ => return wrong("Neither permitted nor excluded", &name),
            };
            out.extend(sequence(&[&self.general(name, text.as_deref(), true)?]));
        }
        let mut out = Vec::new();
        for (tag, own) in [(0xa0, permitted), (0xa1, excluded)] {
            if !own.is_empty() {
                out.extend(value(tag, &own));
            }
        }
        Ok(value(48, &out))
    }
    /// Section 4.2.1.13.
    fn points(&self, text: &str) -> Made<Vec<u8>> {
        let full = |own: Vec<u8>| value(0xa0, &value(0xa0, &own));
        let mut out = Vec::new();
        for (name, text) in self.list(text)? {
            if text.is_some() {
                out.extend(sequence(&[&full(self.general(
                    &name,
                    text.as_deref(),
                    false,
                )?)]));
                continue;
            }
            let Some(section) = self.config.all(&name) else {
                return wrong("There is no section", &name);
            };
            let all = |text: &str| {
                let mut out = Vec::new();
                for (name, text) in self.list(text)? {
                    out.extend(self.general(&name, text.as_deref(), false)?);
                }
                Ok::<_, String>(out)
            };
            let (mut place, mut reasons, mut issuer) = (Vec::new(), Vec::new(), Vec::new());
            for (name, text) in section {
                match &name[..] {
                    "fullname" => place = full(all(text)?),
                    "CRLissuer" => issuer = value(0xa2, &all(text)?),
                    "reasons" => {
                        let own = self.bits(text, &REASONS)?;
                        reasons = value(0x81, Der(&own).read(3).unwrap_or_default());
                    }
                    _ => return wrong("Unknown name of a distribution point", name),
                }
            }
            out.extend(sequence(&[&place, &reasons, &issuer]));
        }
        Ok(value(48, &out))
    }
    /// Section 4.2.1.4.
    fn policies(&self, text: &str) -> Made<Vec<u8>> {
        let mut out = Vec::new();
        let mut plain = false;
        for (name, _) in self.list(text)? {
            let Some(section) = name.strip_prefix('@') else {
                match &name[..] {
                    "ia5org" => plain = true,
                    name => out.extend(sequence(&[&value(6, &identifier(name)?)])),
                }
                continue;
            };
            let Some(all) = self.config.all(section) else {
                return wrong("There is no section", section);
            };
            let (mut policy, mut more) = (None, Vec::new());
            for (name, text) in all {
                match base(name) {
                    "policyIdentifier" => policy = Some(identifier(text)?),
                    "CPS" => {
                        let kind = value(6, b"\x2b\x06\x01\x05\x05\x07\x02\x01");
                        more.extend(sequence(&[&kind, &value(22, text.as_bytes())]));
                    }
                    "userNotice" => {
                        let section = text.strip_prefix('@').unwrap_or(text);
                        let kind = value(6, b"\x2b\x06\x01\x05\x05\x07\x02\x02");
                        more.extend(sequence(&[&kind, &self.notice(section, plain)?]));
                    }
                    _ => return wrong("Unknown name of a policy", name),
                }
            }
            let Some(policy) = policy else {
                return wrong("There is no policyIdentifier in", section);
            };
            let more = if more.is_empty() {
                more
            } else {
                value(48, &more)
            };
            out.extend(sequence(&[&value(6, &policy), &more]));
        }
        Ok(value(48, &out))
    }
    fn notice(&self, section: &str, plain: bool) -> Made<Vec<u8>> {
        let Some(all) = self.config.all(section) else {
            return wrong("There is no section", section);
        };
        let shown = |text: &str| match text.split_once(':') {
            Some(("UTF8", text)) => value(12, text.as_bytes()),
            Some(("BMP", text)) => {
                let own: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
                value(30, &own)
            }
            Some(("VISIBLE", text)) => value(26, text.as_bytes()),
            _ => value(26, text.as_bytes()),
        };
        let (mut text, mut company, mut numbers) = (Vec::new(), Vec::new(), Vec::new());
        for (name, own) in all {
            match &name[..] {
                "explicitText" => text = shown(own),
                "organization" if plain => company = value(22, own.as_bytes()),
                "organization" => company = shown(own),
                "noticeNumbers" => {
                    for own in own.split(',') {
                        numbers.extend(value(2, &whole(own.trim())?));
                    }
                }
                _ => return wrong("Unknown name of a notice", name),
            }
        }
        if company.is_empty() != numbers.is_empty() {
            return Err("A notice needs both organization and noticeNumbers".into());
        }
        let mut reference = Vec::new();
        if !company.is_empty() {
            reference = sequence(&[&company, &value(48, &numbers)]);
        }
        Ok(sequence(&[&reference, &text]))
    }
    /// All of a section, for a file with extensions.
    pub fn section(&self, name: &str) -> Made<Vec<Own>> {
        let Some(all) = self.config.all(name) else {
            return wrong("There is no section", name);
        };
        // The identifier of its own key comes ahead of the other one.
        let mut all: Vec<_> = all.iter().collect();
        let at = |last| {
            let kind = Some(oid(last).to_vec());
            all.iter().position(|own| named(&own.0) == kind)
        };
        if let (Some(theirs), Some(own)) = (at(35), at(14)) {
            if theirs < own {
                all.swap(theirs, own);
            }
        }
        let mut out = Vec::new();
        for (name, text) in all {
            match self.make(name, text) {
                Ok(own) => add(&mut out, own),
                Err(why) => return Err(format!("{name}: {why}")),
            }
        }
        Ok(out)
    }
    /// What a section is tried with, before there is anything to put it into. `signs` is false for
    /// a request, which has no issuer.
    pub fn trial(config: &'a Config, signs: bool) -> Self {
        Self {
            config,
            subject: &[48, 0],
            info: &[],
            issuer: signs.then_some(Issuer {
                name: &[48, 0],
                serial: &[1],
                key_id: Some(vec![0]),
                others: None,
                info: &[],
                own: false,
            }),
        }
    }
}
impl Context<'_> {
    /// Name the keys of the new certificate and of the one that signs it, unless that was done, or
    /// ruled out with "none", whose value is empty.
    pub fn identify(&self, all: &mut Vec<Own>) -> Made<()> {
        let has = |all: &[Own], last| all.iter().any(|own| own.oid == oid(last));
        if !has(all, 14) {
            all.extend(self.make("subjectKeyIdentifier", "hash")?);
        }
        let others = self
            .issuer
            .as_ref()
            .is_some_and(|own| own.info != self.info);
        if !has(all, 35) && others {
            all.extend(self.make("authorityKeyIdentifier", "keyid, issuer")?);
        }
        all.retain(|own| !own.value.is_empty());
        Ok(())
    }
}
/// Add an extension, in the place of one of the same kind.
pub fn add(all: &mut Vec<Own>, own: Option<Own>) {
    if let Some(own) = own {
        all.retain(|had| had.oid != own.oid);
        all.push(own);
    }
}
/// A name without the period and the number that tell two of the same apart.
fn base(name: &str) -> &str {
    name.split_once('.').map_or(name, |own| own.0)
}
fn identifier(text: &str) -> Made<Vec<u8>> {
    named(text.trim()).map_or_else(|| wrong("Unknown object identifier", text), Ok)
}
fn whole(text: &str) -> Made<Vec<u8>> {
    match number(text) {
        Some(own) => Ok(integer(&own)),
        None => wrong("This is no number", text),
    }
}
const USES: [(&str, &str); 9] = [
    ("digitalSignature", "Digital Signature"),
    ("nonRepudiation", "Non Repudiation"),
    ("keyEncipherment", "Key Encipherment"),
    ("dataEncipherment", "Data Encipherment"),
    ("keyAgreement", "Key Agreement"),
    ("keyCertSign", "Certificate Sign"),
    ("cRLSign", "CRL Sign"),
    ("encipherOnly", "Encipher Only"),
    ("decipherOnly", "Decipher Only"),
];
const KINDS: [(&str, &str); 8] = [
    ("client", "SSL Client"),
    ("server", "SSL Server"),
    ("email", "S/MIME"),
    ("objsign", "Object Signing"),
    ("reserved", "Unused"),
    ("sslCA", "SSL CA"),
    ("emailCA", "S/MIME CA"),
    ("objCA", "Object Signing CA"),
];
const REASONS: [(&str, &str); 9] = [
    ("unused", "Unused"),
    ("keyCompromise", "Key Compromise"),
    ("CACompromise", "CA Compromise"),
    ("affiliationChanged", "Affiliation Changed"),
    ("superseded", "Superseded"),
    ("cessationOfOperation", "Cessation Of Operation"),
    ("certificateHold", "Certificate Hold"),
    ("privilegeWithdrawn", "Privilege Withdrawn"),
    ("AACompromise", "AA Compromise"),
];

#[test]
fn values_that_no_one_can_mean() {
    let config = Config::parse("[l]\nCN=a\n[bad]\nfoo=a").unwrap();
    let context = Context {
        config: &config,
        subject: &[],
        info: &[],
        issuer: None,
    };
    for (name, text) in [
        ("foo", "bar"),
        ("subjectAltName", ""),
        ("subjectAltName", "foo"),
        ("subjectAltName", "DNS:"),
        ("subjectAltName", "DNS:a,"),
        ("subjectAltName", "IP:1.2.3"),
        ("subjectAltName", "IP:1.2.3.4/8"),
        ("subjectAltName", "@none"),
        ("subjectAltName", "dirName:bad"),
        ("nameConstraints", "permitted;IP:1.2.3.4"),
        ("nameConstraints", "permitted;IP:1.2.3.4/ffff::"),
        ("basicConstraints", "CA:maybe"),
        ("keyUsage", "foo"),
        ("authorityKeyIdentifier", "keyid"),
        ("1.2.3", "x"),
        ("1.2.3", "DER:0"),
    ] {
        assert!(context.make(name, text).is_err(), "{name}={text}");
    }
    let own = context
        .make("subjectAltName", "critical, DNS.1:a, dirName:l")
        .unwrap()
        .unwrap();
    assert!(own.critical);
    assert_eq!(
        own.value,
        hex("3013820161a40e300c310a30080603550403 0c0161"
            .replace(' ', "")
            .as_str())
        .unwrap()
    );
}
