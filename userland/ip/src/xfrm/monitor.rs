//! ip xfrm monitor: what the kernel tells its groups of states and policies.
use super::show::{attributes, fields, masks, Look};
use super::*;
use crate::monitor::Watch;
use bu_netcfg::invalid;

/// The multicast groups, and those that have no name of their own here.
const GROUPS: [(&str, u32); 6] = [
    ("acquire", 1),
    ("expire", 2),
    ("SA", 3),
    ("policy", 4),
    ("aevent", 5),
    ("report", 6),
];
const MAPPINGS: u32 = 8;
/// Netlink's own messages, such as the end of a list.
const OWN: u16 = 16;

const HELP: &str = "Usage: ip xfrm monitor [nokeys] [all-nsid] [all | EVENT]...

  acquire expire SA policy aevent report
";

impl Ip<'_> {
    pub fn watch_xfrm(&mut self, mut words: Words) -> Result<()> {
        let mut groups = vec![];
        let (mut keys, mut everywhere) = (true, false);
        while let Some(key) = words.next() {
            let is = |full: &str| !key.is_empty() && full.as_bytes().starts_with(key);
            if key == b"nokeys" {
                keys = false
            } else if key == b"all" {
                groups.extend(1..=MAPPINGS)
            } else if is("all-nsid") {
                everywhere = true
            } else if let Some((_, group)) = GROUPS.iter().find(|g| is(g.0)) {
                groups.push(*group)
            } else if is("help") {
                return Err(refuse(HELP, 255));
            } else {
                let text: [&[u8]; 3] = [
                    b"Argument \"",
                    key,
                    b"\" is unknown, try \"ip xfrm monitor help\".",
                ];
                return Err(say(&text, 255));
            }
        }
        if groups.is_empty() {
            groups.extend(1..=MAPPINGS)
        }
        if !self.net.answers(Netlink::Xfrm) {
            return Err(unsupported());
        }
        let mut events = self.net.listen(Netlink::Xfrm, &groups)?;
        if everywhere {
            events.everywhere()?
        }
        let look = self.look(keys);
        let mut watch = Watch::plain(everywhere, self.opt.time.map(|_| self.zone()));
        self.w.flush()?;
        loop {
            let list = match events.next() {
                Ok(Some(list)) => list,
                Ok(None) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::OutOfMemory => {
                    bu_sys::eprintln!("ip: some messages were lost: they came too fast");
                    continue;
                }
                Err(e) => return Err(e),
            };
            watch.namespace = events.namespace();
            for m in list.iter().filter(|m| m.kind >= OWN) {
                let lead = self.lead(&watch, "")?;
                if m.kind == kind::GET_DEFAULT {
                    self.w.write_all(&lead)?;
                    self.print_defaults(&m.body)?
                } else if let Some(text) = self.xfrm_event(m, &look)? {
                    self.w.write_all(&lead)?;
                    self.print_xfrm(&text)?
                } else {
                    bu_sys::eprintln!("ip: unknown message of type {}", m.kind)
                }
            }
            self.w.flush()?
        }
    }
    /// The text of one message, or None for a kind that has none.
    fn xfrm_event(&mut self, m: &Message, look: &Look) -> Result<Option<String>> {
        let b = &m.body;
        // What follows the record in one that has met a limit.
        const HARD: usize = 8;
        let (title, state, extra) = match m.kind {
            kind::NEW_STATE => ("", true, 0),
            kind::UPDATE_STATE => ("Updated ", true, 0),
            kind::DELETE_STATE => ("Deleted ", true, 0),
            kind::EXPIRE => ("Expired ", true, HARD),
            kind::NEW_POLICY => ("", false, 0),
            kind::UPDATE_POLICY => ("Updated ", false, 0),
            kind::DELETE_POLICY => ("Deleted ", false, 0),
            kind::EXPIRE_POLICY => ("Expired ", false, HARD),
            _ => return self.other_event(m, look),
        };
        let size = if state { sa::SIZE } else { pol::SIZE };
        // A deleted record is an attribute behind the name of the record.
        let (body, attrs) = match m.kind {
            kind::DELETE_STATE => {
                let attrs = attributes(b, id::SIZE)?;
                let body = fields(&attrs, attr::STATE, size)?;
                (body.ok_or_else(invalid)?, attrs)
            }
            kind::DELETE_POLICY => {
                let attrs = attributes(b, sel::SIZE + 8)?;
                let body = fields(&attrs, attr::POLICY, size)?;
                (body.ok_or_else(invalid)?, attrs)
            }
            _ => (&b[..], attributes(b, size + extra)?),
        };
        let mut text = title.to_string();
        if state {
            text += &self.state_text(body, &attrs, look)?
        } else {
            let (head, rest) = self.policy_text(body, &attrs, look)?;
            text += &(head + &rest)
        }
        if extra != 0 {
            text += &format!("\thard {}\n", b[size])
        }
        Ok(Some(text))
    }
    fn other_event(&mut self, m: &Message, look: &Look) -> Result<Option<String>> {
        let b = &m.body;
        let long = |size: usize| (b.len() >= size).then_some(()).ok_or_else(invalid);
        Ok(Some(match m.kind {
            kind::ACQUIRE => {
                const FROM: usize = id::SIZE;
                const SELECTOR: usize = FROM + 16;
                const POLICY: usize = SELECTOR + sel::SIZE;
                const MASKS: usize = POLICY + pol::SIZE;
                const SIZE: usize = MASKS + 16;
                let attrs = attributes(b, SIZE)?;
                let mut text = format!("acquire {}\n", self.protocol_and_spi(b, 0));
                text += &format!("  sel {}\n", self.selector_text(&b[SELECTOR..], 0)?);
                let policy = &b[POLICY..MASKS];
                let (head, rest) = self.policy_text(policy, &attrs, look)?;
                text += &format!("  policy {head}");
                for line in rest.lines() {
                    let gap = match line.starts_with("\tmark ") {
                        true => "",
                        false => "    ",
                    };
                    text += &format!("{gap}{line}\n")
                }
                if self.opt.stats > 0 {
                    let sequence = word_at(b, MASKS + 12);
                    text += &format!("  seq {sequence:#010x} {}", masks(b, MASKS))
                }
                text + "\n"
            }
            kind::EVENT => {
                const FROM: usize = id::SIZE;
                const FLAGS: usize = FROM + 16;
                long(FLAGS + 8)?;
                let flags = word_at(b, FLAGS);
                let mut text = format!("Async event  ({}) ", with_0x(flags));
                for (bit, what) in [
                    (0x10, " replay update "),
                    (0x20, " timer expired "),
                    (0x40, " policy updated "),
                ] {
                    if flags & bit != 0 {
                        text += what
                    }
                }
                let family = half(b, FAMILY);
                let from = self.place(b, FROM, family);
                text + &format!("\n\tsrc {from} {}", self.subject(b, word_at(b, FLAGS + 4))?)
            }
            kind::MAPPING => {
                const REQUEST: usize = id::SIZE;
                const OLD: usize = REQUEST + 4;
                const NEW: usize = OLD + 16;
                const PORTS: usize = NEW + 16;
                long(PORTS + 4)?;
                let family = half(b, FAMILY);
                let text = format!(
                    "Mapping change {}:{} -> {}:{}\n\t",
                    self.place(b, OLD, family),
                    port(b, PORTS),
                    self.place(b, NEW, family),
                    port(b, PORTS + 2)
                );
                text + &self.subject(b, word_at(b, REQUEST))?
            }
            kind::REPORT => {
                const SELECTOR: usize = 4;
                let attrs = attributes(b, SELECTOR + sel::SIZE)?;
                let s = &b[SELECTOR..];
                let protocol = named_or(&PROTOCOLS, b[0]);
                let selector = self.selector_text(s, 0)?;
                let mut text = format!("report proto {protocol} \n  sel {selector}\n");
                if let Some(a) = fields(&attrs, attr::CARE_OF, 16)? {
                    let family = half(s, sel::FAMILY);
                    text += &format!("  coa {}\n", self.place(a, 0, family))
                }
                text
            }
            kind::FLUSH_STATES => {
                let protocol = b.first().ok_or_else(invalid)?;
                format!("Flushed state proto {}\n", named_or(&PROTOCOLS, *protocol))
            }
            kind::FLUSH_POLICIES => match attributes(b, 0)?.u8(attr::POLICY_TYPE) {
                Some(n) => format!("Flushed policy ptype {} \n", named_or(&POLICY_TYPES, n)),
                None => "Flushed policy \n".into(),
            },
            _ => return Ok(None),
        }))
    }
    /// The state that an event is about, after its source.
    fn subject(&mut self, b: &[u8], request: u32) -> Result<String> {
        let protocol = self.protocol_name(b[FAMILY + 2])?;
        Ok(format!(
            "dst {}  reqid {} protocol {protocol}  SPI {}\n",
            self.place(b, 0, half(b, FAMILY)),
            with_0x(request),
            with_0x(network_word(b, id::SPI))
        ))
    }
}
/// The family in struct xfrm_usersa_id, which its protocol follows.
const FAMILY: usize = 20;
fn with_0x(n: u32) -> String {
    format!("{n:#x}")
}
