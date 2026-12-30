//! A message as people read it: each field of RFC 5652 with its name.
use super::{
    super::{
        asn1parse,
        names::{tag_name, Look},
        text::{capitals, dump},
    },
    ber, sealed, signed, COMPRESSED, DIGESTED,
};
use bu_cipher::der::Der;
use bu_tls::x509::{self, dotted, integer, long, View};

struct Page {
    out: Vec<u8>,
    look: Look,
}
/// A number that is not long as it is, and another one with hexadecimal digits.
fn number(raw: &[u8]) -> String {
    let (negative, own) = integer(raw);
    let sign = if negative { "-" } else { "" };
    match own.len() {
        0..=8 => {
            let value = own.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
            format!("{sign}{value}")
        }
        _ => format!("{sign}0x{}", capitals(&own, "")),
    }
}
/// The name of an identifier, and its numbers.
fn object(oid: &[u8]) -> String {
    let numbers = dotted(oid);
    let name = match long(oid) {
        own if own == numbers => "undefined".into(),
        own => own,
    };
    format!("{name} ({numbers})")
}
impl Page {
    fn line(&mut self, indent: usize, text: &str) {
        self.out.extend(" ".repeat(indent).bytes());
        self.out.extend(text.bytes());
        self.out.push(b'\n');
    }
    fn bytes(&mut self, indent: usize, raw: &[u8]) {
        let width = 16 - (indent - 4) / 4;
        self.out.extend(dump(raw, width, indent).bytes());
    }
    fn string(&mut self, indent: usize, title: &str, raw: &[u8]) {
        self.line(indent, &format!("{title}: "));
        self.bytes(indent + 2, raw);
    }
    fn name(&mut self, indent: usize, title: &str, raw: &[u8]) {
        self.out.extend(" ".repeat(indent).bytes());
        self.out.extend(format!("{title}: ").bytes());
        self.out.extend(self.look.show(raw, indent));
        self.out.push(b'\n');
    }
    fn bits(&mut self, indent: usize, title: &str, raw: &[u8]) {
        let (unused, own) = raw.split_first().unwrap_or((&0, &[]));
        self.line(indent, &format!("{title}:  ({unused} unused bits)"));
        self.bytes(indent + 2, own);
    }
    /// A value of any kind behind a title.
    fn any(&mut self, indent: usize, title: &str, raw: &[u8]) -> Option<()> {
        let mut own = Der(raw);
        let tag = own.peek()?;
        let inside = own.read(tag)?;
        let kind = tag_name(tag);
        let text = match tag {
            5 => {
                self.line(indent, &format!("{title}NULL"));
                return Some(());
            }
            1 => (if inside == [0] { "FALSE" } else { "TRUE" }).into(),
            2 | 10 => number(inside),
            6 => object(inside),
            23 | 24 => x509::time(&mut Der(raw))?,
            12 | 18 | 19 | 20 | 22 | 26 | 30 => {
                let text = x509::text(tag, inside);
                String::from_utf8_lossy(&bu_tls::printable(text.as_bytes())).into_owned()
            }
            4 | 3 => {
                self.line(indent, &format!("{title}{kind}:"));
                self.bytes(indent + 2, inside);
                return Some(());
            }
            _ => {
                let kind = if tag & 0xc0 == 0 { kind } else { "OTHER" };
                self.line(indent, &format!("{title}{kind}:"));
                self.out.extend(asn1parse::listed(raw, false)?);
                return Some(());
            }
        };
        self.line(indent, &format!("{title}{kind}:{text}"));
        Some(())
    }
    /// What is inside of an AlgorithmIdentifier.
    fn algorithm(&mut self, indent: usize, mut own: Der) -> Option<()> {
        let oid = own.oid()?;
        self.line(indent, &format!("algorithm: {}", object(oid)));
        match own.peek() {
            None => self.line(indent, "parameter: <ABSENT>"),
            Some(_) => self.any(indent, "parameter: ", own.0)?,
        }
        Some(())
    }
    fn titled(&mut self, indent: usize, title: &str, own: Der) -> Option<()> {
        self.line(indent, &format!("{title}: "));
        self.algorithm(indent + 2, own)
    }
    fn certificate(&mut self, at: usize, raw: &[u8]) -> Option<()> {
        let own = View::read(raw)?;
        self.line(at, "d.certificate: ");
        self.line(at + 2, "cert_info: ");
        let to = at + 4;
        match own.version {
            0 => self.line(to, "version: <ABSENT>"),
            version => self.line(to, &format!("version: {version}")),
        }
        self.line(to, &format!("serialNumber: {}", number(own.serial)));
        self.titled(to, "signature", own.algorithm)?;
        self.name(to, "issuer", own.issuer);
        self.line(to, "validity: ");
        for (title, raw) in [("notBefore", own.start), ("notAfter", own.end)] {
            let time = x509::time(&mut Der(raw))?;
            self.line(to + 2, &format!("{title}: {time}"));
        }
        self.name(to, "subject", own.subject);
        self.line(to, &format!("key: {}X509_PUBKEY: ", " ".repeat(to)));
        let mut info = Der::sequence(own.info)?;
        self.titled(to + 2, "algor", info.seq()?)?;
        self.bits(to + 2, "public_key", info.read(3)?);
        self.line(to, "issuerUID: <ABSENT>");
        self.line(to, "subjectUID: <ABSENT>");
        self.line(to, "extensions:");
        if own.extensions.is_empty() {
            self.line(to + 2, "<ABSENT>");
        }
        for (count, one) in own.extensions.iter().enumerate() {
            if count > 0 {
                self.out.push(b'\n');
            }
            self.line(to + 4, &format!("object: {}", object(one.oid)));
            let critical = if one.critical { "TRUE" } else { "FALSE" };
            self.line(to + 4, &format!("critical: {critical}"));
            self.string(to + 4, "value", one.value);
        }
        self.titled(at + 2, "sig_alg", own.signed.algorithm)?;
        let mut whole = Der::sequence(raw)?;
        whole.seq()?;
        whole.seq()?;
        self.bits(at + 2, "signature", whole.read(3)?);
        Some(())
    }
    fn who(&mut self, at: usize, own: &signed::Who) {
        match own {
            signed::Who::Issued(issuer, serial) => {
                self.line(at, "d.issuerAndSerialNumber: ");
                self.name(at + 2, "issuer", issuer);
                self.line(at + 2, &format!("serialNumber: {}", number(serial)));
            }
            signed::Who::Key(id) => self.string(at, "d.subjectKeyIdentifier", id),
        }
    }
    /// The attributes of a set, whose tag is one of a place.
    fn attributes(&mut self, at: usize, title: &str, set: Option<&[u8]>) -> Option<()> {
        self.line(at, &format!("{title}:"));
        let Some(set) = set else {
            self.line(at + 2, "<ABSENT>");
            return Some(());
        };
        let mut set = Der(set);
        let mut first = true;
        while set.peek().is_some() {
            if !std::mem::take(&mut first) {
                self.out.push(b'\n');
            }
            let mut own = set.seq()?;
            self.line(at + 4, &format!("object: {}", object(own.oid()?)));
            self.line(at + 4, "set:");
            let mut values = Der(own.read(49)?);
            while let Some(tag) = values.peek() {
                self.any(at + 6, "", values.element(tag)?.0)?;
            }
        }
        Some(())
    }
    /// EncapsulatedContentInfo.
    fn content(&mut self, at: usize, own: Der) -> Option<()> {
        let (kind, content) = signed::content(own)?;
        self.line(at, "encapContentInfo: ");
        self.line(at + 2, &format!("eContentType: {}", object(kind)));
        match content {
            None => self.line(at + 2, "eContent: <ABSENT>"),
            Some(own) => self.string(at + 2, "eContent", own),
        }
        Some(())
    }
    fn signed(&mut self, raw: &[u8]) -> Option<()> {
        let mut own = Der::sequence(raw)?;
        let all = signed::Signed::read(raw)?;
        self.line(4, &format!("version: {}", number(own.read(2)?)));
        self.line(4, "digestAlgorithms:");
        for (count, one) in all.digests.iter().enumerate() {
            if count > 0 {
                self.out.push(b'\n');
            }
            self.algorithm(8, Der::sequence(one)?)?;
        }
        own.read(49)?;
        self.content(4, own.seq()?)?;
        self.line(4, "certificates:");
        if all.certificates.is_empty() {
            self.line(6, "<ABSENT>");
        }
        for (count, one) in all.certificates.iter().enumerate() {
            if count > 0 {
                self.out.push(b'\n');
            }
            self.certificate(6, one)?;
        }
        self.line(4, "crls:");
        if all.lists.is_empty() {
            self.line(6, "<ABSENT>");
        }
        for one in &all.lists {
            self.any(6, "d.crl: ", one)?;
        }
        self.line(4, "signerInfos:");
        for (count, one) in all.signers.iter().enumerate() {
            if count > 0 {
                self.out.push(b'\n');
            }
            let mut own = Der::sequence(one.raw)?;
            self.line(8, &format!("version: {}", number(own.read(2)?)));
            self.who(8, &one.who);
            self.titled(8, "digestAlgorithm", one.digest)?;
            self.attributes(8, "signedAttrs", one.signed)?;
            self.titled(8, "signatureAlgorithm", one.algorithm)?;
            self.string(8, "signature", one.signature);
            signed::Who::read(&mut own)?;
            let mut last = None;
            while let Some(tag) = own.peek() {
                last = Some(own.read(tag)?).filter(|_| tag == 0xa1);
            }
            self.attributes(8, "unsignedAttrs", last)?;
        }
        Some(())
    }
    /// EncryptedContentInfo.
    fn sealed(&mut self, at: usize, title: &str, mut own: Der) -> Option<()> {
        self.line(at, &format!("{title}: "));
        self.line(at + 2, &format!("contentType: {}", object(own.oid()?)));
        self.titled(at + 2, "contentEncryptionAlgorithm", own.seq()?)?;
        match own.peek() {
            None => self.line(at + 2, "encryptedContent: <ABSENT>"),
            Some(_) => {
                let raw = ber::joined(&mut own, 0x80)?;
                self.string(at + 2, "encryptedContent", &raw);
            }
        }
        Some(())
    }
    fn recipient(&mut self, tag: u8, raw: &[u8]) -> Option<()> {
        let mut own = Der(raw);
        let mut version = Der(raw);
        let version = |tag| Some(number(version.read(tag)?));
        match tag {
            48 => {
                self.line(6, "d.ktri: ");
                self.line(8, &format!("version: {}", { version }(2)?));
                own.read(2)?;
                let who = signed::Who::read(&mut own)?;
                self.who(8, &who);
                self.titled(8, "keyEncryptionAlgorithm", own.seq()?)?;
                self.string(8, "encryptedKey", own.read(4)?);
            }
            0xa1 => {
                self.line(6, "d.kari: ");
                self.line(8, &format!("version: {}", { version }(2)?));
                own.read(2)?;
                let mut from = Der(own.read(0xa0)?);
                match from.peek()? {
                    0xa1 => {
                        let mut key = Der(from.read(0xa1)?);
                        self.line(8, "d.originatorKey: ");
                        self.titled(10, "algorithm", key.seq()?)?;
                        self.bits(10, "publicKey", key.read(3)?);
                    }
                    _ => {
                        let who = signed::Who::read(&mut from)?;
                        self.who(8, &who);
                    }
                }
                match own.peek()? {
                    0xa1 => {
                        let more = Der(own.read(0xa1)?).read(4)?;
                        self.string(8, "ukm", more);
                    }
                    _ => self.line(8, "ukm: <ABSENT>"),
                }
                self.titled(8, "keyEncryptionAlgorithm", own.seq()?)?;
                self.line(8, "recipientEncryptedKeys:");
                let mut keys = own.seq()?;
                let mut first = true;
                while keys.peek().is_some() {
                    if !std::mem::take(&mut first) {
                        self.out.push(b'\n');
                    }
                    let mut one = keys.seq()?;
                    if one.peek()? == 0xa0 {
                        self.line(12, "d.rKeyId: ");
                        let id = Der(one.read(0xa0)?).read(4)?;
                        self.string(14, "subjectKeyIdentifier", id);
                        self.line(14, "date: <ABSENT>");
                        self.line(14, "other: <ABSENT>");
                    } else {
                        let who = signed::Who::read(&mut one)?;
                        self.who(12, &who);
                    }
                    self.string(12, "encryptedKey", one.read(4)?);
                }
            }
            0xa2 => {
                self.line(6, "d.kekri: ");
                self.line(8, &format!("version: {}", { version }(2)?));
                own.read(2)?;
                self.line(8, "kekid: ");
                self.string(10, "keyIdentifier", own.seq()?.read(4)?);
                self.line(10, "date: <ABSENT>");
                self.line(10, "other: <ABSENT>");
                self.titled(8, "keyEncryptionAlgorithm", own.seq()?)?;
                self.string(8, "encryptedKey", own.read(4)?);
            }
            0xa3 => {
                self.line(6, "d.pwri: ");
                self.line(8, &format!("version: {}", { version }(2)?));
                own.read(2)?;
                match own.peek()? {
                    0xa0 => {
                        let derive = Der(own.read(0xa0)?);
                        self.titled(8, "keyDerivationAlgorithm", derive)?;
                    }
                    _ => self.line(8, "keyDerivationAlgorithm: <ABSENT>"),
                }
                self.titled(8, "keyEncryptionAlgorithm", own.seq()?)?;
                self.string(8, "encryptedKey", own.read(4)?);
            }
            _ => self.line(6, "d.ori: "),
        }
        Some(())
    }
    fn envelope(&mut self, raw: &[u8], authenticated: bool) -> Option<()> {
        let mut own = Der::sequence(raw)?;
        self.line(4, &format!("version: {}", number(own.read(2)?)));
        match own.peek()? {
            0xa0 => {
                self.line(4, "originatorInfo: ");
                own.read(0xa0)?;
            }
            _ => self.line(4, "originatorInfo: <ABSENT>"),
        }
        self.line(4, "recipientInfos:");
        let mut set = Der(own.read(49)?);
        let mut first = true;
        while let Some(tag) = set.peek() {
            if !std::mem::take(&mut first) {
                self.out.push(b'\n');
            }
            self.recipient(tag, set.read(tag)?)?;
        }
        if authenticated {
            self.sealed(4, "authEncryptedContentInfo", own.seq()?)?;
            let mut set = |tag| match own.peek() {
                Some(next) if next == tag => own.read(tag),
                _ => None,
            };
            let covered = set(0xa1);
            self.attributes(4, "authAttrs", covered)?;
            self.string(4, "mac", own.read(4)?);
        } else {
            self.sealed(4, "encryptedContentInfo", own.seq()?)?;
        }
        let last = own.peek().and_then(|tag| own.read(tag));
        let title = if authenticated {
            "unauthAttrs"
        } else {
            "unprotectedAttrs"
        };
        self.attributes(4, title, last)
    }
    fn whole(&mut self, raw: &[u8]) -> Option<()> {
        self.line(0, "CMS_ContentInfo: ");
        let (kind, inside) = signed::kind(raw)?;
        self.line(2, &format!("contentType: {}", object(kind)));
        let title = match kind {
            signed::DATA => "d.data",
            signed::SIGNED => "d.signedData",
            sealed::ENVELOPED => "d.envelopedData",
            sealed::AUTHENTICATED => "d.authEnvelopedData",
            sealed::ENCRYPTED => "d.encryptedData",
            DIGESTED => "d.digestedData",
            COMPRESSED => "d.compressedData",
            _ => "d.other",
        };
        let Some(inside) = inside else {
            self.line(2, &format!("{title}: <ABSENT>"));
            return Some(());
        };
        if title == "d.other" {
            return self.any(2, "d.other: ", inside);
        }
        self.line(2, &format!("{title}: "));
        match kind {
            signed::DATA => self.bytes(4, Der(inside).read(4)?),
            signed::SIGNED => self.signed(inside)?,
            sealed::ENVELOPED | sealed::AUTHENTICATED => {
                self.envelope(inside, kind == sealed::AUTHENTICATED)?;
            }
            sealed::ENCRYPTED => {
                let mut own = Der::sequence(inside)?;
                self.line(4, &format!("version: {}", number(own.read(2)?)));
                self.sealed(4, "encryptedContentInfo", own.seq()?)?;
                let last = own.peek().and_then(|tag| own.read(tag));
                self.attributes(4, "unprotectedAttrs", last)?;
            }
            _ => {
                let mut own = Der::sequence(inside)?;
                self.line(4, &format!("version: {}", number(own.read(2)?)));
                let small = kind == COMPRESSED;
                let title = if small {
                    "compressionAlgorithm"
                } else {
                    "digestAlgorithm"
                };
                self.titled(4, title, own.seq()?)?;
                self.content(4, own.seq()?)?;
                if !small {
                    self.string(4, "digest", own.read(4)?);
                }
            }
        }
        Some(())
    }
}
/// All of a message, which is in DER. What is damaged ends the text, and gives false.
pub fn message(raw: &[u8], look: Look) -> (Vec<u8>, bool) {
    let mut page = Page {
        out: Vec::new(),
        look,
    };
    let whole = page.whole(raw).is_some();
    (page.out, whole)
}
