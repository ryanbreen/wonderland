//! What -O, -j, and -J of tune2fs change: the features of a volume, some of which
//! need a file or other checksums.
use super::super::check::{NewJournal, Work};
use super::super::header::feature;
use super::super::layout::*;
use super::*;
use crate::crc::crc32c;
use crate::make::journal_blocks;
use crate::make::quota::FILES;

const EXTRA_FIELDS: usize = 1 << 6;
/// The kernel mounts it only for reading.
const FROZEN: usize = 1 << 12;
/// What can be set and cleared, by the words of the superblock.
const SETTABLE: [usize; 3] = [
    JOURNAL | INDEXES | FAST_COMMIT | ORPHAN_FILE | STABLE_INODES,
    FILETYPE | EXTENTS | FLEX | SEED | LARGE_FOLDERS | MMP | EA_INODES | ENCRYPT | CASEFOLD,
    LARGE_FILE
        | HUGE_FILE
        | GROUP_SUMS
        | MANY_FOLDERS
        | EXTRA_FIELDS
        | FROZEN
        | QUOTA
        | PROJECT
        | METADATA_SUMS
        | VERITY,
];
const CLEARABLE: [usize; 3] = [
    JOURNAL | INDEXES | FAST_COMMIT | ORPHAN_FILE | RESIZE,
    FILETYPE | SEED | MMP,
    LARGE_FILE | HUGE_FILE | MANY_FOLDERS | EXTRA_FIELDS | FROZEN | QUOTA | PROJECT | METADATA_SUMS,
];
/// Files or directories have to be looked at after one of these was cleared.
const CHECKED: [usize; 3] = [RESIZE, FILETYPE, LARGE_FILE | HUGE_FILE];

/// The message about the first of these bits in a word of the superblock.
fn unsupported(on: bool, (word, bits): (usize, usize)) -> Error {
    let mut all = [0; 3];
    all[word] = bits;
    let what = if on { "Setting" } else { "Clearing" };
    let names = super::super::header::names(all);
    let name = names.first().map_or("", |name| name);
    let text = format!("{what} filesystem feature '{name}' not supported.\n");
    reported(text.into_bytes(), 1)
}

const QUOTA_OPTIONS: &str = "
Bad quota options specified.

Following valid quota options are available (pass by separating with comma):
\t[^]usr[quota]
\t[^]grp[quota]
\t[^]prj[quota]


";
const JOURNAL_OPTIONS: &str = "
Bad journal options specified.

Journal options are separated by commas, and may take an argument which
\tis set off by an equals ('=') sign.

Valid journal options are:
\tsize=<journal size in megabytes>
\tdevice=<journal device>
\tlocation=<journal location>
\tfast_commit_size=<fast commit area size in kilobytes>

The journal size must be between 1024 and 10240000 filesystem blocks.

";

/// What is said of a new journal.
#[derive(Clone, Default)]
struct Wish {
    megabytes: Option<usize>,
    /// Where it begins: a block, or a byte if there is a unit.
    from: Option<(usize, bool)>,
    /// How many KiB of it are for fast commits.
    fast: Option<usize>,
    /// The device that has it.
    device: Option<OsString>,
}
#[derive(Default)]
pub(in crate::admin) struct Wanted {
    /// Which features to have or not to have, in the order of the command line.
    features: Option<Vec<(usize, usize, bool)>>,
    /// A new journal.
    journal: Option<Wish>,
    /// Which files of quota to have or not to have.
    quotas: [Option<bool>; 3],
    /// How long a new file for the list of orphans is: blocks, or bytes if that says so.
    pub orphans: Option<(usize, bool)>,
    /// How often -f was given.
    pub force: usize,
}
impl Wanted {
    pub fn features(&mut self, text: &str) -> Result<()> {
        if self.features.is_some() {
            return Err(usage("-O may only be specified once"));
        }
        let wrong = || {
            let shown = spelled(text.as_bytes());
            let shown = format!("Invalid filesystem option set: {shown}\n");
            reported(shown.into_bytes(), 1)
        };
        let mut list = Vec::new();
        for word in text.split([',', ' ']) {
            let (on, name) = match word.strip_prefix(['^', '-']) {
                Some(name) => (false, name),
                None => (true, word.strip_prefix('+').unwrap_or(word)),
            };
            let (word, bit) = feature(name).ok_or_else(wrong)?;
            list.push((word, bit, on));
        }
        self.features = Some(list);
        Ok(())
    }
    pub fn quotas(&mut self, text: &str) -> Result<()> {
        for word in text.split(',').filter(|word| !word.is_empty()) {
            let name = word.strip_prefix('^').unwrap_or(word);
            let kind = ["usr", "grp", "prj"]
                .iter()
                .position(|&known| name.strip_suffix("quota").unwrap_or(name) == known);
            let kind = kind.ok_or_else(|| reported(QUOTA_OPTIONS.into(), 1))?;
            self.quotas[kind] = Some(name == word);
        }
        Ok(())
    }
    /// Which of these files are to be made, and which are to go.
    fn quota_work(
        &self,
        disk: &Disk,
        (was, bits): (usize, &mut usize),
    ) -> Result<[Option<bool>; 3]> {
        let mut wanted = self.quotas;
        let has = FILES.map(|(_, _, at)| was & QUOTA != 0 && long(&disk.sb, at) != 0);
        if was & !*bits & QUOTA != 0 {
            if wanted != [None; 3] {
                writeln!(
                    bu_sys::messages(),
                    "\nWarning: '^quota' option overrides '-Q'arguments."
                )?;
            }
            wanted = [Some(false); 3];
        } else if *bits & !was & QUOTA != 0 && wanted == [None; 3] {
            wanted = [Some(true), Some(true), None];
        }
        if (was ^ *bits) & PROJECT != 0 {
            wanted[2] = Some(*bits & PROJECT != 0);
        }
        if wanted[2] == Some(true) && disk.inode_bytes() < 256 {
            let text = "Cannot enable project feature; inode size too small.\n";
            return Err(reported(text.into(), 1));
        }
        let work = std::array::from_fn(|kind| wanted[kind].filter(|&on| on != has[kind]));
        let after = |kind: usize| work[kind].unwrap_or(has[kind]);
        if self.quotas != [None; 3] || (was ^ *bits) & (QUOTA | PROJECT) != 0 {
            *bits &= !QUOTA;
            *bits |= if (0..3).any(after) { QUOTA } else { 0 };
        }
        // Files can have projects without one that counts them.
        match work[2] {
            Some(true) => *bits |= PROJECT,
            Some(false) => *bits &= !PROJECT,
            None if self.quotas[2] == Some(false) => *bits &= !PROJECT,
            None => {}
        }
        Ok(work)
    }
    /// Whether the list of files that wait for their end goes, by itself or with the
    /// journal.
    pub fn drops_orphans(&self) -> bool {
        let gone =
            |f: &(usize, usize, bool)| !f.2 && f.0 == 0 && f.1 & (JOURNAL | ORPHAN_FILE) != 0;
        self.features.iter().flatten().any(gone)
    }
    /// Whether the journal goes.
    pub fn drops_journal(&self) -> bool {
        let list = self.features.iter().flatten();
        let last = list.filter(|f| f.0 == 0 && f.1 & JOURNAL != 0).last();
        last.is_some_and(|f| !f.2)
    }
    pub fn journal(&mut self, text: Option<&str>) -> Result<()> {
        let Some(text) = text else {
            self.journal.get_or_insert_default();
            return Ok(());
        };
        let wrong = || reported(JOURNAL_OPTIONS.into(), 1);
        let wish = self.journal.get_or_insert_default();
        for word in text.split(',') {
            let (name, value) = word.split_once('=').ok_or_else(wrong)?;
            let number = || {
                value
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(wrong)
            };
            match name {
                "size" => wish.megabytes = Some(number()?),
                "fast_commit_size" => wish.fast = Some(number()?),
                "location" => wish.from = Some(location(value).ok_or_else(wrong)?),
                "device" if !value.is_empty() => wish.device = Some(value.into()),
                _ => return Err(wrong()),
            }
        }
        Ok(())
    }

    /// Change the bits in the superblock, and tell what is to be done for them.
    pub fn apply(
        &self,
        disk: &mut Disk,
        place: (&OsStr, bool),
        out: &mut impl Write,
    ) -> Result<Work> {
        let (path, mounted) = place;
        let was = [disk.compat(), disk.incompat(), disk.restrict()];
        let mut bits = was;
        for &(word, bit, on) in self.features.iter().flatten() {
            if (word, bit) == (1, WIDE) {
                if on != (was[1] & WIDE != 0) {
                    let (flag, how) = if on {
                        ('b', "enable")
                    } else {
                        ('s', "disable")
                    };
                    let path = spelled(path.as_bytes());
                    writeln!(
                        bu_sys::messages(),
                        "Please run `resize2fs -{flag} {path}' to {how} 64-bit mode."
                    )?;
                }
            } else if on {
                bits[word] |= bit;
            } else {
                bits[word] &= !bit;
            }
        }
        let sums = disk.has_sums();
        if bits[2] & METADATA_SUMS != 0 {
            // These take the place of the older ones.
            bits[2] &= !GROUP_SUMS;
        } else if sums {
            // Groups say which of their inodes were never used, which needs a checksum.
            bits[2] |= GROUP_SUMS;
            bits[1] &= !SEED;
        }
        // A wish that cannot be done is a mistake also where the disk is that way already.
        for &(word, bit, on) in self.features.iter().flatten() {
            // What ours does not change here is refused below, where it would change.
            let known = match (on, word) {
                (true, 2) => SETTABLE[2] | SPARSE,
                (true, _) => SETTABLE[word],
                (false, 1) => CLEARABLE[1] | FLEX | CASEFOLD,
                (false, 2) => CLEARABLE[2] | GROUP_SUMS,
                (false, _) => CLEARABLE[word],
            };
            if (word, bit) != (1, WIDE) && bit & !known != 0 {
                return Err(unsupported(on, (word, bit)));
            }
        }
        let mut work = Work {
            quotas: self.quota_work(disk, (was[2], &mut bits[2]))?,
            ..Work::default()
        };
        let on: [usize; 3] = std::array::from_fn(|i| bits[i] & !was[i]);
        let off: [usize; 3] = std::array::from_fn(|i| was[i] & !bits[i]);
        // One kind of checksums of the groups follows the other.
        let follows = (was[2] ^ bits[2]) & METADATA_SUMS != 0;
        for (changed, known, on) in [(off, CLEARABLE, false), (on, SETTABLE, true)] {
            let mut unknown: [usize; 3] = std::array::from_fn(|i| changed[i] & !known[i]);
            if follows {
                unknown[2] &= !GROUP_SUMS;
            }
            if let Some(word) = unknown.iter().position(|&bits| bits != 0) {
                return Err(unsupported(on, (word, unknown[word])));
            }
        }
        // Blocks of an index have checksums that are none for blocks of names.
        work.flat = off[0] & INDEXES != 0 && sums;
        if on[2] & METADATA_SUMS != 0 && bits[1] & EXTENTS == 0 {
            writeln!(
                out,
                "Extents are not enabled.  The file extent tree can be checksummed, whereas \
                 block maps cannot.  Not enabling extents reduces the coverage of metadata \
                 checksumming.  Re-run with -O extent to rectify."
            )?;
        }
        let wide = self.features.iter().flatten().any(|&f| f == (1, WIDE, true));
        if on[2] & METADATA_SUMS != 0 && bits[1] & WIDE == 0 && !wide {
            writeln!(
                out,
                "64-bit filesystem support is not enabled.  The larger fields afforded by \
                 this feature enable full-strength checksumming.  Run resize2fs -b to rectify."
            )?;
        }
        if on[1] & MMP != 0 {
            let seconds = match word(&disk.sb, 0x166) {
                0 => 5,
                n => n,
            };
            writeln!(
                out,
                "Multiple mount protection has been enabled with update interval {seconds}s."
            )?;
            work.protect = Some(path.into());
        }
        work.unprotect = off[1] & MMP != 0;
        work.all_sums = follows;
        if on[1] & SEED != 0 && bits[2] & METADATA_SUMS == 0 {
            let text = "Setting feature 'metadata_csum_seed' is only supported\non filesystems with the metadata_csum feature enabled.\n";
            return Err(reported(text.into(), 1));
        }
        if on[1] & SEED != 0 {
            // They start from a number of their own.
            let seed = disk.seed as usize;
            put32(&mut disk.sb, 0x270, seed);
        } else if off[1] & SEED != 0 {
            // They start from the UUID again.
            put32(&mut disk.sb, 0x270, 0);
            if crc32c(u32::MAX, &disk.sb[104..120]) != disk.seed {
                work.all_sums = true;
                fixed_seed(disk)?;
            }
        }
        if follows {
            // The kind of the checksums, of which there is one.
            disk.sb[0x175] = u8::from(!sums);
        }
        // Entries of directories get the type of their file with it.
        let mut checked = on[1] & FILETYPE != 0 || (0..3).any(|i| off[i] & CHECKED[i] != 0);
        work.sums = on[2] & GROUP_SUMS != 0 || work.all_sums;
        work.no_journal = off[0] & JOURNAL != 0;
        let listed = was[0] & ORPHAN_FILE != 0;
        work.no_orphans = off[0] & ORPHAN_FILE != 0;
        let mut size = self.journal.clone();
        if on[0] & JOURNAL != 0 {
            size.get_or_insert_default();
        } else if size.is_some() && bits[0] & JOURNAL != 0 {
            return Err(reported(
                b"The filesystem already has a journal.\n".into(),
                1,
            ));
        }
        if size.is_none() && bits[0] & JOURNAL == 0 {
            if on[0] & ORPHAN_FILE != 0 {
                let text = "orphan_file feature can be set only for filesystems with journal.\n";
                return Err(reported(text.into(), 1));
            }
            // The kernel does not use the list without a journal, and e2fsck finds
            // fault with it.
            work.no_orphans |= listed && work.no_journal;
        }
        if on[0] & ORPHAN_FILE != 0 {
            let usual = crate::make::orphan_blocks(disk.blocks);
            let given = self
                .orphans
                .map(|(n, bytes)| if bytes { n.div_ceil(disk.size) } else { n });
            work.orphans = Some(given.unwrap_or(usual));
        }
        if mounted && (checked || work != Work::default() || size.is_some()) {
            let names = super::super::header::names(std::array::from_fn(|i| on[i] | off[i]));
            let name = match names.first() {
                _ if work.quotas != [None; 3] => "quota",
                Some(name) if size.is_none() => name,
                _ => "has_journal",
            };
            let text = format!(
                "The {name} feature may only be changed when the filesystem is unmounted.\n"
            );
            return Err(reported(text.into_bytes(), 1));
        }
        if work.no_journal && self.detach(disk, &mut work, out)? {
            let alone = Work {
                no_journal: true,
                apart: work.apart.clone(),
                no_orphans: listed,
                ..Work::default()
            };
            if work != alone || off[0] & ORPHAN_FILE != 0 || size.is_some() {
                return Err(refused(
                    "without the changes that the journal holds, the filesystem needs a check: \
                     clear only has_journal, and run e2fsck -f before anything else",
                ));
            }
            // The check takes the list of orphans away as well.
            (work.no_orphans, work.given_up) = (false, true);
            bits[1] &= !NEEDS_RECOVERY;
        }
        if work.no_orphans && (disk.restrict() & ORPHANS != 0 || long(&disk.sb, 0xe8) != 0) {
            return Err(refused(
                "files that were deleted while they were open wait for their end: run e2fsck first",
            ));
        }
        if (0..3).any(|i| on[i] != 0) && long(&disk.sb, 76) == 0 {
            // The first revision has no features.
            for (at, value) in [(76, 1), (84, 11)] {
                put32(&mut disk.sb, at, value);
            }
            put(&mut disk.sb, 88, 128);
        }
        if on[0] & INDEXES != 0 && disk.sb[0xec..0xfc] == [0; 16] {
            // Nobody may know which names get the same hash.
            disk.sb[0xec..0xfc].copy_from_slice(&Uuid::v4(random()?).0);
            disk.sb[0xfc] = 1;
        }
        if on[1] & CASEFOLD != 0 {
            // Names are of UTF-8, and what is none is allowed.
            put32(&mut disk.sb, 0x27c, 1);
        }
        if on[1] & ENCRYPT != 0 {
            // AES-256-XTS for contents, and AES-256-CTS for names.
            put32(&mut disk.sb, 0x254, 0x0401);
        }
        // The files bring the bits of these.
        let made = [JOURNAL | ORPHAN_FILE, 0, 0];
        for i in 0..3 {
            put32(&mut disk.sb, 92 + 4 * i, bits[i] & !(on[i] & made[i]));
        }
        checked |= work.given_up;
        if checked {
            let state = word(&disk.sb, 58) & !1;
            put(&mut disk.sb, 58, state);
            writeln!(out, "\nPlease run e2fsck -f on the filesystem.\n")?;
        }
        if let Some(wish) = size {
            match &wish.device {
                Some(device) => {
                    work.apart = Some((join(disk, device, out)?, vec![0; 16]));
                }
                None => work.journal = blocks(disk, &wish, bits[0] & FAST_COMMIT != 0, out)?,
            }
        }
        Ok(work)
    }
    /// A journal on another device keeps the changes and a list of who uses it. The answer
    /// says whether changes are lost.
    fn detach(&self, disk: &Disk, work: &mut Work, out: &mut impl Write) -> Result<bool> {
        if !disk.journal_is_elsewhere() {
            return Ok(false);
        }
        let holds = disk.incompat() & NEEDS_RECOVERY != 0;
        if holds && self.force < 2 {
            return Err(refused(
                "the journal on another device holds changes, which are lost without it: -f -f gives them up",
            ));
        }
        match Apart::with(&disk.sb[0xd0..0xe0]) {
            Some(place) => work.apart = Some((place, disk.sb[104..120].to_vec())),
            None if self.force == 0 => {
                return Err(refused(
                    "the journal is on another device, which is not found, and still names this filesystem: -f gives it up",
                ));
            }
            None => {}
        }
        writeln!(out, "Journal removed")?;
        Ok(holds)
    }
}
/// Refuse a volume where values of attributes have files of their own, whose hashes start from
/// the same number as the checksums.
pub(super) fn fixed_seed(disk: &Disk) -> Result<()> {
    if disk.incompat() & EA_INODES != 0 {
        return Err(refused(
            "values of attributes that lie in inodes of their own have hashes that start from the UUID",
        ));
    }
    Ok(())
}
/// Where a journal begins, by a block or by the byte in it.
pub fn location(text: &str) -> Option<(usize, bool)> {
    let digits = text.trim_end_matches(|c: char| !c.is_ascii_digit());
    let n = digits.parse::<usize>().ok()?;
    let log = match text[digits.len()..].to_ascii_lowercase().as_str() {
        "" => return Some((n, false)),
        "k" => 10,
        "m" => 20,
        "g" => 30,
        "t" => 40,
        _ => return None,
    };
    Some((n.checked_mul(1 << log)?, true))
}
/// Have a journal on another device be that of the volume.
fn join(disk: &mut Disk, device: &OsStr, out: &mut impl Write) -> Result<PathBuf> {
    let shown = spelled(device.as_bytes());
    let place =
        Apart::place(device).ok_or_else(|| refused(format!("Unable to resolve '{shown}'")))?;
    let shown = spelled(place.as_os_str().as_bytes());
    let failed = |e: Error| {
        let why = bu_diag::file_error(&e);
        refused(format!("{why} \n\twhile trying to open journal on {shown}"))
    };
    let journal = Apart::open(&place, disk.size).map_err(failed)?;
    journal
        .check_for(disk.sb[104..120].try_into().unwrap())
        .map_err(failed)?;
    writeln!(out, "Creating journal on device {shown}: done")?;
    let sb = &mut disk.sb;
    let features = long(sb, 92) | JOURNAL;
    put32(sb, 92, features);
    sb[0xd0..0xe0].copy_from_slice(&journal.uuid);
    put32(sb, 0xe0, 0);
    put32(sb, 0xe4, journal.number);
    sb[0xfd] = 0;
    Ok(place)
}
/// The blocks of a new journal.
fn blocks(
    disk: &Disk,
    wish: &Wish,
    fast: bool,
    out: &mut impl Write,
) -> Result<Option<NewJournal>> {
    write!(out, "Creating journal inode: ")?;
    let wrong = |text: String| Err(reported(text.into_bytes(), 1));
    let Some(usual) = journal_blocks(disk.blocks) else {
        let text = "\nFilesystem too small for a journal\n\ntune2fs: Journal must be at least 1024 blocks \n\twhile trying to create journal file\n";
        return wrong(text.into());
    };
    let mut count = usual;
    if let Some(size) = wish.megabytes {
        count = size.saturating_mul(1 << 20) / disk.size;
        if !(1024..=10_240_000).contains(&count) {
            return wrong(format!(
                "\nThe total requested journal size is {count} blocks; it must be\nbetween 1024 and 10240000 blocks.  Aborting.\n"
            ));
        }
    }
    let kept = wish
        .fast
        .map(|n| n.saturating_mul(1024).div_ceil(disk.size));
    let fast = if fast { kept.unwrap_or(count / 64) } else { 0 };
    if count.saturating_add(fast) > disk.wide(12, 0x158) / 2 {
        return wrong("\nTotal journal size too big for filesystem.\n".into());
    }
    let from = wish
        .from
        .map(|(at, bytes)| if bytes { at / disk.size } else { at });
    if from.is_some_and(|at| at < disk.first || at >= disk.blocks) {
        return wrong("\nThe location of the journal is not in the filesystem.\n".into());
    }
    Ok(Some(NewJournal {
        count: count + fast,
        fast,
        from,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::super::check::tests::image;
    use super::super::super::run;
    use super::*;
    use crate::Format;
    use std::ffi::OsString;

    /// The bytes after tune2fs, and whether it was done.
    fn tuned(name: &str, all: &[u8], args: &[&str]) -> (Vec<u8>, bool) {
        let path = std::env::temp_dir().join(format!("bu-ext2-{name}-{}", std::process::id()));
        std::fs::write(&path, all).unwrap();
        let mut words: Vec<OsString> = args.iter().map(OsString::from).collect();
        words.push(path.clone().into());
        let done = run("tune2fs", "", &words, &mut std::io::sink()).is_ok();
        let all = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        (all, done)
    }

    #[test]
    fn a_change_asks_the_backups_first_and_keeps_what_it_was_not_asked_for() {
        let options = Format {
            inode: 256,
            per: Some(1024),
            restrict: SPARSE | PROJECT,
            ..Format::default()
        };
        let mut f = image("tuned", options);
        let good = read(&mut f, 0, 4 << 20).unwrap();
        let bits = |all: &[u8]| long(&all[1024..2048], 100) & (PROJECT | QUOTA);
        for (args, left) in [
            (&["-L", "x"][..], PROJECT),
            (&["-O", "dir_nlink"], PROJECT),
            (&["-Q", "usrquota"], PROJECT | QUOTA),
            (&["-Q", "^prjquota"], 0),
            (&["-O", "^project"], 0),
        ] {
            let (all, done) = tuned("kept", &good, args);
            assert!(done && bits(&all) == left, "{args:?}");
        }
        assert!(tuned("journal", &good, &["-j"]).1);
        // The backup in the group 1 is none.
        let mut bad = good.clone();
        bad[(1 + 1024) * 1024 + 56] ^= 1;
        for args in [["-j"].as_slice(), &["-Q", "usrquota"], &["-L", "x"]] {
            let (all, done) = tuned("backup", &bad, args);
            assert!(!done && all == bad, "{args:?}");
        }
    }

    /// A journal on another device that is gone, with changes in it.
    #[test]
    fn a_lost_journal_is_given_up_when_asked_twice() {
        let options = Format {
            compat: JOURNAL,
            restrict: SPARSE,
            ..Format::default()
        };
        let mut f = image("elsewhere", options);
        let mut all = read(&mut f, 0, 4 << 20).unwrap();
        let sb = &mut all[1024..2048];
        sb[0xd0..0xe0].fill(7);
        put32(sb, 0xe0, 0);
        put32(sb, 0xe4, 0x700);
        let bits = long(sb, 96) | NEEDS_RECOVERY;
        put32(sb, 96, bits);
        for args in [
            &["-L", "x"][..],
            &["-O", "^has_journal"],
            &["-f", "-O", "^has_journal"],
            &["-f", "-f", "-O", "^has_journal,quota"],
        ] {
            let (now, done) = tuned("held", &all, args);
            assert!(!done && now == all, "{args:?}");
        }
        let (now, done) = tuned("given", &all, &["-f", "-f", "-O", "^has_journal"]);
        let sb = &now[1024..2048];
        assert!(done && long(sb, 92) & JOURNAL == 0 && long(sb, 96) & NEEDS_RECOVERY == 0);
        assert!(sb[0xd0..0xe8].iter().all(|&b| b == 0) && word(sb, 58) & 1 == 0);
    }
}
