//! A list of files as it is kept: a small record for each, and their names one behind the other.
use crate::debug::{self, tell};
use crate::{attrs::Look, say::{Say, Shown}};
use bu_rsync::{
    attrs::{Attrs, Shared},
    list::{self, Entry},
    wire::number,
};
use std::{cmp::Ordering, sync::Arc};

/// Marks of a file.
pub mod mark {
    /// It was named, or is ahead of what was named: --delete looks into it.
    pub const TOP: u16 = 1;
    /// What is in this folder is not in the lists.
    pub const EMPTY: u16 = 2;
    /// The same name came before. This one only takes its place in the count.
    pub const DOUBLE: u16 = 4;
    pub const SUM: u16 = 8;
    /// The first of several hard links.
    pub const FIRST: u16 = 32;
    /// Its data was sent once.
    pub const SENT: u16 = 64;
    /// The receiver takes no notice of it.
    pub const LEFT: u16 = 128;
    /// With -R a path that begins at the root is sent with its slash. It counts for the order only.
    pub const ROOTED: u16 = 256;
    /// It is an empty folder, and --prune-empty-dirs takes it out. It is marked as a double, too.
    pub const PRUNED: u16 = 512;
}
const NONE: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub struct File {
    pub size: i64,
    pub time: i64,
    pub nanos: u32,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// Where the last part of the name begins, and its length.
    at: u32,
    length: u16,
    /// At the sender: which source it is from.
    pub root: u16,
    /// The number of the folder's name in `dirs`.
    dir: u32,
    extra: u32,
    pub marks: u16,
}
impl File {
    pub fn kind(&self) -> u32 {
        self.mode & list::KIND
    }
    pub fn is_folder(&self) -> bool {
        self.kind() == list::FOLDER
    }
    pub fn is_file(&self) -> bool {
        self.kind() == list::FILE
    }
    pub fn is_link(&self) -> bool {
        self.kind() == list::LINK
    }
    pub fn is_device(&self) -> bool {
        matches!(self.kind(), list::CHAR | list::BLOCK)
    }
    pub fn has(&self, mark: u16) -> bool {
        self.marks & mark != 0
    }
}
/// What only some files have.
#[derive(Clone, Debug, Default)]
pub struct Extra {
    pub device: (u32, u32),
    pub target: Shared<u8>,
    /// What the names of one file have in common.
    pub link: Option<(i64, i64)>,
    pub attrs: Attrs,
    pub atime: i64,
    /// What the source was as the list was made, for --remove-source-files.
    pub source: Option<Box<Look>>,
}

#[derive(Default)]
pub struct Files {
    names: Vec<u8>,
    dirs: Vec<(u32, u16)>,
    pub items: Vec<File>,
    extras: Vec<Extra>,
    /// The index of the first entry, and the number of the folder that the list is of.
    pub start: i32,
    pub folder: usize,
    /// How many entries came in the lists ahead of it.
    pub ahead: usize,
    /// The folder itself, which the index ahead of the first one stands for.
    pub own: Option<(Vec<u8>, File)>,
    pub own_extra: Option<Extra>,
    /// How many folders came in the lists ahead of it.
    pub folders: usize,
    sum: usize,
    /// The bytes of all targets.
    targets: usize,
    /// The entries by folder and name.
    order: std::sync::OnceLock<Vec<u32>>,
    /// With --iconv the index of an entry is its place as it was sent: the numbers of the entries in their
    /// order, and their places in it by number. Both are empty if the two are the same.
    sent: Vec<u32>,
    places: Vec<u32>,
}
impl Files {
    pub fn new(start: i32, folder: usize, sum: usize) -> Self {
        Self { start, folder, sum, ..Self::default() }
    }
    /// The memory that the list takes, without the attributes.
    pub fn size(&self) -> u64 {
        let records = self.items.len() * (size_of::<File>() + 4) + self.extras.len() * size_of::<Extra>() + self.dirs.len() * 8;
        (size_of::<Self>() + self.names.len() + self.targets + records) as u64
    }
    pub fn end(&self) -> i32 {
        self.start + number(self.items.len())
    }
    /// The index of the entry at the place AT.
    pub fn index(&self, at: usize) -> i32 {
        self.start + self.sent.get(at).map_or_else(|| number(at), |n| number(*n))
    }
    /// The place of the entry with INDEX.
    pub fn place(&self, index: i32) -> Option<usize> {
        let n = usize::try_from(i64::from(index) - i64::from(self.start)).ok().filter(|n| *n < self.items.len())?;
        Some(self.places.get(n).map_or(n, |at| *at as usize))
    }
    /// The numbers that the folders of the list have, by their places. The first one has the number FIRST.
    pub fn numbers(&self, first: usize) -> Vec<(usize, usize)> {
        let folders = (0..self.items.len()).map(|n| self.places.get(n).map_or(n, |at| *at as usize));
        let folders = folders.filter(|at| self.items[*at].is_folder());
        let mut numbers: Vec<_> = folders.enumerate().map(|(n, at)| (at, first + n)).collect();
        if !self.places.is_empty() {
            numbers.sort_unstable();
        }
        numbers
    }
    /// Add what ENTRY says, and give its record. `None`: there are more files than can be counted.
    pub fn add(&mut self, e: &Entry) -> Option<&mut File> {
        // The list behind this one begins two further on.
        self.start.checked_add(i32::try_from(self.items.len()).ok()?)?.checked_add(2)?;
        let place = |n: usize| u32::try_from(n).ok().filter(|n| *n != NONE);
        place(self.names.len() + 2 * e.name.len() + e.sum.len())?;
        let rooted = e.name.starts_with(b"/");
        let name = &e.name[usize::from(rooted)..];
        let (dir, base) = match name.iter().rposition(|b| *b == b'/') {
            Some(at) => (&name[..at], &name[at + 1..]),
            None => (&b""[..], name),
        };
        if self.dirs.is_empty() || self.folder_name(self.dirs.len() - 1) != dir {
            self.dirs.push((place(self.names.len())?, u16::try_from(dir.len()).ok()?));
            self.names.extend_from_slice(dir);
        }
        let mut marks = if rooted { mark::ROOTED } else { 0 };
        for (yes, mark) in [
            (e.is_folder() && e.flags & list::flag::TOP != 0, mark::TOP),
            (e.is_folder() && e.flags & list::flag::SAME_MAJOR != 0, mark::EMPTY),
            (!e.sum.is_empty(), mark::SUM),
            (e.flags & list::flag::FIRST_LINK != 0, mark::FIRST),
        ] {
            marks |= if yes { mark } else { 0 };
        }
        self.names.extend_from_slice(&e.sum);
        let at = place(self.names.len())?;
        self.names.extend_from_slice(base);
        let special = !matches!(e.kind(), list::FILE | list::FOLDER);
        let mut extra = NONE;
        if special || e.link.is_some() || e.atime != 0 || e.attrs != Attrs::default() {
            extra = place(self.extras.len())?;
            self.targets += e.target.len();
            self.extras.push(Extra {
                device: e.device,
                target: e.target.clone(),
                link: e.link,
                attrs: e.attrs.clone(),
                atime: e.atime,
                source: None,
            });
        }
        self.items.push(File {
            size: e.size,
            time: e.time,
            nanos: e.nanos.unsigned_abs(),
            mode: e.mode,
            uid: e.uid,
            gid: e.gid,
            at,
            length: u16::try_from(base.len()).ok()?,
            root: 0,
            dir: place(self.dirs.len() - 1)?,
            extra,
            marks,
        });
        self.items.last_mut()
    }
    /// Keep what the source of the last file is.
    pub fn stamp(&mut self, look: Look) {
        let Some(file) = self.items.last_mut() else { return };
        if file.extra == NONE {
            let Some(n) = u32::try_from(self.extras.len()).ok().filter(|n| *n != NONE) else { return };
            file.extra = n;
            self.extras.push(Extra::default());
        }
        self.extras[file.extra as usize].source = Some(Box::new(look));
    }
    fn folder_name(&self, dir: usize) -> &[u8] {
        let (at, length) = self.dirs[dir];
        &self.names[at as usize..][..usize::from(length)]
    }
    /// The folder that a file is in. It has no name at the root.
    pub fn dir(&self, file: &File) -> &[u8] {
        self.folder_name(file.dir as usize)
    }
    pub fn base(&self, file: &File) -> &[u8] {
        &self.names[file.at as usize..][..usize::from(file.length)]
    }
    /// The path in the transfer, in place of what NAME has.
    pub fn name_into(&self, file: &File, name: &mut Vec<u8>) {
        name.clear();
        let dir = self.dir(file);
        if !dir.is_empty() {
            name.extend_from_slice(dir);
            name.push(b'/');
        }
        name.extend_from_slice(self.base(file));
    }
    pub fn name(&self, file: &File) -> Vec<u8> {
        let mut name = Vec::new();
        self.name_into(file, &mut name);
        name
    }
    pub fn extra(&self, file: &File) -> Option<&Extra> {
        self.extras.get(file.extra as usize)
    }
    /// The sum of --checksum.
    pub fn sum(&self, file: &File) -> Option<&[u8]> {
        file.has(mark::SUM).then(|| &self.names[file.at as usize - self.sum..][..self.sum])
    }
    /// What was sent of entry N, for a hard link to it.
    pub fn entry(&self, n: usize) -> Option<Entry> {
        let file = self.items.get(n)?;
        let extra = self.extra(file).cloned().unwrap_or_default();
        Some(Entry {
            flags: 0,
            name: self.name(file),
            size: file.size,
            time: file.time,
            nanos: file.nanos.cast_signed(),
            mode: file.mode,
            atime: extra.atime,
            uid: file.uid,
            gid: file.gid,
            user: None,
            group: None,
            device: extra.device,
            target: extra.target,
            link: extra.link,
            sum: self.sum(file).unwrap_or_default().to_vec(),
            attrs: extra.attrs,
        })
    }
    fn compare(&self, protocol: i32, a: &File, b: &File) -> Ordering {
        let (above, below) = (a.has(mark::ROOTED), b.has(mark::ROOTED));
        if above == below && protocol >= 29 {
            let is_top = |file: &File| file.length == 1 && self.base(file) == b"." && self.dir(file).is_empty();
            let tops = (is_top(a), is_top(b));
            if tops.0 || tops.1 {
                return tops.1.cmp(&tops.0);
            }
            // The first parts of the two paths that differ, whether these are folders, and whether more follows.
            let (one, two) = if a.dir == b.dir {
                ((self.base(a), a.is_folder(), false), (self.base(b), b.is_folder(), false))
            } else {
                parted((self.dir(a), self.base(a), a.is_folder()), (self.dir(b), self.base(b), b.is_folder()))
            };
            return one.1.cmp(&two.1).then_with(|| {
                let shared = std::iter::zip(one.0, two.0).take_while(|(a, b)| a == b).count();
                // A folder compares as if a slash ended its name.
                let end = |folder: bool| if folder { Some(&b'/') } else { None };
                one.0.get(shared).or(end(one.1)).cmp(&two.0.get(shared).or(end(two.1))).then(one.2.cmp(&two.2))
            });
        }
        let (mut one, mut two) = (self.name(a), self.name(b));
        for (name, rooted) in [(&mut one, above), (&mut two, below)] {
            if rooted {
                name.insert(0, b'/');
            }
        }
        list::order(protocol, (&one, a.is_folder()), (&two, b.is_folder()))
    }
    /// Put the numbers of this computer in the place of the sender's.
    pub fn map_ids(&mut self, o: &crate::options::Options, parts: bool, users: &mut crate::ids::Map, groups: &mut crate::ids::Map) {
        let (mut user, mut group) = (None, None);
        for file in &mut self.items {
            if o.owner && user.is_none_or(|(from, _)| from != file.uid) {
                user = Some((file.uid, users.of(file.uid)));
            }
            if o.group && group.is_none_or(|(from, _)| from != file.gid) {
                group = Some((file.gid, groups.of(file.gid)));
            }
            (file.uid, file.gid) = (user.map_or(file.uid, |(_, to)| to), group.map_or(file.gid, |(_, to)| to));
        }
        // With --numeric-ids the original maps them only where the list is in one piece.
        if o.acls && !(o.numeric && parts) {
            for extra in &mut self.extras {
                for acl in [&mut extra.attrs.access, &mut extra.attrs.default].into_iter().flatten() {
                    *acl = Arc::new(crate::attrs::here(acl, users, groups));
                }
            }
        }
    }
    /// Say what is in the list as --debug wants it. FROM gives the column of where a file comes from.
    pub fn tell(&self, o: &crate::options::Options, say: &Say, role: &str, from: impl Fn(&File, &[u8]) -> String) {
        // Both sides of a local copy have the same list, and one of them says it.
        let told = role == "sender" || !o.local;
        for (at, file) in self.items.iter().enumerate().filter(|(_, file)| told && file.has(mark::DOUBLE)) {
            tell!(o, say, DUP 1, "removing duplicate name {} from file list ({})", Shown(&self.name(file)), self.index(at));
        }
        if !o.debug.has(debug::FLIST, 3) {
            return;
        }
        let count = self.items.len();
        say.line(format_args!("[{role}] flist start={}, used={count}, low=0, high={}", self.start, number(count) - 1));
        for (at, file) in self.items.iter().enumerate() {
            let name = self.name(file);
            let (end, mut flags) = if file.is_folder() { ("/", 4) } else { ("", 0) };
            flags -= if file.has(mark::EMPTY) { flags } else { 0 };
            flags += u8::from(file.has(mark::TOP));
            say.line(format_args!(
                "[{role}] i={} {} {}{end} mode=0{:o} len={} uid={} gid={} flags={flags}",
                self.index(at), from(file, &name), Shown(&name), file.mode, say.number(file.size), file.uid, file.gid
            ));
        }
    }
    /// Whether the list has NAME.
    pub fn has_name(&self, name: &[u8]) -> bool {
        self.of_name(name).next().is_some()
    }
    /// Whether a folder above NAME was named.
    pub fn is_below_named(&self, name: &[u8]) -> bool {
        let mut name = name;
        while !name.is_empty() && name != b"." {
            name = crate::tree::Tree::split(name).0;
            let above: &[u8] = if name.is_empty() { b"." } else { name };
            if self.of_name(above).any(|file| file.has(mark::TOP)) {
                return true;
            }
        }
        false
    }
    fn of_name<'a>(&'a self, name: &'a [u8]) -> impl Iterator<Item = &'a File> {
        let (dir, base) = crate::tree::Tree::split(name);
        let order = self.order.get_or_init(|| {
            let numbers = std::iter::zip(0.., &self.items);
            let mut order: Vec<u32> = numbers.filter(|(_, file)| !file.has(mark::PRUNED)).map(|(n, _)| n).collect();
            order.sort_unstable_by(|a, b| self.key(*a).cmp(&self.key(*b)));
            order
        });
        let at = order.partition_point(|n| self.key(*n) < (dir, base));
        order[at..].iter().take_while(move |n| self.key(**n) == (dir, base)).map(|n| &self.items[*n as usize])
    }
    fn key(&self, n: u32) -> (&[u8], &[u8]) {
        let file = &self.items[n as usize];
        (self.dir(file), self.base(file))
    }
    /// Take out the folders with nothing but folders in them. KEEP says which of them stay all the same.
    pub fn prune(&mut self, keep: impl Fn(&[u8]) -> bool) {
        let mut full = std::collections::HashSet::new();
        for file in &self.items {
            let name = if file.is_folder() { self.name(file) } else { self.dir(file).to_vec() };
            if file.is_folder() && !keep(&name) {
                continue;
            }
            let mut name = &name[..];
            while !name.is_empty() && full.insert(name.to_vec()) {
                name = crate::tree::Tree::split(name).0;
            }
        }
        for n in 0..self.items.len() {
            let name = self.name(&self.items[n]);
            if self.items[n].is_folder() && name != b"." && !full.contains(&name) {
                self.items[n].marks |= mark::DOUBLE | mark::PRUNED;
            }
        }
    }
    /// A folder that came twice, once only as the way to something, counts as named.
    pub fn join_doubles(&mut self) {
        let mut first = 0;
        for i in 1..self.items.len() {
            let file = &self.items[i];
            if !file.has(mark::DOUBLE) {
                first = i;
            } else if file.is_folder() && self.items[first].is_folder() && self.name(file) == self.name(&self.items[first]) {
                const WAY: u16 = mark::TOP | mark::EMPTY;
                let marks = file.marks;
                let first = &mut self.items[first].marks;
                *first = match (*first & WAY == WAY, marks & WAY == WAY) {
                    (true, false) => *first & !WAY | marks & WAY,
                    (false, true) => *first,
                    _ => (*first | marks & mark::TOP) & (marks | !mark::EMPTY),
                };
            }
        }
    }
    /// Bring the files in the order that both sides count them in, and mark those that came twice. If names were
    /// CONVERTED, they are counted as they were sent.
    pub fn sort(&mut self, protocol: i32, converted: bool) {
        let mut items = std::mem::take(&mut self.items);
        if converted {
            let mut sent: Vec<u32> = std::iter::zip(0.., &items).map(|(n, _)| n).collect();
            sent.sort_by(|a, b| self.compare(protocol, &items[*a as usize], &items[*b as usize]));
            self.places = vec![0; items.len()];
            for (at, n) in std::iter::zip(0.., &sent) {
                self.places[*n as usize] = at;
            }
            items = sent.iter().map(|n| items[*n as usize].clone()).collect();
            self.sent = sent;
        } else {
            items.sort_by(|a, b| self.compare(protocol, a, b));
        }
        for i in 1..items.len() {
            let (before, after) = items.split_at_mut(i);
            let (last, file) = (&before[i - 1], &mut after[0]);
            if last.length == file.length && last.is_folder() == file.is_folder() && last.has(mark::ROOTED) == file.has(mark::ROOTED) && self.base(last) == self.base(file) && self.dir(last) == self.dir(file) {
                file.marks |= mark::DOUBLE;
            }
        }
        // A folder wins over something else of its name.
        for i in 0..items.len() {
            if !items[i].is_folder() {
                continue;
            }
            let file = File { mode: list::FILE, ..items[i].clone() };
            let at = items.partition_point(|item| self.compare(protocol, item, &file).is_lt());
            let same = items[at..].iter_mut().take_while(|item| self.compare(protocol, item, &file).is_eq());
            for other in same.filter(|item| !item.is_folder()) {
                other.marks |= mark::DOUBLE;
            }
        }
        self.items = items;
    }
}

type Part<'a> = (&'a [u8], bool, bool);
/// The first parts where two paths differ. Each path is a folder, the last part, and whether that is a folder.
fn parted<'a>(a: (&'a [u8], &'a [u8], bool), b: (&'a [u8], &'a [u8], bool)) -> (Part<'a>, Part<'a>) {
    let shared = std::iter::zip(a.0, b.0).take_while(|(a, b)| a == b).count();
    let ends = |dir: &[u8]| dir.get(shared).is_none_or(|b| *b == b'/');
    // They part behind all that is shared, or in the middle of a name.
    let from = if shared == 0 {
        0
    } else if ends(a.0) && ends(b.0) {
        shared + 1
    } else {
        a.0[..shared].iter().rposition(|b| *b == b'/').map_or(0, |n| n + 1)
    };
    let part = |(dir, base, folder): (&'a [u8], &'a [u8], bool)| match dir.get(from..) {
        Some(rest) if !rest.is_empty() => {
            let end = rest.iter().position(|b| *b == b'/').unwrap_or(rest.len());
            (&rest[..end], true, true)
        }
        _ => (base, folder, false),
    };
    (part(a), part(b))
}

#[cfg(test)]
mod tests {
    use super::{mark, Files};
    use bu_rsync::list::Entry;

    #[test]
    fn files_are_sorted_and_doubles_are_marked() {
        let mut files = Files::new(1, 0, 0);
        for (name, mode) in [
            ("e", 0o40755), ("e-", 0o100644), ("m", 0o100644), (".", 0o40755), ("d/x", 0o100644), ("d", 0o40755),
            ("e/a", 0o100644), ("m", 0o100600), ("d/b", 0o40755), ("d/b/c", 0o100644), ("d.x", 0o40755),
        ] {
            files.add(&Entry { name: name.into(), mode, ..Entry::default() });
        }
        files.sort(32, false);
        let names: Vec<String> = files
            .items
            .iter()
            .map(|file| String::from_utf8(files.name(file)).unwrap() + if file.has(mark::DOUBLE) { "=" } else { "" })
            .collect();
        assert_eq!(names.join(" "), ". e- m m= d.x d d/x d/b d/b/c e e/a");
    }

    /// The order of names that are kept in two parts is that of whole names.
    #[test]
    fn names_in_parts_have_the_same_order() {
        let mut files = Files::new(1, 0, 0);
        let mut seed = 7_usize;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
            (seed >> 12) % n
        };
        files.add(&Entry { name: b".".to_vec(), mode: 0o40755, ..Entry::default() });
        for _ in 0..300 {
            let parts: Vec<&str> = (0..=next(3)).map(|_| ["a", "a-", "ab", "a0", "b", ".", "b.c"][next(6)]).collect();
            let mode = if next(2) == 0 { 0o40755 } else { 0o100644 };
            files.add(&Entry { name: parts.join("/").into(), mode, ..Entry::default() });
        }
        for a in &files.items {
            for b in &files.items {
                let (one, two) = (files.name(a), files.name(b));
                let whole = bu_rsync::list::order(32, (&one, a.is_folder()), (&two, b.is_folder()));
                assert_eq!(files.compare(32, a, b), whole, "{} {}", one.escape_ascii(), two.escape_ascii());
            }
        }
    }
}
