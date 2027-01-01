//! ISAKMP (RFC 2408), which sets up the keys of IPsec: IKE in its first version (RFC 2407 and
//! RFC 2409) and in its second (RFC 7296). Most of it is encrypted, and says no more than that.
use super::{ip::Hosts, *};

/// The version of the first header, which settles how the payloads behind it are to be read.
#[derive(Clone, Copy, PartialEq)]
enum Ike {
    One,
    Two,
}

const PAYLOADS: &[(u32, &str)] = &[
    (0, "none"),
    (1, "sa"),
    (2, "p"),
    (3, "t"),
    (4, "ke"),
    (5, "id"),
    (6, "cert"),
    (7, "cr"),
    (8, "hash"),
    (9, "sig"),
    (10, "nonce"),
    (11, "n"),
    (12, "d"),
    (13, "vid"),
    (33, "v2sa"),
    (34, "v2ke"),
    (35, "v2IDi"),
    (36, "v2IDr"),
    (37, "v2cert"),
    (38, "v2cr"),
    (39, "v2auth"),
    (40, "v2nonce"),
    (41, "v2n"),
    (42, "v2d"),
    (43, "v2vid"),
    (44, "v2TSi"),
    (45, "v2TSr"),
    (46, "v2e"),
    (47, "v2cp"),
    (48, "v2eap"),
];
const EXCHANGES: &[(u32, &str)] = &[
    (0, "none"),
    (1, "base"),
    (2, "ident"),
    (3, "auth"),
    (4, "agg"),
    (5, "inf"),
    (32, "oakley-quick"),
    (33, "oakley-newgroup"),
    (34, "ikev2_init"),
    (35, "ikev2_auth"),
    (36, "child_sa"),
    (37, "inf2"),
];
const PROTOCOLS: &[(u32, &str)] = &[
    (1, "isakmp"),
    (2, "ipsec-ah"),
    (3, "ipsec-esp"),
    (4, "ipcomp"),
];
const AH: &[(u32, &str)] = &[
    (1, "(reserved)"),
    (2, "md5"),
    (3, "sha"),
    (4, "1des"),
    (5, "sha2-256"),
    (6, "sha2-384"),
    (7, "sha2-512"),
];
const ESP: &[(u32, &str)] = &[
    (1, "1des-iv64"),
    (2, "1des"),
    (3, "3des"),
    (4, "rc5"),
    (5, "idea"),
    (6, "cast"),
    (7, "blowfish"),
    (8, "3idea"),
    (9, "1des-iv32"),
    (10, "rc4"),
    (11, "null"),
    (12, "aes"),
];
const IPCOMP: &[(u32, &str)] = &[(1, "oui"), (2, "deflate"), (3, "lzs")];
const GROUPS: &[(u32, &str)] = &[
    (1, "modp768"),
    (2, "modp1024"),
    (3, "EC2N 2^155"),
    (4, "EC2N 2^185"),
    (5, "modp1536"),
    (6, "iana-grp06"),
    (7, "iana-grp07"),
    (8, "iana-grp08"),
    (9, "iana-grp09"),
    (10, "iana-grp10"),
    (11, "iana-grp11"),
    (12, "iana-grp12"),
    (13, "iana-grp13"),
    (14, "modp2048"),
    (15, "modp3072"),
    (16, "modp4096"),
    (17, "modp6144"),
    (18, "modp8192"),
];
const LIFE: &[(u32, &str)] = &[(1, "sec"), (2, "kb")];

/// What a transform's attribute is called, and the names of its values.
type Attribute = (&'static str, &'static [(u32, &'static str)]);
/// Of the first phase (RFC 2409, appendix A), from number 1.
const FIRST: &[Attribute] = &[
    (
        "enc",
        &[
            (1, "1des"),
            (2, "idea"),
            (3, "blowfish"),
            (4, "rc5"),
            (5, "3des"),
            (6, "cast"),
            (7, "aes"),
        ],
    ),
    (
        "hash",
        &[
            (1, "md5"),
            (2, "sha1"),
            (3, "tiger"),
            (4, "sha2-256"),
            (5, "sha2-384"),
            (6, "sha2-512"),
        ],
    ),
    (
        "auth",
        &[
            (1, "preshared"),
            (2, "dss"),
            (3, "rsa sig"),
            (4, "rsa enc"),
            (5, "rsa enc revised"),
        ],
    ),
    ("group desc", GROUPS),
    ("group type", &[(1, "MODP"), (2, "ECP"), (3, "EC2N")]),
    ("group prime", &[]),
    ("group gen1", &[]),
    ("group gen2", &[]),
    ("group curve A", &[]),
    ("group curve B", &[]),
    ("lifetype", LIFE),
    ("lifeduration", &[]),
    ("prf", &[]),
    ("keylen", &[]),
    ("field", &[]),
    ("order", &[]),
];
/// Of the second phase (RFC 2407, section 4.5).
const SECOND: &[Attribute] = &[
    ("lifetype", LIFE),
    ("life", &[]),
    ("group desc", GROUPS),
    ("enc mode", &[(1, "tunnel"), (2, "transport")]),
    (
        "auth",
        &[
            (1, "hmac-md5"),
            (2, "hmac-sha1"),
            (3, "1des-mac"),
            (4, "keyed"),
        ],
    ),
    ("keylen", &[]),
    ("rounds", &[]),
    ("dictsize", &[]),
    ("privalg", &[]),
];
/// The kinds of transform in the second version, and the numbers of each.
const TRANSFORMS: [(&str, &[(u32, &str)]); 5] = [
    ("encr", ESP),
    (
        "prf",
        &[
            (1, "hmac-md5"),
            (2, "hmac-sha"),
            (3, "hmac-tiger"),
            (4, "aes128_xcbc"),
        ],
    ),
    (
        "integ",
        &[
            (1, "hmac-md5"),
            (2, "hmac-sha"),
            (3, "dec-mac"),
            (4, "kpdk-md5"),
            (5, "aes-xcbc"),
        ],
    ),
    ("dh", GROUPS),
    ("esn", &[(0, "no-esn"), (1, "esn")]),
];
const NAMES: &[(u32, &str)] = &[
    (1, "IPv4"),
    (2, "FQDN"),
    (3, "user FQDN"),
    (4, "IPv4net"),
    (5, "IPv6"),
    (6, "IPv6net"),
    (7, "IPv4range"),
    (8, "IPv6range"),
    (9, "ASN1 DN"),
    (10, "ASN1 GN"),
    (11, "keyid"),
];
const CERTIFICATES: &[(u32, &str)] = &[
    (0, "none"),
    (1, "pkcs7"),
    (2, "pgp"),
    (3, "dns"),
    (4, "x509sign"),
    (5, "x509ke"),
    (6, "kerberos"),
    (7, "crl"),
    (8, "arl"),
    (9, "spki"),
    (10, "x509attr"),
];
const RESPONDER_LIFETIME: u16 = 24576;
const REPLAY_STATUS: u16 = 24577;
const NOTES: &[(u32, &str)] = &[
    (1, "INVALID-PAYLOAD-TYPE"),
    (2, "DOI-NOT-SUPPORTED"),
    (3, "SITUATION-NOT-SUPPORTED"),
    (4, "INVALID-COOKIE"),
    (5, "INVALID-MAJOR-VERSION"),
    (6, "INVALID-MINOR-VERSION"),
    (7, "INVALID-EXCHANGE-TYPE"),
    (8, "INVALID-FLAGS"),
    (9, "INVALID-MESSAGE-ID"),
    (10, "INVALID-PROTOCOL-ID"),
    (11, "INVALID-SPI"),
    (12, "INVALID-TRANSFORM-ID"),
    (13, "ATTRIBUTES-NOT-SUPPORTED"),
    (14, "NO-PROPOSAL-CHOSEN"),
    (15, "BAD-PROPOSAL-SYNTAX"),
    (16, "PAYLOAD-MALFORMED"),
    (17, "INVALID-KEY-INFORMATION"),
    (18, "INVALID-ID-INFORMATION"),
    (19, "INVALID-CERT-ENCODING"),
    (20, "INVALID-CERTIFICATE"),
    (21, "CERT-TYPE-UNSUPPORTED"),
    (22, "INVALID-CERT-AUTHORITY"),
    (23, "INVALID-HASH-INFORMATION"),
    (24, "AUTHENTICATION-FAILED"),
    (25, "INVALID-SIGNATURE"),
    (26, "ADDRESS-NOTIFICATION"),
    (27, "NOTIFY-SA-LIFETIME"),
    (28, "CERTIFICATE-UNAVAILABLE"),
    (29, "UNSUPPORTED-EXCHANGE-TYPE"),
    (30, "UNEQUAL-PAYLOAD-LENGTHS"),
    (8192, "RESERVED"),
    (16384, "CONNECTED"),
    (24576, "RESPONDER-LIFETIME"),
    (24577, "REPLAY-STATUS"),
    (24578, "INITIAL-CONTACT"),
];
const COOKIE: u16 = 16390;
const NOTES_2: &[(u32, &str)] = &[
    (1, "unsupported_critical_payload"),
    (4, "invalid_ike_spi"),
    (5, "invalid_major_version"),
    (7, "invalid_syntax"),
    (9, "invalid_message_id"),
    (11, "invalid_spi"),
    (14, "no_protocol_chosen"),
    (17, "invalid_ke_payload"),
    (24, "authentication_failed"),
    (34, "single_pair_required"),
    (35, "no_additional_sas"),
    (36, "internal_address_failure"),
    (37, "failed:cp_required"),
    (39, "invalid_selectors"),
    (16384, "initial_contact"),
    (16385, "set_window_size"),
    (16386, "additional_ts_possible"),
    (16387, "ipcomp_supported"),
    (16388, "nat_detection_source_ip"),
    (16389, "nat_detection_destination_ip"),
    (16390, "cookie"),
    (16391, "use_transport_mode"),
    (16392, "http_cert_lookup_supported"),
    (16393, "rekey_sa"),
    (16394, "tfc_padding_not_supported"),
    (16395, "non_first_fragment_also"),
];
const NAMES_2: &[(u32, &str)] = &[
    (1, "ipv4"),
    (2, "fqdn"),
    (3, "rfc822"),
    (5, "ipv6"),
    (9, "dn"),
    (10, "gn"),
    (11, "keyid"),
];
const PROOFS: &[(u32, &str)] = &[
    (0, "invalid"),
    (1, "rsasig"),
    (2, "shared-secret"),
    (3, "dsssig"),
];

const HEADER: usize = 28;
/// How many exchanges are remembered at once, by who began them.
const BEGUN: usize = 1024;

impl Show {
    pub(super) fn isakmp(&mut self, p: Part<'_>, h: &Hosts) -> Done {
        self.proto = "isakmp";
        if p.len < HEADER || p.d.len() < HEADER {
            return Err(Cut);
        }
        let verbose = self.opt.verbose;
        let (first, second): ([u8; 8], [u8; 8]) = (p.array(0)?, p.array(8)?);
        let (next, version) = (p.u8(16)?, p.u8(17)?);
        let (exchange, flags) = (p.u8(18)?, p.u8(19)?);
        let (message, length) = (p.u32(20)?, p.u32(24)? as usize);
        self.o.s("isakmp");
        if verbose > 0 {
            say!(
                self,
                " {}.{} msgid {message:08x}",
                version >> 4,
                version & 15
            );
        }
        if verbose > 1 {
            self.o.s(" cookie ");
            self.o.hexes(&first);
            self.o.s("->");
            self.o.hexes(&second);
        }
        self.o.c(b':');
        let ike = match version >> 4 {
            1 => Ike::One,
            2 => Ike::Two,
            _ => return Ok(()),
        };
        if ike == Ike::One {
            let phase = if message == 0 { "1" } else { "2/others" };
            let who = self.initiator(first, second, h);
            say!(self, " phase {phase} {who} ");
            self.named(EXCHANGES, exchange, "#%");
            if flags != 0 {
                self.o.c(b'[');
                self.letters(flags, &[(1, b'E'), (2, b'C')]);
                self.o.c(b']');
            }
        } else {
            self.o.s(if message == 0 {
                " parent_sa "
            } else {
                " child_sa "
            });
            self.named(EXCHANGES, exchange, "#%");
            if flags != 0 {
                self.o.c(b'[');
                self.letters(flags, &[(8, b'I'), (16, b'V'), (32, b'R')]);
                self.o.c(b']');
            }
        }
        if verbose == 0 {
            return Ok(());
        }
        self.o.c(b':');
        if flags & 1 != 0 {
            self.o.s(" [encrypted ");
            self.named(PAYLOADS, next, "#%");
            self.o.c(b']');
        } else {
            self.payloads(next, p.skip(HEADER), ike);
        }
        if length != p.len {
            say!(self, " (len mismatch: isakmp {length}/ip {})", p.len);
        }
        Ok(())
    }
    pub(super) fn letters(&mut self, flags: u8, names: &[(u8, u8)]) {
        for (bit, letter) in names {
            if flags & bit != 0 {
                self.o.c(*letter);
            }
        }
    }
    /// `I` for who sends as the one that began, `R` for the other, and `?` where the start of
    /// the exchange was not seen. What begins one has no cookie of the other side yet.
    fn initiator(&mut self, first: [u8; 8], second: [u8; 8], h: &Hosts) -> char {
        let (from, to) = (h.from, h.to);
        if second == [0; 8] && !self.begun.contains_key(&first) {
            if self.begun.len() >= BEGUN {
                self.begun.clear();
            }
            self.begun.insert(first, from);
        }
        match self.begun.get(&first) {
            Some(who) if *who == from => 'I',
            Some(who) if *who == to => 'R',
            _ => '?',
        }
    }

    /// The payloads, each of which names the next.
    fn payloads(&mut self, mut kind: u8, p: Part<'_>, ike: Ike) {
        let mut rest = p;
        while kind != 0 {
            let header = (rest.u8(0), rest.u8(1), rest.size(2));
            let (Ok(next), Ok(critical), Ok(size)) = header else {
                return self.cut_payload(kind);
            };
            if size < 4 || size > rest.len || rest.need(size).is_err() {
                return self.cut_payload(kind);
            }
            self.o.s("\n    (");
            let data = rest.slice(4, size - 4);
            if data.len == 0 {
                return self.o.c(b')');
            }
            let done = self.payload(kind, critical & 0x80 != 0, data, ike);
            if done.is_err() {
                self.cut_payload(kind);
            }
            self.o.c(b')');
            // What is encrypted names the first payload inside of it.
            if done.is_err() || (ike == Ike::Two && kind == 46) {
                return;
            }
            rest = rest.skip(size);
            kind = next;
        }
    }
    fn cut_payload(&mut self, kind: u8) {
        self.o.s(" [|");
        self.payload_name(kind);
        self.o.c(b']');
    }
    fn payload_name(&mut self, kind: u8) {
        match kind {
            14..=32 => say!(self, "pay{kind}"),
            _ => self.named(PAYLOADS, kind, "#%"),
        }
    }
    fn payload(&mut self, kind: u8, critical: bool, p: Part<'_>, ike: Ike) -> Done {
        if ike == Ike::Two && (33..=48).contains(&kind) {
            self.o.s(match kind {
                33 => "sa",
                40 => "nonce",
                41 => "n",
                _ => "",
            });
            if !matches!(kind, 33 | 40 | 41) {
                self.payload_name(kind);
            }
            self.o.s(if critical { "[C]:" } else { ":" });
            return self.payload_2(kind, p);
        }
        self.payload_name(kind);
        if (1..=13).contains(&kind) {
            self.o.c(b':');
            return self.payload_1(kind, p);
        }
        Ok(())
    }

    fn payload_1(&mut self, kind: u8, p: Part<'_>) -> Done {
        match kind {
            1 => return self.association(p),
            2 => return self.proposal_1(p),
            3 => return self.transform_1(0, p),
            4 => {
                say!(self, " key len={}", p.len);
                self.every_byte(p)?;
            }
            5 => return self.who(p),
            6 | 7 => {
                say!(self, " len={} type=", p.len);
                self.named(CERTIFICATES, p.u8(0)?, "#%");
                self.every_byte(p)?;
            }
            8 | 9 | 13 => {
                say!(self, " len={}", p.len);
                self.every_byte(p)?;
            }
            10 => {
                say!(self, " n len={}", p.len);
                self.every_byte(p)?;
                if self.opt.verbose == 2 {
                    self.o.s("  data=(");
                    self.ends(p)?;
                    self.o.c(b')');
                }
            }
            11 => return self.note_1(p),
            _ => {
                let doi = p.u32(0)?;
                let (protocol, size, count) = (p.u8(4)?, usize::from(p.u8(5)?), p.u16(6)?);
                self.o.s(" doi=");
                self.doi(doi);
                self.o.s(" proto=");
                self.protected_by(doi, protocol);
                say!(self, " spilen={size} nspi={count}");
                for i in 0..usize::from(count) {
                    self.o.s(if i == 0 { " spi=" } else { "," });
                    let Ok(spi) = p.get(8 + i * size, size) else {
                        if i > 0 {
                            self.o.0.pop();
                            self.o.c(b',');
                        }
                        return Err(Cut);
                    };
                    self.o.hexes(spi);
                }
            }
        }
        Ok(())
    }
    fn doi(&mut self, doi: u32) {
        self.named(&[(1, "ipsec")], doi, "%");
    }
    fn protected_by(&mut self, doi: u32, protocol: u8) {
        if doi == 1 {
            self.named(PROTOCOLS, protocol, "#%");
        } else {
            self.o.dec(protocol);
        }
    }
    /// A security association with what is proposed for it.
    fn association(&mut self, p: Part<'_>) -> Done {
        let (doi, situation) = (p.u32(0)?, p.u32(4)?);
        self.o.s(" doi=");
        self.doi(doi);
        self.o.s(" situation=");
        if doi != 1 {
            self.o.dec(situation);
            return Ok(());
        }
        let mut first = true;
        for (bit, name) in [(1, "identity"), (2, "secrecy"), (4, "integrity")] {
            if situation & bit != 0 {
                self.o.s(if first { "" } else { "+" });
                self.o.s(name);
                first = false;
            }
        }
        // The levels of secrecy and of integrity stand in front of the proposals then.
        if situation != 1 {
            say!(self, " ident={}", p.u32(8)?);
            return Ok(());
        }
        self.children(2, p.skip(8), |show, _, p| show.proposal_1(p))
    }
    /// Payloads of one kind inside of another.
    fn children(
        &mut self,
        kind: u8,
        p: Part<'_>,
        each: impl Fn(&mut Self, usize, Part<'_>) -> Done,
    ) -> Done {
        let (indent, name) = match kind {
            2 => ("\n        (", "p"),
            _ => ("\n            (", "t"),
        };
        let mut rest = p;
        for number in 1.. {
            let header = (rest.u8(0), rest.size(2));
            let (Ok(next), Ok(size)) = header else {
                say!(self, " [|{name}]");
                return Ok(());
            };
            if size < 4 || size > rest.len {
                say!(self, " [|{name}]");
                return Ok(());
            }
            self.o.s(indent);
            self.o.s(name);
            self.o.c(b':');
            let done = each(self, number, rest.slice(4, size - 4));
            if done.is_err() {
                say!(self, " [|{name}]");
            }
            self.o.c(b')');
            if done.is_err() || next != kind {
                break;
            }
            rest = rest.skip(size);
        }
        Ok(())
    }
    fn proposal_1(&mut self, p: Part<'_>) -> Done {
        let (number, protocol) = (p.u8(0)?, p.u8(1)?);
        let (size, count) = (usize::from(p.u8(2)?), p.u8(3)?);
        say!(self, " #{number} protoid=");
        self.named(PROTOCOLS, protocol, "#%");
        say!(self, " transform={count}");
        self.spi(p, size)?;
        self.children(3, p.skip(4 + size), |show, _, p| show.transform_1(protocol, p))
    }
    fn spi(&mut self, p: Part<'_>, size: usize) -> Done {
        if size > 0 {
            self.o.s(" spi=");
            self.o.hexes(p.get(4, size)?);
        }
        Ok(())
    }
    fn transform_1(&mut self, protocol: u8, p: Part<'_>) -> Done {
        let (number, id) = (p.u8(0)?, p.u8(1)?);
        say!(self, " #{number} id=");
        let (names, attributes): (&[(u32, &str)], &[Attribute]) = match protocol {
            1 => (&[(1, "ike")], FIRST),
            2 => (AH, SECOND),
            3 => (ESP, SECOND),
            4 => (IPCOMP, SECOND),
            _ => (&[], &[]),
        };
        let unknown = if names.is_empty() { "%" } else { "#%" };
        self.named(names, id, unknown);
        self.o.c(b' ');
        self.attributes(p.skip(4), attributes)
    }
    fn attributes(&mut self, p: Part<'_>, names: &[Attribute]) -> Done {
        let mut rest = p;
        while rest.len > 0 {
            let size = self.attribute(rest, names).inspect_err(|_| {
                self.o.s("[|attr]");
            });
            match size {
                Ok(size) => rest = rest.skip(size),
                Err(_) => return Ok(()),
            }
        }
        Ok(())
    }
    /// An attribute with its value in two bytes, or with its length in them.
    fn attribute(&mut self, p: Part<'_>, names: &[Attribute]) -> Done<usize> {
        let (first, value) = (p.u16(0)?, p.u16(2)?);
        let (kind, short) = (first & 0x7fff, first & 0x8000 != 0);
        let size = if short { 0 } else { usize::from(value) };
        let bytes = p.get(4, size)?;
        if 4 + size > p.len {
            return Err(Cut);
        }
        let known = usize::from(kind)
            .checked_sub(1)
            .and_then(|i| names.get(i))
            .filter(|(name, _)| !name.is_empty());
        self.o.s("(type=");
        match known {
            Some((name, _)) => self.o.s(name),
            None => say!(self, "#{kind}"),
        }
        if short {
            self.o.s(" value=");
            match known.and_then(|(_, values)| name_of(values, value.into())) {
                Some(name) => self.o.s(name),
                None => self.o.hex4(value),
            }
        } else {
            say!(self, " len={size} value=");
            self.o.hexes(bytes);
        }
        self.o.c(b')');
        Ok(4 + size)
    }
    /// Who an end says it is, or for which addresses it speaks.
    fn who(&mut self, p: Part<'_>) -> Done {
        let (kind, protocol, port) = (p.u8(0)?, p.u8(1)?, p.u16(2)?);
        let id = p.skip(4);
        self.o.s(" idtype=");
        self.named(NAMES, kind, "#%");
        self.o.s(" protoid=");
        match name_of(names::PROTOCOL_NAMES, protocol.into()) {
            Some(name) if self.opt.numeric == 0 => self.o.s(name),
            _ => self.o.dec(protocol),
        }
        say!(self, " port={port}");
        if id.len == 0 {
            return Ok(());
        }
        say!(self, " len={}", id.len);
        let least = match kind {
            1 => 4,
            4 | 7 => 8,
            5 => 16,
            6 | 8 => 32,
            _ => 0,
        };
        if id.len < least {
            say!(self, " [bad: < {least}]");
            return Ok(());
        }
        if least > 0 || matches!(kind, 2 | 3) {
            self.o.c(b' ');
        }
        match kind {
            1 => self.ip4(id.array(0)?),
            2 | 3 => self.o.text(id.get(0, id.len)?),
            4 | 7 => {
                self.ip4(id.array(0)?);
                self.o.c(if kind == 4 { b'/' } else { b'-' });
                self.o.ip4(id.array(4)?);
            }
            5 => self.ip6(id.array(0)?),
            6 => {
                self.ip6(id.array(0)?);
                self.o.s("/0x");
                self.o.hexes(id.get(16, 16)?);
            }
            8 => {
                self.ip6(id.array(0)?);
                self.o.c(b'-');
                self.ip6(id.array(16)?);
            }
            _ => self.every_byte(id)?,
        }
        Ok(())
    }
    fn note_1(&mut self, p: Part<'_>) -> Done {
        let doi = p.u32(0)?;
        let (protocol, size, kind) = (p.u8(4)?, usize::from(p.u8(5)?), p.u16(6)?);
        self.o.s(" doi=");
        self.doi(doi);
        self.o.s(" proto=");
        self.protected_by(doi, protocol);
        self.o.s(" type=");
        self.named(NOTES, kind, "#%");
        if size > 0 {
            self.o.s(" spi=");
            self.o.hexes(p.get(8, size)?);
        }
        let data = p.skip(8 + size);
        if data.len == 0 {
            return Ok(());
        }
        match kind {
            RESPONDER_LIFETIME if doi == 1 => {
                self.o.s(" attrs=(");
                self.attributes(data, SECOND)?;
            }
            REPLAY_STATUS if doi == 1 => {
                self.o.s(" status=(");
                let on = data.u32(0)? != 0;
                self.o.s("replay detection ");
                self.o.s(if on { "enabled" } else { "disabled" });
            }
            _ => {
                self.o.s(" data=(");
                self.ends(data)?;
            }
        }
        self.o.c(b')');
        Ok(())
    }
    /// The first ten bytes of some data, and no more than twenty of its last.
    fn ends(&mut self, p: Part<'_>) -> Done {
        let d = p.get(0, p.len)?;
        let (first, rest) = d.split_at(d.len().min(10));
        self.o.hexes(first);
        self.o.s("...");
        self.o.hexes(&rest[rest.len().saturating_sub(20)..]);
        Ok(())
    }

    fn payload_2(&mut self, kind: u8, p: Part<'_>) -> Done {
        let more = self.opt.verbose > 1;
        match kind {
            33 => {
                say!(self, " len={}", p.len);
                p.need(4)?;
                return self.children(2, p, |show, _, p| show.proposal_2(p));
            }
            34 => {
                say!(self, " len={} group=", p.len.saturating_sub(4));
                self.named(GROUPS, p.u16(0)?, "#%");
                self.every_byte(p.skip(4))?;
            }
            35 | 36 => {
                say!(self, " len={}", p.len);
                self.every_byte(p)?;
                let (name, id) = (name_of(NAMES_2, p.u8(0)?.into()), p.skip(4));
                if let (Some(name), true) = (name, id.len > 0) {
                    say!(self, " {name}:");
                    let id = id.get(0, id.len)?;
                    match name {
                        "fqdn" | "rfc822" => self.dotted(id),
                        _ => self.o.hexes(id),
                    }
                }
            }
            39 => {
                say!(self, " len={} method=", p.len);
                self.named(PROOFS, p.u8(0)?, "#%");
                let proof = p.skip(4);
                if proof.len > 0 {
                    self.o.s(if more { " authdata=(" } else { " data=(" });
                    self.all_or_ends(proof, more)?;
                }
            }
            40 => {
                say!(self, " len={}", p.len);
                self.o.s(if more { " nonce=(" } else { " data=(" });
                self.all_or_ends(p, more)?;
            }
            41 => return self.note_2(p),
            43 => {
                say!(self, " len={} vid=", p.len);
                self.dotted(p.get(0, p.len)?);
                self.every_byte(p)?;
            }
            _ => {
                say!(self, " len={}", p.len);
                self.every_byte(p)?;
            }
        }
        Ok(())
    }
    /// With `-vvv`, all that a payload holds.
    fn every_byte(&mut self, p: Part<'_>) -> Done {
        if self.opt.verbose > 2 && p.len > 0 {
            self.o.c(b' ');
            self.o.hexes(p.get(0, p.len)?);
        }
        Ok(())
    }
    fn all_or_ends(&mut self, p: Part<'_>, all: bool) -> Done {
        if all {
            self.o.hexes(p.get(0, p.len)?);
            self.o.s(") ");
        } else {
            self.ends(p)?;
            self.o.c(b')');
        }
        Ok(())
    }
    /// Text, with a point for each byte that is none.
    fn dotted(&mut self, bytes: &[u8]) {
        for byte in bytes {
            let shown = matches!(byte, b' '..=b'~');
            self.o.c(if shown { *byte } else { b'.' });
        }
    }
    fn proposal_2(&mut self, p: Part<'_>) -> Done {
        let (number, protocol) = (p.u8(0)?, p.u8(1)?);
        let (size, count) = (usize::from(p.u8(2)?), p.u8(3)?);
        say!(self, " #{number} protoid=");
        self.named(PROTOCOLS, protocol, "#%");
        say!(self, " transform={count} len={}", p.len + 4);
        self.spi(p, size)?;
        self.children(3, p.skip(4 + size), |show, i, p| show.transform_2(i, p))
    }
    fn transform_2(&mut self, number: usize, p: Part<'_>) -> Done {
        // The second version counts its transforms by their place.
        let (kind, id) = (p.u8(0)?, p.u16(2)?);
        say!(self, " #{number} type=");
        let known = usize::from(kind)
            .checked_sub(1)
            .and_then(|i| TRANSFORMS.get(i));
        match known {
            Some((name, ids)) => {
                say!(self, "{name} id=");
                self.named(ids, id, "#%");
            }
            None => say!(self, "#{kind} id={id}"),
        }
        self.o.c(b' ');
        self.attributes(p.skip(4), &KEY_LENGTH)
    }
    fn note_2(&mut self, p: Part<'_>) -> Done {
        let (protocol, size, kind) = (p.u8(0)?, usize::from(p.u8(1)?), p.u16(2)?);
        self.o.s(" prot_id=");
        self.named(PROTOCOLS, protocol, "#%");
        say!(self, " type={kind}(");
        self.o.s(match name_of(NOTES_2, kind.into()) {
            Some(name) => name,
            None => match kind {
                0..8192 => "error",
                8192..16384 => "private-error",
                16384..40960 => "status",
                _ => "private-status",
            },
        });
        self.o.c(b')');
        if size > 0 {
            self.o.s(" spi=");
            self.o.hexes(p.get(4, size)?);
        }
        let data = p.skip(4 + size);
        if data.len > 0 && kind == COOKIE {
            self.o.s(" data=(");
            if data.len > 30 {
                self.ends(data)?;
            } else {
                self.o.hexes(data.get(0, data.len)?);
            }
            self.o.c(b')');
        }
        Ok(())
    }
}

/// The one attribute of the second version (RFC 7296, section 3.3.5), at its number.
const KEY_LENGTH: [Attribute; 14] = {
    let mut all: [Attribute; 14] = [("", &[]); 14];
    all[13] = ("keylen", &[]);
    all
};
