//! What tune2fs and e2label change: fields of the superblock, which every copy
//! of it repeats.
use super::check::Work;
use super::layout::{
    CASEFOLD, GROUP_SUMS, JOURNAL_DEVICE, NEEDS_RECOVERY, SEED, STABLE_INODES, WIDE,
};
use super::*;
mod features;
pub use features::location;
use features::{fixed_seed, Wanted};

pub(super) const USAGE: &str =
    "Usage: tune2fs [-f] [-j] [-l] [-c max_mounts_count] [-C mount_count]
	[-e errors_behavior] [-E extended-option[,...]] [-g group]
	[-i interval[d|m|s|w]] [-I new_inode_size] [-J journal_options] [-L volume_label]
	[-m reserved_blocks_percent] [-M last_mounted_dir]
	[-o [^]mount_options[,...]] [-O [^]feature[,...]]
	[-Q quota_options] [-r reserved_blocks_count] [-T last_check_time]
	[-u user] [-U UUID] [-z undo_file] device
";
const EXTENDED: &str = "
Bad options specified.

Extended options are separated by commas, and may take an argument which
	is set off by an equals ('=') sign.

Valid extended options are:
	clear_mmp
	orphan_file_size=<size of the orphan file>
	hash_alg=<hash algorithm>
	mount_opts=<extended default mount options>
	mmp_update_interval=<mmp update interval in seconds>
	stride=<RAID per-disk chunk size in blocks>
	stripe_width=<RAID stride*data disks in blocks>
	force_fsck
	test_fs
	^test_fs
	encoding=<encoding>
	encoding_flags=<flags>
";
/// The three ways to keep a journal are one number of two bits, in which one
/// replaces another.
const JOURNAL_WAYS: usize = 0x60;
/// Default mount options, by their bits.
const MOUNT: [(&str, usize); 12] = [
    ("debug", 1),
    ("bsdgroups", 2),
    ("user_xattr", 4),
    ("acl", 8),
    ("uid16", 0x10),
    ("journal_data", 0x20),
    ("journal_data_ordered", 0x40),
    ("journal_data_writeback", 0x60),
    ("nobarrier", 0x100),
    ("block_validity", 0x200),
    ("discard", 0x400),
    ("nodelalloc", 0x800),
];
const HASHES: [&str; 3] = ["legacy", "half_md4", "tea"];

pub(super) fn usage(text: &str) -> Error {
    reported(format!("tune2fs: {text}\n{USAGE}").into_bytes(), 1)
}
pub(super) fn refused(text: impl std::fmt::Display) -> Error {
    Error::other(text.to_string())
}
/// A whole number as strtol(3) reads it: decimal, hexadecimal after 0x, or
/// octal after 0.
pub(super) fn integer(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.starts_with(['+', '-']) {
        return None;
    }
    let n = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16)
    } else if digits.len() > 1 && digits.starts_with('0') {
        i64::from_str_radix(&digits[1..], 8)
    } else {
        digits.parse()
    }
    .ok()?;
    Some(if negative { -n } else { n })
}
/// A number of days, or of what the unit after it says, in seconds.
fn interval(text: &str) -> Option<u64> {
    let (digits, unit) = match text.as_bytes().last()? {
        b's' => (&text[..text.len() - 1], 1),
        b'd' | b'D' => (&text[..text.len() - 1], 86400),
        b'w' | b'W' => (&text[..text.len() - 1], 604_800),
        b'm' | b'M' => (&text[..text.len() - 1], 2_592_000),
        _ => (text, 86400),
    };
    Some(integer(digits)?.cast_unsigned().saturating_mul(unit))
}
/// A percentage with six significant digits.
fn percentage(value: f64) -> String {
    if value == 0. {
        return "0".into();
    }
    let whole = value.log10().floor() as i32;
    let text = format!("{value:.*}", (5 - whole).max(0) as usize);
    text.trim_end_matches('0').trim_end_matches('.').into()
}

/// What the command line asks for, read before the image is opened.
#[derive(Default)]
pub(super) struct Changes {
    most: Option<i64>,
    mounts: Option<i64>,
    policy: Option<usize>,
    group: Option<usize>,
    interval: Option<usize>,
    percent: Option<f64>,
    reserved: Option<u64>,
    /// Whether the copies of the superblock are to be few.
    sparse: Option<bool>,
    checked: Option<Timestamp>,
    user: Option<usize>,
    label: Option<Vec<u8>>,
    inode: Option<usize>,
    directory: Option<Vec<u8>>,
    uuid: Option<OsString>,
    mount: Option<OsString>,
    extended: Option<OsString>,
    wanted: Wanted,
}
impl Changes {
    pub(super) fn label(label: &OsStr) -> Self {
        Self {
            label: Some(label.as_bytes().into()),
            ..Self::default()
        }
    }
    /// Whether a person says that no other host has the volume.
    pub(super) fn frees(&self) -> bool {
        let options = self.extended.as_deref().and_then(OsStr::to_str);
        options.is_some_and(|options| options.split(',').any(|item| item == "clear_mmp"))
    }
    pub(super) fn parse(p: &Parsed<'_>) -> Result<Self> {
        let mut changes = Self::default();
        for option in &p.options {
            match option.name {
                "f" => changes.wanted.force += 1,
                "j" => changes.wanted.journal(None)?,
                _ => {}
            }
            let Some(value) = option.value else { continue };
            let text = value.to_str().unwrap_or_default();
            let bad = |what: &str| usage(&format!("bad {what} - {}", spelled(value.as_bytes())));
            match option.name {
                "c" => {
                    let n = if text == "random" {
                        let mut byte = [0];
                        bu_sys::random_bytes(&mut byte)?;
                        Some(20 + i64::from(byte[0] % 21))
                    } else {
                        integer(text)
                    };
                    changes.most = Some(
                        n.filter(|n| (-32767..=16000).contains(n))
                            .ok_or_else(|| bad("mounts count"))?,
                    );
                }
                "C" => {
                    changes.mounts = Some(
                        integer(text)
                            .filter(|n| (-32768..=16000).contains(n))
                            .ok_or_else(|| bad("mounts count"))?,
                    );
                }
                // As atoi(3) reads it, and no other number means anything.
                "s" => {
                    let digits = text.trim_start().trim_start_matches('+');
                    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
                    changes.sparse = match digits[..end].trim_start_matches('0') {
                        "" if !digits.starts_with('-') => Some(false),
                        "1" => Some(true),
                        _ => None,
                    };
                }
                "e" => {
                    let known = ["continue", "remount-ro", "panic"];
                    let policy = known.iter().position(|&k| k == text);
                    changes.policy = Some(policy.ok_or_else(|| bad("error behavior"))? + 1);
                }
                "g" | "u" => {
                    let user = option.name == "u";
                    let id = integer(text).or_else(|| {
                        let name = value.as_bytes();
                        let id = if user {
                            bu_sys::acl::user_id(name)
                        } else {
                            bu_sys::acl::group_id(name)
                        };
                        id.map(i64::from)
                    });
                    let what = if user { "uid" } else { "gid" };
                    let kind = if user { "user" } else { "group" };
                    let id = id.ok_or_else(|| bad(&format!("{what}/{kind} name")))?;
                    // The original keeps the lower half, which is someone else.
                    let id = u16::try_from(id).map_err(|_| {
                        refused(format!("reserved blocks {what} is too big ({id})"))
                    })?;
                    let place = if user {
                        &mut changes.user
                    } else {
                        &mut changes.group
                    };
                    *place = Some(id.into());
                }
                "i" => {
                    let n = interval(text).ok_or_else(|| bad("interval"))?;
                    let n = u32::try_from(n).map_err(|_| {
                        refused(format!("interval between checks is too big ({n})"))
                    })?;
                    changes.interval = Some(n as usize);
                }
                "m" => {
                    let percent = text.parse::<f64>().ok();
                    changes.percent = Some(
                        percent
                            .filter(|v| (0.0..=50.0).contains(v))
                            .ok_or_else(|| bad("reserved block ratio"))?,
                    );
                }
                "r" => {
                    let n = integer(text).ok_or_else(|| bad("reserved blocks count"))?;
                    changes.reserved = Some(n.cast_unsigned());
                }
                "I" => {
                    let n = integer(text).and_then(|n| usize::try_from(n).ok());
                    let n = n.ok_or_else(|| bad("inode size"))?;
                    if !n.is_power_of_two() {
                        return Err(usage(&format!("Inode size must be a power of two- {n}")));
                    }
                    changes.inode = Some(n);
                }
                "T" => changes.checked = Some(moment(value)?),
                "L" => changes.label = Some(value.as_bytes().into()),
                "M" => changes.directory = Some(value.as_bytes().into()),
                "U" => changes.uuid = Some(value.into()),
                "o" if changes.mount.is_some() => {
                    return Err(usage("-o may only be specified once"));
                }
                "o" => changes.mount = Some(value.into()),
                "E" => {
                    let sizes = text
                        .split(',')
                        .filter_map(|w| w.strip_prefix("orphan_file_size="));
                    for size in sizes {
                        let found = features::location(size).filter(|size| size.0 > 0);
                        changes.wanted.orphans = Some(found.ok_or_else(|| {
                            let size = spelled(size.as_bytes());
                            let text = format!("Invalid size of orphan file {size}\n{EXTENDED}");
                            reported(text.into_bytes(), 1)
                        })?);
                    }
                    changes.extended = Some(value.into());
                }
                "O" => changes
                    .wanted
                    .features(value.to_str().unwrap_or("\u{fffd}"))?,
                "J" => changes.wanted.journal(Some(text))?,
                "Q" => changes
                    .wanted
                    .quotas(value.to_str().unwrap_or("\u{fffd}"))?,
                _ => {}
            }
        }
        Ok(changes)
    }

    /// Give all inodes more bytes, which needs other places for them. The answer says whether
    /// that was done.
    pub(super) fn widen(
        &self,
        f: &mut File,
        disk: &Disk,
        (mounted, log): (bool, Option<&mut Undo>),
        out: &mut impl Write,
    ) -> Result<bool> {
        let Some(bytes) = self.inode else {
            return Ok(false);
        };
        let now = disk.inode_bytes();
        let text = if bytes == now {
            format!("The inode size is already {bytes}\n")
        } else if bytes < now {
            "Shrinking inode size is not supported\n".into()
        } else if bytes > disk.size {
            format!("Invalid inode size {bytes} (max {})\n", disk.size)
        } else if mounted {
            "The inode size may only be changed when the filesystem is unmounted.\n".into()
        } else {
            let title = format!("Setting inode size {bytes}\n");
            let order = check::Order {
                shape: check::Shape {
                    inode: bytes,
                    ..check::Shape::of(disk)
                },
                // Everything moves, so all of it is looked at first.
                trusted: false,
                any: false,
                stride: None,
                time: super::now()?,
                bars: false,
                title: title.as_bytes(),
                log,
            };
            return check::resize(f, order, out).map(|()| true).map_err(|e| {
                let text = match Fault::of(&e) {
                    Some(check::DAMAGED) => "Please run e2fsck -f on the filesystem.\n".into(),
                    Some(why) => format!("tune2fs: {why} while changing the inode size\n"),
                    None => return e,
                };
                reported(text.into_bytes(), 1)
            });
        };
        Err(reported(text.into_bytes(), 1))
    }
    /// Make the changes in memory, and say so in the order of the original. The answer
    /// is what more is to be done for them. `place` is the path of the disk, and
    /// whether it is mounted.
    pub(super) fn apply(
        &self,
        disk: &mut Disk,
        place: (&OsStr, bool),
        out: &mut impl Write,
    ) -> Result<Work> {
        let blocks = disk.blocks;
        if let Some(most) = self.most {
            let most = if most == 0 { -1 } else { most };
            put(&mut disk.sb, 54, most as u16 as usize);
            writeln!(out, "Setting maximal mount count to {most}")?;
        }
        if let Some(mounts) = self.mounts {
            put(&mut disk.sb, 52, mounts as u16 as usize);
            writeln!(out, "Setting current mount count to {mounts}")?;
        }
        if let Some(policy) = self.policy {
            put(&mut disk.sb, 60, policy);
            writeln!(out, "Setting error behavior to {policy}")?;
        }
        if let Some(group) = self.group {
            if word(&disk.sb, 82) == group {
                writeln!(out, "Reserved blocks gid already set to {group}")?;
            } else {
                put(&mut disk.sb, 82, group);
                writeln!(out, "Setting reserved blocks gid to {group}")?;
            }
        }
        if let Some(n) = self.interval {
            put32(&mut disk.sb, 68, n);
            writeln!(out, "Setting interval between checks to {n} seconds")?;
        }
        if let Some(percent) = self.percent {
            let n = (blocks as f64 * percent / 100.) as usize;
            disk.reserve(n);
            let percent = percentage(percent);
            writeln!(
                out,
                "Setting reserved blocks percentage to {percent}% ({n} blocks)"
            )?;
        }
        if let Some(n) = self.reserved {
            if n > blocks as u64 / 2 {
                return Err(refused(format!("reserved blocks count is too big ({n})")));
            }
            disk.reserve(n as usize);
            writeln!(out, "Setting reserved blocks count to {n}")?;
        }
        if let Some(time) = self.checked {
            put32(&mut disk.sb, 64, time.seconds() as usize);
            disk.sb[0x277] = (time.seconds() >> 32) as u8;
            let date = zone()
                .format(time, "%a %b %e %T %Y")
                .map_err(|_| super::bad())?;
            writeln!(out, "Setting time filesystem last checked to {date}\n")?;
        }
        if let Some(user) = self.user {
            put(&mut disk.sb, 80, user);
            writeln!(out, "Setting reserved blocks uid to {user}")?;
        }
        match self.sparse {
            Some(true) if disk.restrict() & 1 == 0 => {
                return Err(refused("the copies of the superblock cannot be made fewer"));
            }
            Some(true) => writeln!(bu_sys::messages(), "\nThe filesystem already has sparse superblocks.")?,
            Some(false) => {
                let text = "\nClearing the sparse superblock flag not supported.\n";
                return Err(super::reported(text.into(), 1));
            }
            None => {}
        }
        if let Some(label) = &self.label {
            if label.len() > 16 {
                writeln!(bu_sys::messages(), "Warning: label too long, truncating.")?;
            }
            store(&mut disk.sb[120..136], label);
        }
        if let Some(directory) = &self.directory {
            store(&mut disk.sb[136..200], directory);
        }
        if let Some(options) = &self.mount {
            mount(disk, options)?;
        }
        let mut work = self.wanted.apply(disk, place, out)?;
        if let Some(uuid) = &self.uuid {
            let was = disk.sb[104..120].to_vec();
            identify(disk, uuid)?;
            if disk.journal_is_elsewhere() && was != disk.sb[104..120] && work.apart.is_none() {
                if place.1 {
                    return Err(refused(
                        "cannot change the UUID: the journal on another device names it, and the \
                         filesystem is mounted",
                    ));
                }
                let device = Apart::with(&disk.sb[0xd0..0xe0]).ok_or_else(|| {
                    refused(
                        "cannot change the UUID: the journal on another device names it, and is not found",
                    )
                })?;
                work.apart = Some((device, was.clone()));
            }
            // Checksums start from it, unless they have a number of their own.
            let all = disk.has_sums() && disk.incompat() & SEED == 0;
            let sums = disk.restrict() & GROUP_SUMS != 0 || all;
            if sums && was != disk.sb[104..120] {
                if place.1 {
                    return Err(refused(
                        "cannot change the UUID: checksums start from it, and the filesystem is \
                         mounted",
                    ));
                }
                work.sums = true;
                work.all_sums |= all;
            }
        }
        if let Some(options) = &self.extended {
            extend(disk, options, out)?;
        }
        Ok(work)
    }
}

/// The time that -T names.
fn moment(value: &OsStr) -> Result<Timestamp> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs();
    let current = Timestamp::new(seconds as i64, 0).map_err(|_| super::bad())?;
    if value == "now" {
        return Ok(current);
    }
    let wrong = || {
        usage(&format!(
            "Couldn't parse date/time specifier: {}",
            spelled(value.as_bytes())
        ))
    };
    let digits = value.to_str().ok_or_else(wrong)?;
    if !matches!(digits.len(), 8 | 10 | 12 | 14) || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return Err(wrong());
    }
    let mut numeric = format!("{digits:0<14}");
    numeric.insert(12, '.');
    zone()
        .parse_numeric(&numeric, current, true)
        .ok()
        .filter(|time| time.seconds() >= 0)
        .ok_or_else(wrong)
}

/// The bits of a default mount option.
fn mount_option(name: &str) -> Option<usize> {
    MOUNT
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, bit)| *bit)
}

/// Default mount options to add, or to remove after a caret.
pub fn mount_options(mut bits: usize, options: &str) -> Option<usize> {
    for word in options.split([',', ' ']) {
        let (clear, name) = match word.strip_prefix('^') {
            Some(name) => (true, name),
            None => (false, word),
        };
        if name.is_empty() && !clear {
            continue;
        }
        let bit = mount_option(name)?;
        bits &= !if bit & JOURNAL_WAYS != 0 {
            JOURNAL_WAYS
        } else {
            bit
        };
        if !clear {
            bits |= bit;
        }
    }
    Some(bits)
}
fn mount(disk: &mut Disk, options: &OsStr) -> Result<()> {
    let bits = long(&disk.sb, 0x100);
    let changed = options.to_str().and_then(|text| mount_options(bits, text));
    let bits = changed.ok_or_else(|| {
        let shown = spelled(options.as_bytes());
        reported(
            format!("Invalid mount option set: {shown}\n").into_bytes(),
            1,
        )
    })?;
    put32(&mut disk.sb, 0x100, bits);
    Ok(())
}

pub(super) fn random() -> Result<[u8; 16]> {
    let mut seed = [0; 16];
    if bu_sys::random_bytes(&mut seed)? != 16 {
        return Err(refused("short random read"));
    }
    Ok(seed)
}
/// Replace the identifier, unless other blocks have checksums that start from
/// it.
fn identify(disk: &mut Disk, value: &OsStr) -> Result<()> {
    let uuid = match value.as_bytes() {
        b"clear" | b"null" => Uuid([0; 16]),
        b"random" => Uuid::v4(random()?),
        b"time" => Uuid::v1(std::time::Duration::from_secs(now()? as u64), random()?),
        // The original follows this message with an empty line.
        bytes => Uuid::parse(bytes).ok_or_else(|| refused("Invalid UUID format\n"))?,
    };
    if uuid.0 == disk.sb[104..120] {
        return Ok(());
    }
    if disk.compat() & STABLE_INODES != 0 {
        let text = "Cannot change the UUID of this filesystem because it has the stable_inodes \
                    feature flag.\n";
        return Err(reported(text.into(), 1));
    }
    if disk.incompat() & SEED == 0 {
        fixed_seed(disk)?;
    }
    disk.sb[104..120].copy_from_slice(&uuid.0);
    Ok(())
}

/// The extended options, in the order of the original.
fn extend(disk: &mut Disk, options: &OsStr, out: &mut impl Write) -> Result<()> {
    let wrong = |first: String| {
        let mut text = first.into_bytes();
        text.extend_from_slice(EXTENDED.as_bytes());
        reported(text, 1)
    };
    let (mut stride, mut stripe, mut text) = (None, None, None);
    let options = options.to_str().ok_or_else(|| wrong(String::new()))?;
    for item in options.split(',').filter(|item| !item.is_empty()) {
        let (name, value) = match item.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (item, None),
        };
        let shown = spelled(value.unwrap_or_default().as_bytes());
        let missing = || wrong(String::new());
        match name {
            // This was done before anything else, or with the file itself.
            "clear_mmp" | "orphan_file_size" => {}
            "stride" => {
                let n = integer(value.ok_or_else(missing)?).filter(|&n| n >= 0);
                stride = Some(n.ok_or_else(|| wrong(format!("Invalid RAID stride: {shown}\n")))?);
            }
            "stripe_width" | "stripe-width" => {
                let n = integer(value.ok_or_else(missing)?).filter(|&n| n >= 0);
                stripe =
                    Some(n.ok_or_else(|| wrong(format!("Invalid RAID stripe-width: {shown}\n")))?);
            }
            "hash_alg" | "hash-alg" => {
                let value = value.ok_or_else(missing)?;
                let known = HASHES.iter().position(|h| h.eq_ignore_ascii_case(value));
                let known =
                    known.ok_or_else(|| wrong(format!("Invalid hash algorithm: {shown}\n")))?;
                disk.sb[0xfc] = known as u8;
                writeln!(out, "Setting default hash algorithm to {shown} ({known})")?;
            }
            "mmp_update_interval" => {
                let n = integer(value.ok_or_else(missing)?).filter(|&n| n >= 0);
                let n =
                    n.ok_or_else(|| wrong(format!("Invalid mmp_update_interval: {shown}\n")))?;
                if n > 300 {
                    return Err(wrong(format!("mmp_update_interval too big: {n}\n")));
                }
                let n = if n == 0 { 5 } else { n };
                put(&mut disk.sb, 0x166, n as usize);
                writeln!(
                    out,
                    "Setting multiple mount protection update interval to {n} seconds"
                )?;
            }
            "mount_opts" => text = Some(value.ok_or_else(missing)?),
            "force_fsck" => {
                let state = word(&disk.sb, 58) | 2;
                put(&mut disk.sb, 58, state);
                writeln!(out, "Setting filesystem error flag to force fsck.")?;
            }
            "test_fs" => {
                let flags = long(&disk.sb, 0x160) | 4;
                put32(&mut disk.sb, 0x160, flags);
                writeln!(out, "Setting test filesystem flag")?;
            }
            "^test_fs" => {
                let flags = long(&disk.sb, 0x160) & !4;
                put32(&mut disk.sb, 0x160, flags);
                writeln!(out, "Clearing test filesystem flag")?;
            }
            "encoding" => {
                let value = value.ok_or_else(missing)?;
                if disk.incompat() & CASEFOLD != 0 {
                    return Err(wrong("Cannot alter existing encoding\n".into()));
                }
                if !matches!(value, "utf8" | "utf8-12.1") {
                    return Err(wrong(format!("Invalid encoding: {shown}\n")));
                }
                let features = disk.incompat() | CASEFOLD;
                put32(&mut disk.sb, 96, features);
                put(&mut disk.sb, 0x27c, 1);
                put(&mut disk.sb, 0x27e, 0);
                writeln!(out, "Setting encoding to '{shown}'")?;
            }
            "encoding_flags" => {
                let value = value.ok_or_else(missing)?;
                if disk.incompat() & CASEFOLD == 0 {
                    let text = "error: An encoding must be explicitly specified when passing \
                                encoding-flags\n";
                    return Err(wrong(text.into()));
                }
                let flags = match value {
                    "strict" => 1,
                    "nostrict" => 0,
                    _ => return Err(wrong(format!("error: Invalid encoding flag: {shown}\n"))),
                };
                put(&mut disk.sb, 0x27e, flags);
                writeln!(out, "Setting encoding_flags to '{shown}'")?;
            }
            _ => return Err(missing()),
        }
    }
    if let Some(n) = stride {
        // The original keeps the lower half of a larger one.
        let n = u16::try_from(n).map_err(|_| refused(format!("stride is too big ({n})")))?;
        put(&mut disk.sb, 0x164, n.into());
        writeln!(out, "Setting stride size to {n}")?;
    }
    if let Some(n) = stripe {
        let n = u32::try_from(n).map_err(|_| refused(format!("stripe width is too big ({n})")))?;
        put32(&mut disk.sb, 0x170, n as usize);
        writeln!(out, "Setting stripe width to {n}")?;
    }
    if let Some(text) = text {
        if text.len() > 63 {
            return Err(refused("extended mount options are longer than 63 bytes"));
        }
        store(&mut disk.sb[0x200..0x240], text.as_bytes());
        let shown = spelled(text.as_bytes());
        writeln!(out, "Setting extended default mount options to '{shown}'")?;
    }
    Ok(())
}

impl Disk {
    /// Refuse a disk whose superblock is not safe to change on its own.
    pub(super) fn changeable(&self) -> Result<()> {
        if self.incompat() & JOURNAL_DEVICE != 0 {
            return Err(reported(b"Cannot modify a journal device.\n".to_vec(), 1));
        }
        self.writable()?;
        Ok(())
    }
    /// Write what the journal holds to its place, or else the superblock of old would
    /// come back with it. The answer says whether there was something.
    pub(super) fn replay(
        &self,
        f: &mut File,
        log: Option<&mut Undo>,
        changes: &Changes,
        out: &mut impl Write,
    ) -> Result<bool> {
        if self.incompat() & NEEDS_RECOVERY == 0 {
            return Ok(false);
        }
        if self.journal_is_elsewhere() && changes.wanted.drops_journal() && changes.wanted.force > 1
        {
            return Ok(false);
        }
        writeln!(out, "Recovering journal.")?;
        let request = Request {
            // Files that were deleted while they were open are dealt with only where
            // they must be.
            replay: !changes.wanted.drops_orphans(),
            log,
            ..Request::new(Mode::Yes, now()?)
        };
        // What is damaged is left for a check that asks.
        let mut why = None;
        let report = check(f, request, |_, event| {
            if let Event::Told(text) = event {
                why = Some(text.to_string());
            }
            Ok(!matches!(event, Event::Problem(_)))
        })?;
        if let (Some(check::Halt::Elsewhere), Some(why)) = (report.halted, why) {
            return Err(refused(why));
        }
        if report.errors || report.halted.is_some() {
            return Err(refused("the journal is damaged: run e2fsck first"));
        }
        Ok(true)
    }
    fn journal_is_elsewhere(&self) -> bool {
        self.sb[0xd0..0xe0] != [0; 16] || long(&self.sb, 0xe4) != 0
    }
    fn reserve(&mut self, blocks: usize) {
        put32(&mut self.sb, 8, blocks & 0xffff_ffff);
        if self.incompat() & WIDE != 0 {
            put32(&mut self.sb, 0x154, blocks >> 32);
        }
    }
    /// The groups that hold a copy of the superblock, which was `old` until now, and where.
    /// This comes before anything is written, so that a disk with one that is not a copy
    /// stays as it was.
    pub(super) fn copies_of(&self, f: &mut File, old: &[u8]) -> Result<Vec<(usize, usize)>> {
        let mut copies = Vec::new();
        for g in (1..self.count).filter(|&g| self.backup(g)) {
            let at = self.start(g) * self.size;
            let found = read(f, at, 1024)?;
            // The copy names its group in 16 bits, as mke2fs does or by the lower
            // half. Linux may leave 0 in a group that it added.
            let named = [g.min(65535), g & 65535, 0].contains(&word(&found, 90));
            if word(&found, 56) != 0xef53
                || found[4..8] != old[4..8]
                || found[20..44] != old[20..44]
                || !named
            {
                return Err(refused(format!(
                    "the copy of the superblock in group {g} does not match, so nothing was \
                     changed"
                )));
            }
            copies.push((g, at));
        }
        Ok(copies)
    }
    /// Write the superblock to each of its copies, and then to its own place.
    pub(super) fn commit(
        &mut self,
        f: &mut File,
        old: &[u8],
        log: Option<&mut Undo>,
    ) -> Result<()> {
        let sums = self.has_sums();
        let mut copies = Vec::new();
        for (g, at) in self.copies_of(f, old)? {
            let mut copy = self.sb.clone();
            // Only the superblock in use says that the disk is clean.
            let state = word(&copy, 58) & !1;
            put(&mut copy, 58, state);
            put(&mut copy, 90, g.min(65535));
            if sums {
                let sum = layout::superblock_sum(&copy);
                put32(&mut copy, 1020, sum);
            }
            copies.push((at, copy));
        }
        if let Some(log) = log {
            let places = copies.iter().map(|(at, _)| at / self.size);
            log.keep(
                f,
                self.size,
                places.chain([1024 / self.size]).map(|n| n..n + 1),
            )?;
        }
        for (at, copy) in copies {
            write(f, at, &copy)?;
        }
        settle(f)?;
        // The kernel writes to the superblock of a mounted disk as well.
        let mut now = read(f, 1024, 1024)?;
        for i in (0..1020).filter(|&i| self.sb[i] != old[i]) {
            now[i] = self.sb[i];
        }
        self.sb = now;
        if sums {
            let sum = layout::superblock_sum(&self.sb);
            put32(&mut self.sb, 1020, sum);
        }
        write(f, 1024, &self.sb)?;
        settle(f)
    }
}

#[test]
fn copies_past_group_65535_are_written() {
    let path = env::temp_dir().join(format!("tune-copies-{}", std::process::id()));
    let mut f = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    fs::remove_file(&path).unwrap();
    // sparse_super2 names the only copy. An ordinary disk of 10 TiB has one in
    // this group, because it is 5 to the seventh.
    let (per, last) = (256, 78125);
    let mut sb = vec![0; 1024];
    put(&mut sb, 56, 0xef53);
    put32(&mut sb, 92, SPARSE_2);
    put32(&mut sb, 0x24c, last);
    let place = (1 + last * per) * 1024;
    write(&mut f, place, &sb).unwrap();
    write(&mut f, 1024, &sb).unwrap();
    let mut disk = Disk {
        sb,
        size: 1024,
        blocks: 1 + (last + 1) * per,
        held: 1 + (last + 1) * per,
        first: 1,
        per,
        ipg: 8,
        table: 1,
        count: last + 1,
        desc: 32,
        ratio: 1,
        seed: 0,
        unchecked: false,
        staged: BTreeMap::new(),
        copied: BTreeMap::new(),
        given: None,
        saved: None,
        kept: layout::Kept::default(),
        odd: Default::default(),
    };
    // By mke2fs, by the lower half, and by nothing. A wrong one stops it.
    for (named, good) in [(65535, true), (last & 65535, true), (0, true), (7, false)] {
        write(&mut f, place + 90, &(named as u16).to_le_bytes()).unwrap();
        let before = disk.sb.clone();
        disk.sb[120] += 1;
        assert_eq!(disk.commit(&mut f, &before, None).is_ok(), good, "{named}");
        let copy = read(&mut f, place, 1024).unwrap();
        assert_eq!(word(&copy, 90), if good { 65535 } else { named });
        assert_eq!(copy[120] == disk.sb[120], good);
    }
}
