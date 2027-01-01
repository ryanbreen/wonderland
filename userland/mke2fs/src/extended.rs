//! The options of -E.
use super::{length, plain};
use bu_uuid::Uuid;
use std::io::{Error, Result, Write};

#[derive(Default)]
pub struct Extended {
    /// The byte of the disk that the filesystem starts at.
    pub offset: Option<usize>,
    pub stride: usize,
    pub stripe: usize,
    pub growth: Option<usize>,
    pub packed: Option<bool>,
    /// Copies of the superblock that sparse_super2 keeps.
    pub copies: Option<usize>,
    /// Seconds between the signs that mmp has a host write.
    pub interval: Option<usize>,
    /// Whether names are in UTF-8 and their case does not count, and whether others are
    /// refused then.
    pub encoding: bool,
    pub strict: Option<bool>,
    pub orphans: Option<usize>,
    /// What the files of quota count.
    pub quotas: Option<[bool; 3]>,
    /// Whether the files of -d leave their extended attributes behind.
    pub plain: bool,
    pub owner: Option<(u32, u32)>,
    pub permissions: Option<usize>,
    pub seed: Option<Uuid>,
    pub test: bool,
    pub discard: Option<bool>,
    pub zeroed: bool,
    pub lazy_tables: Option<bool>,
    pub lazy_journal: Option<bool>,
}
/// Whether lists say that already, before all of them are known.
pub fn is_plain(lists: &[&str]) -> bool {
    let mut words = lists.iter().flat_map(|list| list.split(','));
    words.any(|word| word == "no_copy_xattrs")
}

/// Refuse a revision that no volume is made with.
pub fn revision(text: &str) -> Result<()> {
    Err(Error::other(match text.parse::<usize>() {
        Ok(1) => return Ok(()),
        Ok(0) => "revision 0 is not supported: it has no features at all".into(),
        Ok(high) => format!("Filesystem revision too high while trying to create revision {high}"),
        Err(_) => format!("bad revision level - {text}"),
    }))
}

const QUOTAS: [&str; 3] = ["usrquota", "grpquota", "prjquota"];
const KNOWN: &str = "
Extended options are separated by commas, and may take an argument which
\tis set off by an equals ('=') sign.

Valid extended options are:
\tmmp_update_interval=<interval>
\tnum_backup_sb=<0|1|2>
\tstride=<RAID per-disk data chunk in blocks>
\tstripe-width=<RAID stride * data disks in blocks>
\toffset=<offset to create the file system>
\tresize=<resize maximum size in blocks>
\tpacked_meta_blocks=<0 to disable, 1 to enable>
\tlazy_itable_init=<0 to disable, 1 to enable>
\tlazy_journal_init=<0 to disable, 1 to enable>
\troot_owner=<uid of root dir>:<gid of root dir>
\troot_perms=<octal root directory permissions>
\torphan_file_size=<size of the orphan file>
\thash_seed=<UUID>
\ttest_fs
\tno_copy_xattrs
\tdiscard
\tnodiscard
\tencoding=<encoding>
\tencoding_flags=<flags>
\tquotatype=<quota type(s) to be enabled>
\tassume_storage_prezeroed=<0 to disable, 1 to enable>
";

/// The offset that lists give, by which the size is known that the rest is about.
pub fn offset(lists: &[&str]) -> usize {
    let words = lists.iter().flat_map(|list| list.split(','));
    let mut offsets = words.filter_map(|word| word.strip_prefix("offset=")?.parse().ok());
    offsets.next_back().unwrap_or(0)
}

/// Read one or more lists, for a filesystem of this many blocks of a size.
pub fn parse(lists: &[&str], blocks: usize, size: usize) -> Result<Extended> {
    let mut e = Extended::default();
    let (mut faults, mut unknown) = (String::new(), Vec::new());
    let lists = lists.iter().filter(|list| !list.is_empty());
    for word in lists.flat_map(|list| list.split(',')) {
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word, None),
        };
        let text = value.unwrap_or_default();
        let number = || text.parse::<usize>().ok();
        // Without a value, a switch is on.
        let switch = || match text {
            "0" => Some(false),
            "1" => Some(true),
            _ if value.is_none() => Some(true),
            _ => None,
        };
        let mut fault = |what: String| faults += &format!("{what}\n");
        match name {
            "stride" => match number().filter(|&n| n <= 65535) {
                Some(n) => e.stride = n,
                None => fault(format!("Invalid stride parameter: {text}")),
            },
            "stripe-width" | "stripe_width" => match number().filter(|&n| n < 1 << 32) {
                Some(n) => e.stripe = n,
                None => fault(format!("Invalid stripe-width parameter: {text}")),
            },
            "offset" if value.is_some() => match number() {
                Some(n) => e.offset = Some(n),
                None => fault(format!("Invalid offset: {text}")),
            },
            // Either of these is in blocks, or in bytes where a unit follows.
            "resize" => match length(text, size).filter(|&n| n > 0) {
                Some(n) if n / size > blocks => e.growth = Some(n / size),
                Some(_) => {
                    fault("The resize maximum must be greater than the filesystem size.".into())
                }
                None => fault(format!("Invalid resize parameter: {text}")),
            },
            "orphan_file_size" => match length(text, size).filter(|&n| n >= size) {
                Some(n) => e.orphans = Some(n / size),
                None => fault(format!("Invalid size of orphan file {text}")),
            },
            "root_owner" => {
                e.owner = if value.is_none() {
                    Some((bu_sys::user_ids().0, bu_sys::real_gid()))
                } else {
                    text.split_once(':')
                        .and_then(|(u, g)| Some((u.parse().ok()?, g.parse().ok()?)))
                };
                if e.owner.is_none() {
                    fault(format!("Invalid root_owner: '{text}'"));
                }
            }
            "root_perms" => {
                e.permissions = usize::from_str_radix(text, 8).ok().filter(|&n| n <= 0o7777);
                if e.permissions.is_none() {
                    fault(format!("Invalid root_perms parameter: {text}"));
                }
            }
            "hash_seed" => {
                e.seed = Uuid::parse(text.as_bytes());
                if e.seed.is_none() {
                    fault(format!("Invalid hash seed: {text}"));
                }
            }
            "test_fs" => e.test = true,
            "no_copy_xattrs" => e.plain = true,
            "discard" => e.discard = Some(true),
            "nodiscard" => e.discard = Some(false),
            "lazy_itable_init"
            | "lazy_journal_init"
            | "packed_meta_blocks"
            | "assume_storage_prezeroed" => match (name, switch()) {
                (_, None) => fault(format!("Invalid {name} parameter: {text}")),
                ("lazy_itable_init", on) => e.lazy_tables = on,
                ("lazy_journal_init", on) => e.lazy_journal = on,
                ("packed_meta_blocks", on) => e.packed = on,
                (_, on) => e.zeroed = on == Some(true),
            },
            "num_backup_sb" => match number().filter(|&n| n < 3) {
                Some(n) => e.copies = Some(n),
                None => fault(format!("Invalid # of backup superblocks: {text}\n")),
            },
            "mmp_update_interval" => match number().filter(|&n| n <= 300) {
                Some(n) => e.interval = Some(n).filter(|&n| n > 0),
                None => fault(format!("Invalid mmp_update_interval: {text}\n")),
            },
            "encoding" => match text {
                "utf8" | "utf8-12.1" => e.encoding = true,
                _ => fault(format!("Invalid encoding: {text}")),
            },
            "encoding_flags" => match text {
                "strict" => e.strict = Some(true),
                "nostrict" => e.strict = Some(false),
                _ => fault(format!("Invalid encoding flag: {text}")),
            },
            // What this asks for is how it is without it.
            "revision" if value.is_some() => revision(text)?,
            "quotatype" if value.is_some() => {
                let mut quotas = [false; 3];
                for kind in text.split(':').filter(|kind| !kind.is_empty()) {
                    match QUOTAS.iter().position(|known| *known == kind) {
                        Some(kind) => quotas[kind] = true,
                        None => fault(format!("Failed to parse quota type at {kind}")),
                    }
                }
                e.quotas = Some(quotas);
            }
            _ => unknown.push(word),
        }
    }
    if !faults.is_empty() || !unknown.is_empty() {
        let unknown = unknown.join(",");
        return Err(plain(format!(
            "{faults}\nBad option(s) specified: {unknown}\n{KNOWN}"
        )));
    }
    if e.stride > 0 && !e.stripe.is_multiple_of(e.stride) {
        writeln!(
            bu_sys::messages(),
            "\nWarning: RAID stripe-width {} not an even multiple of stride {}.\n",
            e.stripe,
            e.stride
        )?;
    }
    Ok(e)
}
