//! --list-packets: what an input consists of, for whoever looks for a mistake in it.
use crate::Gpg;
use bu_pgp::{
    algorithm::{bits, counts, plain, Curve, ECDH},
    armor::Line,
    files,
    key::PublicKey,
    packet::{tag, Bytes, Content, Header, OnePass, Packets, Size},
    say::{day, hex, shown, Failure, Result},
    signature::{subs, Notation, Signature, Sub},
    verify::Opening,
};
use std::ffi::OsString;

/// Bytes of a name between quotation marks.
fn text(raw: &[u8]) -> String {
    let one = |b: &u8| match b {
        0x20..=0x7e => char::from(*b).to_string(),
        b => format!("\\x{b:02x}"),
    };
    raw.iter().map(one).collect()
}
fn numbers(raw: &[u8]) -> String {
    raw.iter().map(u8::to_string).collect::<Vec<_>>().join(" ")
}
/// So many seconds in years, days, hours, and minutes.
fn span(seconds: u32) -> String {
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86400);
    let (years, days, hours, minutes) = (days / 365, days % 365, hours % 24, minutes % 60);
    match (years, days) {
        (0, 0) => format!("{hours}h{minutes}m"),
        (0, _) => format!("{days}d{hours}h{minutes}m"),
        _ => format!("{years}y{days}d{hours}h{minutes}m"),
    }
}
fn notation(own: Option<Notation>) -> String {
    match own {
        None => "[error]".into(),
        Some(own) if own.readable => format!("{}={}", shown(own.name), shown(own.value)),
        Some(own) => format!("{}=[not human readable]", shown(own.name)),
    }
}
/// What a subpacket says, as far as this program knows its kind.
fn meaning(sig: &Signature, own: Sub<'_>) -> Option<String> {
    let mut body = Bytes(own.body);
    let first = own.body.first().copied();
    Some(match own.kind {
        2 => format!("sig created {}", day(body.word()?.into())),
        3 => match body.word()? {
            0 => "sig does not expire".into(),
            own => format!("sig expires after {}", span(own)),
        },
        4 => if first? == 0 {
            "not exportable"
        } else {
            "exportable"
        }
        .into(),
        5 => {
            let [depth, amount, ..] = own.body else {
                return None;
            };
            format!("trust signature of depth {depth}, value {amount}")
        }
        6 => format!("regular expression: \"{}\"", shown(own.body)),
        7 => if first? == 0 {
            "not revocable"
        } else {
            "revocable"
        }
        .into(),
        9 => match body.word()? {
            0 => "key does not expire".into(),
            own => format!("key expires after {}", span(own)),
        },
        11 => format!("pref-sym-algos: {}", numbers(own.body)),
        12 => {
            let [class, algorithm, print @ ..] = own.body else {
                return None;
            };
            format!(
                "revocation key: c={class:02x} a={algorithm} f={}",
                hex(print)
            )
        }
        16 => format!("issuer key ID {}", hex(own.body)),
        20 => format!("notation: {}", notation(bu_pgp::signature::notation(own))),
        21 => format!("pref-hash-algos: {}", numbers(own.body)),
        22 => format!("pref-zip-algos: {}", numbers(own.body)),
        23 => format!("keyserver preferences: {}", hex(own.body)),
        24 => format!("preferred keyserver: {}", shown(own.body)),
        25 => if first? == 0 {
            "not primary user ID"
        } else {
            "primary user ID"
        }
        .into(),
        26 => format!("policy: {}", shown(own.body)),
        27 => {
            let flags: Vec<_> = own.body.iter().map(|f| format!("{f:02X}")).collect();
            format!("key flags: {}", flags.join(" "))
        }
        28 => "signer's user ID".into(),
        29 => format!(
            "revocation reason 0x{:02x} ({})",
            first?,
            shown(&own.body[1..])
        ),
        30 => format!("features: {}", hex(own.body)),
        32 => match Signature::read(own.body) {
            Ok(own) => format!(
                "signature: v{}, class 0x{:02X}, algo {}, digest algo {}",
                own.version, own.class, own.algorithm, own.hash.0
            ),
            Err(_) => "signature: [broken]".into(),
        },
        33 => format!("issuer fpr v{} {}", first?, hex(&own.body[1..])),
        34 => format!("pref-aead-algos: {}", numbers(own.body)),
        37 => match own.body.len() % sig.hash.size().max(1) {
            0 => format!("attst-sigs: {}", own.body.len() / sig.hash.size().max(1)),
            _ => "attst-sigs: [invalid length]".into(),
        },
        _ => return None,
    })
}

impl Gpg {
    pub fn list_packets(&self, operands: &[OsString]) -> Result<()> {
        if operands.len() > 1 {
            self.con
                .plain("usage: gpg [options] --list-packets [filename]");
            return Err(Failure::new("", crate::STOPPED));
        }
        let hyphen = OsString::from("-");
        let name = operands.first().unwrap_or(&hyphen);
        let from = files::input(name, self.set.special).map_err(|e| {
            let name = shown(name.as_encoded_bytes());
            self.dies(format_args!("can't open '{name}': {}", e.text))
        })?;
        let mut packets = Packets::new(from, true);
        let checker = self.checker();
        let mut any = false;
        let mut opening = Opening::default();
        let mut sealed = None;
        loop {
            let next = packets.next();
            packets
                .notes
                .take()
                .into_iter()
                .for_each(|own| own.tell(&self.con));
            let Some(next) = next? else {
                // A signed text is made of lines, which are no packets, and its signatures.
                if packets.signed().is_none() {
                    break;
                }
                any = true;
                self.con.line(":clear-signed text:");
                while packets.text()? != Line::End {}
                continue;
            };
            any = true;
            let own = next.header.tag;
            if let tag::ENCRYPTED | tag::PROTECTED | tag::AEAD = own {
                self.encrypted(&next.header, &mut packets);
                self.con.flush();
                let opening = std::mem::take(&mut opening);
                sealed = checker.opens(own, &mut packets, opening)?;
                if sealed.is_none() {
                    break;
                }
                continue;
            }
            self.packet(&next.header, &next.content, &mut packets)?;
            if let tag::SESSION_KEY | tag::PASSPHRASE = own {
                self.con.flush();
                checker.key_packet(&next, &mut opening)?;
            }
            if packets.is_cut() {
                self.con.flush();
                self.con.error("the input ends within this packet");
            }
        }
        if !any {
            return Err(Failure::new("No data", 58));
        }
        self.con.flush();
        checker.sealed(sealed.as_ref(), &mut packets, None);
        Ok(())
    }
    fn front(&self, head: &Header) {
        let con = &self.con;
        let (size, more) = match head.size {
            Size::Known(own) => (own, ""),
            Size::Partial => (0, " partial"),
            Size::Whole => (0, " indeterminate"),
        };
        let new = if head.first & 0x40 != 0 {
            " new-ctb"
        } else {
            ""
        };
        con.line(format!(
            "# off={} ctb={:02x} tag={} hlen={} plen={size}{more}{new}",
            head.offset, head.first, head.tag, head.length
        ));
    }
    fn packet(&self, head: &Header, content: &Content, packets: &mut Packets) -> Result<()> {
        let con = &self.con;
        self.front(head);
        let (Content::Bytes(raw) | Content::Cut(raw)) = content else {
            return self.stream(head, packets);
        };
        let wrong = |why: &str| {
            con.flush();
            con.error(format_args!("packet({}) {why}", head.tag));
        };
        match head.tag {
            tag::SESSION_KEY => match raw[..] {
                [version, ..] if raw.len() >= 12 => {
                    let (id, algorithm) = (hex(&raw[1..9]), raw[9]);
                    con.line(format!(
                        ":pubkey enc packet: version {version}, algo {algorithm}, keyid {id}"
                    ));
                    let mut rest = Bytes(&raw[10..]);
                    let told =
                        |own: &[u8], size| con.line(format!("\tdata: {}", self.number(size, own)));
                    while let Some((size, own)) = rest.number() {
                        told(own, size);
                        if algorithm == ECDH {
                            break;
                        }
                    }
                    if !rest.0.is_empty() {
                        told(rest.0, rest.0.len() * 8);
                    }
                }
                _ => {
                    wrong("too short");
                    con.line(":pubkey enc packet: [too short]");
                }
            },
            tag::SIGNATURE => match Signature::read(raw) {
                Ok(own) => self.signature(&own),
                Err(why) => {
                    wrong(&why);
                    let own = if why.contains("unknown") {
                        "unknown version"
                    } else {
                        &why
                    };
                    con.line(format!(":signature packet: [{own}]"));
                }
            },
            tag::PASSPHRASE => {
                let [version, cipher, rest @ ..] = &raw[..] else {
                    wrong("too short");
                    con.line(":symkey enc packet: [too short]");
                    return Ok(());
                };
                let (aead, rest) = match (version, rest) {
                    (5, [own, rest @ ..]) => (*own, rest),
                    _ => (0, rest),
                };
                if rest.len() < 2 {
                    wrong("too short");
                    con.line(":symkey enc packet: [too short]");
                    return Ok(());
                }
                let (kind, hash) = (rest[0], rest[1]);
                let gone = match kind {
                    0 => 2,
                    3 => 11,
                    _ => 10,
                };
                let own = rest.len().saturating_sub(gone);
                let own = match own {
                    0 => String::new(),
                    own => format!(", encrypted seskey {own} bytes"),
                };
                con.line(format!(
                    ":symkey enc packet: version {version}, cipher {cipher}, aead {aead}, s2k {kind}, hash {hash}{own}"
                ));
                if let (1 | 3, Some(salt)) = (kind, rest.get(2..10)) {
                    let count = rest.get(10).filter(|_| kind == 3).map(|own| {
                        let count = (16 + u64::from(own & 15)) << ((own >> 4) + 6);
                        format!(", count {count} ({own})")
                    });
                    con.line(format!("\tsalt {}{}", hex(salt), count.unwrap_or_default()));
                }
            }
            tag::ONE_PASS => match OnePass::read(raw) {
                Ok(own) => {
                    con.line(format!(":onepass_sig packet: keyid {}", hex(&own.issuer)));
                    con.line(format!(
                        "\tversion {}, sigclass 0x{:02x}, digest {}, pubkey {}, last={}",
                        own.version, own.class, own.hash, own.algorithm, own.last
                    ));
                }
                Err(why) => {
                    con.flush();
                    con.error(why);
                    con.line(":onepass_sig packet: [too short]");
                }
            },
            tag::PUBLIC_KEY | tag::SECRET_KEY | tag::PUBLIC_SUBKEY | tag::SECRET_SUBKEY => {
                self.key(head.tag, raw, &wrong);
            }
            tag::MARKER => match &raw[..] {
                b"PGP" => con.line(":marker packet: PGP"),
                _ => {
                    con.flush();
                    con.error("invalid marker packet");
                    con.line(":marker packet: [invalid]");
                }
            },
            tag::TRUST => con.line(format!(":trust packet: {}", hex(raw))),
            tag::USER_ID => con.line(format!(":user ID packet: \"{}\"", text(raw))),
            tag::ATTRIBUTE => {
                let own: Vec<_> = subs(raw).collect();
                let kinds: Vec<_> = own.iter().map(|own| own.kind.to_string()).collect();
                match own.is_empty() {
                    true => con.line(format!(
                        ":attribute packet: [bad attribute packet of size {}]",
                        raw.len()
                    )),
                    false => con.line(format!(
                        ":attribute packet: {} bytes, with parts of type {}",
                        raw.len(),
                        kinds.join(" ")
                    )),
                }
            }
            tag::OLD_COMMENT => {
                con.line(format!(":OpenPGP draft comment packet: \"{}\"", text(raw)))
            }
            tag::COMMENT => con.line(format!(":comment packet: \"{}\"", text(raw))),
            own @ 60..=63 => con.line(format!(":packet {own}: length {} - private", raw.len())),
            own => con.line(format!(":packet {own}: length {} - unknown", raw.len())),
        }
        Ok(())
    }
    /// One of those that may be of any size.
    fn stream(&self, head: &Header, packets: &mut Packets) -> Result<()> {
        let con = &self.con;
        match head.tag {
            tag::COMPRESSED => {
                let first = packets.bytes(1)?.0;
                let Some(algorithm) = first.first().copied() else {
                    return Err(Failure::invalid_packet());
                };
                con.line(format!(":compressed packet: algo={algorithm}"));
                packets.enter(algorithm)
            }
            tag::LITERAL => {
                let own = packets.literal(head.size)?;
                let size = match head.size {
                    Size::Known(all) => {
                        format!("{} bytes", all.saturating_sub(own.head.len() as u64))
                    }
                    _ => "unknown length".into(),
                };
                con.line(format!(
                    ":literal data packet:\n\tmode {} ({:x}), created {}, name=\"{}\",\n\traw data: {size}",
                    match own.mode {
                        own @ 0x21..=0x7e => char::from(own),
                        _ => '?',
                    },
                    own.mode,
                    own.time,
                    shown(&own.name)
                ));
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn encrypted(&self, head: &Header, packets: &mut Packets) {
        let con = &self.con;
        self.front(head);
        match (head.tag, packets.ahead(4)) {
            (tag::AEAD, [_, cipher, mode, chunk]) => con.line(format!(
                ":aead encrypted packet: cipher={cipher} aead={mode} cb={chunk}"
            )),
            (tag::AEAD, _) => con.line(":aead encrypted packet:"),
            _ => con.line(":encrypted data packet:"),
        }
        let size = match head.size {
            Size::Known(all) => all.to_string(),
            _ => "unknown".into(),
        };
        con.line(format!("\tlength: {size}"));
        if head.tag == tag::PROTECTED {
            con.line("\tmdc_method: 2");
        }
    }
    /// A number, whole where somebody wants to see everything.
    fn number(&self, told: usize, raw: &[u8]) -> String {
        match self.con.verbose.get() {
            0 => format!("[{told} bits]"),
            _ => hex(raw),
        }
    }
    fn key(&self, kind: u8, raw: &[u8], wrong: &dyn Fn(&str)) {
        let con = &self.con;
        let name = match kind {
            tag::PUBLIC_KEY => "public key",
            tag::SECRET_KEY => "secret key",
            tag::PUBLIC_SUBKEY => "public sub key",
            _ => "secret sub key",
        };
        let (own, rest) = match PublicKey::read(raw) {
            Ok((own, _)) if own.version < 4 => {
                return con.line(format!(":key packet: [obsolete version {}]", own.version));
            }
            Ok(own) => own,
            Err(why) => {
                wrong(&why);
                let own = if why.contains("unknown") {
                    "unknown version"
                } else {
                    &why
                };
                return con.line(format!(":key packet: [{own}]"));
            }
        };
        let size = match own.version {
            5 => format!(", pkbytes {}", own.body.len() - 10),
            _ => String::new(),
        };
        con.line(format!(
            ":{name} packet:\n\tversion {}, algo {}, created {}, expires 0{size}",
            own.version, own.algorithm, own.created
        ));
        if counts(own.algorithm).is_none() {
            return con.line(format!("\tunknown algorithm {}", own.algorithm));
        }
        for (at, number) in own.numbers.iter().enumerate() {
            let curve = own.curve().filter(|_| at == 0);
            let curve = curve.map(|own: &Curve| format!(" {} ({})", own.name, own.dotted));
            let curve = curve.unwrap_or_default();
            con.line(format!(
                "\tpkey[{at}]: {}{curve}",
                self.number(own.bits[at], number)
            ));
        }
        if matches!(kind, tag::SECRET_KEY | tag::SECRET_SUBKEY) {
            let size = rest.len();
            let kept = match rest {
                [] => "0 bytes, missing".into(),
                [0, ..] => format!("{size} bytes, not protected"),
                [_, _, 101, _, b'G', b'N', b'U', 1, ..] => "somewhere else".into(),
                [_, _, 101, _, b'G', b'N', b'U', 2, own @ ..] => {
                    let serial = own.split_first().unwrap_or((&0, &[])).1;
                    format!("in the card {}", hex(serial))
                }
                [own, ..] => format!("{size} bytes, protected (type {own})"),
            };
            con.line(format!("\tprivate part: {kept}"));
        }
        con.line(format!("\tkeyid: {}", own.long_id()));
    }
    fn signature(&self, sig: &Signature) {
        let con = &self.con;
        con.line(format!(
            ":signature packet: algo {}, keyid {}",
            sig.algorithm,
            sig.long_id()
        ));
        let old = if sig.version < 4 { 5 } else { 0 };
        con.line(format!(
            "\tversion {}, created {}, md5len {old}, sigclass 0x{:02x}",
            sig.version, sig.created, sig.class
        ));
        let [a, b] = sig.start;
        con.line(format!(
            "\tdigest algo {}, begin of digest {a:02x} {b:02x}",
            sig.hash.0
        ));
        if sig.version > 3 {
            let areas = [("hashed ", &sig.hashed), ("", &sig.unhashed)];
            for (word, own) in areas
                .iter()
                .flat_map(|own| subs(own.1).map(|one| (own.0, one)))
            {
                let critical = if own.critical { "critical " } else { "" };
                let told = meaning(sig, own).unwrap_or_else(|| "?".into());
                let size = own.body.len();
                con.line(format!(
                    "\t{critical}{word}subpkt {} len {size} ({told})",
                    own.kind
                ));
            }
        }
        if counts(sig.algorithm).is_none() {
            return con.line(format!("\tunknown algorithm {}", sig.algorithm));
        }
        for own in &sig.numbers {
            con.line(format!("\tdata: {}", self.number(bits(own), plain(own))));
        }
    }
}
