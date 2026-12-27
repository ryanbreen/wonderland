//! ip xfrm state: the states of IPsec, each a direction of one connection
//! with its algorithms and keys.
use super::show::attributes;
use super::*;
use bu_netcfg::invalid;
use bu_netcfg::kernel::DUMP;

/// The bits of an offload: the state is for what comes in, and the device
/// does more than the algorithms.
pub const INBOUND: u8 = 2;
pub const PACKETS: u8 = 4;
const LONGEST_NAME: usize = 63;
/// More than any algorithm takes, and little enough for an attribute.
const LONGEST_KEY: usize = 8192;

const HELP: &str = "Usage: ip xfrm state {add | update} ID [ALGORITHM]... [mode MODE] [reqid N]
         [mark MARK [mask MASK]] [seq N] [replay-window N] [replay-seq N]
         [replay-oseq N] [replay-seq-hi N] [replay-oseq-hi N] [flag FLAG...]
         [extra-flag EXTRA-FLAG...] [sel SELECTOR] [limit WHAT N]...
         [encap ENCAP SPORT DPORT ADDRESS] [coa ADDRESS] [ctx CONTEXT]
         [offload [crypto | packet] dev NAME dir {in | out}]
         [output-mark MARK [mask MASK]] [if_id N] [tfcpad N] [dir {in | out}]
       ip xfrm state allocspi ID [mode MODE] [mark MARK [mask MASK]] [reqid N]
         [seq N] [dir {in | out}] [min SPI max SPI]
       ip xfrm state {delete | get} ID [mark MARK [mask MASK]]
       ip xfrm state {list | deleteall} [nokeys] [ID] [mode MODE] [reqid N]
         [flag FLAG...]
       ip xfrm state flush [proto PROTOCOL]
       ip xfrm state count

  ID          [src ADDRESS] [dst ADDRESS] [proto PROTOCOL] [spi SPI]
  PROTOCOL    esp ah comp route2 hao
  ALGORITHM   {enc | auth} NAME KEY, auth-trunc NAME KEY BITS,
              aead NAME KEY BITS, or comp NAME
  MODE        transport tunnel beet ro in_trigger
  FLAG        noecn decap-dscp nopmtudisc wildrecv icmp af-unspec align4 esn
  EXTRA-FLAG  dont-encap-dscp oseq-may-wrap
  SELECTOR    [src PREFIX] [dst PREFIX] [dev NAME] [proto PROTOCOL]
              [sport PORT] [dport PORT] [type N] [code N] [key N]
  WHAT        byte-soft byte-hard packet-soft packet-hard time-soft time-hard
              time-use-soft time-use-hard
  ENCAP       espinudp espinudp-nonike espintcp
";

fn direction(word: &[u8]) -> Result<u8> {
    match word {
        b"in" => Ok(1),
        b"out" => Ok(2),
        _ => Err(wrong(word, "DIR value is not \"in\" or \"out\"")),
    }
}
/// A key: digits after 0x, or the bytes of the word itself.
fn key(word: &[u8]) -> Option<Vec<u8>> {
    let digits = word.strip_prefix(b"0x").filter(|d| !d.is_empty());
    let Some(digits) = digits else {
        return Some(word.into());
    };
    let digit = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
    let digits: Option<Vec<u8>> = digits.iter().map(|b| digit(*b)).collect();
    // The first of an odd number of digits stands alone.
    let pairs = digits.as_ref()?.rchunks(2).rev();
    Some(pairs.map(|p| p.iter().fold(0, |n, d| n << 4 | d)).collect())
}
/// An error about a word that is a key, or can be one in the wrong place. It does
/// not show the word, because others may read what a script writes to a log.
fn unshown(what: &str, why: &str) -> io::Error {
    let text = format!("Error: {what} {why}");
    say(&[text.as_bytes()], 255)
}
/// What a state is asked to have beside its fixed fields.
#[derive(Default)]
struct Algorithms {
    crypt: Option<()>,
    auth: Option<()>,
    comp: Option<()>,
    aead: bool,
}
impl Algorithms {
    /// Read the words after `kind`, and return the attribute.
    fn read(&mut self, kind: &[u8], words: &mut Words) -> Result<(u16, Vec<u8>)> {
        const WHAT: &str = "ALGO-TYPE";
        let (number_of, last) = match kind {
            b"enc" => (attr::CRYPT, None),
            b"auth" => (attr::AUTH, None),
            b"auth-trunc" => (attr::AUTH_CUT, Some("ALGO-TRUNC-LEN")),
            b"aead" => (attr::AEAD, Some("ALGO-ICV-LEN")),
            _ => (attr::COMP, None),
        };
        self.aead |= number_of == attr::AEAD;
        if matches!(number_of, attr::CRYPT | attr::AEAD) {
            once(&mut self.crypt, WHAT, kind, ())?
        }
        if matches!(number_of, attr::AUTH | attr::AUTH_CUT | attr::AEAD) {
            once(&mut self.auth, WHAT, kind, ())?
        }
        if number_of == attr::COMP {
            once(&mut self.comp, WHAT, kind, ())?
        }
        let name = words.next().ok_or_else(|| required("ALGO-NAME"))?;
        if name.len() > LONGEST_NAME {
            return Err(unshown("ALGO-NAME", "value is too long"));
        }
        let mut data = name.to_vec();
        data.resize(LONGEST_NAME + 1, 0);
        let mut secret = vec![];
        if number_of != attr::COMP {
            let word = words.next().ok_or_else(|| required("ALGO-KEYMAT"))?;
            let read = key(word).filter(|k| k.len() <= LONGEST_KEY);
            secret = read.ok_or_else(|| unshown("ALGO-KEYMAT", "value is invalid"))?
        }
        data.extend((secret.len() as u32 * 8).to_ne_bytes());
        if let Some(what) = last {
            let word = words.next().ok_or_else(|| required(what))?;
            let bits = number(word).ok_or_else(|| unshown(what, "value is invalid"))?;
            data.extend(bits.to_ne_bytes())
        }
        data.extend(secret);
        Ok((number_of, data))
    }
    /// Refuse what does not go with the protocol.
    fn check(&self, protocol: u8, mode: u8, care_of: bool) -> Result<()> {
        let name = named_or(&PROTOCOLS, protocol);
        let with = |text: &str| Err(unfit(format!("{text} with XFRM-PROTO value \"{name}\"")));
        let (crypt, comp) = (self.crypt.is_some(), self.comp.is_some());
        let auth = self.auth.is_some();
        match protocol {
            ESP | AH | COMP => {
                let beet = mode == BEET && protocol == ESP;
                if !matches!(mode, TRANSPORT | TUNNEL) && !beet {
                    return with("MODE value is invalid");
                }
                match protocol {
                    ESP if comp => return with("ALGO-TYPE value \"comp\" is invalid"),
                    ESP if !crypt => {
                        return with("ALGO-TYPE value \"enc\" or \"aead\" is required")
                    }
                    AH if crypt || comp => {
                        let text = "ALGO-TYPE values \"enc\", \"aead\", and \"comp\" are invalid";
                        return with(text);
                    }
                    AH if !auth => {
                        return with("ALGO-TYPE value \"auth\" or \"auth-trunc\" is required")
                    }
                    COMP if crypt || auth => {
                        let text = "ALGO-TYPE values \"enc\", \"auth\", \"auth-trunc\", and \
                                    \"aead\" are invalid";
                        return with(text);
                    }
                    COMP if !comp => return with("ALGO-TYPE value \"comp\" is required"),
                    _ => (),
                }
                if care_of {
                    return with("\"coa\" is invalid");
                }
                Ok(())
            }
            _ if mode == TRANSPORT => with("\"mode\" is required"),
            _ if !matches!(mode, ROUTE_OPTIMIZATION | IN_TRIGGER) => with("MODE value is invalid"),
            _ if crypt || auth || comp => with("ALGO is invalid"),
            _ if !care_of => with("\"coa\" is required"),
            _ => Ok(()),
        }
    }
}

/// What the states of a list, or those to delete, must have.
#[derive(Default)]
struct Wanted {
    id: Option<Id>,
    mode: Option<u8>,
    request: Option<u32>,
    flags: Option<u32>,
    family: u8,
}
impl Wanted {
    fn admits(&self, b: &[u8]) -> bool {
        let family = half(b, sa::FAMILY);
        let address = |p: &Option<Prefix>, at: usize| {
            p.as_ref()
                .is_none_or(|p| same(&p.bytes, address_of(b, at, family), p.len))
        };
        let id = self.id.as_ref().is_none_or(|id| {
            address(&id.from, sa::FROM)
                && address(&id.to, sa::ID)
                && id.protocol.is_none_or(|p| b[sa::ID + id::PROTOCOL] == p)
                && id
                    .spi
                    .is_none_or(|n| network_word(b, sa::ID + id::SPI) == n)
        });
        id && (self.family == 0 || family == self.family.into())
            && self.mode.is_none_or(|m| b[sa::MODE] == m)
            && self.request.is_none_or(|n| word_at(b, sa::REQUEST) == n)
            && self.flags.is_none_or(|f| u32::from(b[sa::FLAGS]) & f != 0)
    }
    /// The kernel leaves out most of what a list does not show.
    fn ask(&self) -> Request {
        let mut r = Request::new(kind::GET_STATE, DUMP, &[]);
        let id = self.id.clone().unwrap_or_default();
        if let Some(p) = id.protocol {
            r.attr(attr::PROTOCOL, &[p]);
        }
        let mut b = vec![0; 36];
        for (p, at, length) in [(&id.from, 0, 34), (&id.to, 16, 35)] {
            if let Some(p) = p {
                put(&mut b, at, &p.bytes);
                b[length] = p.len
            }
        }
        put(&mut b, 32, &u16::from(self.family).to_ne_bytes());
        r.attr(attr::FILTER, &b);
        r
    }
}

impl Ip<'_> {
    pub fn states(&mut self, mut words: Words) -> Result<()> {
        const COMMANDS: [&str; 13] = [
            "add",
            "update",
            "allocspi",
            "delete",
            "deleteall",
            "list",
            "show",
            "lst",
            "ls",
            "get",
            "flush",
            "count",
            "help",
        ];
        let command = words.next().unwrap_or(b"list");
        match whole(command, &COMMANDS) {
            b"add" => self.change_state(kind::NEW_STATE, words),
            b"update" => self.change_state(kind::UPDATE_STATE, words),
            b"allocspi" => self.allocate(words),
            b"delete" => self.one_state(kind::DELETE_STATE, words),
            b"get" => self.one_state(kind::GET_STATE, words),
            b"list" | b"show" | b"lst" | b"ls" => {
                let (wanted, keys) = self.wanted_states(words)?;
                let look = self.look(keys);
                for m in self.ask_xfrm(wanted.ask())? {
                    if m.body.len() < sa::SIZE {
                        return Err(invalid());
                    }
                    if wanted.admits(&m.body) {
                        self.print_state(&m, &look)?
                    }
                }
                Ok(())
            }
            b"deleteall" => {
                let (wanted, _) = self.wanted_states(words)?;
                self.delete_all(|ip| {
                    let all = Request::new(kind::GET_STATE, DUMP, &[]);
                    let list = ip.ask_xfrm(all)?;
                    let list = list.iter().filter(|m| m.body.len() >= sa::SIZE);
                    let list = list.filter(|m| wanted.admits(&m.body));
                    list.map(|m| delete(&m.body)).collect()
                })
            }
            b"flush" => {
                let mut chosen = None;
                while let Some(key) = words.next() {
                    if key != b"proto" {
                        return Err(unknown_word(key));
                    }
                    once(&mut chosen, "proto", key, 0)?;
                    chosen = Some(protocol(words.value()?)?)
                }
                let protocol = chosen.unwrap_or(0);
                if self.opt.stats > 1 {
                    let name = named_or(&PROTOCOLS, protocol);
                    writeln!(self.w, "Flush state with XFRM-PROTO value \"{name}\"")?
                }
                self.ask_xfrm(Request::new(kind::FLUSH_STATES, 0, &[protocol]))?;
                Ok(())
            }
            b"count" => self.count_states(),
            b"help" => Err(refuse(HELP, 255)),
            _ => Err(unknown(command, "xfrm state")),
        }
    }
    fn count_states(&mut self) -> Result<()> {
        const COUNT: u16 = 1;
        const TABLE: u16 = 2;
        let r = Request::new(kind::GET_STATES_INFO, 0, &[0xff; 4]);
        let list = self.ask_xfrm(r)?;
        let attrs = attributes(&list.first().ok_or_else(invalid)?.body, 4)?;
        let count = attrs.u32(COUNT).ok_or_else(invalid)?;
        write!(self.w, "\t SAD count {count}")?;
        if self.opt.stats > 0 {
            if let Some(t) = show::fields(&attrs, TABLE, 8)? {
                let (buckets, most) = (word_at(t, 0), word_at(t, 4));
                write!(self.w, " (buckets count {buckets} Max {most})")?
            }
        }
        writeln!(self.w)
    }
    fn print_state(&mut self, m: &Message, look: &show::Look) -> Result<()> {
        let attrs = attributes(&m.body, sa::SIZE)?;
        let text = self.state_text(&m.body, &attrs, look)?;
        self.print_xfrm(&text)
    }
    fn wanted_states(&mut self, mut words: Words) -> Result<(Wanted, bool)> {
        let mut w = Wanted::default();
        let mut keys = true;
        while let Some(key) = words.peek() {
            if w.id.is_none() && Id::starts(key) {
                w.id = Some(Id::read(&mut words, self.opt.family, true)?);
                continue;
            }
            words.next();
            match key {
                b"nokeys" => keys = false,
                b"mode" => w.mode = Some(mode(&mut words)?),
                b"reqid" => w.request = Some(request(&mut words)?),
                b"flag" => {
                    let more = flags(&mut words, &STATE_FLAGS, 0xff)?;
                    w.flags = Some(w.flags.unwrap_or(0) | more)
                }
                _ => return Err(unknown_word(key)),
            }
        }
        let own = w.id.as_ref().map_or(0, Id::family);
        w.family = if own == 0 { self.opt.family } else { own };
        Ok((w, keys))
    }
    /// The family of a state whose addresses have none.
    fn family_or(&self, id: &Id) -> u8 {
        let families = [id.family(), self.opt.family, INET];
        families.into_iter().find(|f| *f != 0).unwrap_or(INET)
    }

    /// Delete one state, or show it.
    fn one_state(&mut self, kind: u16, mut words: Words) -> Result<()> {
        let mut id: Option<Id> = None;
        let mut marks = None;
        while let Some(key) = words.peek() {
            if key == b"mark" {
                words.next();
                marks = Some(mark(&mut words)?)
            } else if id.is_none() {
                id = Some(Id::read(&mut words, self.opt.family, false)?)
            } else {
                return Err(unknown_word(key));
            }
        }
        let known = id.unwrap_or_default();
        let mut r = named_state(kind, &known.bytes(), self.family_or(&known));
        if known.from.is_some() || known.to.is_some() {
            r.attr(attr::SOURCE, &known.source());
        }
        put_mark(&mut r, marks);
        let look = self.look(true);
        for m in self.ask_xfrm(r)? {
            if m.kind == kind::NEW_STATE {
                self.print_state(&m, &look)?
            }
        }
        Ok(())
    }

    /// Ask the kernel for an SPI that no other state has.
    fn allocate(&mut self, mut words: Words) -> Result<()> {
        let mut b = vec![0; sa::SIZE + 8];
        let mut id: Option<Id> = None;
        let (mut marks, mut way, mut least, mut most) = (None, None, None, None);
        while let Some(key) = words.peek() {
            const WORDS: [&[u8]; 7] = [b"mode", b"mark", b"reqid", b"seq", b"min", b"max", b"dir"];
            if !WORDS.contains(&key) {
                if id.is_some() {
                    return Err(unknown_word(key));
                }
                id = Some(Id::read(&mut words, self.opt.family, false)?);
                continue;
            }
            words.next();
            match key {
                b"mode" => b[sa::MODE] = mode(&mut words)?,
                b"mark" => marks = Some(mark(&mut words)?),
                b"reqid" => put(&mut b, sa::REQUEST, &request(&mut words)?.to_ne_bytes()),
                b"seq" => put(&mut b, sa::SEQUENCE, &sequence(&mut words)?.to_be_bytes()),
                b"min" => least = Some(after(&mut words, "min")?),
                b"max" => most = Some(after(&mut words, "max")?),
                _ => way = Some(direction(words.value()?)?),
            }
        }
        let id = id.ok_or_else(|| unfit("Not enough information: ID is required"))?;
        if id.spi.is_some() {
            return Err(unfit("\"spi\" is invalid"));
        }
        let (least, most) = match (least, most) {
            // The numbers below are kept (RFC 4303, section 2.1).
            (None, None) if id.protocol == Some(COMP) => (0x100, 0xffff),
            (None, None) => (0x100, 0x0fff_ffff),
            (Some(_), None) => return Err(unfit("\"max\" is missing")),
            (None, Some(_)) => return Err(unfit("\"min\" is missing")),
            (Some(a), Some(b)) if a > b => {
                let text = "value after \"min\" is larger than value after \"max\"";
                return Err(unfit(text));
            }
            (Some(a), Some(b)) => (a, b),
        };
        self.fill(&mut b, &id);
        put(&mut b, sa::SIZE, &least.to_ne_bytes());
        put(&mut b, sa::SIZE + 4, &most.to_ne_bytes());
        let mut r = Request::new(kind::ALLOCATE, 0, &b);
        if let Some(way) = way {
            r.attr(attr::DIRECTION, &[way]);
        }
        put_mark(&mut r, marks);
        let look = self.look(true);
        for m in self.ask_xfrm(r)? {
            self.print_state(&m, &look)?
        }
        Ok(())
    }
    /// Put who a state is between into its fixed fields.
    fn fill(&self, b: &mut [u8], id: &Id) {
        put(b, sa::ID, &id.bytes());
        put(b, sa::FROM, &id.source());
        let family = u16::from(self.family_or(id));
        put(b, sa::FAMILY, &family.to_ne_bytes())
    }

    /// Add a state, or change the one that has its name.
    fn change_state(&mut self, kind: u16, mut words: Words) -> Result<()> {
        let mut b = vec![0; sa::SIZE];
        unlimited(&mut b[sa::LIMITS..sa::USE]);
        let mut id: Option<Id> = None;
        let mut algorithms = Algorithms::default();
        // Attributes in the order of the words, and then the rest.
        let mut list: Vec<(u16, Vec<u8>)> = vec![];
        let (mut marks, mut out_mark, mut way) = (None, None, None);
        let (mut care_of, mut named) = (None, None);
        let (mut offload, mut interface, mut padding) = (None, None, None);
        let mut extra = 0;
        let mut window = 0;
        let (mut seq, mut oseq) = (None, None);
        let (mut high, mut out_high) = (0, 0);
        let mut algorithm = false;
        while let Some(key) = words.peek() {
            let start = words.clone();
            words.next();
            let after_algorithm = std::mem::take(&mut algorithm);
            match key {
                b"mode" => b[sa::MODE] = mode(&mut words)?,
                b"mark" => marks = Some(mark(&mut words)?),
                b"reqid" => put(&mut b, sa::REQUEST, &request(&mut words)?.to_ne_bytes()),
                b"seq" => put(&mut b, sa::SEQUENCE, &sequence(&mut words)?.to_be_bytes()),
                b"replay-window" => window = after(&mut words, "replay-window")?,
                b"replay-seq" => seq = Some(after(&mut words, "replay-seq")?),
                b"replay-oseq" => oseq = Some(after(&mut words, "replay-oseq")?),
                b"replay-seq-hi" => high = after(&mut words, "replay-seq-hi")?,
                b"replay-oseq-hi" => out_high = after(&mut words, "replay-oseq-hi")?,
                b"flag" => b[sa::FLAGS] |= flags(&mut words, &STATE_FLAGS, 0xff)? as u8,
                b"extra-flag" => extra |= flags(&mut words, &EXTRA_FLAGS, u32::MAX)?,
                b"sel" => {
                    let word = words.peek().ok_or_else(incomplete)?;
                    if !Selector::starts(word) {
                        return Err(unknown_word(word));
                    }
                    let s = self.selector(&mut words)?;
                    put(&mut b, 0, &s.bytes(0))
                }
                b"limit" => limit(&mut words, &mut b[sa::LIMITS..])?,
                b"encap" => list.push((attr::ENCAP, self.encapsulation(&mut words)?)),
                b"coa" => {
                    let family = id.as_ref().map_or(0, Id::family);
                    let family = if family == 0 { self.opt.family } else { family };
                    let address = prefix(words.value()?, "coa", family)?;
                    let mut data = address.bytes;
                    data.resize(16, 0);
                    once(&mut care_of, "coa", key, ())?;
                    list.push((attr::CARE_OF, data))
                }
                b"ctx" => {
                    once(&mut named, "ctx", key, ())?;
                    list.push(context(&mut words)?)
                }
                b"offload" => {
                    let (data, to) = self.offload_words(&mut words)?;
                    way = Some(to);
                    offload = Some((attr::OFFLOAD, data))
                }
                b"output-mark" => {
                    let n = after(&mut words, "output-mark")?;
                    out_mark = Some((n, mask(&mut words, "mask")?))
                }
                b"if_id" => interface = Some(after(&mut words, "if_id")?),
                b"tfcpad" => padding = Some(after(&mut words, "tfcpad")?),
                b"dir" => way = Some(direction(words.value()?)?),
                b"enc" | b"auth" | b"auth-trunc" | b"aead" | b"comp" => {
                    list.push(algorithms.read(key, &mut words)?);
                    algorithm = true
                }
                _ if after_algorithm && id.is_some() => {
                    return Err(unshown("the word after ALGORITHM", "is unknown"))
                }
                _ if id.is_some() => return Err(unknown_word(key)),
                _ => {
                    words = start;
                    id = Some(Id::read(&mut words, self.opt.family, false)?)
                }
            }
        }
        let id = id.ok_or_else(|| unfit("Not enough information: ID is required"))?;
        let protocol = id.protocol.unwrap_or(0);
        algorithms.check(protocol, b[sa::MODE], care_of.is_some())?;
        self.fill(&mut b, &id);
        list.extend(offload);
        let long = b[sa::FLAGS] & ESN as u8 != 0;
        if long && window == 0 {
            let text = "Error: esn flag set without replay-window.";
            return Err(say(&[text.as_bytes()], 255));
        }
        if long || window > 32 {
            // The bitmap that follows is empty, and the kernel makes it.
            let fields = [
                window.div_ceil(32),
                oseq.unwrap_or(0),
                seq.unwrap_or(0),
                out_high,
                high,
                window,
            ];
            let data = fields.iter().flat_map(|n| n.to_ne_bytes()).collect();
            list.push((attr::REPLAY_LONG, data))
        } else {
            b[sa::WINDOW] = window as u8;
            if seq.is_some() || oseq.is_some() {
                let fields = [oseq.unwrap_or(0), seq.unwrap_or(0), 0];
                let data = fields.iter().flat_map(|n| n.to_ne_bytes()).collect();
                list.push((attr::REPLAY, data))
            }
        }
        let mut r = Request::new(kind, 0, &b);
        for (kind, data) in list {
            r.attr(kind, &data);
        }
        if extra != 0 {
            r.u32(attr::EXTRA_FLAGS, extra);
        }
        put_mark(&mut r, marks);
        if let Some(n) = interface {
            r.u32(attr::INTERFACE, n);
        }
        if let Some(n) = padding {
            r.u32(attr::PADDING, n);
        }
        if let Some((n, mask)) = out_mark {
            r.u32(attr::OUTPUT_MARK, n);
            if let Some(mask) = mask {
                r.u32(attr::OUTPUT_MASK, mask);
            }
        }
        if let Some(way) = way {
            r.attr(attr::DIRECTION, &[way]);
        }
        self.ask_xfrm(r)?;
        Ok(())
    }
    /// struct xfrm_encap_tmpl, after `encap`.
    fn encapsulation(&mut self, words: &mut Words) -> Result<Vec<u8>> {
        let word = words.value()?;
        let kind = valid(word, "ENCAP-TYPE", named(&ENCAPSULATIONS, word))?;
        let mut b = vec![0; 24];
        put(&mut b, 0, &kind.to_ne_bytes());
        for (at, what) in [(2, "SPORT"), (4, "DPORT")] {
            let word = words.value()?;
            let port = number(word).and_then(|n| u16::try_from(n).ok());
            let why = format!("{what} value after \"encap\" is invalid");
            let port = port.ok_or_else(|| wrong(word, &why))?;
            put(&mut b, at, &port.to_be_bytes())
        }
        let address = Prefix::address(words.value()?, self.opt.family)?;
        put(&mut b, 8, &address.bytes);
        Ok(b)
    }
    /// `[crypto | packet] dev NAME dir {in | out}`, and the direction.
    fn offload_words(&mut self, words: &mut Words) -> Result<(Vec<u8>, u8)> {
        let mut flags = 0;
        let mut word = words.value()?;
        if matches!(word, b"crypto" | b"packet") {
            if word == b"packet" {
                flags = PACKETS
            }
            word = words.value()?
        }
        let mut data = self.offload_device(word, words)?;
        let word = words.value()?;
        if word != b"dir" {
            return Err(wrong(word, "Missing DIR keyword"));
        }
        let way = direction(words.value()?)?;
        if way == 1 {
            flags |= INBOUND
        }
        data.extend([flags, 0, 0, 0]);
        Ok((data, way))
    }
    /// The index of the device after `dev`, which is `word`.
    pub fn offload_device(&mut self, word: &[u8], words: &mut Words) -> Result<Vec<u8>> {
        if word != b"dev" {
            return Err(wrong(word, "Missing dev keyword"));
        }
        let name = words.value()?;
        let index = self
            .index(name)
            .map_err(|_| wrong(name, "Invalid device name"))?;
        Ok(index.to_ne_bytes().into())
    }
}
fn request(words: &mut Words) -> Result<u32> {
    let word = words.value()?;
    valid(word, "REQID", number(word))
}
fn sequence(words: &mut Words) -> Result<u32> {
    let word = words.value()?;
    valid(word, "SEQ", number(word))
}
/// A request that names one state: struct xfrm_usersa_id.
fn named_state(kind: u16, id: &[u8], family: u8) -> Request {
    let mut b = id[..id::PROTOCOL].to_vec();
    b.extend(u16::from(family).to_ne_bytes());
    b.extend([id[id::PROTOCOL], 0]);
    Request::new(kind, 0, &b)
}
/// The request that deletes a state of a list.
fn delete(b: &[u8]) -> Result<Request> {
    let family = half(b, sa::FAMILY) as u8;
    let mut r = named_state(kind::DELETE_STATE, &b[sa::ID..sa::ID + id::SIZE], family);
    r.attr(attr::SOURCE, &b[sa::FROM..sa::FROM + 16]);
    if let Some(m) = show::fields(&attributes(b, sa::SIZE)?, attr::MARK, 8)? {
        r.attr(attr::MARK, m);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(key(b"0x0102"), Some(vec![1, 2]));
        assert_eq!(key(b"0x123"), Some(vec![1, 0x23]));
        assert_eq!(key(b"secret"), Some(b"secret".to_vec()));
        assert_eq!(key(b"0x"), Some(b"0x".to_vec()));
        assert_eq!(key(b"0xzz"), None);
    }
}
