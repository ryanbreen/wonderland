//! The options of -E.
use super::{length, plain};
use bu_uuid::Uuid;
use std::io::{Error, Result, Write};

#[derive(Default)]
pub struct Extended {
    pub stride: usize,
    pub stripe: usize,
    pub growth: Option<usize>,
    pub orphans: Option<usize>,
    pub owner: Option<(u32, u32)>,
    pub permissions: Option<usize>,
    pub seed: Option<Uuid>,
    pub test: bool,
    pub discard: Option<bool>,
    pub zeroed: bool,
    pub lazy_tables: Option<bool>,
    pub lazy_journal: Option<bool>,
}

const KNOWN: &str = "
Extended options are separated by commas, and may take an argument which
\tis set off by an equals ('=') sign.

Valid extended options are:
\tstride=<RAID per-disk data chunk in blocks>
\tstripe-width=<RAID stride * data disks in blocks>
\tresize=<resize maximum size in blocks>
\tlazy_itable_init=<0 to disable, 1 to enable>
\tlazy_journal_init=<0 to disable, 1 to enable>
\troot_owner=<uid of root dir>:<gid of root dir>
\troot_perms=<octal root directory permissions>
\torphan_file_size=<size of the orphan file>
\thash_seed=<UUID>
\ttest_fs
\tdiscard
\tnodiscard
\tassume_storage_prezeroed=<0 to disable, 1 to enable>
";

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
            "discard" => e.discard = Some(true),
            "nodiscard" => e.discard = Some(false),
            "lazy_itable_init" | "lazy_journal_init" | "assume_storage_prezeroed" => {
                match (name, switch()) {
                    (_, None) => fault(format!("Invalid {name} parameter: {text}")),
                    ("lazy_itable_init", on) => e.lazy_tables = on,
                    ("lazy_journal_init", on) => e.lazy_journal = on,
                    (_, on) => e.zeroed = on == Some(true),
                }
            }
            // What these ask for is how it is without them.
            "packed_meta_blocks" if text == "0" => {}
            "revision" if text == "1" => {}
            "mmp_update_interval"
            | "num_backup_sb"
            | "offset"
            | "packed_meta_blocks"
            | "revision"
            | "encoding"
            | "encoding_flags"
            | "quotatype"
            | "no_copy_xattrs" => {
                let text = format!("the extended option {name} is not supported");
                return Err(Error::other(text));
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
