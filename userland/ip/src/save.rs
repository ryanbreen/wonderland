//! What `save` writes, and `restore` and `showdump` read, for addresses,
//! routes, and rules: a number that says which, then the kernel's messages as
//! rtnetlink(7) sends them. The original's files have the same form.
use crate::args::*;
use crate::{addr, monitor, route, rule, Ip, Json};
use bu_netcfg::kernel::{messages, Message, Netlink, Request, CREATE};
use bu_netcfg::{refuse, Refusal, Result};
use std::io::{self, IsTerminal, Read, Write};

/// EEXIST of errno(3).
const EXISTS: i32 = 17;
/// What a file holds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    Addresses = 0x4736_1222,
    Routes = 0x4531_1224,
    Rules = 0x7170_6986,
}
impl Saved {
    /// The kind of its messages, and the status for a file of another kind.
    fn kind(self) -> (u16, u8) {
        match self {
            Self::Addresses => (addr::NEW, 255),
            Self::Routes => (route::NEW, 1),
            Self::Rules => (rule::NEW, 255),
        }
    }
}

impl Ip<'_> {
    pub fn save(&mut self, what: Saved, list: &[Message]) -> Result<()> {
        if !self.net.fixture() && io::stdout().is_terminal() {
            return Err(say(&[b"Not sending a binary stream to stdout"], 1));
        }
        self.w.write_all(&(what as u32).to_ne_bytes())?;
        for m in list {
            self.w.write_all(&m.bytes())?
        }
        Ok(())
    }
    /// Read a file from standard input, and whether its last message is
    /// whole. In a batch the file is what follows the command there.
    fn saved(&mut self, what: Saved) -> Result<(Vec<Message>, bool)> {
        let mut data = vec![];
        match &mut self.lines {
            Some(batch) => data = batch.rest(),
            None => {
                io::stdin().lock().read_to_end(&mut data)?;
            }
        }
        let (kind, status) = what.kind();
        let mut magic = [0; 4];
        let have = data.len().min(4);
        magic[..have].copy_from_slice(&data[..have]);
        let magic = u32::from_ne_bytes(magic);
        if have < 4 || magic != what as u32 {
            let text = format!(
                "Magic mismatch ({} elems, {magic:x} magic)\n",
                u8::from(have == 4)
            );
            return Err(refuse(text, status));
        }
        let (list, whole) = messages(&data[4..]);
        if let Some(m) = list.iter().find(|m| m.kind != kind) {
            let text = format!("The file has a message of type {}, not {kind}.", m.kind);
            return Err(say(&[text.as_bytes()], status));
        }
        Ok((list, whole))
    }
    /// Show a file with `row`.
    pub fn show_saved(
        &mut self,
        what: Saved,
        row: fn(&mut Self, &Message) -> Result<()>,
    ) -> Result<()> {
        let (list, whole) = self.saved(what)?;
        for m in &list {
            row(self, m)?
        }
        if what == Saved::Addresses && self.out.json {
            // One object holds them all, as no device does.
            let list = std::mem::take(&mut self.out.rows);
            let one = Json::Object(vec![("addr_info", Json::Array(list))]);
            self.out.rows.push(one)
        }
        self.out.close(self.w)?;
        if whole {
            Ok(())
        } else {
            Err(monitor::cut_short(2))
        }
    }
    /// Give the kernel each message of a file again. One that it refuses is
    /// reported, and the rest still go.
    pub fn restore(&mut self, what: Saved, mut words: Words) -> Result<()> {
        // It would be taken for a filter, which a file has none of.
        if let Some(word) = words.next() {
            let text = b"\" is garbage: restore takes the whole file.";
            return Err(say(&[b"Error: \"", word, text], 255));
        }
        let (mut list, whole) = self.saved(what)?;
        if !self.net.netlink() {
            return Err(unsupported());
        }
        if what == Saved::Routes {
            // A gateway must be within reach before a route goes through it.
            let mut far = vec![];
            for m in &list {
                far.push(route::leads_on(m)?)
            }
            let mut order: Vec<_> = far.into_iter().zip(list).collect();
            order.sort_by_key(|o| o.0);
            list = order.into_iter().map(|o| o.1).collect()
        }
        let mut missing = false;
        for m in &list {
            let request = match what {
                Saved::Routes => route::again(m, m.kind, CREATE)?,
                _ => Request::new(m.kind, CREATE, &m.body),
            };
            let Some(e) = self.net.ask(Netlink::Route, request)?.error else {
                continue;
            };
            // What is there already is not missing.
            missing |= e.errno != EXISTS;
            let e = e.refusal();
            if let Some(r) = e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
                io::stderr().lock().write_all(&r.text)?
            }
        }
        match (whole, missing) {
            (false, _) => Err(monitor::cut_short(1)),
            (_, true) if what == Saved::Addresses => Err(refuse("", 255)),
            (_, true) => Err(refuse("", 2)),
            _ => Ok(()),
        }
    }
}
