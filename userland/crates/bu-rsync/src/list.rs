//! The list of files: an entry, with what it leaves out because the one before had it too.
use crate::plan::{can, Agreed};
use crate::attrs::{self, Attrs, Shared};
use std::cmp::Ordering;
use crate::wire::{number, Result, Source, Writer};

/// The longest name that has a sense here, and the longest part of one: a name of 255 letters can have three
/// bytes for each. The system may take less, which is an error of that one file.
pub const LONGEST_NAME: usize = 0x7fff;
pub const LONGEST_PART: usize = 1023;
/// The longest target of a link, and the longest name of a user or group.
pub const LONGEST_TARGET: usize = 0xffff;
pub const LONGEST_ID: usize = 255;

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
    /// Further links to the same file share it.
    pub target: Shared<u8>,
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

/// What an entry can leave out because the one before had it.
#[derive(Clone, Default)]
pub struct Lists {
    last: Entry,
    /// The device number that protocol 27 compares with. It is 0 behind a file, a folder, and a link.
    packed: u32,
    sets: attrs::Tables,
    /// Nothing was written yet. The first entry has its user and group even if they are 0.
    first: bool,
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
    also(p >= 28 && o.atimes, flag::SAME_ATIME);
    let rest = flags & !known;
    (rest != 0).then_some(rest)
}

impl Lists {
    pub fn new() -> Self {
        Self { first: true, ..Self::default() }
    }
    /// The same, with at most MOST bytes for the attributes. 0 stands for no limit.
    pub fn limited(most: u64) -> Self {
        let mut new = Self::new();
        new.sets.most = most;
        new
    }
    /// The memory that the attributes take.
    pub fn size(&self) -> u64 {
        self.sets.size
    }
    /// Read the flags of an entry, and tell whether the list goes on.
    fn flags(&self, r: &mut impl Source, a: &Agreed) -> Result<Option<u32>> {
        if a.has(can::NAMES) {
            let flags = r.varint()?.cast_unsigned();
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
    /// Read the next entry of a list that begins at index START into E, whose memory is used again. LEADER
    /// gives an entry that came before in this list, by its number there. At the end of the list, give the
    /// error number that protocol 30 and up put there, or 0.
    pub fn read(
        &mut self, r: &mut impl Source, a: &Agreed, start: i32, leader: impl FnOnce(usize) -> Option<Entry>,
        e: &mut Entry,
    ) -> Result<Option<i32>> {
        let (o, p) = (&a.options, a.protocol);
        let Some(flags) = self.flags(r, a)? else {
            return Ok(Some(if a.has(can::NAMES) { r.varint()? } else { 0 }));
        };
        if (p >= 31 || a.has(can::SAFE_LIST)) && !a.has(can::NAMES) && flags == flag::LONG | flag::FIRST_LINK {
            return Ok(Some(r.varint()?));
        }
        let mut name = std::mem::take(&mut e.name);
        name.clear();
        *e = Entry { flags, name, ..Entry::default() };
        let shared = if flags & flag::SAME_NAME != 0 { usize::from(r.byte()?) } else { 0 };
        let more = match (flags & flag::LONG_NAME != 0, p >= 30) {
            (false, _) => usize::from(r.byte()?),
            (true, false) => r.count()?,
            (true, true) => r.var_count()?,
        };
        if shared > self.last.name.len() {
            return r.fault("more of the last name than it has");
        }
        r.at_most(shared.saturating_add(more), LONGEST_NAME, "bytes in a name")?;
        e.name.extend_from_slice(&self.last.name[..shared]);
        e.name.extend_from_slice(r.take(more)?);
        if e.name.is_empty() {
            return r.fault("an empty name");
        }
        if e.name[shared..].contains(&0) {
            return r.fault("a name with a zero byte");
        }
        if e.name.len() > LONGEST_PART && e.name.split(|b| *b == b'/').any(|part| part.len() > LONGEST_PART) {
            return r.fault("a name with a part that is too long");
        }
        if p >= 30 && flags & flag::LINKED != 0 && flags & flag::FIRST_LINK == 0 {
            let first = r.varint()?;
            if first < 0 {
                return r.fault(format!("a link to entry {first}"));
            }
            e.link = Some((0, i64::from(first)));
            // The first one is in this list: it has said the rest.
            if first >= start {
                let place = usize::try_from(i64::from(first) - i64::from(start));
                let Some(leader) = place.ok().and_then(leader) else {
                    return r.fault(format!("a link to entry {first}, which is not there yet"));
                };
                let name = std::mem::take(&mut e.name);
                let link = e.link;
                *e = Entry { flags, name, link, user: None, group: None, ..leader };
                self.attrs(r, a, e)?;
                self.keep(e);
                return Ok(None);
            }
        }
        e.size = if p >= 30 { r.var(3)? } else { r.long()? };
        if e.size < 0 {
            return r.fault(format!("a file of {} bytes", e.size));
        }
        e.time = match (flags & flag::SAME_TIME != 0, p >= 30) {
            (true, _) => self.last.time,
            (false, true) => r.var(4)?,
            // The old form has no sign: a time before 1970 comes out in the next century.
            (false, false) => i64::from(r.int()?.cast_unsigned()),
        };
        if p >= 31 && flags & flag::NANOS != 0 {
            e.nanos = r.varint()?;
            if !(0..1_000_000_000).contains(&e.nanos) {
                return r.fault(format!("{} nanoseconds", e.nanos));
            }
        }
        e.mode = if flags & flag::SAME_MODE != 0 { self.last.mode } else { r.int()?.cast_unsigned() };
        let is_known = matches!(e.kind(), FILE | FOLDER | LINK | CHAR | BLOCK | PIPE | SOCKET);
        if e.mode & !(KIND | 0o7777) != 0 || !is_known && !(e.mode == 0 && o.missing) {
            return r.fault(format!("the mode {:o}", e.mode));
        }
        e.atime = self.last.atime;
        if o.atimes && !e.is_folder() && flags & flag::SAME_ATIME == 0 {
            e.atime = r.var(4)?;
        }
        (e.uid, e.gid) = (self.last.uid, self.last.gid);
        if o.owner && flags & flag::SAME_UID == 0 {
            e.uid = if p >= 30 { r.varint()? } else { r.int()? }.cast_unsigned();
            if p >= 30 && flags & flag::USER_NAME != 0 {
                let n = usize::from(r.byte()?);
                e.user = Some(r.take(n)?.to_vec());
            }
        }
        if o.group && flags & flag::SAME_GID == 0 {
            e.gid = if p >= 30 { r.varint()? } else { r.int()? }.cast_unsigned();
            if p >= 30 && flags & flag::GROUP_NAME != 0 {
                let n = usize::from(r.byte()?);
                e.group = Some(r.take(n)?.to_vec());
            }
        }
        let numbered = o.devices && e.is_device() || o.specials && e.is_special() && p < 31;
        if let Some(bit) = unexplained(flags, a, e, numbered) {
            return r.fault(format!("the flag {bit:04x} on an entry of mode {:o}", e.mode));
        }
        e.device = self.last.device;
        if o.devices && e.is_device() || o.specials && e.is_special() && p < 31 {
            if p < 28 {
                if flags & flag::LONG == 0 {
                    self.packed = r.int()?.cast_unsigned();
                }
                e.device = if e.is_device() { unpacked(self.packed) } else { self.last.device };
            } else {
                let major = match (flags & flag::SAME_MAJOR != 0, p >= 30) {
                    (true, _) => self.last.device.0,
                    (false, true) => r.varint()?.cast_unsigned(),
                    (false, false) => r.int()?.cast_unsigned(),
                };
                let minor = match (p >= 30, flags & flag::GROUP_NAME != 0) {
                    (true, _) => r.varint()?.cast_unsigned(),
                    (false, true) => u32::from(r.byte()?),
                    (false, false) => r.int()?.cast_unsigned(),
                };
                e.device = (major, minor);
            }
        } else if !e.is_special() {
            self.packed = 0;
        }
        if o.links && e.kind() == LINK {
            let n = if p >= 30 { r.var_count()? } else { r.count()? };
            r.at_most(n, LONGEST_TARGET, "bytes in the target of a link")?;
            e.target = r.take(n)?.into();
            if e.target.contains(&0) {
                return r.fault("a NUL in the target of a link");
            }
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
        self.attrs(r, a, e)?;
        self.keep(e);
        Ok(None)
    }
    fn attrs(&mut self, r: &mut impl Source, a: &Agreed, e: &mut Entry) -> Result<()> {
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
        let last = &mut self.last;
        last.name.clear();
        last.name.extend_from_slice(&e.name);
        (last.time, last.mode, last.uid, last.gid) = (e.time, e.mode, e.uid, e.gid);
        // A further link to a file says nothing of a device.
        if e.is_device() {
            last.device = e.device;
        }
        last.link = e.link.or(last.link);
        if !e.is_folder() {
            last.atime = e.atime;
        }
    }

    /// Write ENTRY of a list that begins at index START, leaving out what the one before had. Of its flags
    /// those count that say something of their own: TOP, SAME_MAJOR of a folder, LINKED, and FIRST_LINK. The
    /// names of its user and group are written if they are there, which is once for each in lists that come in parts.
    pub fn write(&mut self, w: &mut Writer, a: &Agreed, start: i32, entry: &Entry) {
        let (o, p) = (&a.options, a.protocol);
        let last = &self.last;
        let own = flag::TOP | flag::LINKED | flag::FIRST_LINK | if entry.is_folder() && p >= 30 { flag::SAME_MAJOR } else { 0 };
        let mut flags = entry.flags & if p < 28 { flag::TOP } else { own };
        // Older protocols have no flag for a folder that is only on the way to another one, and do not count it as named.
        if p < 30 && entry.is_folder() && entry.flags & flag::SAME_MAJOR != 0 {
            flags &= !flag::TOP;
        }
        let mut same = |yes: bool, bit: u32| {
            if yes {
                flags |= bit;
            }
        };
        let shared = std::iter::zip(&last.name, &entry.name).take(255).take_while(|(a, b)| a == b).count();
        let rest = &entry.name[shared..];
        // A name that is too long for its place is left out, as that of a user without a name is.
        let known = |name: &Option<Vec<u8>>| name.as_ref().is_some_and(|name| name.len() <= LONGEST_ID);
        same(entry.mode == last.mode, flag::SAME_MODE);
        same(entry.time == last.time, flag::SAME_TIME);
        same(!o.owner || entry.uid == last.uid && !self.first, flag::SAME_UID);
        same(!o.group || entry.gid == last.gid && !self.first, flag::SAME_GID);
        same(shared > 0, flag::SAME_NAME);
        same(rest.len() > 255, flag::LONG_NAME);
        same(p >= 31 && entry.nanos != 0, flag::NANOS);
        same(o.atimes && !entry.is_folder() && entry.atime == last.atime, flag::SAME_ATIME);
        if p >= 30 {
            same(o.owner && (entry.uid != last.uid || self.first) && known(&entry.user), flag::USER_NAME);
            same(o.group && (entry.gid != last.gid || self.first) && known(&entry.group), flag::GROUP_NAME);
        } else if p >= 28 {
            same(entry.link.is_some(), flag::LINKED);
            same(entry.link.is_some_and(|link| last.link.is_some_and(|last| last.0 == link.0)), flag::USER_NAME);
        }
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
            w.varint(number(flags & !flag::LONG | if flags == flag::LONG { flag::LONG } else { 0 }));
        } else {
            let [low, high, ..] = flags.to_le_bytes();
            w.byte(low);
            if p >= 28 && flags & flag::LONG != 0 {
                w.byte(high);
            }
        }
        if let Ok(shared @ 1..) = u8::try_from(shared) {
            w.byte(shared);
        }
        match (u8::try_from(rest.len()), p >= 30) {
            (Ok(size), _) => w.byte(size),
            (Err(_), true) => w.varint(number(rest.len())),
            (Err(_), false) => w.int(number(rest.len())),
        }
        w.bytes(rest);
        if p >= 30 && flags & flag::LINKED != 0 && flags & flag::FIRST_LINK == 0 {
            let first = entry.link.map_or(0, |link| number(link.1));
            w.varint(first);
            if first >= start {
                self.write_attrs(w, a, entry);
                return self.keep(entry);
            }
        }
        if p >= 30 {
            w.var(entry.size, 3);
        } else {
            w.long(entry.size);
        }
        match (flags & flag::SAME_TIME != 0, p >= 30) {
            (true, _) => {}
            (false, true) => w.var(entry.time, 4),
            // The old form has the low 32 bits of a time.
            (false, false) => w.int(i32::try_from(entry.time).unwrap_or_else(|_| {
                u32::try_from(entry.time & 0xffff_ffff).unwrap_or_default().cast_signed()
            })),
        }
        if flags & flag::NANOS != 0 {
            w.varint(entry.nanos);
        }
        if flags & flag::SAME_MODE == 0 {
            w.int(entry.mode.cast_signed());
        }
        if o.atimes && !entry.is_folder() && flags & flag::SAME_ATIME == 0 {
            w.var(entry.atime, 4);
        }
        for (wanted, bit, id, name) in [
            (o.owner, flag::SAME_UID, entry.uid, &entry.user),
            (o.group, flag::SAME_GID, entry.gid, &entry.group),
        ] {
            if wanted && flags & bit == 0 {
                if p >= 30 {
                    w.varint(id.cast_signed());
                    if let Some(name) = name.as_ref().filter(|_| known(name)) {
                        w.short_string(name);
                    }
                } else {
                    w.int(id.cast_signed());
                }
            }
        }
        if numbered && p < 28 {
            if flags & flag::LONG == 0 {
                self.packed = packed(device.0, device.1);
                w.int(self.packed.cast_signed());
            }
        } else if numbered {
            match (flags & flag::SAME_MAJOR != 0, p >= 30) {
                (true, _) => {}
                (false, true) => w.varint(device.0.cast_signed()),
                (false, false) => w.int(device.0.cast_signed()),
            }
            match (p >= 30, u8::try_from(device.1)) {
                (true, _) => w.varint(device.1.cast_signed()),
                (false, Ok(minor)) => w.byte(minor),
                (false, Err(_)) => w.int(device.1.cast_signed()),
            }
        } else if !entry.is_special() {
            self.packed = 0;
        }
        if o.links && entry.kind() == LINK {
            if p >= 30 {
                w.varint(number(entry.target.len()));
            } else {
                w.int(number(entry.target.len()));
            }
            w.bytes(&entry.target);
        }
        if let Some((dev, inode)) = entry.link.filter(|_| p < 30) {
            if p < 28 || flags & flag::USER_NAME == 0 {
                w.long(dev);
            }
            w.long(inode);
        }
        if o.checksum && (entry.kind() == FILE || p < 28) {
            w.bytes(&entry.sum);
            w.0.resize(w.0.len() + a.list_sum.size() - entry.sum.len(), 0);
        }
        let device = if numbered { device } else { last.device };
        self.write_attrs(w, a, entry);
        self.keep(entry);
        self.last.device = device;
    }
    fn write_attrs(&mut self, w: &mut Writer, a: &Agreed, entry: &Entry) {
        self.first = false;
        if a.options.acls && entry.kind() != LINK {
            self.sets.write_acl(w, &entry.attrs, entry.is_folder());
        }
        if a.options.xattrs {
            self.sets.write_xattrs(w, &entry.attrs.xattrs);
        }
    }

    /// The end of a list, with an error number for protocol 30 and up. Gives whether the number has a place there.
    pub fn end(w: &mut Writer, a: &Agreed, error: i32) -> bool {
        if a.has(can::NAMES) {
            w.varint(0);
            w.varint(error);
        } else if error != 0 && (a.protocol >= 31 || a.has(can::SAFE_LIST)) {
            let [low, high, ..] = (flag::LONG | flag::FIRST_LINK).to_le_bytes();
            w.bytes(&[low, high]);
            w.varint(error);
        } else {
            w.byte(0);
            return error == 0;
        }
        true
    }
}

/// The place of a name in a list: both sides put a list in this order before its entries are counted. From
/// protocol 29 on "." is first, and a folder's files come ahead of the folders in it.
pub fn order(protocol: i32, a: (&[u8], bool), b: (&[u8], bool)) -> Ordering {
    if protocol < 29 {
        return a.0.cmp(b.0);
    }
    match (a.0 == b".", b.0 == b".") {
        (false, false) => {}
        (a, b) => return b.cmp(&a),
    }
    let shared = std::iter::zip(a.0, b.0).take_while(|(a, b)| a == b).count();
    // The parts of both paths where they first differ.
    let from = a.0[..shared].iter().rposition(|b| *b == b'/').map_or(0, |n| n + 1);
    let part = |(name, folder): (&[u8], bool)| {
        let end = name[shared..].iter().position(|b| *b == b'/').map(|n| shared + n);
        (end.is_some() || folder, end.unwrap_or(name.len()), end.is_some())
    };
    let (one, two) = (part(a), part(b));
    if one.0 != two.0 {
        return one.0.cmp(&two.0);
    }
    // A folder compares as if a slash ended its name.
    let bytes = |name: &[u8], end: usize, at: usize| name[from..end].get(at).copied();
    let end = |folder: bool| if folder { Some(b'/') } else { None };
    let at = shared - from;
    let (x, y) = (a.0, b.0);
    let mut i = at;
    loop {
        let one_byte = bytes(x, one.1, i).or(if i == one.1 - from { end(one.0) } else { None });
        let two_byte = bytes(y, two.1, i).or(if i == two.1 - from { end(two.0) } else { None });
        match one_byte.cmp(&two_byte) {
            Ordering::Equal if one_byte.is_some() => i += 1,
            // One path is the folder of the other: what holds comes first.
            Ordering::Equal => return one.2.cmp(&two.2),
            other => return other,
        }
    }
}
