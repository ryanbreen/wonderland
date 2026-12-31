//! The superblock, the journal, and the block of multiple mount protection,
//! as dumpe2fs shows them. The fields are those of the kernel.org ext4
//! documentation.
use super::layout::*;
use super::*;
use crate::crc::crc32c;

/// The names of the bits that are set. A bit without a name shows its number
/// behind `unknown`.
fn features(bits: usize, names: &[(usize, &str)], unknown: &str) -> Vec<String> {
    (0..32)
        .filter(|bit| bits >> bit & 1 != 0)
        .map(|bit| {
            names
                .iter()
                .find(|(n, _)| *n == bit)
                .map_or_else(|| format!("{unknown}{bit}"), |(_, name)| (*name).into())
        })
        .collect()
}
/// Which of the three words of the superblock has a feature, and its bit there.
pub fn feature(name: &str) -> Option<(usize, usize)> {
    // Older names of two features.
    let name = match name {
        "extents" => "extent",
        "resize_inode" | "resize-inode" => "resize_inode",
        name => name,
    };
    [COMPATIBLE, INCOMPATIBLE, READ_ONLY]
        .iter()
        .enumerate()
        .find_map(|(word, names)| {
            let (bit, _) = names.iter().find(|(_, known)| *known == name)?;
            Some((word, 1 << bit))
        })
}
/// The names of the features that Breenix reads and does not write, or nothing if this is none
/// of ext2, ext3, or ext4. One that it needs and that is absent has a circumflex before it, as
/// tune2fs(8) writes it. `needs_recovery` is not among them, because a mount replays the journal.
/// The second is whether an ext4 has its journal on another device, and the third whether there
/// is something left to replay.
pub fn unwritten(f: &File) -> Result<(Vec<String>, bool, bool)> {
    let mut sb = [0; 0xe8];
    f.read_exact_at(&mut sb, 1024)?;
    if word(&sb, 56) != 0xef53 {
        return Ok((Vec::new(), false, false));
    }
    // The first revision has no words of features.
    let has = |at| if long(&sb, 76) == 0 { 0 } else { long(&sb, at) };
    let (kept, needed, written) = (has(92), has(96), has(100));
    let filetype = needed & FILETYPE == 0;
    let absent = filetype.then(|| "^filetype".to_string());
    let old = [FILETYPE | NEEDS_RECOVERY, SPARSE | LARGE_FILE];
    let new = [
        META_BG | EXTENTS | WIDE | FLEX | SEED,
        HUGE_FILE | GROUP_SUMS | MANY_FOLDERS | EXTRA_SIZE | METADATA_SUMS,
    ];
    // An ext3 is written without a look at its journal.
    let ext4 = needed & !old[0] != 0 || written & !old[1] != 0;
    let orphans = if kept & JOURNAL != 0 { ORPHANS } else { 0 };
    let more = names([
        if ext4 {
            kept & (FAST_COMMIT | SNAPSHOTS)
        } else {
            0
        },
        needed & !(old[0] | new[0]),
        written & !(old[1] | new[1] | orphans),
    ]);
    // The inode of the journal tells, as the checker goes by it too.
    let elsewhere = kept & JOURNAL != 0 && long(&sb, 0xe0) == 0;
    Ok((
        absent.into_iter().chain(more).collect(),
        elsewhere,
        needed & NEEDS_RECOVERY != 0,
    ))
}
/// The names of the features of a superblock that are not among those of the
/// three words.
pub(super) fn missing(known: [usize; 3], sb: &[u8]) -> Vec<String> {
    names(std::array::from_fn(|i| long(sb, 92 + 4 * i) & !known[i]))
}
/// The names of the features that these three words have.
pub(super) fn names(bits: [usize; 3]) -> Vec<String> {
    let names = [COMPATIBLE, INCOMPATIBLE, READ_ONLY];
    (0..3)
        .flat_map(|i| features(bits[i], names[i], "FEATURE_"))
        .collect()
}
const COMPATIBLE: &[(usize, &str)] = &[
    (0, "dir_prealloc"),
    (1, "imagic_inodes"),
    (2, "has_journal"),
    (3, "ext_attr"),
    (4, "resize_inode"),
    (5, "dir_index"),
    (6, "lazy_bg"),
    (8, "snapshot_bitmap"),
    (9, "sparse_super2"),
    (10, "fast_commit"),
    (11, "stable_inodes"),
    (12, "orphan_file"),
];
const INCOMPATIBLE: &[(usize, &str)] = &[
    (0, "compression"),
    (1, "filetype"),
    (2, "needs_recovery"),
    (3, "journal_dev"),
    (4, "meta_bg"),
    (6, "extent"),
    (7, "64bit"),
    (8, "mmp"),
    (9, "flex_bg"),
    (10, "ea_inode"),
    (12, "dirdata"),
    (13, "metadata_csum_seed"),
    (14, "large_dir"),
    (15, "inline_data"),
    (16, "encrypt"),
    (17, "casefold"),
];
const READ_ONLY: &[(usize, &str)] = &[
    (0, "sparse_super"),
    (1, "large_file"),
    (3, "huge_file"),
    (4, "uninit_bg"),
    (5, "dir_nlink"),
    (6, "extra_isize"),
    (8, "quota"),
    (9, "bigalloc"),
    (10, "metadata_csum"),
    (11, "replica"),
    (12, "read-only"),
    (13, "project"),
    (14, "shared_blocks"),
    (15, "verity"),
    (16, "orphan_present"),
];
const MOUNT: &[(usize, &str)] = &[
    (0, "debug"),
    (1, "bsdgroups"),
    (2, "user_xattr"),
    (3, "acl"),
    (4, "uid16"),
    (8, "nobarrier"),
    (9, "block_validity"),
    (10, "discard"),
    (11, "nodelalloc"),
];
/// Why the kernel last marked the file system as damaged.
const REASONS: &[&str] = &[
    "UNKNOWN",
    "EIO",
    "ENOMEM",
    "EFSBADCRC",
    "EFSCORRUPTED",
    "ENOSPC",
    "ENOKEY",
    "EROFS",
    "EFBIG",
    "EEXIST",
    "ERANGE",
    "EOVERFLOW",
    "EBUSY",
    "ENOTDIR",
    "ENOTEMPTY",
    "ESHUTDOWN",
    "EFAULT",
];

fn list(names: &[String]) -> String {
    if names.is_empty() {
        "(none)".into()
    } else {
        names.join(" ")
    }
}
fn row(out: &mut impl Write, label: &str, value: impl std::fmt::Display) -> Result<()> {
    writeln!(out, "{label:<26}{value}")
}
/// A row whose value comes from the image.
fn text(out: &mut impl Write, label: &str, value: &[u8]) -> Result<()> {
    write!(out, "{label:<26}")?;
    out.write_all(&displayed(field(value)))?;
    writeln!(out)
}
/// Kilobytes, in the first unit that leaves fewer than four digits and a bit.
fn amount(mut kilobytes: usize, units: [&str; 5]) -> String {
    let mut unit = 0;
    while kilobytes >= 8192 && unit + 1 < units.len() {
        kilobytes = kilobytes.wrapping_add(512) >> 10;
        unit += 1;
    }
    format!("{kilobytes}{}", units[unit])
}
fn interval(seconds: usize) -> String {
    let mut parts = Vec::new();
    let mut rest = seconds;
    for (unit, label) in [(2592000, "month"), (604800, "week"), (86400, "day")] {
        let n = rest / unit;
        rest %= unit;
        if n != 0 {
            parts.push(format!("{n} {label}{}", if n == 1 { "" } else { "s" }))
        }
    }
    if rest != 0 {
        parts.push(format!(
            "{}:{:02}:{:02}",
            rest / 3600,
            rest / 60 % 60,
            rest % 60
        ));
    }
    if parts.is_empty() {
        "<none>".into()
    } else {
        parts.join(", ")
    }
}
fn uuid_at(b: &[u8], at: usize) -> Uuid {
    Uuid(b[at..at + 16].try_into().unwrap())
}
pub(super) fn date(zone: &Zone, seconds: usize) -> Result<String> {
    Timestamp::new(seconds as i64, 0)
        .and_then(|t| zone.format(t, "%a %b %e %T %Y"))
        .map_err(|_| bad())
}

/// When a filesystem was last mounted, or else made or changed, which is asked
/// about before it is replaced.
pub fn history(f: &mut File) -> Result<String> {
    let disk = Disk::open(
        f,
        How {
            unchecked: true,
            any: true,
            journal: true,
        },
    )?;
    let sb = &disk.sb;
    let time = |at, high| date(&zone(), long(sb, at) | (sb[high] as usize) << 32);
    Ok(if long(sb, 44) != 0 {
        let place = match field(&sb[136..200]) {
            b"" => String::new(),
            place => format!("on {} ", spelled(place)),
        };
        format!("last mounted {place}on {}", time(44, 0x275)?)
    } else if long(sb, 0x108) != 0 {
        format!("created on {}", time(0x108, 0x276)?)
    } else {
        format!("last modified on {}", time(48, 0x274)?)
    })
}

impl Disk {
    pub(super) fn header(&self, out: &mut impl Write) -> Result<()> {
        let sb = &self.sb;
        let zone = zone();
        // Eight more bits carry a time past 2106.
        let time = |at, high| long(sb, at) | (sb[high] as usize) << 32;
        for (label, bytes, fallback) in [
            ("Filesystem volume name:", &sb[120..136], "<none>"),
            ("Last mounted on:", &sb[136..200], "<not available>"),
        ] {
            if field(bytes).is_empty() {
                row(out, label, fallback)?;
            } else {
                text(out, label, bytes)?;
            }
        }
        let uuid = uuid_at(sb, 104);
        if uuid.0 == [0; 16] {
            row(out, "Filesystem UUID:", "<none>")?;
        } else {
            row(out, "Filesystem UUID:", uuid)?;
        }
        row(out, "Filesystem magic number:", "0xEF53")?;
        let dynamic = long(sb, 76) != 0;
        let revision = if dynamic { "dynamic" } else { "original" };
        let shown = format!("{} ({revision})", long(sb, 76));
        row(out, "Filesystem revision #:", shown)?;
        let mut names = features(self.compat(), COMPATIBLE, "FEATURE_C");
        names.extend(features(self.incompat(), INCOMPATIBLE, "FEATURE_I"));
        names.extend(features(self.restrict(), READ_ONLY, "FEATURE_R"));
        row(out, "Filesystem features:", list(&names))?;
        let flags = long(sb, 0x160);
        if flags != 0 {
            let mut shown = String::new();
            for (bit, name) in [
                (1, "signed_directory_hash "),
                (2, "unsigned_directory_hash "),
                (4, "test_filesystem "),
            ] {
                if flags & bit != 0 {
                    shown.push_str(name);
                }
            }
            if shown.is_empty() {
                shown.push_str("(none)");
            }
            row(out, "Filesystem flags:", shown)?;
        }
        let options = long(sb, 0x100);
        let mut names = features(options & !0x60, MOUNT, "MNTOPT_");
        let journal = ["", "_data", "_data_ordered", "_data_writeback"][options >> 5 & 3];
        if !journal.is_empty() {
            names.insert(0, format!("journal{journal}"));
        }
        row(out, "Default mount options:", list(&names))?;
        if sb[0x200] != 0 {
            text(out, "Mount options:", &sb[0x200..0x240])?;
        }
        let state = word(sb, 58);
        let clean = if state & 1 != 0 { "clean" } else { "not clean" };
        let errors = if state & 2 != 0 { " with errors" } else { "" };
        row(out, "Filesystem state:", format!("{clean}{errors}"))?;
        let behavior = match word(sb, 60) {
            1 => "Continue",
            2 => "Remount read-only",
            3 => "Panic",
            _ => "Unknown (continue)",
        };
        row(out, "Errors behavior:", behavior)?;
        let system = match long(sb, 72) {
            0 => "Linux",
            1 => "Hurd",
            2 => "Masix",
            3 => "FreeBSD",
            4 => "Lites",
            _ => "(unknown os)",
        };
        row(out, "Filesystem OS type:", system)?;
        row(out, "Inode count:", long(sb, 0))?;
        row(out, "Block count:", self.wide(4, 0x150))?;
        row(out, "Reserved block count:", self.wide(8, 0x154))?;
        let some = |out: &mut _, label, value: usize| match value {
            0 => Ok(()),
            _ => row(out, label, value),
        };
        some(out, "Overhead clusters:", long(sb, 0x248))?;
        row(out, "Free blocks:", self.wide(12, 0x158))?;
        row(out, "Free inodes:", long(sb, 16))?;
        row(out, "First block:", self.first)?;
        row(out, "Block size:", self.size)?;
        let clustered = self.restrict() & BIGALLOC != 0;
        let label = if clustered {
            "Cluster size:"
        } else {
            "Fragment size:"
        };
        row(out, label, 1024usize.wrapping_shl(long(sb, 28) as u32))?;
        if self.incompat() & WIDE != 0 {
            row(out, "Group descriptor size:", self.desc)?;
        }
        some(out, "Reserved GDT blocks:", word(sb, 206))?;
        row(out, "Blocks per group:", self.per)?;
        let label = if clustered {
            "Clusters per group:"
        } else {
            "Fragments per group:"
        };
        row(out, label, long(sb, 36))?;
        row(out, "Inodes per group:", self.ipg)?;
        row(out, "Inode blocks per group:", self.table)?;
        some(out, "RAID stride:", word(sb, 0x164))?;
        some(out, "RAID stripe width:", long(sb, 0x170))?;
        some(out, "First meta block group:", long(sb, 0x104))?;
        if sb[0x174] != 0 {
            row(
                out,
                "Flex block group size:",
                1usize.wrapping_shl(u32::from(sb[0x174])),
            )?;
        }
        if time(0x108, 0x276) > 0 {
            row(out, "Filesystem created:", date(&zone, time(0x108, 0x276))?)?;
        }
        let mounted = time(44, 0x275);
        if mounted == 0 {
            row(out, "Last mount time:", "n/a")?;
        } else {
            row(out, "Last mount time:", date(&zone, mounted)?)?;
        }
        row(out, "Last write time:", date(&zone, time(48, 0x274))?)?;
        row(out, "Mount count:", word(sb, 52))?;
        row(out, "Maximum mount count:", word(sb, 54) as i16)?;
        let checked = time(64, 0x277);
        row(out, "Last checked:", date(&zone, checked)?)?;
        let pause = long(sb, 68);
        let shown = format!("{pause} ({})", interval(pause));
        row(out, "Check interval:", shown)?;
        if pause > 0 {
            row(out, "Next check after:", date(&zone, checked + pause)?)?;
        }
        let written = long(sb, 0x178) | long(sb, 0x17c) << 32;
        if written != 0 {
            let shown = amount(written, [" kB", " MB", " GB", " TB", " PB"]);
            row(out, "Lifetime writes:", shown)?;
        }
        for (label, kind, at) in [
            ("Reserved blocks uid:", "user", 80),
            ("Reserved blocks gid:", "group", 82),
        ] {
            let id = word(sb, at) as u32;
            let name = match (id, kind) {
                (0, _) => Some(OsString::from("root")),
                (_, "user") => bu_sys::owner_name(id),
                _ => bu_sys::group_name(id),
            };
            write!(out, "{label:<26}{id} ({kind} ")?;
            out.write_all(name.as_deref().unwrap_or(OsStr::new("unknown")).as_bytes())?;
            writeln!(out, ")")?
        }
        if dynamic {
            row(out, "First inode:", long(sb, 84))?;
            row(out, "Inode size:", word(sb, 88))?;
            some(out, "Required extra isize:", word(sb, 0x15c))?;
            some(out, "Desired extra isize:", word(sb, 0x15e))?;
        }
        if sb[0xd0..0xe0] != [0; 16] {
            row(out, "Journal UUID:", uuid_at(sb, 0xd0))?;
        }
        some(out, "Journal inode:", long(sb, 0xe0))?;
        if long(sb, 0xe4) != 0 {
            row(out, "Journal device:", format!("0x{:04x}", long(sb, 0xe4)))?;
        }
        some(out, "First orphan inode:", long(sb, 0xe8))?;
        if sb[0xfc] != 0 || self.compat() & 32 != 0 {
            let hash = match sb[0xfc] {
                0 => "legacy".into(),
                1 => "half_md4".into(),
                2 => "tea".into(),
                n => format!("HASHALG_{n}"),
            };
            row(out, "Default directory hash:", hash)?;
        }
        if sb[0xec..0xfc] != [0; 16] {
            row(out, "Directory Hash Seed:", uuid_at(sb, 0xec))?;
        }
        match sb[0xfd] {
            0 => {}
            1 => row(out, "Journal backup:", "inode blocks")?,
            n => row(out, "Journal backup:", format!("type {n}"))?,
        }
        let backups = [long(sb, 0x24c), long(sb, 0x250)];
        if backups != [0; 2] {
            let mut shown = String::new();
            for n in backups.into_iter().filter(|&n| n != 0) {
                shown.push_str(&format!("{n} "));
            }
            row(out, "Backup block groups:", shown)?;
        }
        if long(sb, 0x180) != 0 {
            row(out, "Snapshot inode:", long(sb, 0x180))?;
            row(out, "Snapshot ID:", long(sb, 0x184))?;
            let reserved = long(sb, 0x188) | long(sb, 0x18c) << 32;
            row(out, "Snapshot reserved blocks:", reserved)?;
        }
        some(out, "Snapshot list head:", long(sb, 0x190))?;
        some(out, "FS Error count:", long(sb, 0x194))?;
        for (which, at, high, code) in [
            ("First", 0x198, 0x278, 0x27a),
            ("Last", 0x1cc, 0x279, 0x27b),
        ] {
            self.trouble(out, &zone, which, (at, high, code))?;
        }
        if self.incompat() & MMP != 0 {
            row(
                out,
                "MMP block number:",
                long(sb, 0x168) | long(sb, 0x16c) << 32,
            )?;
            row(out, "MMP update interval:", word(sb, 0x166))?;
        }
        some(out, "User quota inode:", long(sb, 0x240))?;
        some(out, "Group quota inode:", long(sb, 0x244))?;
        some(out, "Project quota inode:", long(sb, 0x26c))?;
        if self.has_sums() {
            let kind = if sb[0x175] == 1 { "crc32c" } else { "unknown" };
            row(out, "Checksum type:", kind)?;
            row(out, "Checksum:", format!("0x{:08x}", long(sb, 1020)))?;
        }
        if sb[0x258..0x268] != [0; 16] {
            row(out, "Encryption PW Salt:", uuid_at(sb, 0x258))?;
        }
        if self.incompat() & SEED != 0 {
            row(out, "Checksum seed:", format!("0x{:08x}", long(sb, 0x270)))?;
        }
        if self.incompat() & CASEFOLD != 0 {
            let name = match word(sb, 0x27c) {
                1 => "utf8-12.1".into(),
                n => format!("UNKNOWN_ENCODING_{n}"),
            };
            row(out, "Character encoding:", name)?;
        }
        if self.compat() & ORPHAN_FILE != 0 {
            row(out, "Orphan file inode:", long(sb, 0x280))?;
        }
        Ok(())
    }
    /// The first or the last error that the kernel met.
    fn trouble(
        &self,
        out: &mut impl Write,
        zone: &Zone,
        which: &str,
        (at, high, code): (usize, usize, usize),
    ) -> Result<()> {
        let sb = &self.sb;
        let time = long(sb, at) | (sb[high] as usize) << 32;
        if time == 0 {
            return Ok(());
        }
        row(out, &format!("{which} error time:"), date(zone, time)?)?;
        // The fields come in another order for the last error.
        let (node, block, function, line) = if which == "First" {
            (at + 4, at + 8, at + 16, at + 48)
        } else {
            (at + 4, at + 12, at + 20, at + 8)
        };
        text(
            out,
            &format!("{which} error function:"),
            &sb[function..function + 32],
        )?;
        row(out, &format!("{which} error line #:"), long(sb, line))?;
        if long(sb, node) != 0 {
            row(out, &format!("{which} error inode #:"), long(sb, node))?;
        }
        let block = long(sb, block) | long(sb, block + 4) << 32;
        if block != 0 {
            row(out, &format!("{which} error block #:"), block)?;
        }
        if sb[code] != 0 {
            let n = sb[code] as usize;
            let name = REASONS
                .get(n - 1)
                .map_or_else(|| format!("UNKNOWN_ERRCODE_{n}"), |name| (*name).into());
            row(out, &format!("{which} error err:"), name)?;
        }
        Ok(())
    }

    /// Show the journal, which is a file of this image, or all of it.
    pub(super) fn journal(&self, f: &mut File, out: &mut impl Write) -> Result<()> {
        let own = self.incompat() & JOURNAL_DEVICE == 0;
        let b = if own {
            let n = long(&self.sb, 0xe0);
            if self.compat() & JOURNAL == 0 || n == 0 {
                return Ok(());
            }
            let failed = |e| during(&e, "reading journal inode");
            let inode = self.inode(f, n).map_err(failed)?;
            let first = self.map(f, n, &inode).map_err(failed)?;
            let failed = |e| during(&e, "reading journal super block");
            let first = first
                .iter()
                .find(|run| run.place == files::Use::Data(0))
                .map_or(0, |run| run.block);
            self.block(f, first).map_err(failed)?
        } else {
            let at = (self.first + 1) * self.size;
            read(f, at, 1024).map_err(|e| during(&e, "reading journal superblock"))?
        };
        // The journal keeps its numbers with the highest byte first.
        let long = |at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        if long(0) != 0xc03b_3998 || !own && long(4) != 4 {
            return Err(if own {
                reported(b"Journal superblock magic number invalid!\n".to_vec(), 1)
            } else {
                Error::other("Couldn't find journal superblock magic numbers")
            });
        }
        let fast = self.compat() & FAST_COMMIT != 0;
        self.journal_head(&b, (own, fast), out)
    }
    /// Show what the superblock of a journal says. `own` says that the file system
    /// holds the journal, and `fast` that a part of it is kept for fast commits.
    pub(super) fn journal_head(
        &self,
        b: &[u8],
        (own, fast): (bool, bool),
        out: &mut impl Write,
    ) -> Result<()> {
        let long = |at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let (size, blocks) = (long(12), long(16));
        let (compat, incompat) = (long(36), long(40));
        let mut names = features(compat, &[(0, "journal_checksum")], "FEATURE_C");
        names.extend(features(
            incompat,
            &[
                (0, "journal_incompat_revoke"),
                (1, "journal_64bit"),
                (2, "journal_async_commit"),
                (3, "journal_checksum_v2"),
                (4, "journal_checksum_v3"),
            ],
            "FEATURE_I",
        ));
        names.extend(features(long(44), &[], "FEATURE_R"));
        row(out, "Journal features:", list(&names))?;
        let shown = amount(blocks * size / 1024, ["k", "M", "G", "T", "P"]);
        row(out, "Total journal size:", shown)?;
        if size != self.size {
            row(out, "Journal block size:", size)?;
        }
        let fast = if fast { kept_for_fast(b) } else { 0 };
        row(out, "Total journal blocks:", blocks)?;
        row(
            out,
            "Max transaction length:",
            (blocks as u32).wrapping_sub(fast as u32),
        )?;
        row(out, "Fast commit length:", fast)?;
        if long(20) != 1 {
            row(out, "Journal first block:", long(20))?;
        }
        row(out, "Journal sequence:", format!("0x{:08x}", long(24)))?;
        row(out, "Journal start:", long(28))?;
        let users = long(64);
        if !own || users > 1 {
            row(out, "Journal number of users:", users)?;
        }
        if !own || users > 1 {
            for i in 0..users.min(48) {
                let user = uuid_at(b, 256 + 16 * i);
                let label = if i == 0 { "Journal users:" } else { "" };
                if user.0 == [0; 16] {
                    row(out, label, "<none>")?;
                } else {
                    row(out, label, user)?;
                }
            }
        }
        if compat & 1 != 0 {
            row(out, "Journal checksum type:", "crc32")?;
        }
        if incompat & 0x18 != 0 {
            let kind = if b[0x50] == 4 { "crc32c" } else { "unknown" };
            row(out, "Journal checksum type:", kind)?;
            row(out, "Journal checksum:", format!("0x{:08x}", long(0xfc)))?;
        }
        if long(32) != 0 {
            row(out, "Journal errno:", long(32) as u32 as i32)?;
        }
        Ok(())
    }

    /// The block that keeps two hosts from mounting at once, if there is one.
    pub(super) fn protected(&self) -> Option<usize> {
        let at = long(&self.sb, 0x168) | long(&self.sb, 0x16c) << 32;
        Some(at).filter(|&at| at != 0 && self.incompat() & MMP != 0)
    }
    /// What it holds, or what is wrong with it.
    pub(super) fn protector(
        &self,
        f: &mut File,
        at: usize,
    ) -> std::result::Result<Vec<u8>, String> {
        let b = self.block(f, at).map_err(|e| match Fault::of(&e) {
            Some(fault) => fault.to_string(),
            None => "MMP: invalid block number".into(),
        })?;
        if self.verifies() && crc32c(self.seed, &b[..1020]) as usize != long(&b, 1020) {
            return Err("MMP block checksum does not match".into());
        }
        if long(&b, 0) != 0x4d_4d50 {
            return Err("MMP: invalid magic number".into());
        }
        Ok(b)
    }
    /// Show the block that keeps two hosts from mounting at once. One that is
    /// damaged is reported, and what follows it is shown all the same.
    pub(super) fn protection(
        &self,
        f: &mut File,
        out: &mut impl Write,
        path: &OsStr,
    ) -> Result<()> {
        let Some(at) = self.protected() else {
            return Ok(());
        };
        let b = match self.protector(f, at) {
            Ok(block) => block,
            Err(wrong) => {
                out.flush()?;
                let mut line =
                    format!("dumpe2fs: {wrong} reading MMP block {at} from '").into_bytes();
                line.extend_from_slice(path.as_bytes());
                line.extend_from_slice(b"'\n\n");
                return bu_sys::messages().write_all(&line);
            }
        };
        let b = &b;
        let time = long(b, 8) | long(b, 12) << 32;
        writeln!(out, "MMP_block:")?;
        writeln!(out, "    mmp_magic: 0x{:x}", long(b, 0))?;
        writeln!(out, "    mmp_check_interval: {}", word(b, 112))?;
        writeln!(out, "    mmp_sequence: 0x{:06x}", long(b, 4))?;
        writeln!(out, "    mmp_update_date: {}", date(&zone(), time)?)?;
        writeln!(out, "    mmp_update_time: {time}")?;
        for (label, bytes) in [("node", &b[16..80]), ("device", &b[80..112])] {
            write!(out, "    mmp_{label}_name: ")?;
            out.write_all(&displayed(field(bytes)))?;
            writeln!(out)?;
        }
        Ok(())
    }
}

/// How many blocks a journal with fast commits keeps for them.
pub(super) fn kept_for_fast(head: &[u8]) -> usize {
    // Without a number of their own, fast commits have 256 blocks.
    match u32::from_be_bytes(head[0x54..0x58].try_into().unwrap()) {
        0 => 256,
        n => n as usize,
    }
}
