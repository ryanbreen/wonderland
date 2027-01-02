//! A message as people read it: each field of RFC 5652, or of RFC 2315, with its name.
use super::{
    super::{
        asn1parse,
        names::{tag_name, Look, CAPITALS},
        text::{capitals, dump},
    },
    ber, sealed, signed,
    store::{self, Both},
    COMPRESSED, DIGESTED,
};
use bu_cipher::der::Der;
use bu_tls::x509::{self, dotted, form, integer, long, Extension, Listing, View};

struct Page {
    out: Vec<u8>,
    look: Look,
    /// With the names that RFC 2315 has.
    older: bool,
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
        let width = 16usize.saturating_sub((indent - 4) / 4).max(1);
        self.out.extend(dump(raw, width, indent).bytes());
    }
    fn either(&self, older: &'static str, newer: &'static str) -> &'static str {
        if self.older {
            older
        } else {
            newer
        }
    }
    /// The parts of a set, with an empty line between two of them.
    fn each<T>(
        &mut self,
        at: usize,
        (title, none): (&str, &str),
        all: &[T],
        show: impl Fn(&mut Self, &T) -> Option<()>,
    ) -> Option<()> {
        self.line(at, &format!("{title}:"));
        if all.is_empty() {
            self.line(at + 2, none);
        }
        for (count, one) in all.iter().enumerate() {
            if count > 0 {
                self.out.push(b'\n');
            }
            show(self, one)?;
        }
        Some(())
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
        let oid = form::oid(&mut own)?;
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
    fn extensions(&mut self, at: usize, all: &[Extension]) -> Option<()> {
        self.each(at, ("extensions", "<ABSENT>"), all, |page, one| {
            page.line(at + 4, &format!("object: {}", object(one.oid)));
            let critical = if one.critical { "TRUE" } else { "FALSE" };
            page.line(at + 4, &format!("critical: {critical}"));
            page.string(at + 4, "value", one.value);
            Some(())
        })
    }
    /// Who signed a certificate or a list, and how.
    fn hand(&mut self, at: usize, raw: &[u8]) -> Option<()> {
        let mut whole = Der::sequence(raw)?;
        whole.seq()?;
        self.titled(at, "sig_alg", whole.seq()?)?;
        self.bits(at, "signature", whole.read(3)?);
        Some(())
    }
    fn time(&mut self, at: usize, title: &str, raw: &[u8]) -> Option<()> {
        let time = x509::time(&mut Der(raw))?;
        self.line(at, &format!("{title}: {time}"));
        Some(())
    }
    fn list(&mut self, at: usize, raw: &[u8]) -> Option<()> {
        let own = Listing::read(raw)?;
        self.line(at, "crl: ");
        let to = at + 2;
        match own.version {
            0 => self.line(to, "version: <ABSENT>"),
            version => self.line(to, &format!("version: {version}")),
        }
        self.titled(to, "sig_alg", own.signed.algorithm)?;
        self.name(to, "issuer", own.issuer);
        self.time(to, "lastUpdate", own.from)?;
        match own.until {
            Some(raw) => self.time(to, "nextUpdate", raw)?,
            None => self.line(to, "nextUpdate: <ABSENT>"),
        }
        self.each(to, ("revoked", "<ABSENT>"), &own.entries, |page, one| {
            page.line(to + 4, &format!("serialNumber: {}", number(one.0)));
            page.time(to + 4, "revocationDate", one.1)?;
            page.extensions(to + 4, &one.2)
        })?;
        self.extensions(to, &own.extensions)?;
        self.hand(at, raw)
    }
    fn certificate(&mut self, at: usize, raw: &[u8]) -> Option<()> {
        let own = View::read(raw)?;
        self.line(at, "cert_info: ");
        let to = at + 2;
        match own.version {
            0 => self.line(to, "version: <ABSENT>"),
            version => self.line(to, &format!("version: {version}")),
        }
        self.line(to, &format!("serialNumber: {}", number(own.serial)));
        self.titled(to, "signature", own.algorithm)?;
        self.name(to, "issuer", own.issuer);
        self.line(to, "validity: ");
        self.time(to + 2, "notBefore", own.start)?;
        self.time(to + 2, "notAfter", own.end)?;
        self.name(to, "subject", own.subject);
        self.line(to, &format!("key: {}X509_PUBKEY: ", " ".repeat(to)));
        let mut info = Der::sequence(own.info)?;
        self.titled(to + 2, "algor", info.seq()?)?;
        self.bits(to + 2, "public_key", info.read(3)?);
        self.line(to, "issuerUID: <ABSENT>");
        self.line(to, "subjectUID: <ABSENT>");
        self.extensions(to, &own.extensions)?;
        self.hand(at, raw)
    }
    fn who(&mut self, at: usize, own: &signed::Who) {
        match own {
            signed::Who::Issued(issuer, serial) => {
                let title = self.either("issuer_and_serial", "d.issuerAndSerialNumber");
                self.line(at, &format!("{title}: "));
                self.name(at + 2, "issuer", issuer);
                let title = self.either("serial", "serialNumber");
                self.line(at + 2, &format!("{title}: {}", number(serial)));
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
            self.line(at + 4, &format!("object: {}", object(form::oid(&mut own)?)));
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
        self.digests(4, &all.digests)?;
        own.read(49)?;
        self.content(4, own.seq()?)?;
        self.kept(4, &all.certificates, &all.lists)?;
        self.signers(4, &all.signers)
    }
    fn digests(&mut self, at: usize, all: &[&[u8]]) -> Option<()> {
        let title = self.either("md_algs", "digestAlgorithms");
        self.each(at, (title, "<EMPTY>"), all, |page, one| {
            page.algorithm(at + 4, Der::sequence(one)?)
        })
    }
    /// Certificates and lists.
    fn kept(&mut self, at: usize, certificates: &[&[u8]], lists: &[&[u8]]) -> Option<()> {
        let title = self.either("cert", "certificates");
        self.each(at, (title, "<ABSENT>"), certificates, |page, one| {
            if !page.older {
                page.line(at + 2, "d.certificate: ");
            }
            page.certificate(at + 4, one)
        })?;
        let title = self.either("crl", "crls");
        self.each(at, (title, "<ABSENT>"), lists, |page, one| {
            if !page.older {
                page.line(at + 2, "d.crl: ");
            }
            page.list(at + 4, one)
        })
    }
    fn signers(&mut self, at: usize, all: &[signed::Signer]) -> Option<()> {
        let title = self.either("signer_info", "signerInfos");
        self.each(at, (title, "<EMPTY>"), all, |page, one| {
            let mut own = Der::sequence(one.raw)?;
            let at = at + 4;
            page.line(at, &format!("version: {}", number(own.read(2)?)));
            page.who(at, &one.who);
            page.titled(at, page.either("digest_alg", "digestAlgorithm"), one.digest)?;
            page.attributes(at, page.either("auth_attr", "signedAttrs"), one.signed)?;
            let title = page.either("digest_enc_alg", "signatureAlgorithm");
            page.titled(at, title, one.algorithm)?;
            page.string(at, page.either("enc_digest", "signature"), one.signature);
            signed::Who::read(&mut own)?;
            let mut last = None;
            while let Some(tag) = own.peek() {
                last = Some(own.read(tag)?).filter(|_| tag == 0xa1);
            }
            page.attributes(at, page.either("unauth_attr", "unsignedAttrs"), last)
        })
    }
    /// EncryptedContentInfo.
    fn sealed(&mut self, at: usize, title: &str, mut own: Der) -> Option<()> {
        self.line(at, &format!("{title}: "));
        let kind = self.either("content_type", "contentType");
        self.line(at + 2, &format!("{kind}: {}", object(form::oid(&mut own)?)));
        let how = self.either("algorithm", "contentEncryptionAlgorithm");
        self.titled(at + 2, how, own.seq()?)?;
        let title = self.either("enc_data", "encryptedContent");
        match own.peek() {
            None => self.line(at + 2, &format!("{title}: <ABSENT>")),
            Some(_) => {
                let raw = ber::joined(&mut own, 0x80)?;
                self.string(at + 2, title, &raw);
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
/// How RFC 2315 has it, where what is signed is another whole message.
impl Page {
    fn recipients(&mut self, at: usize, all: &[&[u8]]) -> Option<()> {
        self.each(at, ("recipientinfo", "<EMPTY>"), all, |page, one| {
            let mut own = Der::sequence(one)?;
            page.line(at + 4, &format!("version: {}", number(own.read(2)?)));
            let who = signed::Who::read(&mut own)?;
            page.who(at + 4, &who);
            page.titled(at + 4, "key_enc_algor", own.seq()?)?;
            page.string(at + 4, "enc_key", own.read(4)?);
            Some(())
        })
    }
    fn nested(&mut self, at: usize, raw: &[u8]) -> Option<()> {
        let (kind, inside) = signed::kind(raw)?;
        self.line(at, &format!("type: {}", object(kind)));
        let title = match kind {
            signed::DATA => "d.data",
            signed::SIGNED => "d.sign",
            sealed::ENVELOPED => "d.enveloped",
            store::BOTH => "d.signed_and_enveloped",
            sealed::ENCRYPTED => "d.encrypted",
            DIGESTED => "d.digest",
            _ => "d.other",
        };
        let Some(inside) = inside else {
            self.line(at, &format!("{title}: <ABSENT>"));
            return Some(());
        };
        if title == "d.other" {
            return self.any(at, "d.other: ", inside);
        }
        self.line(at, &format!("{title}: "));
        let to = at + 2;
        if kind == signed::DATA {
            self.bytes(to, Der(inside).read(4)?);
            return Some(());
        }
        let mut own = Der::sequence(inside)?;
        self.line(to, &format!("version: {}", number(own.read(2)?)));
        match kind {
            signed::SIGNED => {
                let all = signed::Signed::read(inside)?;
                self.digests(to, &all.digests)?;
                own.read(49)?;
                self.line(to, "contents: ");
                self.nested(to + 2, own.element(48)?.0)?;
                self.kept(to, &all.certificates, &all.lists)?;
                self.signers(to, &all.signers)
            }
            sealed::ENVELOPED => {
                self.recipients(to, &signed::each(own.read(49)?)?)?;
                self.sealed(to, "enc_data", own.seq()?)
            }
            store::BOTH => {
                let all = Both::read(inside)?;
                self.recipients(to, &all.recipients)?;
                self.digests(to, &all.digests)?;
                self.sealed(to, "enc_data", all.sealed)?;
                self.kept(to, &all.certificates, &all.lists)?;
                self.signers(to, &all.signers)
            }
            sealed::ENCRYPTED => self.sealed(to, "enc_data", own.seq()?),
            _ => {
                self.titled(to, "md", own.seq()?)?;
                self.line(to, "contents: ");
                self.nested(to + 2, own.element(48)?.0)?;
                self.string(to, "digest", own.read(4)?);
                Some(())
            }
        }
    }
}
/// All of a message, which is in DER. What is damaged ends the text, and gives false.
pub fn message(raw: &[u8], look: Look) -> (Vec<u8>, bool) {
    let mut page = Page {
        out: Vec::new(),
        look,
        older: false,
    };
    let whole = page.whole(raw).is_some();
    (page.out, whole)
}
/// The same with the names of PKCS #7.
pub fn older(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut page = Page {
        out: b"PKCS7: \n".to_vec(),
        look: CAPITALS,
        older: true,
    };
    let whole = page.nested(2, raw).is_some();
    (page.out, whole)
}
