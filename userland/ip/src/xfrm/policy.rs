//! ip xfrm policy: which packets need IPsec, and which states will do for
//! them.
use super::show::{attributes, fields};
use super::*;
use bu_netcfg::invalid;
use bu_netcfg::kernel::DUMP;

const HELP: &str = "Usage: ip xfrm policy {add | update} SELECTOR dir DIR [ctx CONTEXT]
         [mark MARK [mask MASK]] [index N] [ptype {main | sub}]
         [action {allow | block}] [priority N] [flag FLAG...] [if_id N]
         [limit WHAT N]... [offload packet dev NAME] [tmpl TEMPLATE]...
       ip xfrm policy {delete | get} {SELECTOR | index N} dir DIR
         [ctx CONTEXT] [mark MARK [mask MASK]] [ptype {main | sub}] [if_id N]
       ip xfrm policy {list | deleteall} [nosock] [SELECTOR] [dir DIR]
         [index N] [ptype {main | sub}] [action {allow | block}] [priority N]
         [flag FLAG...]
       ip xfrm policy flush [ptype {main | sub}]
       ip xfrm policy count
       ip xfrm policy set [hthresh4 LOCAL REMOTE] [hthresh6 LOCAL REMOTE]
       ip xfrm policy setdefault {DIR {accept | block}}...
       ip xfrm policy getdefault

  DIR       in out fwd
  FLAG      localok icmp
  SELECTOR  [src PREFIX] [dst PREFIX] [dev NAME] [proto PROTOCOL]
            [sport PORT] [dport PORT] [type N] [code N] [key N]
  TEMPLATE  [src ADDRESS] [dst ADDRESS] proto {esp | ah | comp | route2 | hao}
            [spi SPI] [mode {transport | tunnel | beet | ro | in_trigger}]
            [reqid N] [level {required | use}]
  WHAT      byte-soft byte-hard packet-soft packet-hard time-soft time-hard
            time-use-soft time-use-hard
";

/// Attributes of the answer to a count, and of the request that sets how long
/// a prefix must be for the table of policies.
const COUNTS: u16 = 1;
const TABLE: u16 = 2;
const THRESHOLDS: [(u16, &str, u32); 2] = [(3, "hthresh4", 32), (4, "hthresh6", 128)];

/// What a policy with no match does with a packet: none said, block, or
/// accept.
const DEFAULTS: [(&str, u8); 3] = [("unspec", 0), ("block", 1), ("accept", 2)];

fn direction(words: &mut Words) -> Result<u8> {
    let word = words.value()?;
    valid(word, "DIR", named(&DIRECTIONS, word))
}
fn action(words: &mut Words) -> Result<u8> {
    let word = words.value()?;
    named(&ACTIONS, word).ok_or_else(|| wrong(word, "ACTION value is invalid\n"))
}
fn policy_type(words: &mut Words) -> Result<u8> {
    let word = words.value()?;
    valid(word, "PTYPE", named(&POLICY_TYPES, word))
}
fn count(words: &mut Words, what: &str) -> Result<u32> {
    let word = words.value()?;
    valid(word, what, number(word))
}
/// struct xfrm_userpolicy_type.
fn put_type(r: &mut Request, kind: Option<u8>) {
    if let Some(kind) = kind {
        r.attr(attr::POLICY_TYPE, &[kind, 0, 0, 0, 0, 0]);
    }
}

/// What the policies of a list, or those to delete, must have.
#[derive(Default)]
struct Wanted {
    selector: Option<Selector>,
    direction: Option<u8>,
    index: Option<u32>,
    kind: Option<u8>,
    action: Option<u8>,
    priority: Option<u32>,
    flags: Option<u32>,
    family: u8,
    /// Leave out the policies that belong to one socket.
    shared: bool,
    /// Leave out the policies for more packets than the selector.
    within: bool,
}
impl Wanted {
    fn admits(&self, b: &[u8], attrs: &bu_netcfg::kernel::Attrs) -> bool {
        (self.family == 0 || half(b, sel::FAMILY) == self.family.into())
            && self
                .selector
                .as_ref()
                .is_none_or(|s| s.admits(b, self.within))
            && self.direction.is_none_or(|d| b[pol::DIRECTION] == d)
            && self.index.is_none_or(|n| word_at(b, pol::INDEX) == n)
            && self
                .kind
                .is_none_or(|k| attrs.u8(attr::POLICY_TYPE).unwrap_or(0) == k)
            && self.action.is_none_or(|a| b[pol::ACTION] == a)
            && self.priority.is_none_or(|n| word_at(b, pol::PRIORITY) == n)
            && self.flags.is_none_or(|f| u32::from(b[pol::FLAGS]) & f != 0)
            && (!self.shared || b[pol::DIRECTION] < 3)
    }
}

impl Ip<'_> {
    pub fn policies(&mut self, mut words: Words) -> Result<()> {
        const COMMANDS: [&str; 15] = [
            "add",
            "update",
            "delete",
            "deleteall",
            "list",
            "show",
            "lst",
            "ls",
            "get",
            "flush",
            "count",
            "set",
            "setdefault",
            "getdefault",
            "help",
        ];
        let command = words.next().unwrap_or(b"list");
        match whole(command, &COMMANDS) {
            b"add" => self.change_policy(kind::NEW_POLICY, words),
            b"update" => self.change_policy(kind::UPDATE_POLICY, words),
            b"delete" => self.one_policy(kind::DELETE_POLICY, words),
            b"get" => self.one_policy(kind::GET_POLICY, words),
            b"list" | b"show" | b"lst" | b"ls" => {
                let wanted = self.wanted_policies(words)?;
                let look = self.look(true);
                for m in self.every_policy()? {
                    if wanted.admits(&m.body, &attributes(&m.body, pol::SIZE)?) {
                        self.print_policy(&m, &look)?
                    }
                }
                Ok(())
            }
            b"deleteall" => {
                let mut wanted = self.wanted_policies(words)?;
                // A socket's own policies go with it, and not by request.
                wanted.shared = true;
                wanted.within = true;
                self.delete_all(|ip| {
                    let mut list = vec![];
                    for m in ip.every_policy()? {
                        let attrs = attributes(&m.body, pol::SIZE)?;
                        if wanted.admits(&m.body, &attrs) {
                            list.push(delete(&m.body, &attrs)?)
                        }
                    }
                    Ok(list)
                })
            }
            b"flush" => {
                let mut chosen = None;
                while let Some(key) = words.next() {
                    if key != b"ptype" {
                        return Err(unknown_word(key));
                    }
                    once(&mut chosen, "ptype", key, 0)?;
                    chosen = Some(policy_type(&mut words)?)
                }
                if self.opt.stats > 1 {
                    writeln!(self.w, "Flush policy")?
                }
                let mut r = Request::new(kind::FLUSH_POLICIES, 0, &[]);
                put_type(&mut r, chosen);
                self.ask_xfrm(r)?;
                Ok(())
            }
            b"count" => self.count_policies(),
            b"set" => self.set_thresholds(words),
            b"setdefault" => self.set_defaults(words),
            b"getdefault" => {
                let r = Request::new(kind::GET_DEFAULT, 0, &[0; 3]);
                let list = self.ask_xfrm(r)?;
                self.print_defaults(&list.first().ok_or_else(invalid)?.body)
            }
            b"help" => Err(refuse(HELP, 255)),
            _ => Err(unknown(command, "xfrm policy")),
        }
    }
    fn every_policy(&mut self) -> Result<Vec<Message>> {
        self.ask_xfrm(Request::new(kind::GET_POLICY, DUMP, &[]))
    }
    fn print_policy(&mut self, m: &Message, look: &show::Look) -> Result<()> {
        let attrs = attributes(&m.body, pol::SIZE)?;
        let (head, rest) = self.policy_text(&m.body, &attrs, look)?;
        self.print_xfrm(&(head + &rest))
    }
    pub fn print_defaults(&mut self, b: &[u8]) -> Result<()> {
        let [inward, forward, outward, ..] = *b else {
            return Err(invalid());
        };
        writeln!(self.w, "Default policies:")?;
        for (name, n) in [("in: ", inward), ("fwd:", forward), ("out:", outward)] {
            let name_of = name_of(&DEFAULTS, n).unwrap_or("unknown");
            writeln!(self.w, " {name} {name_of}")?
        }
        Ok(())
    }
    fn count_policies(&mut self) -> Result<()> {
        let r = Request::new(kind::GET_POLICIES_INFO, 0, &[0xff; 4]);
        let list = self.ask_xfrm(r)?;
        let attrs = attributes(&list.first().ok_or_else(invalid)?.body, 4)?;
        let counts = fields(&attrs, COUNTS, 24)?.ok_or_else(invalid)?;
        let n = |i: usize| word_at(counts, i * 4);
        write!(self.w, "\t SPD IN  {} OUT {} FWD {}", n(0), n(1), n(2))?;
        if self.opt.stats > 0 {
            write!(self.w, " (Sock: IN {} OUT {} FWD {})", n(3), n(4), n(5))?
        }
        writeln!(self.w)?;
        if self.opt.stats > 1 {
            if let Some(t) = fields(&attrs, TABLE, 8)? {
                let (buckets, most) = (word_at(t, 0), word_at(t, 4));
                writeln!(self.w, "\t SPD buckets: count {buckets} Max {most}")?
            }
            for (kind, version) in [(THRESHOLDS[0].0, 4), (THRESHOLDS[1].0, 6)] {
                if let Some(t) = fields(&attrs, kind, 2)? {
                    let (local, remote) = (t[0], t[1]);
                    writeln!(
                        self.w,
                        "\t SPD IPv{version} thresholds: local {local} remote {remote}"
                    )?
                }
            }
        }
        Ok(())
    }
    fn set_thresholds(&mut self, mut words: Words) -> Result<()> {
        let mut r = Request::new(kind::SET_POLICIES_INFO, 0, &[0xff; 4]);
        let mut seen = [None; 2];
        while let Some(key) = words.next() {
            let known = THRESHOLDS.iter().zip(&mut seen);
            let mut known = known.filter(|(t, _)| t.1.as_bytes() == key);
            let ((kind, name, most), seen) = known.next().ok_or_else(|| unknown_word(key))?;
            once(seen, name, key, ())?;
            let mut lengths = [0; 2];
            for (to, side) in lengths.iter_mut().zip(["LBITS", "RBITS"]) {
                let word = words.value()?;
                let n = number(word).filter(|n| n <= most);
                *to = valid(word, &format!("{name} {side}"), n)? as u8
            }
            r.attr(*kind, &lengths);
        }
        self.ask_xfrm(r)?;
        Ok(())
    }
    fn set_defaults(&mut self, mut words: Words) -> Result<()> {
        // In, forward, and out, and 0 for one that stays.
        let mut ways = [None; 3];
        while let Some(key) = words.next() {
            let at = ["in", "fwd", "out"]
                .iter()
                .position(|w| w.as_bytes() == key);
            let at = at.ok_or_else(|| wrong(key, "unknown direction"))?;
            let name = ["in", "fwd", "out"][at];
            once(&mut ways[at], name, key, 0)?;
            let word = words.value()?;
            let choice = match word {
                b"block" => Some(1),
                b"accept" | b"allow" => Some(2),
                _ => None,
            };
            ways[at] = Some(valid(word, &format!("{name} policy"), choice)?)
        }
        let ways = ways.map(|w| w.unwrap_or(0));
        self.ask_xfrm(Request::new(kind::SET_DEFAULT, 0, &ways))?;
        Ok(())
    }
    fn wanted_policies(&mut self, mut words: Words) -> Result<Wanted> {
        let mut w = Wanted::default();
        while let Some(key) = words.peek() {
            if w.selector.is_none() && Selector::starts(key) {
                w.selector = Some(self.selector(&mut words)?);
                continue;
            }
            words.next();
            match key {
                b"dir" => w.direction = Some(direction(&mut words)?),
                b"index" => w.index = Some(count(&mut words, "INDEX")?),
                b"ptype" => w.kind = Some(policy_type(&mut words)?),
                b"action" => w.action = Some(action(&mut words)?),
                b"priority" => w.priority = Some(count(&mut words, "PRIORITY")?),
                b"flag" => {
                    let more = flags(&mut words, &POLICY_FLAGS, 0xff)?;
                    w.flags = Some(w.flags.unwrap_or(0) | more)
                }
                b"nosock" => w.shared = true,
                _ => return Err(unknown_word(key)),
            }
        }
        let own = w.selector.as_ref().map_or(0, Selector::family);
        w.family = if own == 0 { self.opt.family } else { own };
        Ok(w)
    }

    /// The family of a policy whose addresses have none.
    fn own_family(&self) -> u8 {
        match self.opt.family {
            0 => INET,
            family => family,
        }
    }
    /// Delete one policy, or show it.
    fn one_policy(&mut self, kind: u16, mut words: Words) -> Result<()> {
        let mut selector: Option<Selector> = None;
        let (mut way, mut index, mut policy) = (None, None, None);
        let (mut marks, mut interface) = (None, None);
        let mut named = None;
        while let Some(key) = words.peek() {
            if selector.is_none() && Selector::starts(key) {
                selector = Some(self.selector(&mut words)?);
                continue;
            }
            words.next();
            match key {
                b"dir" => {
                    once(&mut way, "dir", key, 0)?;
                    way = Some(direction(&mut words)?)
                }
                b"index" => {
                    once(&mut index, "index", key, 0)?;
                    index = Some(count(&mut words, "INDEX")?)
                }
                b"ptype" => {
                    once(&mut policy, "ptype", key, 0)?;
                    policy = Some(policy_type(&mut words)?)
                }
                b"ctx" => once(&mut named, "ctx", key, context(&mut words)?)?,
                b"mark" => marks = Some(mark(&mut words)?),
                b"if_id" => interface = Some(count(&mut words, "IF_ID")?),
                _ => return Err(unknown_word(key)),
            }
        }
        if selector.is_some() && index.is_some() {
            return Err(garbage("SELECTOR", b"INDEX"));
        }
        let missing = |what: &str| unfit(format!("Not enough information: {what} required."));
        let way = way.ok_or_else(|| missing("DIR is"))?;
        if selector.is_none() && index.is_none() {
            return Err(missing("either SELECTOR or INDEX is"));
        }
        // struct xfrm_userpolicy_id.
        let mut b = selector.unwrap_or_default().bytes(self.own_family());
        b.extend(index.unwrap_or(0).to_ne_bytes());
        b.extend([way, 0, 0, 0]);
        let mut r = Request::new(kind, 0, &b);
        put_type(&mut r, policy);
        put_mark(&mut r, marks);
        if let Some((kind, data)) = named {
            r.attr(kind, &data);
        }
        if let Some(n) = interface {
            r.u32(attr::INTERFACE, n);
        }
        let look = self.look(true);
        for m in self.ask_xfrm(r)? {
            if m.kind == kind::NEW_POLICY {
                self.print_policy(&m, &look)?
            }
        }
        Ok(())
    }

    /// Add a policy, or change the one with the same selector.
    fn change_policy(&mut self, kind: u16, mut words: Words) -> Result<()> {
        let mut b = vec![0; pol::SIZE];
        unlimited(&mut b[pol::LIMITS..pol::USE]);
        let mut selector: Option<Selector> = None;
        let mut templates: Vec<Vec<u8>> = vec![];
        let (mut way, mut policy, mut named) = (None, None, None);
        let (mut marks, mut interface, mut offload) = (None, None, None);
        while let Some(key) = words.peek() {
            if selector.is_none() && Selector::starts(key) {
                selector = Some(self.selector(&mut words)?);
                continue;
            }
            words.next();
            match key {
                b"dir" => {
                    once(&mut way, "dir", key, 0)?;
                    way = Some(direction(&mut words)?)
                }
                b"ptype" => {
                    once(&mut policy, "ptype", key, 0)?;
                    policy = Some(policy_type(&mut words)?)
                }
                b"ctx" => once(&mut named, "ctx", key, context(&mut words)?)?,
                b"mark" => marks = Some(mark(&mut words)?),
                b"index" => {
                    let n = count(&mut words, "INDEX")?;
                    put(&mut b, pol::INDEX, &n.to_ne_bytes())
                }
                b"priority" => {
                    let n = count(&mut words, "PRIORITY")?;
                    put(&mut b, pol::PRIORITY, &n.to_ne_bytes())
                }
                b"action" => b[pol::ACTION] = action(&mut words)?,
                b"flag" => b[pol::FLAGS] |= flags(&mut words, &POLICY_FLAGS, 0xff)? as u8,
                b"if_id" => interface = Some(count(&mut words, "IF_ID")?),
                b"limit" => limit(&mut words, &mut b[pol::LIMITS..])?,
                b"offload" => {
                    let word = words.value()?;
                    if word != b"packet" {
                        return Err(wrong(word, "Invalid offload mode"));
                    }
                    let word = words.value()?;
                    let mut data = self.offload_device(word, &mut words)?;
                    data.extend([state::PACKETS, 0, 0, 0]);
                    offload = Some(data)
                }
                b"tmpl" => {
                    words.peek().ok_or_else(incomplete)?;
                    templates.push(self.template_words(&mut words)?)
                }
                _ => return Err(duplicate("unknown", key)),
            }
        }
        let way = way.ok_or_else(|| unfit("Not enough information: DIR is required."))?;
        b[pol::DIRECTION] = way;
        let s = selector.unwrap_or_default().bytes(self.own_family());
        let family = half(&s, sel::FAMILY);
        put(&mut b, 0, &s);
        for t in &mut templates {
            // One without addresses is of the policy's family.
            if half(t, tmpl::FAMILY) == 0 {
                put(t, tmpl::FAMILY, &family.to_ne_bytes())
            }
        }
        let mut r = Request::new(kind, 0, &b);
        put_type(&mut r, policy);
        if !templates.is_empty() {
            r.attr(attr::TEMPLATES, &templates.concat());
        }
        put_mark(&mut r, marks);
        if let Some((kind, data)) = named {
            r.attr(kind, &data);
        }
        if let Some(n) = interface {
            r.u32(attr::INTERFACE, n);
        }
        if let Some(data) = offload {
            r.attr(attr::OFFLOAD, &data);
        }
        self.ask_xfrm(r)?;
        Ok(())
    }
    /// struct xfrm_user_tmpl, after `tmpl`.
    fn template_words(&mut self, words: &mut Words) -> Result<Vec<u8>> {
        let mut id: Option<Id> = None;
        let mut b = vec![0; tmpl::SIZE];
        // Any algorithm will do.
        b[tmpl::MASKS..].fill(0xff);
        while let Some(key) = words.peek() {
            let start = words.clone();
            words.next();
            match key {
                b"mode" => b[tmpl::MODE] = mode(words)?,
                b"reqid" => {
                    let n = count(words, "REQID")?;
                    put(&mut b, tmpl::REQUEST, &n.to_ne_bytes())
                }
                b"level" => {
                    let word = words.value()?;
                    let level = named(&LEVELS, word);
                    let why = "LEVEL value is invalid\n";
                    b[tmpl::OPTIONAL] = level.ok_or_else(|| wrong(word, why))?
                }
                _ => {
                    *words = start;
                    if id.is_some() {
                        break;
                    }
                    // The addresses and the protocol, once, at any place.
                    id = Some(Id::read(words, self.opt.family, false)?);
                }
            }
        }
        let id = id.unwrap_or_default();
        put(&mut b, 0, &id.bytes());
        put(&mut b, tmpl::FAMILY, &u16::from(id.family()).to_ne_bytes());
        put(&mut b, tmpl::FROM, &id.source());
        Ok(b)
    }
}
/// The request that deletes a policy of a list, with all that tells it from
/// another one of the same selector.
fn delete(b: &[u8], attrs: &bu_netcfg::kernel::Attrs) -> Result<Request> {
    let mut id = b[..sel::SIZE].to_vec();
    id.extend(&b[pol::INDEX..pol::INDEX + 4]);
    id.extend([b[pol::DIRECTION], 0, 0, 0]);
    let mut r = Request::new(kind::DELETE_POLICY, 0, &id);
    put_type(&mut r, attrs.u8(attr::POLICY_TYPE).filter(|k| *k != 0));
    if let Some(m) = fields(attrs, attr::MARK, 8)? {
        r.attr(attr::MARK, m);
    }
    if let Some(n) = attrs.u32(attr::INTERFACE) {
        r.u32(attr::INTERFACE, n);
    }
    Ok(r)
}
