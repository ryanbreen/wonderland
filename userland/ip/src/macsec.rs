//! ip macsec and the arguments of a link of type macsec: ip-macsec(8), IEEE
//! 802.1AE. The numbers are those of the kernel's published if_macsec.h, as a
//! program that includes it prints them.
use crate::args::*;
use crate::kinds::{pack, put, unknown_word, wide, Data};
use crate::out::{Fields, Json, Row};
use crate::Ip;
use bu_netcfg::kernel::{Attrs, Message, Netlink, Request, DUMP};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip macsec [show [DEV]]
       ip macsec {add | set} DEV tx sa NUMBER [SETTING]... [key ID KEY]
       ip macsec del DEV tx sa NUMBER
       ip macsec {add | set} DEV rx SCI [on | off]
       ip macsec {add | set} DEV rx SCI sa NUMBER [SETTING]... [key ID KEY]
       ip macsec del DEV rx SCI [sa NUMBER]
       ip macsec offload DEV {off | phy | mac}

  SCI      sci NUMBER | port PORT address LLADDR
  SETTING  pn NUMBER | xpn NUMBER | salt SALT | ssci NUMBER | on | off
";
/// What `ip link help macsec` prints.
pub const ARGUMENTS: &str = "
  {sci NUMBER | [address LLADDR] port PORT}
  cipher {default | gcm-aes-128 | gcm-aes-256 | gcm-aes-xpn-128 |
          gcm-aes-xpn-256}
  icvlen NUMBER
  encrypt {on | off}
  send_sci {on | off}
  end_station {on | off}
  scb {on | off}
  protect {on | off}
  replay {on | off}
  window NUMBER
  validate {strict | check | disabled}
  encodingsa NUMBER
  offload {mac | phy | off}
";
const FAMILY: &[u8] = b"macsec";
/// The names on the command line and in the output, by their numbers.
const CIPHERS: [(&str, &str, u64); 5] = [
    ("default", "GCM-AES-128", 0x0080_0200_0100_0001),
    ("gcm-aes-128", "GCM-AES-128", 0x0080_C200_0100_0001),
    ("gcm-aes-256", "GCM-AES-256", 0x0080_C200_0100_0002),
    ("gcm-aes-xpn-128", "GCM-AES-XPN-128", 0x0080_C200_0100_0003),
    ("gcm-aes-xpn-256", "GCM-AES-XPN-256", 0x0080_C200_0100_0004),
];
const VALIDATION: [&str; 3] = ["disabled", "check", "strict"];
const OFFLOAD: [&str; 3] = ["off", "phy", "mac"];
/// Counters: those of the device, of what it sends, of a channel that it
/// hears, and of an association that sends and one that receives.
const DEVICE: &[(u16, &str)] = &[
    (1, "OutPktsUntagged"),
    (2, "InPktsUntagged"),
    (3, "OutPktsTooLong"),
    (4, "InPktsNoTag"),
    (5, "InPktsBadTag"),
    (6, "InPktsUnknownSCI"),
    (7, "InPktsNoSCI"),
    (8, "InPktsOverrun"),
];
const SENT: &[(u16, &str)] = &[
    (1, "OutPktsProtected"),
    (2, "OutPktsEncrypted"),
    (3, "OutOctetsProtected"),
    (4, "OutOctetsEncrypted"),
];
const HEARD: &[(u16, &str)] = &[
    (1, "InOctetsValidated"),
    (2, "InOctetsDecrypted"),
    (3, "InPktsUnchecked"),
    (4, "InPktsDelayed"),
    (5, "InPktsOK"),
    (6, "InPktsInvalid"),
    (7, "InPktsLate"),
    (8, "InPktsNotValid"),
    (9, "InPktsNotUsingSA"),
    (10, "InPktsUnusedSA"),
];
const SENT_BY: &[(u16, &str)] = &[(6, "OutPktsProtected"), (7, "OutPktsEncrypted")];
const HEARD_BY: &[(u16, &str)] = &[
    (1, "InPktsOK"),
    (2, "InPktsInvalid"),
    (3, "InPktsNotValid"),
    (4, "InPktsNotUsingSA"),
    (5, "InPktsUnusedSA"),
];

fn usage() -> std::io::Error {
    refuse(HELP, 255)
}
/// A word for a message. A long one can be a key in the wrong place, which nobody else is to
/// read, in a log for example.
fn shown_word(word: &[u8]) -> &[u8] {
    if word.len() > 20 {
        b"..."
    } else {
        word
    }
}
fn wrong(word: &[u8], why: &str) -> std::io::Error {
    crate::args::wrong(shown_word(word), why)
}
/// One of these names, as its number.
fn choice(words: &mut Words, option: &str, list: &[&str]) -> Result<u8> {
    let word = words.value()?;
    let n = list.iter().position(|n| n.as_bytes() == word);
    let names: Vec<_> = list.iter().map(|n| format!("\"{n}\"")).collect();
    let n = n.ok_or_else(|| must(option, &format!("one of {}", names.join(", ")), shown_word(word)))?;
    Ok(n as u8)
}
fn port(word: &[u8]) -> Result<u16> {
    match number(word).map(u16::try_from) {
        Some(Ok(0)) => Err(wrong(word, "expected port != 0")),
        Some(Ok(n)) => Ok(n),
        _ => Err(wrong(word, "expected port")),
    }
}
/// The number of a secure channel, which is written in hexadecimal.
fn channel(word: &[u8]) -> Result<u64> {
    let digits = word.strip_prefix(b"0x").unwrap_or(word);
    let hexadecimal = [b"0x", digits].concat();
    wide(&hexadecimal).ok_or_else(|| wrong(word, "expected sci"))
}
/// A channel is the address of its host and a port.
fn joined(address: [u8; 6], port: u16) -> u64 {
    let [a, b, c, d, e, f] = address;
    let [g, h] = port.to_be_bytes();
    u64::from_be_bytes([a, b, c, d, e, f, g, h])
}
fn mac(word: &[u8]) -> Result<[u8; 6]> {
    let bytes = hardware(word).ok().and_then(|b| b.try_into().ok());
    let word = shown_word(word);
    bytes.ok_or_else(|| {
        let first: [&[u8]; 5] = [
            b"\"",
            word,
            b"\" is invalid lladdr.\nError: argument \"",
            word,
            b"\" is wrong: expected lladdr",
        ];
        say(&first, 255)
    })
}
/// An association number.
fn association(word: &[u8]) -> Result<u8> {
    let n = number(word).filter(|&n| n < 4);
    Ok(n.ok_or_else(|| wrong(word, "expected an { 0..3 }"))? as u8)
}
/// Bytes in hexadecimal, two digits each.
fn bytes(word: &[u8]) -> Option<Vec<u8>> {
    if word.is_empty() || word.len() % 2 != 0 || !word.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let pairs = word.chunks(2).map(|p| digits(p, 16).map(|n| n as u8));
    pairs.collect()
}
fn digits_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// IFLA_MACSEC_*: the arguments of a link.
pub fn read(words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    // Which channel the link sends on comes first.
    match words.peek() {
        Some(b"sci") => {
            words.next();
            data.push((1, channel(words.value()?)?.to_be_bytes().into()))
        }
        Some(b"port") => {
            words.next();
            data.push((2, port(words.value()?)?.to_be_bytes().into()))
        }
        Some(b"address") => {
            words.next();
            let address = mac(words.value()?)?;
            if words.next() != Some(b"port") {
                return Err(say(&[b"macsec: an address needs a port after it"], 1));
            }
            let n = joined(address, port(words.value()?)?);
            data.push((1, n.to_be_bytes().into()))
        }
        _ => {}
    }
    let (mut cipher, mut tag, mut encoding) = (None, None, None);
    let (mut replay, mut window) = (None, None);
    let mut on = [false; 3];
    while let Some(key) = words.next() {
        match key {
            b"cipher" => {
                let word = words.value()?;
                let found = CIPHERS.iter().find(|c| c.0.as_bytes() == word);
                let why = "expected: default, gcm-aes-128, gcm-aes-256, gcm-aes-xpn-128 or \
                           gcm-aes-xpn-256";
                cipher = Some(found.ok_or_else(|| wrong(word, why))?.2)
            }
            b"icvlen" => {
                let word = words.value()?;
                let n = number(word).filter(|n| (8..=16).contains(n));
                let why = "ICV length must be in the range {8..16}";
                tag = Some(n.ok_or_else(|| wrong(word, why))? as u8)
            }
            b"encrypt" => data.push((7, vec![words.off_on("encrypt")?.into()])),
            b"protect" => data.push((8, vec![words.off_on("protect")?.into()])),
            b"send_sci" => {
                on[0] = words.off_on("send_sci")?;
                data.push((9, vec![on[0].into()]))
            }
            b"end_station" => {
                on[1] = words.off_on("end_station")?;
                data.push((10, vec![on[1].into()]))
            }
            b"scb" => {
                on[2] = words.off_on("scb")?;
                data.push((11, vec![on[2].into()]))
            }
            b"replay" => replay = Some(words.off_on("replay")?),
            b"window" => {
                let word = words.value()?;
                let n = number(word).ok_or_else(|| wrong(word, "expected replay window size"));
                window = Some(n?)
            }
            b"validate" => data.push((13, vec![choice(words, "validate", &VALIDATION)?])),
            b"encodingsa" => encoding = Some(association(words.value()?)?),
            b"offload" => data.push((15, vec![choice(words, "offload", &OFFLOAD)?])),
            _ => return Err(unknown_word(b"macsec", "command", shown_word(key))),
        }
    }
    let refused = |text: String| Err(say(&[text.as_bytes()], 1));
    match (replay, window) {
        (None, Some(n)) => {
            return refused(format!(
                "replay window set, but replay protection not enabled. did you mean 'replay on window {n}'?"
            ))
        }
        (Some(true), None) => {
            return refused(
                "replay protection enabled, but no window set. did you mean 'replay on window VALUE'?".into(),
            )
        }
        _ => {}
    }
    if on.iter().filter(|&&on| on).count() > 1 {
        return refused("invalid combination of send_sci/end_station/scb".into());
    }
    data.extend(cipher.map(|n| (4, n.to_ne_bytes().to_vec())));
    data.extend(tag.map(|n| (3, vec![n])));
    let window = window.filter(|_| replay == Some(true));
    data.extend(window.map(|n| (5, n.to_ne_bytes().to_vec())));
    data.extend(replay.map(|on| (12, vec![on.into()])));
    data.extend(encoding.map(|n| (6, vec![n])));
    Ok(data)
}

/// A number in the kernel's order, or in the order of the network.
fn long(a: &Attrs, attr: u16) -> Option<u64> {
    a.get(attr)?.try_into().ok().map(u64::from_ne_bytes)
}
fn long_be(a: &Attrs, attr: u16) -> Option<u64> {
    a.get(attr)?.try_into().ok().map(u64::from_be_bytes)
}
fn name_of(list: &[&'static str], n: u8) -> &'static str {
    list.get(usize::from(n)).copied().unwrap_or("(unknown)")
}
fn cipher_name(n: u64) -> &'static str {
    CIPHERS
        .iter()
        .find(|c| c.2 == n)
        .map_or("(unknown)", |c| c.1)
}
fn switch(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}
/// What -details prints for a link.
pub fn shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    if let Some(n) = long_be(a, 1) {
        let n = format!("{n:016x}");
        put(row, &mut json, "sci", &format!("sci {n}"), n)
    }
    let flag = |row: &mut Row, json: &mut Fields, attr, word: &str, key| {
        if let Some(on) = a.u8(attr).map(|n| n != 0) {
            put(row, json, key, &format!("{word} {}", switch(on)), on)
        }
    };
    let name = |row: &mut Row, json: &mut Fields, word: &str, key, name: &'static str| {
        put(row, json, key, &format!("{word} {name}"), name)
    };
    let count = |row: &mut Row, json: &mut Fields, word: &str, key, n: Option<u32>| {
        if let Some(n) = n {
            put(row, json, key, &format!("{word} {n}"), n)
        }
    };
    flag(row, &mut json, 8, "protect", "protect");
    if let Some(n) = long(a, 4) {
        name(row, &mut json, "cipher", "cipher_suite", cipher_name(n))
    }
    count(row, &mut json, "icvlen", "icv_len", a.u8(3).map(u32::from));
    count(
        row,
        &mut json,
        "encodingsa",
        "encoding_sa",
        a.u8(6).map(u32::from),
    );
    if let Some(n) = a.u8(13) {
        name(
            row,
            &mut json,
            "validate",
            "validation",
            name_of(&VALIDATION, n),
        )
    }
    if let Some(n) = a.u8(15) {
        name(row, &mut json, "offload", "offload", name_of(&OFFLOAD, n))
    }
    for (attr, word, key) in [
        (7, "encrypt", "encrypt"),
        (9, "send_sci", "inc_sci"),
        (10, "end_station", "es"),
        (11, "scb", "scb"),
        (12, "replay", "replay_protect"),
    ] {
        flag(row, &mut json, attr, word, key)
    }
    if a.u8(12).is_some_and(|on| on != 0) {
        count(row, &mut json, "window", "window", a.u32(5))
    }
    json
}

/// The settings of an association.
#[derive(Default)]
struct Settings {
    /// The number of the next packet, and whether it has 64 bits.
    packet: Option<(u64, bool)>,
    salt: Option<Vec<u8>>,
    short_channel: Option<u32>,
    /// The key's number and the key.
    key: Option<(Vec<u8>, Vec<u8>)>,
    active: Option<bool>,
}
impl Settings {
    fn read(words: &mut Words) -> Result<Self> {
        let mut s = Self::default();
        while let Some(key) = words.next() {
            match key {
                b"pn" | b"xpn" => {
                    let (name, extended) = if key == b"pn" {
                        ("pn", false)
                    } else {
                        ("xpn", true)
                    };
                    if s.packet.is_some() {
                        return Err(garbage(name, key));
                    }
                    let word = words.value()?;
                    let n = wide(word).filter(|&n| extended || n <= u32::MAX.into());
                    let n = n.ok_or_else(|| wrong(word, &format!("expected {name}")))?;
                    if n == 0 {
                        return Err(wrong(word, &format!("expected {name} != 0")));
                    }
                    s.packet = Some((n, extended))
                }
                b"salt" => {
                    let word = words.value()?;
                    let salt = bytes(word).filter(|b| b.len() == 12);
                    let salt = salt.ok_or_else(|| wrong(word, "expected salt of 24 digits"))?;
                    once(&mut s.salt, "salt", shown_word(word), salt)?
                }
                b"ssci" => {
                    let word = words.value()?;
                    let hexadecimal = word.strip_prefix(b"0x").unwrap_or(word);
                    let n = digits(hexadecimal, 16);
                    let n = n.ok_or_else(|| wrong(word, "expected ssci"))?;
                    once(&mut s.short_channel, "ssci", shown_word(word), n)?
                }
                b"key" => {
                    let word = words.value()?;
                    let id = bytes(word).filter(|b| b.len() <= 16);
                    let mut id = id.ok_or_else(|| wrong(word, "expected key id"))?;
                    id.resize(16, 0);
                    let secret = bytes(words.value()?).filter(|b| matches!(b.len(), 16 | 32));
                    let text = b"macsec: a key has 32 or 64 hexadecimal digits";
                    let secret = secret.ok_or_else(|| say(&[text], 255))?;
                    if s.key.is_some() {
                        return Err(garbage("key", b"key"));
                    }
                    s.key = Some((id, secret))
                }
                b"on" | b"off" => s.active = Some(key == b"on"),
                _ => {
                    let text: [&[u8]; 4] = [
                        b"macsec: unknown command \"",
                        shown_word(key),
                        b"\"?\n",
                        HELP.as_bytes(),
                    ];
                    return Err(refuse(text.concat(), 255));
                }
            }
        }
        Ok(s)
    }
    fn attributes(self, number: u8) -> Vec<u8> {
        let mut data: Data = vec![(1, vec![number])];
        data.extend(self.packet.map(|(n, extended)| {
            let bytes = match extended {
                true => n.to_ne_bytes().to_vec(),
                false => (n as u32).to_ne_bytes().to_vec(),
            };
            (3, bytes)
        }));
        data.extend(self.salt.map(|b| (9, b)));
        data.extend(self.short_channel.map(|n| (8, n.to_be_bytes().to_vec())));
        if let Some((id, key)) = self.key {
            data.extend([(5, id), (4, key)])
        }
        data.extend(self.active.map(|on| (2, vec![on.into()])));
        pack(data)
    }
}
/// The channel of another host: `sci NUMBER`, or its address and port.
fn peer(words: &mut Words) -> Result<u64> {
    let (mut address, mut n) = (None, None);
    let missing = || refuse(format!("expected sci\n{HELP}"), 255);
    loop {
        let Some(key) = words.next() else {
            return Err(missing());
        };
        match key {
            b"sci" if address.is_none() && n.is_none() => return channel(words.value()?),
            b"port" => n = Some(port(words.value()?)?),
            b"address" => address = Some(mac(words.value()?)?),
            _ if address.is_none() && n.is_none() => {
                return Err(wrong(key, "expected sci, port, or address"))
            }
            _ => return Err(missing()),
        }
        if let (Some(address), Some(n)) = (address, n) {
            return Ok(joined(address, n));
        }
    }
}

/// A line of names and one of numbers under them, or fields in JSON.
fn counters(row: &mut Row, json: &mut Fields, list: &[(u16, &'static str)], a: &Attrs) {
    let mut names = String::from("    stats:");
    let mut values = String::from("          ");
    for &(attr, name) in list {
        let n = long(a, attr)
            .or_else(|| a.u32(attr).map(u64::from))
            .unwrap_or(0);
        names.push_str(&format!(" {name}"));
        values.push_str(&format!(" {n:>width$}", width = name.len()));
        json.push((name, n.into()))
    }
    row.text(format!("{names}\n{values}\n"))
}

impl Ip<'_> {
    pub fn macsec(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().ok_or_else(usage)?;
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("help") {
            return Err(usage());
        }
        if is("show") {
            return self.macsec_show(words);
        }
        // The numbers of the three commands for an association that sends, and
        // the two that receive come before and after them.
        let step = match () {
            _ if is("add") => 0u8,
            _ if is("set") => 2,
            _ if is("delete") => 1,
            _ if is("offload") => 3,
            _ => return Err(unknown(command, "macsec")),
        };
        let device = words.next().ok_or_else(usage)?;
        let index = self.find(device)?.ok_or_else(|| absent(device))?;
        let index = crate::link::Link::parse(&index)?.index;
        if step == 3 {
            if words.peek().is_none() {
                return Err(usage());
            }
            let n = choice(&mut words, "offload", &OFFLOAD)?;
            return self.macsec_change(10, index, vec![(9, pack(vec![(1, vec![n])]))]);
        }
        let (first, mut data): (u8, Data) = match words.next() {
            Some(b"tx") => (4, vec![]),
            Some(b"rx") => {
                let n = peer(&mut words)?.to_be_bytes().to_vec();
                let mut channel: Data = vec![(1, n)];
                if words.peek() != Some(b"sa") {
                    match words.next() {
                        Some(word @ (b"on" | b"off")) if step != 1 => {
                            channel.push((2, vec![u8::from(word == b"on")]))
                        }
                        None => {}
                        Some(_) => return Err(usage()),
                    }
                    if words.peek().is_some() {
                        return Err(usage());
                    }
                    return self.macsec_change(1 + step, index, vec![(2, pack(channel))]);
                }
                (7, vec![(2, pack(channel))])
            }
            _ => return Err(usage()),
        };
        if words.next() != Some(b"sa") {
            return Err(usage());
        }
        let number = association(words.value()?)?;
        let settings = Settings::read(&mut words)?;
        let refused = |text: &str| Err(say(&[text.as_bytes()], 1));
        match step {
            0 if settings.key.is_none() => return refused("cannot create SA without key"),
            0 if settings.packet.is_none() => return refused("must specify a packet number != 0"),
            2 if settings.key.is_some() => return refused("cannot change key on SA"),
            2 if settings.salt.is_some() || settings.short_channel.is_some() => {
                return refused("cannot change salt or ssci on SA")
            }
            _ => {}
        }
        // Only the number says which one goes.
        let settings = if step == 1 {
            Settings::default()
        } else {
            settings
        };
        data.push((3, settings.attributes(number)));
        self.macsec_change(first + step, index, data)
    }
    fn macsec_family(&mut self) -> Result<u16> {
        self.generic(FAMILY, "MACsec")
    }
    fn macsec_change(&mut self, command: u8, index: u32, data: Data) -> Result<()> {
        let family = self.macsec_family()?;
        let mut r = Request::new(family, 0, &[command, 1, 0, 0]);
        r.u32(1, index);
        for (attr, value) in data {
            r.attr(attr, &value);
        }
        self.net.ask(Netlink::Generic, r)?.check().map(drop)
    }
    fn macsec_show(&mut self, mut words: Words) -> Result<()> {
        let only = match words.next() {
            Some(name) => {
                let m = self.find(name)?.ok_or_else(|| absent(name))?;
                Some(crate::link::Link::parse(&m)?.index)
            }
            None => None,
        };
        if words.next().is_some() {
            return Err(usage());
        }
        let family = self.macsec_family()?;
        let r = Request::new(family, DUMP, &[0, 1, 0, 0]);
        for m in self.net.ask(Netlink::Generic, r)?.check()? {
            self.macsec_row(&m, only)?
        }
        self.out.close(self.w)
    }
    fn macsec_row(&mut self, m: &Message, only: Option<u32>) -> Result<()> {
        let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?;
        let index = a.u32(1).ok_or_else(invalid)?;
        if only.is_some_and(|only| only != index) {
            return Ok(());
        }
        let name = self.link_name(index)?;
        let secy = a.nest(4)?;
        let mut row = self.out.row();
        row.put("ifindex", index);
        row.text(format!("{index}: "));
        row.put("ifname", &name[..]);
        row.text(&name);
        row.text(": ");
        let mut json = vec![];
        let flag = |row: &mut Row, json: &mut Fields, name: &'static str, on: bool| {
            put(row, json, name, &format!("{name} {}", switch(on)), on)
        };
        let has = |attr| secy.u8(attr).is_some_and(|n| n != 0);
        flag(&mut row, &mut json, "protect", has(6));
        if let Some(n) = secy.u8(9) {
            let name = name_of(&VALIDATION, n);
            put(
                &mut row,
                &mut json,
                "validate",
                &format!("validate {name}"),
                name,
            )
        }
        // A window is there when the device counts packets.
        let window = secy.u32(3);
        for name in ["sc", "sa"] {
            flag(&mut row, &mut json, name, window.is_some())
        }
        for (attr, name) in [
            (10, "encrypt"),
            (11, "send_sci"),
            (12, "end_station"),
            (13, "scb"),
            (7, "replay"),
        ] {
            flag(&mut row, &mut json, name, has(attr))
        }
        if let Some(n) = window.filter(|_| has(7)) {
            put(&mut row, &mut json, "window", &format!("window {n}"), n)
        }
        let suite = cipher_name(long(&secy, 4).unwrap_or(0));
        let extended = suite.contains("XPN");
        let tag = u32::from(secy.u8(5).unwrap_or(0));
        row.text(format!(
            "\n    cipher suite: {suite}, using ICV length {tag}\n"
        ));
        json.extend([("cipher_suite", suite.into()), ("icv_length", tag.into())]);
        let sci = long_be(&secy, 1).unwrap_or(0);
        let encoding = u32::from(secy.u8(2).unwrap_or(0));
        row.text(format!("    TXSC: {sci:016x} on SA {encoding}\n"));
        json.extend([
            ("sci", format!("{sci:#x}").into()),
            ("encoding_sa", encoding.into()),
        ]);
        let stats = self.opt.stats > 0;
        for (attr, list) in [(8, DEVICE), (7, SENT)] {
            if stats && a.get(attr).is_some() {
                counters(&mut row, &mut json, list, &a.nest(attr)?)
            }
        }
        let list = associations(&mut row, &a.nest(5)?, extended, stats.then_some(SENT_BY))?;
        json.push(("sa_list", list));
        let mut heard = vec![];
        for (_, value) in a.nest(6)?.0 {
            let c = Attrs::parse(value)?;
            let sci = long_be(&c, 1).unwrap_or(0);
            let on = c.u8(2).is_some_and(|n| n != 0);
            row.text(format!("    RXSC: {sci:016x}, state {}\n", switch(on)));
            let mut inside: Fields =
                vec![("sci", format!("{sci:#x}").into()), ("active", on.into())];
            if stats && c.get(4).is_some() {
                counters(&mut row, &mut inside, HEARD, &c.nest(4)?)
            }
            let list = associations(&mut row, &c.nest(3)?, extended, stats.then_some(HEARD_BY))?;
            inside.push(("sa_list", list));
            heard.push(Json::Object(inside))
        }
        json.push(("rx_sc", Json::Array(heard)));
        if let Some(n) = a.nest(9)?.u8(1) {
            let name = name_of(&OFFLOAD, n);
            put(
                &mut row,
                &mut json,
                "offload",
                &format!("    offload: {name}"),
                name,
            )
        } else if row.text.last() == Some(&b'\n') {
            row.text.pop();
        }
        for (key, value) in json {
            row.put(key, value)
        }
        self.out.emit(self.w, row)
    }
}
/// The associations of one channel. A key has only its number here.
fn associations(
    row: &mut Row,
    list: &Attrs,
    extended: bool,
    stats: Option<&[(u16, &'static str)]>,
) -> Result<Json> {
    let mut all = vec![];
    for (_, value) in &list.0 {
        let a = Attrs::parse(value)?;
        let number = u32::from(a.u8(1).unwrap_or(0));
        let packet = long(&a, 3).or_else(|| a.u32(3).map(u64::from)).unwrap_or(0);
        let on = a.u8(2).is_some_and(|n| n != 0);
        let key = digits_of(a.get(5).unwrap_or_default());
        let mut json: Fields = vec![("an", number.into()), ("pn", packet.into())];
        row.text(format!("        {number}: PN {packet},"));
        if extended {
            let short = a
                .get(8)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u32::from_be_bytes);
            row.text(format!("SSCI {short:08x}"));
            json.push(("ssci", format!("{short:#x}").into()))
        }
        row.text(format!(" state {}, key {key}\n", switch(on)));
        json.extend([("active", on.into()), ("key", key.into())]);
        if let Some(names) = stats.filter(|_| a.get(6).is_some()) {
            counters(row, &mut json, names, &a.nest(6)?)
        }
        all.push(Json::Object(json))
    }
    Ok(Json::Array(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(text: &str) -> Result<Data> {
        let list: Vec<&[u8]> = text.split_whitespace().map(str::as_bytes).collect();
        read(&mut Words(&list))
    }

    #[test]
    fn a_channel_is_an_address_and_a_port() {
        let want = vec![(1, vec![2, 0, 0, 0, 0, 1, 0, 11])];
        assert_eq!(link("address 02:00:00:00:00:01 port 11").unwrap(), want);
        assert_eq!(link("sci 020000000001000b").unwrap(), want);
        for bad in [
            "address 02:00 port 5",
            "address 02:00:00:00:00:01",
            "encrypt on port 5",
            "sci 11112222333344445",
            "scb on end_station on",
        ] {
            assert!(link(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_key_is_never_in_a_message() {
        let secret = "8181818181818181818181818181818z";
        let line = ["pn", "1", "key", "01", secret];
        let list: Vec<&[u8]> = line.iter().map(|w| w.as_bytes()).collect();
        let e = Settings::read(&mut Words(&list)).err().unwrap();
        assert!(!e.to_string().contains("8181"), "{e}");
    }
}
