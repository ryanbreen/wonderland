//! The records of ip xfrm in text. They have no JSON form, and -json leaves
//! them as they are.
use super::*;
use crate::monitor::stamp;
use bu_netcfg::invalid;
use bu_netcfg::kernel::{word, Attrs};
use bu_time::Zone;
use std::fmt::Write;

/// How much of the records is shown.
pub struct Look {
    pub keys: bool,
    pub zone: Zone,
}
const SHARES: [(&str, u8); 4] = [("any", 0), ("session", 1), ("user", 2), ("unique", 3)];

/// A number in hexadecimal, with 0x unless it is zero.
pub fn hex(n: u32) -> String {
    if n == 0 {
        "0".into()
    } else {
        format!("{n:#x}")
    }
}
/// Eight flags, each as one digit.
fn digits_of(flags: u8) -> String {
    format!("0x{flags:08b}")
}
/// The names of the flags set, and what is left in hexadecimal.
fn flag_names(flags: u32, names: &[(&str, u32)]) -> String {
    let mut rest = flags;
    let mut list = vec![];
    for (name, bit) in names {
        if flags & bit != 0 {
            list.push(name.to_string());
            rest &= !bit
        }
    }
    if rest != 0 {
        list.push(format!("{rest:x}"))
    }
    list.join(" ")
}
fn long_at(b: &[u8], at: usize) -> u64 {
    u64::from_ne_bytes(std::array::from_fn(|i| b[at + i]))
}
/// A record's attributes, which follow its `size` bytes.
pub fn attributes(b: &[u8], size: usize) -> Result<Attrs<'_>> {
    Attrs::parse(b.get(size..).ok_or_else(invalid)?)
}
/// An attribute's fields, if it is there. One that is too short is an error.
pub fn fields<'a>(attrs: &Attrs<'a>, kind: u16, size: usize) -> Result<Option<&'a [u8]>> {
    let Some(data) = attrs.get(kind) else {
        return Ok(None);
    };
    (data.len() >= size)
        .then_some(Some(data))
        .ok_or_else(invalid)
}
fn mark_text(attrs: &Attrs) -> Result<String> {
    let fields = fields(attrs, attr::MARK, 8)?;
    Ok(fields.map_or(String::new(), |m| {
        format!("mark {}/{} ", hex(word_at(m, 0)), hex(word_at(m, 4)))
    }))
}

impl Ip<'_> {
    pub fn look(&self, keys: bool) -> Look {
        let zone = self.zone();
        Look { keys, zone }
    }
    /// An address of a record. One of no known family has no text.
    pub fn place(&self, b: &[u8], at: usize, family: u16) -> String {
        match u8::try_from(family) {
            Ok(INET | INET6) => {
                let text = self.address_text(address_of(b, at, family));
                String::from_utf8_lossy(&text).into_owned()
            }
            _ => "???".into(),
        }
    }
    fn when(&self, seconds: u64, look: &Look) -> Result<String> {
        match i64::try_from(seconds) {
            Ok(0) => Ok("-".into()),
            Ok(n) => stamp(&look.zone, n, "%Y-%m-%d %H:%M:%S"),
            Err(_) => Err(invalid()),
        }
    }
    /// A selector, whose text ends before the end of its line. One that has
    /// no family of its own has that of its state.
    pub fn selector_text(&mut self, b: &[u8], state: u16) -> Result<String> {
        let family = match half(b, sel::FAMILY) {
            0 => state,
            family => family,
        };
        let mut t = format!(
            "src {}/{} dst {}/{} ",
            self.place(b, sel::FROM, family),
            b[sel::FROM_LENGTH],
            self.place(b, sel::TO, family),
            b[sel::TO_LENGTH]
        );
        let protocol = b[sel::PROTOCOL];
        if protocol != 0 {
            write!(t, "proto {} ", self.protocol_name(protocol)?).map_err(io::Error::other)?
        }
        let (from, to) = (port(b, sel::FROM_PORT), port(b, sel::TO_PORT));
        let from = Some(from).filter(|_| half(b, sel::FROM_PORT_MASK) != 0);
        let to = Some(to).filter(|_| half(b, sel::TO_PORT_MASK) != 0);
        let mut put = |name: &str, n: Option<u16>| {
            if let Some(n) = n {
                t.push_str(&format!("{name} {n} "))
            }
        };
        match protocol {
            1 | 58 => {
                put("type", from);
                put("code", to)
            }
            135 => {
                put("type", from);
                if let Some(to) = to.filter(|_| self.opt.stats > 0) {
                    t.push_str(&format!("(dport) {:#06x} ", to.swap_bytes()))
                }
            }
            47 => {
                if from.or(to).is_some() {
                    t.push_str(&format!("key {} ", network_word_of(b)))
                }
            }
            _ => {
                put("sport", from);
                put("dport", to)
            }
        }
        let device = word_at(b, sel::DEVICE);
        if device != 0 {
            let name = self.link_name(device)?;
            t.push_str(&format!("dev {} ", String::from_utf8_lossy(&name)))
        }
        if self.opt.stats > 0 {
            t.push_str(&format!("uid {}", word_at(b, sel::USER)))
        }
        Ok(t)
    }
    /// The protocol, the SPI, the number of the request, and the mode.
    fn identity(&self, b: &[u8], at: usize, request: u32, mode: u8) -> String {
        let mut t = self.protocol_and_spi(b, at);
        t.push_str(&format!("reqid {request}"));
        if self.opt.stats > 0 {
            t.push_str(&format!("({request:#010x})"))
        }
        t + &format!(" mode {}\n", named_or(&MODES, mode))
    }
    pub fn protocol_and_spi(&self, b: &[u8], at: usize) -> String {
        let spi = network_word(b, at + id::SPI);
        let protocol = named_or(&PROTOCOLS, b[at + id::PROTOCOL]);
        match self.opt.stats {
            0 if spi == 0 => format!("proto {protocol} "),
            0 => format!("proto {protocol} spi {spi:#010x} "),
            _ => format!("proto {protocol} spi {spi:#010x}({spi}) "),
        }
    }
    /// The limits of a record, and how much of them is used.
    fn lifetimes(&self, limits: &[u8], used: &[u8], look: &Look) -> Result<String> {
        let most = |i: usize| match long_at(limits, i * 8) {
            u64::MAX => "(INF)".into(),
            n => n.to_string(),
        };
        let time = |i: usize| long_at(limits, i * 8);
        let mut t = String::from("\tlifetime config:\n");
        for (at, unit) in [(0, "bytes"), (2, "packets")] {
            let (soft, hard) = (most(at), most(at + 1));
            t += &format!("\t  limit: soft {soft}({unit}), hard {hard}({unit})\n")
        }
        for (at, since) in [(4, "add"), (6, "use")] {
            let (soft, hard) = (time(at), time(at + 1));
            t += &format!("\t  expire {since}: soft {soft}(sec), hard {hard}(sec)\n")
        }
        let (bytes, packets) = (long_at(used, 0), long_at(used, 8));
        let added = self.when(long_at(used, 16), look)?;
        let first = self.when(long_at(used, 24), look)?;
        t += &format!("\tlifetime current:\n\t  {bytes}(bytes), {packets}(packets)\n");
        Ok(t + &format!("\t  add {added} use {first}\n"))
    }
    /// An algorithm: its name, its key, and for some a length after `trailer`
    /// bytes of numbers.
    fn algorithm(&self, name: &str, data: &[u8], trailer: usize, look: &Look) -> Result<String> {
        const NAME: usize = 64;
        let bits = word(data, NAME).ok_or_else(invalid)?;
        let key = NAME + 4 + trailer;
        let key = data.get(key..key + bits as usize / 8).ok_or_else(invalid)?;
        let title = data[..NAME].split(|b| *b == 0).next().unwrap_or_default();
        let mut t = format!("\t{name} {} ", String::from_utf8_lossy(title));
        if !look.keys {
            t.push_str("<<Keys hidden>>")
        } else if !key.is_empty() {
            t.push_str("0x");
            for b in key {
                t += &format!("{b:02x}")
            }
            if self.opt.stats > 0 {
                t += &format!(" ({bits} bits)")
            }
        }
        if trailer > 0 {
            t += &format!(" {}", word_at(data, NAME + 4))
        }
        t.push('\n');
        Ok(t)
    }
    /// What a device does for a record.
    fn offload(&mut self, attrs: &Attrs, state: bool) -> Result<String> {
        let Some(data) = fields(attrs, attr::OFFLOAD, 5)? else {
            return Ok(String::new());
        };
        let name = self.link_name(word_at(data, 0))?;
        let flags = data[4];
        let direction = match flags & state::INBOUND {
            _ if !state => "",
            0 => " dir out",
            _ => " dir in",
        };
        let mode = match flags & state::PACKETS {
            0 => "crypto",
            _ => "packet",
        };
        Ok(format!(
            "\tcrypto offload parameters: dev {}{direction} mode {mode}\n",
            String::from_utf8_lossy(&name)
        ))
    }
    fn last_used(&self, attrs: &Attrs, look: &Look) -> Result<String> {
        Ok(match fields(attrs, attr::LAST_USED, 8)? {
            Some(t) => format!("\tlastused {}\n", self.when(long_at(t, 0), look)?),
            None => String::new(),
        })
    }
    fn context_text(attrs: &Attrs) -> Result<String> {
        let Some(data) = fields(attrs, attr::CONTEXT, 8)? else {
            return Ok(String::new());
        };
        let text = data[8..].split(|b| *b == 0).next().unwrap_or_default();
        let text = String::from_utf8_lossy(text);
        Ok(format!("\tsecurity context {text} \n"))
    }

    /// A state: struct xfrm_usersa_info, and its attributes.
    pub fn state_text(&mut self, b: &[u8], attrs: &Attrs, look: &Look) -> Result<String> {
        if b.len() < sa::SIZE {
            return Err(invalid());
        }
        let loud = self.opt.stats > 0;
        let family = half(b, sa::FAMILY);
        let (from, to) = (
            self.place(b, sa::FROM, family),
            self.place(b, sa::ID, family),
        );
        let mut t = format!("src {from} dst {to}\n\t");
        t += &self.identity(b, sa::ID, word_at(b, sa::REQUEST), b[sa::MODE]);
        t += &format!("\treplay-window {} ", b[sa::WINDOW]);
        let flags = b[sa::FLAGS];
        if loud {
            t += &format!("seq {:#010x} ", network_word(b, sa::SEQUENCE))
        }
        if loud || flags != 0 {
            t += &format!("flag {}", flag_names(flags.into(), &STATE_FLAGS))
        }
        if loud {
            if let Some(more) = attrs.u32(attr::EXTRA_FLAGS).filter(|f| *f != 0) {
                t += &format!("extra_flag {}", flag_names(more, &EXTRA_FLAGS))
            }
            t += &format!(" ({})", digits_of(flags))
        }
        t.push('\n');
        let mut marks = mark_text(attrs)?;
        if let Some(n) = attrs.u32(attr::OUTPUT_MARK) {
            marks += &format!("output-mark {}", hex(n));
            if let Some(mask) = attrs.u32(attr::OUTPUT_MASK) {
                marks += &format!("/{}", hex(mask))
            }
        }
        if !marks.is_empty() {
            t += &format!("\t{marks}\n")
        }
        let auth = match attrs.get(attr::AUTH_CUT) {
            // The kernel names the same algorithm twice.
            Some(data) => Some(("auth-trunc", data, 4)),
            None => attrs.get(attr::AUTH).map(|data| ("auth", data, 0)),
        };
        let others = [
            (attr::AEAD, "aead", 4),
            (attr::CRYPT, "enc", 0),
            (attr::COMP, "comp", 0),
        ];
        let others = others.map(|(kind, name, n)| attrs.get(kind).map(|data| (name, data, n)));
        for (name, data, trailer) in auth.into_iter().chain(others.into_iter().flatten()) {
            t += &self.algorithm(name, data, trailer, look)?
        }
        if let Some(e) = fields(attrs, attr::ENCAP, 24)? {
            t += &format!(
                "\tencap type {} sport {} dport {} addr {}\n",
                named_or(&ENCAPSULATIONS, half(e, 0)),
                port(e, 2),
                port(e, 4),
                self.place(e, 8, family)
            )
        }
        if let Some(a) = fields(attrs, attr::CARE_OF, 16)? {
            t += &format!("\tcoa {}\n", self.place(a, 0, family))
        }
        t += &self.last_used(attrs, look)?;
        t += &replay(attrs)?;
        t += &self.offload(attrs, true)?;
        if let Some(n) = attrs.u32(attr::INTERFACE) {
            t += &format!("\tif_id {}\n", hex(n))
        }
        if let Some(n) = attrs.u32(attr::PADDING) {
            t += &format!("\ttfcpad {n}\n")
        }
        match attrs.u8(attr::DIRECTION) {
            Some(1) => t += "\tdir in\n",
            Some(2) => t += "\tdir out\n",
            Some(n) => t += &format!("\tdir other ({n})\n"),
            None => (),
        }
        if b[..sel::SIZE].iter().any(|b| *b != 0) {
            t += &format!("\tsel {}\n", self.selector_text(b, family)?)
        }
        if loud {
            t += &self.lifetimes(&b[sa::LIMITS..], &b[sa::USE..], look)?;
            let n = |i: usize| word_at(b, sa::STATS + i * 4);
            let (window, replay, failed) = (n(0), n(1), n(2));
            t += &format!("\tstats:\n\t  replay-window {window} replay {replay} failed {failed}\n")
        }
        Ok(t + &Self::context_text(attrs)?)
    }

    /// A policy: its selector, and the lines after it.
    pub fn policy_text(
        &mut self,
        b: &[u8],
        attrs: &Attrs,
        look: &Look,
    ) -> Result<(String, String)> {
        if b.len() < pol::SIZE {
            return Err(invalid());
        }
        let loud = self.opt.stats > 0;
        let head = self.selector_text(b, 0)? + "\n";
        let mut t = Self::context_text(attrs)?;
        // The policies of one socket have directions of their own.
        let direction = b[pol::DIRECTION];
        t += &match direction.checked_sub(3) {
            None => format!("\tdir {} ", named_or(&DIRECTIONS, direction)),
            Some(n) => format!("\tsocket {} ", named_or(&DIRECTIONS, n)),
        };
        if loud || b[pol::ACTION] != 0 {
            t += &format!("action {} ", named_or(&ACTIONS, b[pol::ACTION]))
        }
        if loud {
            t += &format!("index {} ", word_at(b, pol::INDEX))
        }
        t += &format!("priority {} ", word_at(b, pol::PRIORITY));
        if let Some(n) = attrs.u8(attr::POLICY_TYPE) {
            t += &format!("ptype {} ", named_or(&POLICY_TYPES, n))
        }
        if loud {
            t += &format!("share {} ", named_or(&SHARES, b[pol::SHARE]))
        }
        let flags = b[pol::FLAGS];
        if loud || flags != 0 {
            t += &format!("flag {}", flag_names(flags.into(), &POLICY_FLAGS))
        }
        if loud {
            t += &format!(" ({})", digits_of(flags))
        }
        t.push('\n');
        if loud {
            t += &self.lifetimes(&b[pol::LIMITS..], &b[pol::USE..], look)?
        }
        let marks = mark_text(attrs)?;
        if !marks.is_empty() {
            t += &format!("\t{marks}\n")
        }
        for one in attrs
            .get(attr::TEMPLATES)
            .unwrap_or_default()
            .chunks_exact(tmpl::SIZE)
        {
            t += &self.template(one)
        }
        t += &self.last_used(attrs, look)?;
        t += &self.offload(attrs, false)?;
        if let Some(n) = attrs.u32(attr::INTERFACE) {
            t += &format!("\tif_id {}\n", hex(n))
        }
        Ok((head, t))
    }
    fn template(&self, b: &[u8]) -> String {
        let family = half(b, tmpl::FAMILY);
        let (from, to) = (self.place(b, tmpl::FROM, family), self.place(b, 0, family));
        let mut t = format!("\ttmpl src {from} dst {to}\n\t\t");
        t += &self.identity(b, 0, word_at(b, tmpl::REQUEST), b[tmpl::MODE]);
        let loud = self.opt.stats > 0;
        if loud || b[tmpl::OPTIONAL] != 0 {
            t += &format!("\t\tlevel {} ", named_or(&LEVELS, b[tmpl::OPTIONAL]));
            if loud {
                t += &format!("share {} ", named_or(&SHARES, b[tmpl::SHARE]))
            }
            t.push('\n')
        }
        if loud {
            t += &format!("\t\t{}\n", masks(b, tmpl::MASKS))
        }
        t
    }
}
/// The masks of the algorithms that will do, which start at `at` with the one
/// to authenticate.
pub fn masks(b: &[u8], at: usize) -> String {
    let n = |i: usize| word_at(b, at + i * 4);
    let (auth, enc, comp) = (n(0), n(1), n(2));
    format!("enc-mask {enc:08x} auth-mask {auth:08x} comp-mask {comp:08x}")
}
/// The key of GRE, which stands in the places of both ports.
fn network_word_of(b: &[u8]) -> u32 {
    u32::from(port(b, sel::FROM_PORT)) << 16 | u32::from(port(b, sel::TO_PORT))
}
/// The window against packets that are sent again, in its short or long form.
fn replay(attrs: &Attrs) -> Result<String> {
    if let Some(r) = fields(attrs, attr::REPLAY_LONG, 24)? {
        let n = |i: usize| word_at(r, i * 4);
        let mut t = format!(
            "\tanti-replay esn context:\n\t seq-hi {:#x}, seq {:#x}, oseq-hi {:#x}, oseq {:#x}\n\
             \t replay_window {}, bitmap-length {}\n",
            n(4),
            n(2),
            n(3),
            n(1),
            n(5),
            n(0)
        );
        // The last word of the window comes first.
        let words: Vec<_> = r[24..].chunks_exact(4).take(n(0) as usize).collect();
        let words: Vec<_> = words.into_iter().rev().collect();
        for line in words.chunks(8) {
            t += "\t ";
            for w in line {
                t += &format!("{:08x} ", word_at(w, 0))
            }
            t.push('\n')
        }
        return Ok(t);
    }
    Ok(match fields(attrs, attr::REPLAY, 12)? {
        Some(r) => format!(
            "\tanti-replay context: seq {:#x}, oseq {:#x}, bitmap {:#010x}\n",
            word_at(r, 4),
            word_at(r, 0),
            word_at(r, 8)
        ),
        None => String::new(),
    })
}
