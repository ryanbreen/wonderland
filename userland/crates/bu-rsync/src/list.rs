//! The list of files: an entry, with what it leaves out because the one before had it too.
use crate::plan::{can, Agreed};
use crate::wire::{Reader, Result, Writer};
use crate::attrs::{self, Attrs};

/// The bits of an entry's flags.
pub mod flag {
    /// A folder that was named, whose extra files --delete removes.
    pub const TOP: u32 = 0x0001;
    pub const SAME_MODE: u32 = 0x0002;
    /// Protocols 28 and up: the flags have a second byte. In 27: the same device number.
    pub const LONG: u32 = 0x0004;
    pub const SAME_UID: u32 = 0x0008;
    pub const SAME_GID: u32 = 0x0010;
    /// The name begins like the one before.
    pub const SAME_NAME: u32 = 0x0020;
    /// The rest of the name is longer than 255 bytes.
    pub const LONG_NAME: u32 = 0x0040;
    pub const SAME_TIME: u32 = 0x0080;
    /// A device: the same major number. A folder: what it holds is not in the list.
    pub const SAME_MAJOR: u32 = 0x0100;
    pub const LINKED: u32 = 0x0200;
    /// Protocols 28 and 29: the file system of a hard link is the same. From 30 on: the user's name follows.
    pub const USER_NAME: u32 = 0x0400;
    /// Protocols 28 and 29: the minor number has one byte. From 30 on: the group's name follows.
    pub const GROUP_NAME: u32 = 0x0800;
    /// The first of several hard links. In place of any entry: an error follows.
    pub const FIRST_LINK: u32 = 0x1000;
    pub const NANOS: u32 = 0x2000;
    pub const SAME_ATIME: u32 = 0x4000;
}

pub const KIND: u32 = 0o170000;
pub const FOLDER: u32 = 0o040000;
pub const FILE: u32 = 0o100000;
pub const LINK: u32 = 0o120000;
pub const CHAR: u32 = 0o020000;
pub const BLOCK: u32 = 0o060000;
pub const PIPE: u32 = 0o010000;
pub const SOCKET: u32 = 0o140000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub flags: u32,
    pub name: Vec<u8>,
    pub size: i64,
    pub time: i64,
    pub nanos: i32,
    pub mode: u32,
    pub atime: i64,
    pub uid: u32,
    pub gid: u32,
    pub user: Option<Vec<u8>>,
    pub group: Option<Vec<u8>>,
    pub device: (u32, u32),
    pub target: Vec<u8>,
    /// Protocols 27 to 29: the file system and the inode of a hard link. From 30 on: (0, the index of the first).
    pub link: Option<(i64, i64)>,
    pub sum: Vec<u8>,
    pub attrs: Attrs,
}
impl Entry {
    pub fn kind(&self) -> u32 {
        self.mode & KIND
    }
    pub fn is_folder(&self) -> bool {
        self.kind() == FOLDER
    }
    fn is_device(&self) -> bool {
        matches!(self.kind(), CHAR | BLOCK)
    }
    fn is_special(&self) -> bool {
        matches!(self.kind(), PIPE | SOCKET)
    }
}

pub enum Next {
    Entry(Box<Entry>),
    /// The list ends, with the error number that protocol 30 and up put there.
    End(i32),
}

/// What an entry can leave out because the one before had it.
#[derive(Clone, Default)]
pub struct Lists {
    last: Entry,
    /// The device number that protocol 27 compares with.
    packed: u32,
    sets: attrs::Tables,
}

fn packed(major: u32, minor: u32) -> u32 {
    minor & 0xff | major << 8 | (minor & !0xff) << 12
}
fn unpacked(n: u32) -> (u32, u32) {
    (n >> 8 & 0xfff, n & 0xff | n >> 12 & !0xff)
}

/// A bit of FLAGS that means nothing that we know for this entry.
fn unexplained(flags: u32, a: &Agreed, e: &Entry, numbered: bool) -> Option<u32> {
    let (o, p) = (&a.options, a.protocol);
    let linked = flags & flag::LINKED != 0;
    let mut known = 0xff;
    let mut also = |yes: bool, bit: u32| known |= if yes { bit } else { 0 };
    also(p >= 28 && (numbered || p >= 30 && e.is_folder()), flag::SAME_MAJOR);
    also(p >= 28 && o.hard_links, flag::LINKED);
    also(if p >= 30 { o.owner } else { linked }, flag::USER_NAME);
    also(if p >= 30 { o.group } else { p >= 28 && numbered }, flag::GROUP_NAME);
    also(p >= 30 && linked, flag::FIRST_LINK);
    also(p >= 31, flag::NANOS);
    also(p >= 30 && o.atimes, flag::SAME_ATIME);
    let rest = flags & !known;
    (rest != 0).then_some(rest)
}

impl Lists {
    pub fn new() -> Self {
        Self::default()
    }
    /// Read the flags of an entry, and tell whether the list goes on.
    fn flags(&self, r: &mut Reader<'_>, a: &Agreed) -> Result<Option<u32>> {
        if a.has(can::NAMES) {
            let flags = r.varint()? as u32;
            return Ok((flags != 0).then_some(flags));
        }
        let first = u32::from(r.byte()?);
        if first == 0 {
            return Ok(None);
        }
        Ok(Some(match a.protocol >= 28 && first & flag::LONG != 0 {
            true => first | u32::from(r.byte()?) << 8,
            false => first,
        }))
    }
    /// The next entry of a list that begins at index START and has the entries SO_FAR.
    pub fn read(&mut self, r: &mut Reader<'_>, a: &Agreed, start: i32, so_far: &[Entry]) -> Result<Next> {
        let (o, p) = (&a.options, a.protocol);
        let Some(flags) = self.flags(r, a)? else {
            let error = if a.has(can::NAMES) { r.varint()? } else { 0 };
            return Ok(Next::End(error));
        };
        if (p >= 31 || a.has(can::SAFE_LIST)) && !a.has(can::NAMES) && flags == flag::LONG | flag::FIRST_LINK {
            return Ok(Next::End(r.varint()?));
        }
        let mut e = Entry { flags, ..Entry::default() };
        let shared = if flags & flag::SAME_NAME != 0 { usize::from(r.byte()?) } else { 0 };
        let more = match (flags & flag::LONG_NAME != 0, p >= 30) {
            (false, _) => usize::from(r.byte()?),
            (true, false) => r.count()?,
            (true, true) => r.var_count()?,
        };
        if shared > self.last.name.len() {
            return r.fault("more of the last name than it has");
        }
        e.name.extend_from_slice(&self.last.name[..shared]);
        e.name.extend_from_slice(r.take(more)?);
        if e.name.is_empty() {
            return r.fault("an empty name");
        }
        if p >= 30 && flags & flag::LINKED != 0 && flags & flag::FIRST_LINK == 0 {
            let first = r.varint()?;
            e.link = Some((0, i64::from(first)));
            // The first one is in this list: it has said the rest.
            if first >= start {
                let Some(leader) = so_far.get((first - start) as usize) else {
                    return r.fault(format!("a link to entry {first}, which is not there yet"));
                };
                let name = std::mem::take(&mut e.name);
                let link = e.link;
                e = Entry { flags, name, link, user: None, group: None, ..leader.clone() };
                self.attrs(r, a, &mut e)?;
                self.keep(&e);
                return Ok(Next::Entry(Box::new(e)));
            }
        }
        e.size = if p >= 30 { r.var(3)? } else { r.long()? };
        e.time = match (flags & flag::SAME_TIME != 0, p >= 30) {
            (true, _) => self.last.time,
            (false, true) => r.var(4)?,
            (false, false) => i64::from(r.int()?),
        };
        if p >= 31 && flags & flag::NANOS != 0 {
            e.nanos = r.varint()?;
        }
        e.mode = if flags & flag::SAME_MODE != 0 { self.last.mode } else { r.int()? as u32 };
        e.atime = self.last.atime;
        if o.atimes && !e.is_folder() && flags & flag::SAME_ATIME == 0 {
            e.atime = r.var(4)?;
        }
        (e.uid, e.gid) = (self.last.uid, self.last.gid);
        if o.owner && flags & flag::SAME_UID == 0 {
            e.uid = if p >= 30 { r.varint()? } else { r.int()? } as u32;
            if p >= 30 && flags & flag::USER_NAME != 0 {
                let n = usize::from(r.byte()?);
                e.user = Some(r.take(n)?.to_vec());
            }
        }
        if o.group && flags & flag::SAME_GID == 0 {
            e.gid = if p >= 30 { r.varint()? } else { r.int()? } as u32;
            if p >= 30 && flags & flag::GROUP_NAME != 0 {
                let n = usize::from(r.byte()?);
                e.group = Some(r.take(n)?.to_vec());
            }
        }
        let numbered = o.devices && e.is_device() || o.specials && e.is_special() && p < 31;
        if let Some(bit) = unexplained(flags, a, &e, numbered) {
            return r.fault(format!("the flag {bit:04x} on an entry of mode {:o}", e.mode));
        }
        e.device = self.last.device;
        if o.devices && e.is_device() || o.specials && e.is_special() && p < 31 {
            if p < 28 {
                if flags & flag::LONG == 0 {
                    self.packed = r.int()? as u32;
                }
                e.device = if e.is_device() { unpacked(self.packed) } else { self.last.device };
            } else {
                let major = match (flags & flag::SAME_MAJOR != 0, p >= 30) {
                    (true, _) => self.last.device.0,
                    (false, true) => r.varint()? as u32,
                    (false, false) => r.int()? as u32,
                };
                let minor = match (p >= 30, flags & flag::GROUP_NAME != 0) {
                    (true, _) => r.varint()? as u32,
                    (false, true) => u32::from(r.byte()?),
                    (false, false) => r.int()? as u32,
                };
                e.device = (major, minor);
            }
        }
        if o.links && e.kind() == LINK {
            let n = if p >= 30 { r.var_count()? } else { r.count()? };
            e.target = r.take(n)?.to_vec();
        }
        if o.hard_links && p < 30 && if p < 28 { e.kind() == FILE } else { flags & flag::LINKED != 0 } {
            let dev = match p >= 28 && flags & flag::USER_NAME != 0 {
                true => self.last.link.map_or(0, |link| link.0),
                false => r.long()?,
            };
            e.link = Some((dev, r.long()?));
        }
        if o.checksum && (e.kind() == FILE || p < 28) {
            e.sum = r.take(a.list_sum.size())?.to_vec();
        }
        self.attrs(r, a, &mut e)?;
        self.keep(&e);
        Ok(Next::Entry(Box::new(e)))
    }
    fn attrs(&mut self, r: &mut Reader<'_>, a: &Agreed, e: &mut Entry) -> Result<()> {
        if a.options.acls && e.kind() != LINK {
            let folder = e.is_folder();
            self.sets.read_acl(r, &mut e.attrs, folder)?;
        }
        if a.options.xattrs {
            self.sets.read_xattrs(r, &mut e.attrs)?;
        }
        Ok(())
    }
    /// What the next entry is compared with.
    fn keep(&mut self, e: &Entry) {
        let link = e.link.or(self.last.link);
        self.last = Entry { link, target: Vec::new(), sum: Vec::new(), attrs: Attrs::default(), ..e.clone() };
    }

    /// Write ENTRY, leaving out what the one before had. Its flags are worked out here, but for TOP.
    pub fn write(&mut self, w: &mut Writer, a: &Agreed, entry: &Entry) {
        let (o, p) = (&a.options, a.protocol);
        let last = &self.last;
        let mut flags = entry.flags & flag::TOP;
        let mut same = |yes: bool, bit: u32| {
            if yes {
                flags |= bit;
            }
        };
        let shared = std::iter::zip(&last.name, &entry.name).take_while(|(a, b)| a == b).count().min(255);
        let rest = &entry.name[shared..];
        same(entry.mode == last.mode, flag::SAME_MODE);
        same(entry.time == last.time, flag::SAME_TIME);
        same(!o.owner || entry.uid == last.uid, flag::SAME_UID);
        same(!o.group || entry.gid == last.gid, flag::SAME_GID);
        same(shared > 0, flag::SAME_NAME);
        same(rest.len() > 255, flag::LONG_NAME);
        same(p >= 31 && entry.nanos != 0, flag::NANOS);
        let numbered = o.devices && entry.is_device() || o.specials && entry.is_special() && p < 31;
        let device = if entry.is_special() { (last.device.0, 0) } else { entry.device };
        if numbered && p < 28 {
            same(entry.is_special() || self.packed == packed(device.0, device.1), flag::LONG);
        } else if numbered {
            same(device.0 == last.device.0, flag::SAME_MAJOR);
            same(p < 30 && device.1 < 256, flag::GROUP_NAME);
        }
        if p >= 28 && flags & 0xff00 != 0 {
            flags |= flag::LONG;
        }
        if flags == 0 {
            // Zero ends the list. TOP says nothing of what is not a folder.
            flags = if a.has(can::NAMES) || entry.is_folder() { flag::LONG } else { flag::TOP };
        }
        if a.has(can::NAMES) {
            w.varint((flags & !flag::LONG | if flags == flag::LONG { flag::LONG } else { 0 }) as i32);
        } else {
            w.byte(flags as u8);
            if p >= 28 && flags & flag::LONG != 0 {
                w.byte((flags >> 8) as u8);
            }
        }
        if shared > 0 {
            w.byte(shared as u8);
        }
        match (rest.len() > 255, p >= 30) {
            (false, _) => w.byte(rest.len() as u8),
            (true, true) => w.varint(rest.len() as i32),
            (true, false) => w.int(rest.len() as i32),
        }
        w.bytes(rest);
        if p >= 30 {
            w.var(entry.size, 3);
        } else {
            w.long(entry.size);
        }
        match (flags & flag::SAME_TIME != 0, p >= 30) {
            (true, _) => {}
            (false, true) => w.var(entry.time, 4),
            (false, false) => w.int(entry.time as i32),
        }
        if flags & flag::NANOS != 0 {
            w.varint(entry.nanos);
        }
        if flags & flag::SAME_MODE == 0 {
            w.int(entry.mode as i32);
        }
        for (wanted, bit, id) in [(o.owner, flag::SAME_UID, entry.uid), (o.group, flag::SAME_GID, entry.gid)] {
            if wanted && flags & bit == 0 {
                if p >= 30 {
                    w.varint(id as i32);
                } else {
                    w.int(id as i32);
                }
            }
        }
        if numbered && p < 28 {
            if flags & flag::LONG == 0 {
                self.packed = packed(device.0, device.1);
                w.int(self.packed as i32);
            }
        } else if numbered {
            match (flags & flag::SAME_MAJOR != 0, p >= 30) {
                (true, _) => {}
                (false, true) => w.varint(device.0 as i32),
                (false, false) => w.int(device.0 as i32),
            }
            match (p >= 30, device.1 < 256) {
                (true, _) => w.varint(device.1 as i32),
                (false, true) => w.byte(device.1 as u8),
                (false, false) => w.int(device.1 as i32),
            }
        }
        if o.links && entry.kind() == LINK {
            if p >= 30 {
                w.varint(entry.target.len() as i32);
            } else {
                w.int(entry.target.len() as i32);
            }
            w.bytes(&entry.target);
        }
        if o.checksum && (entry.kind() == FILE || p < 28) {
            let mut sum = entry.sum.clone();
            sum.resize(a.list_sum.size(), 0);
            w.bytes(&sum);
        }
        let device = if numbered { device } else { last.device };
        self.last = Entry { device, ..entry.clone() };
    }

    /// The end of a list, with an error number for protocol 30 and up.
    pub fn end(w: &mut Writer, a: &Agreed, error: i32) {
        w.byte(0);
        if a.has(can::NAMES) {
            w.varint(error);
        }
    }
}
