//! What -o, an fstab row, and the options that stand for either ask for.
use crate::{image::Words, request::errno};
use bu_opt::Parsed;
use bu_sys::mounting::attribute;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

// mount(2).
pub const READ_ONLY: u64 = 1;
pub const REMOUNT: u64 = 32;
pub const MOVE: u64 = 8192;
pub const BIND: u64 = 4096;
pub const REC: u64 = 16384;
const NO_ACCESS_TIME: u64 = 1024;
const RELATIVE: u64 = 1 << 21;
const STRICT: u64 = 1 << 24;
/// Read-only, nosuid, nodev, and noexec: what a bind mount takes over from
/// the mount that it shows.
const LOCKS: u64 = 1 | 2 | 4 | 8;

/// How a mount passes on what is mounted below it (mount_namespaces(7)).
const PROPAGATION: [(&str, u64); 8] = [
    ("unbindable", 1 << 17),
    ("private", 1 << 18),
    ("slave", 1 << 19),
    ("shared", 1 << 20),
    ("runbindable", 1 << 17 | REC),
    ("rprivate", 1 << 18 | REC),
    ("rslave", 1 << 19 | REC),
    ("rshared", 1 << 20 | REC),
];

fn propagation(word: &[u8]) -> Option<u64> {
    let mut all = PROPAGATION.iter();
    all.find(|(name, _)| name.as_bytes() == word)
        .map(|&(_, flags)| flags)
}

/// A flag that any filesystem can have.
struct Flag {
    on: &'static str,
    /// The word that turns it off, if there is one.
    off: &'static str,
    /// Its bit in mount(2).
    bit: u64,
    /// Its bit in mount_setattr(2), for one that belongs to a mount and not to its
    /// filesystem.
    attribute: u64,
    /// Whether the filesystem is told about it.
    told: bool,
}
const fn flag(on: &'static str, off: &'static str, bit: u64, attribute: u64, told: bool) -> Flag {
    Flag {
        on,
        off,
        bit,
        attribute,
        told,
    }
}
const FLAGS: &[Flag] = &[
    flag("ro", "rw", READ_ONLY, attribute::READ_ONLY, true),
    flag("nosuid", "suid", 2, attribute::NO_SUID, false),
    flag("nodev", "dev", 4, attribute::NO_DEVICES, false),
    flag("noexec", "exec", 8, attribute::NO_EXEC, false),
    flag("sync", "async", 16, 0, true),
    flag("mand", "nomand", 64, 0, true),
    flag("dirsync", "", 128, 0, true),
    flag(
        "nosymfollow",
        "symfollow",
        256,
        attribute::NO_SYMLINKS,
        false,
    ),
    flag(
        "noatime",
        "atime",
        NO_ACCESS_TIME,
        attribute::NO_ACCESS_TIME,
        false,
    ),
    flag(
        "nodiratime",
        "diratime",
        2048,
        attribute::NO_DIRECTORY_ACCESS_TIME,
        false,
    ),
    flag("silent", "loud", 1 << 15, 0, false),
    flag("relatime", "norelatime", RELATIVE, 0, false),
    flag("iversion", "noiversion", 1 << 23, 0, false),
    flag(
        "strictatime",
        "nostrictatime",
        STRICT,
        attribute::STRICT_ACCESS_TIME,
        false,
    ),
    flag("lazytime", "nolazytime", 1 << 25, 0, true),
];
/// The flag that a word is about, and whether it turns the flag on.
fn known(name: &[u8]) -> Option<(&'static Flag, bool)> {
    let mut all = FLAGS.iter();
    all.find(|f| name == f.on.as_bytes() || name == f.off.as_bytes())
        .map(|f| (f, name == f.on.as_bytes()))
}

/// The words that choose the operation.
const OPERATIONS: [(&str, u64); 4] = [
    ("remount", REMOUNT),
    ("bind", BIND),
    ("rbind", BIND | REC),
    ("move", MOVE),
];

/// Words for mount, umount, and other readers of fstab, which no filesystem gets to see.
const OURS: [&str; 17] = [
    "nofail",
    "fail",
    "auto",
    "noauto",
    "_netdev",
    "user",
    "users",
    "nouser",
    "nousers",
    "owner",
    "noowner",
    "group",
    "nogroup",
    "comment",
    "helper",
    "uhelper",
    "encryption",
];
/// Of those, the ones that a helper gets none of either.
const NOT_FOR_HELPERS: [&str; 5] = ["auto", "noauto", "owner", "group", "comment"];
/// Labels for SELinux. The kernel knows them only where it runs.
const LABELS: [&str; 5] = [
    "context",
    "fscontext",
    "defcontext",
    "rootcontext",
    "seclabel",
];

fn is(name: &[u8], words: &[&str]) -> bool {
    words.iter().any(|word| word.as_bytes() == name)
}

fn split(word: &[u8]) -> (&[u8], Option<&[u8]>) {
    match word.iter().position(|&b| b == b'=') {
        Some(at) => (&word[..at], Some(&word[at + 1..])),
        None => (word, None),
    }
}

/// A value without the quotation marks that let it hold a comma.
fn unquoted(value: &[u8]) -> &[u8] {
    let inner = value
        .strip_prefix(b"\"")
        .and_then(|v| v.strip_suffix(b"\""));
    inner.unwrap_or(value)
}

/// What an option asks for, or the error number for what makes no sense.
type Asked<T> = Option<Result<T, i32>>;

/// What to change about a mount.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub set: u64,
    pub clear: u64,
}
impl Change {
    fn turn(&mut self, bits: u64, mask: u64, on: bool) {
        self.set &= !mask;
        self.clear |= mask;
        if on {
            self.set |= bits;
        }
    }
}

#[derive(Default)]
pub struct Options {
    /// The words that count, in the order that they came in.
    words: Vec<Vec<u8>>,
    /// A quotation mark that nothing closes.
    unclosed: bool,
    pub flags: u64,
    /// The flags that a word such as rw or suid turned off.
    cleared: u64,
    pub data: OsString,
    /// The same, one option at a time, with what the filesystem is told about the flags.
    pub told: Vec<(OsString, Option<OsString>)>,
    /// What to change on the mount itself.
    pub top: Change,
    /// What to change on every mount of the tree.
    pub tree: Change,
    /// Whether the filesystem, and not the mount alone, is to be read-only.
    pub read_only: bool,
    pub propagation: Vec<u64>,
    /// The mode for a missing target's directories, or a word that is none.
    pub mkdir: Option<Result<u32, OsString>>,
    pub noauto: bool,
    pub nofail: bool,
    pub image: Words,
    /// -w was given, which rules out a read-only mount instead.
    pub writable: bool,
    /// ro or rw was given for the mount itself.
    pub access: bool,
    /// It was given for the filesystem alone.
    pub filesystem_alone: bool,
    /// It was given for the mount alone.
    pub mount_alone: bool,
    /// The directory of the filesystem to show at the target.
    pub part: Asked<OsString>,
    /// The mapping of IDs, as it was written.
    pub mapping: Option<OsString>,
    /// Who the root of the mount is to belong to, and its mode.
    pub owner: Asked<u32>,
    pub group: Asked<u32>,
    pub mode: Asked<u32>,
    /// The types that a source without one may turn out to have.
    pub kinds: Option<OsString>,
    /// Whether the source and the target are to be taken as they are.
    pub literal: (bool, bool),
}

/// Which options count when both an fstab row and the command line have some.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Ignore,
    Append,
    Prepend,
    Replace,
}

/// Whether two words are about the same thing, so that only the later one counts.
fn same(one: &[u8], other: &[u8]) -> bool {
    let about = |word| known(split(word).0).map(|(flag, _)| flag.on);
    let who = |word: &[u8]| {
        let word = word.strip_prefix(b"no").unwrap_or(word);
        let words: [&[u8]; 4] = [b"user", b"users", b"owner", b"group"];
        words.iter().position(|&w| w == word)
    };
    about(one).is_some_and(|flag| about(other) == Some(flag))
        || who(one).is_some_and(|w| who(other) == Some(w))
}

impl Options {
    /// Take in the words of a list, where a comma within quotation marks is no end.
    fn add(&mut self, s: &OsStr) {
        let mut quoted = false;
        let words = s.as_bytes().split(|&b| {
            quoted ^= b == b'"';
            b == b',' && !quoted
        });
        words.for_each(|word| self.word(word));
        self.unclosed |= quoted;
    }

    fn word(&mut self, word: &[u8]) {
        let name = split(word).0;
        if matches!(name, b"" | b"defaults") || word == b"none" {
            return;
        }
        // The last word about a thing counts, in its new place.
        self.words.retain(|old| old != word && !same(old, word));
        self.words.push(word.to_vec());
    }

    /// Let the words for other users bring in what they imply, unless a later word is
    /// about the same.
    fn imply(&mut self) {
        for word in std::mem::take(&mut self.words) {
            let implied: &[&[u8]] = match &word[..] {
                b"user" | b"users" => &[b"noexec", b"nosuid", b"nodev"],
                b"owner" | b"group" => &[b"nosuid", b"nodev"],
                _ => &[],
            };
            self.word(&word);
            implied.iter().for_each(|word| self.word(word));
        }
    }

    /// Work out what the words ask for.
    fn settle(mut self) -> Self {
        self.imply();
        for word in std::mem::take(&mut self.words) {
            self.apply(&word);
            self.words.push(word);
        }
        self
    }

    fn apply(&mut self, word: &[u8]) {
        let (name, value) = split(word);
        if let Some(flags) = propagation(word) {
            self.propagation.push(flags);
        } else if let Some((flag, on)) = known(name) {
            self.turn(flag, on, unquoted(value.unwrap_or_default()));
        } else if let Some((_, bits)) = OPERATIONS.iter().find(|(n, _)| n.as_bytes() == word) {
            self.flags |= bits;
        } else if name.starts_with(b"x-") || name.starts_with(b"X-") {
            self.special(name, value);
        } else if self.image.take(word) {
        } else if is(name, &OURS) {
            match name {
                b"nofail" | b"fail" => self.nofail = name == b"nofail",
                b"auto" | b"noauto" => self.noauto = name == b"noauto",
                _ => {}
            }
        } else if !is(name, &LABELS) || selinux() {
            if !self.data.is_empty() {
                self.data.push(",")
            }
            self.data.push(OsStr::from_bytes(word));
            let value = value.map(|v| OsStr::from_bytes(unquoted(v)).to_owned());
            self.told.push((OsStr::from_bytes(name).into(), value));
        }
    }

    fn turn(&mut self, flag: &Flag, on: bool, value: &[u8]) {
        if on {
            self.flags |= flag.bit;
            self.cleared &= !flag.bit;
        } else {
            self.flags &= !flag.bit;
            self.cleared |= flag.bit;
        }
        // Of the three ways to keep access times, mount(2) takes one.
        if on && matches!(flag.bit, RELATIVE | STRICT | NO_ACCESS_TIME) {
            self.flags &= !(RELATIVE | STRICT | NO_ACCESS_TIME) | flag.bit;
        }
        let has = |word: &[u8]| value.split(|&b| b == b',').any(|v| v == word);
        // ro and rw are for the mount, its filesystem, or both.
        let (mount_alone, filesystem_alone) = (has(b"vfs"), has(b"fs"));
        if flag.bit == READ_ONLY {
            if !mount_alone || filesystem_alone {
                self.read_only = on;
            }
            self.filesystem_alone = filesystem_alone && !mount_alone;
            self.mount_alone = mount_alone && !filesystem_alone;
            if self.filesystem_alone {
                return;
            }
            self.access = true;
        } else if flag.told {
            let word = if on { flag.on } else { flag.off };
            self.told.push((word.into(), None));
        }
        let change = if has(b"recursive") {
            &mut self.tree
        } else {
            &mut self.top
        };
        let times = attribute::ACCESS_TIME;
        match flag.on {
            "relatime" if on => change.turn(0, times, false),
            "relatime" => {}
            "strictatime" if !on && change.set & attribute::NO_ACCESS_TIME != 0 => {}
            "noatime" | "strictatime" => change.turn(flag.attribute, times, on),
            _ if flag.attribute != 0 => change.turn(flag.attribute, flag.attribute, on),
            _ => {}
        }
    }

    /// An option for mount itself. The lower-case x- is the older name of mkdir alone.
    fn special(&mut self, name: &[u8], value: Option<&[u8]>) {
        let Some(what) = name[2..].strip_prefix(b"mount.") else {
            return;
        };
        let text = unquoted(value.unwrap_or_default());
        if what == b"mkdir" {
            return self.make_directory(text);
        }
        if name[0] == b'x' {
            return;
        }
        let owned = || OsStr::from_bytes(text).to_owned();
        let id = |of: fn(&[u8]) -> Option<u32>| match std::str::from_utf8(text) {
            Ok("") => Err(errno::ENOENT),
            Ok(number) if number.bytes().all(|b| b.is_ascii_digit()) => {
                number.parse().map_err(|_| errno::ERANGE)
            }
            _ => of(text).ok_or(errno::EINVAL),
        };
        // The first of each counts.
        match what {
            b"subdir" => {
                self.part.get_or_insert_with(|| match text {
                    b"" => Err(0),
                    _ => Ok(owned()),
                });
            }
            b"idmap" => {
                self.mapping.get_or_insert_with(owned);
            }
            b"owner" => {
                let id = || id(bu_sys::acl::user_id);
                self.owner.get_or_insert_with(id);
            }
            b"group" => {
                let id = || id(bu_sys::acl::group_id);
                self.group.get_or_insert_with(id);
            }
            b"mode" => {
                self.mode.get_or_insert_with(|| match octal(text) {
                    _ if text.is_empty() => Err(errno::ENOENT),
                    Some(mode) if mode > 0o7777 => Err(errno::ERANGE),
                    mode => mode.ok_or(errno::EINVAL),
                });
            }
            b"auto-fstypes" if !text.is_empty() => {
                self.kinds.get_or_insert_with(owned);
            }
            b"noloop" => self.image.refuse(),
            b"nocanonicalize" => {
                self.literal.0 |= matches!(text, b"" | b"source");
                self.literal.1 |= matches!(text, b"" | b"target");
            }
            _ => {}
        }
    }

    fn make_directory(&mut self, text: &[u8]) {
        self.mkdir = Some(match octal(text) {
            _ if text.is_empty() => Ok(0o755),
            Some(mode) if mode <= 0o7777 => Ok(mode),
            _ => Err(OsStr::from_bytes(text).to_owned()),
        });
    }

    /// The words, with ro or rw first, as an error names them.
    pub fn text(&self) -> OsString {
        self.list(|_| true)
    }

    /// The words that a mount.TYPE program gets.
    pub fn for_helper(&self) -> OsString {
        let image = ["loop", "offset", "sizelimit"];
        self.list(|word| {
            let name = split(word).0;
            let hidden = name.starts_with(b"x-")
                || name.starts_with(b"X-")
                || propagation(word).is_some()
                || is(name, &NOT_FOR_HELPERS)
                || is(name, &image)
                || is(name, &LABELS) && !selinux();
            !hidden
        })
    }

    fn list(&self, wanted: impl Fn(&[u8]) -> bool) -> OsString {
        let mut all = if self.flags & READ_ONLY != 0 {
            b"ro".to_vec()
        } else {
            b"rw".to_vec()
        };
        let access = |word: &[u8]| matches!(split(word).0, b"ro" | b"rw");
        for word in self.words.iter().filter(|w| !access(w) && wanted(w)) {
            all.push(b',');
            all.extend(word);
        }
        OsStr::from_bytes(&all).to_owned()
    }

    /// The error number of an option that makes no sense. For one that has none, it is 0.
    pub fn nonsense(&self) -> Option<i32> {
        if self.unclosed {
            return Some(errno::EINVAL);
        }
        let ids = [&self.owner, &self.group, &self.mode];
        let of = |asked: &Asked<u32>| asked.as_ref().and_then(|a| a.as_ref().err().copied());
        let part = self.part.as_ref().and_then(|p| p.as_ref().err().copied());
        ids.into_iter().find_map(of).or(part)
    }

    fn command_line(&mut self, p: &Parsed<'_>) {
        for o in &p.options {
            match o.name {
                "options" => self.add(o.value.unwrap()),
                "read-only" | "ro" => self.add(OsStr::new("ro")),
                "rw" | "read-write" => {
                    self.writable = true;
                    self.add(OsStr::new("rw"))
                }
                "bind" | "move" | "rbind" => self.add(OsStr::new(o.name)),
                "mkdir" => {
                    let mode = o.value.unwrap_or_default().as_bytes();
                    self.word(&[b"X-mount.mkdir=", mode].concat())
                }
                name => {
                    if let Some(kind) = name.strip_prefix("make-") {
                        self.add(OsStr::new(kind));
                    }
                }
            }
        }
        if let Some(mapping) = mapping(p) {
            self.words.retain(|w| !w.starts_with(b"X-mount.idmap"));
            self.word(&[b"X-mount.idmap=", &mapping[..]].concat());
        }
    }

    pub fn parse(p: &Parsed<'_>, base: &OsStr, mode: Mode) -> Self {
        let mut opts = Self::default();
        if mode == Mode::Append {
            opts.command_line(p);
        }
        if mode != Mode::Ignore {
            opts.add(base);
            // A remount that the command line asks for is one of the filesystem, unless
            // the command line says bind as well.
            let mut given = Self::default();
            given.command_line(p);
            let has = |word: &[u8]| given.words.iter().any(|w| w == word);
            if has(b"remount") && !has(b"bind") {
                opts.words.retain(|w| !matches!(&w[..], b"bind" | b"rbind"));
            }
        }
        if matches!(mode, Mode::Prepend | Mode::Ignore) {
            opts.command_line(p);
        }
        opts.settle()
    }

    /// The flags for the second step of a bind mount. The original's nosuid,
    /// nodev, noexec, and ro stay unless an option turns them off.
    pub fn over(&self, existing: &OsStr) -> u64 {
        let mut now = Self::default();
        now.add(existing);
        self.flags & !REC | now.settle().flags & LOCKS & !self.cleared
    }
}

fn octal(text: &[u8]) -> Option<u32> {
    let digits = text.iter().all(|b| (b'0'..=b'7').contains(b));
    let text = std::str::from_utf8(text).ok().filter(|_| digits)?;
    u32::from_str_radix(text, 8).ok()
}

/// Whether the kernel runs SELinux.
fn selinux() -> bool {
    let known = std::fs::read_to_string("/proc/filesystems").unwrap_or_default();
    known.lines().any(|line| line.ends_with("\tselinuxfs"))
}

/// What --map-users and --map-groups ask for, as X-mount.idmap has it.
fn mapping(p: &Parsed<'_>) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    for o in &p.options {
        let kind = match o.name {
            "map-users" => b"u:",
            "map-groups" => b"g:",
            _ => continue,
        };
        let value = o.value.unwrap_or_default().as_bytes();
        if value.starts_with(b"/") {
            return Some(value.to_vec());
        }
        if !all.is_empty() {
            all.push(b' ');
        }
        all.extend([kind, value].concat());
    }
    (!all.is_empty()).then(|| [b"\"", &all[..], b"\""].concat())
}

/// The lines of uid_map and of gid_map (user_namespaces(7)) for a list of
/// [TYPE:]FROM:TO:COUNT, where TYPE is u, g, or b for both.
pub fn maps(text: &[u8]) -> Result<[String; 2], i32> {
    let text = std::str::from_utf8(text).map_err(|_| errno::EINVAL)?;
    let mut maps = [String::new(), String::new()];
    for part in text.split_ascii_whitespace() {
        let mut fields: Vec<&str> = part.split(':').collect();
        let kinds = match fields[0] {
            "u" => 0..1,
            "g" => 1..2,
            "b" => 0..2,
            _ => {
                fields.insert(0, "b");
                0..2
            }
        };
        let number = |text: &&str| text.parse::<u32>().ok();
        let numbers: Option<Vec<u32>> = fields[1..].iter().map(number).collect();
        let (from, to, count) = match numbers.as_deref() {
            Some(&[from, to, count]) if count > 0 => (from, to, count),
            _ => return Err(errno::EINVAL),
        };
        for kind in kinds {
            maps[kind] += &format!("{from} {to} {count}\n");
        }
    }
    if maps.iter().all(String::is_empty) {
        return Err(errno::EINVAL);
    }
    Ok(maps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(text: &str) -> Options {
        let mut opts = Options::default();
        opts.add(OsStr::new(text));
        opts.settle()
    }

    #[test]
    fn user_policy_and_atime_are_not_filesystem_data() {
        let opts = options("user,noauto,exec,relatime,strictatime,x-systemd.automount,size=1m");
        assert!(opts.noauto);
        assert_eq!(opts.flags, (1 << 24) | 6);
        assert_eq!(opts.data, "size=1m");
    }

    #[test]
    fn remount_and_bind_flags_do_not_leak_into_filesystem_data() {
        let opts = options("rw,exec,ro,noexec,bind,remount,size=8k");
        assert_eq!(opts.flags, 4096 + 32 + 8 + 1);
        assert_eq!(opts.data, "size=8k");
    }

    #[test]
    fn a_bind_mount_keeps_what_the_original_forbids() {
        let existing = OsStr::new("ro,nosuid,nodev,relatime");
        assert_eq!(options("rbind,noexec").over(existing), BIND | 1 | 2 | 4 | 8);
        assert_eq!(options("bind,rw,suid").over(existing), BIND | 4);
    }

    #[test]
    fn directory_modes_are_octal() {
        let mode = |text| options(text).mkdir;
        assert_eq!(mode("X-mount.mkdir"), Some(Ok(0o755)));
        assert_eq!(mode("x-mount.mkdir=\"0711\""), Some(Ok(0o711)));
        assert_eq!(mode("X-mount.mkdir=9"), Some(Err("9".into())));
        assert_eq!(mode("X-mount.mkdir=+7"), Some(Err("+7".into())));
    }

    /// As the reference passes them to a helper that writes down its arguments.
    #[test]
    fn a_helper_gets_the_words_that_count() {
        for (given, passed) in [
            ("", "rw"),
            ("nosuid,foo,ro", "ro,nosuid,foo"),
            ("user,nosuid,nouser", "rw,nosuid,nouser"),
            ("noexec,exec", "rw,exec"),
            ("users,suid,dev", "rw,users,noexec,suid,dev"),
            ("user,nouser", "rw,nouser"),
            (
                "owner,comment=x,x-a,X-b,auto,shared,loop,offset=1",
                "rw,nosuid,nodev",
            ),
            ("ro=vfs,noexec=recursive", "ro,noexec=recursive"),
            ("q=\"a,b\",z,_netdev", "rw,q=\"a,b\",z,_netdev"),
        ] {
            assert_eq!(options(given).for_helper(), passed, "{given}");
        }
    }

    #[test]
    fn read_only_can_be_for_the_mount_or_for_the_filesystem() {
        use attribute::READ_ONLY as BIT;
        for (given, filesystem, alone, top, tree) in [
            ("ro", true, false, BIT, 0),
            ("ro=vfs", false, true, BIT, 0),
            ("ro=fs", true, false, 0, 0),
            ("ro=\"vfs,fs\"", true, false, BIT, 0),
            ("ro=recursive", true, false, 0, BIT),
            ("ro,rw", false, false, 0, 0),
        ] {
            let opts = options(given);
            let found = (
                opts.read_only,
                opts.mount_alone,
                opts.top.set,
                opts.tree.set,
            );
            assert_eq!(found, (filesystem, alone, top, tree), "{given}");
        }
    }

    /// As mount 2.41.5 mounts a tmpfs with them.
    #[test]
    fn the_last_of_the_options_for_access_counts() {
        for (args, read_only) in [
            (["-w", "-o", "ro"], true),
            (["-o", "ro", "-w"], false),
            (["-r", "-o", "rw"], false),
            (["-o", "rw", "-r"], true),
        ] {
            let args = args.map(OsString::from);
            let parsed = bu_opt::getopt_native(crate::OPTIONS, &args).unwrap();
            let opts = Options::parse(&parsed, OsStr::new(""), Mode::Prepend);
            assert_eq!(opts.settle().read_only, read_only, "{args:?}");
        }
    }

    #[test]
    fn mappings() {
        let both = |line: &str| Ok([line.to_owned(), line.to_owned()]);
        assert_eq!(maps(b"0:1000:1"), both("0 1000 1\n"));
        assert_eq!(maps(b"b:0:5:1 5:0:1"), both("0 5 1\n5 0 1\n"));
        let apart = ["1000 7 1\n".to_owned(), "0 9 3\n".to_owned()];
        assert_eq!(maps(b"u:1000:7:1 g:0:9:3"), Ok(apart));
        for wrong in ["", "0:0", "0:0:0", "x:0:0:1", "-1:0:1", "0:0:1,1:1:1"] {
            assert_eq!(maps(wrong.as_bytes()), Err(errno::EINVAL), "{wrong}");
        }
    }
}
