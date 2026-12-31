//! The fields of the superblock and of the descriptors of groups that can be set by name: see
//! "Super Block" and "Block Group Descriptors" in the kernel.org ext4 documentation.
use super::super::super::tune::random;
use super::change::time;
use super::*;
use crate::crc::{group_sum, group_sum_16};

/// How a field is set.
enum Field {
    /// A number, by its place and its bytes.
    Number(usize, usize),
    /// A number whose upper half lies apart: the places of both, and the bytes of each.
    Halves(usize, usize, usize),
    /// A number that can be below zero.
    Signed(usize, usize),
    /// Seconds, with the place of the byte that holds what goes beyond 32 bits.
    Time(usize, usize),
    Text(usize, usize),
    Id(usize),
    /// How names are hashed.
    Hash(usize),
    /// Which letters are the same in capitals.
    Letters(usize),
    /// So many numbers of so many bytes.
    List(usize, usize, usize),
}
use Field::*;

/// The fields of the superblock, in the order of the original's list.
const SUPER: &[(&str, Field)] = &[
    ("inodes_count", Number(0, 4)),
    ("blocks_count", Halves(4, 0x150, 4)),
    ("r_blocks_count", Halves(8, 0x154, 4)),
    ("free_blocks_count", Halves(0xc, 0x158, 4)),
    ("free_inodes_count", Number(0x10, 4)),
    ("first_data_block", Number(0x14, 4)),
    ("log_block_size", Number(0x18, 4)),
    ("log_cluster_size", Signed(0x1c, 4)),
    ("blocks_per_group", Number(0x20, 4)),
    ("clusters_per_group", Number(0x24, 4)),
    ("inodes_per_group", Number(0x28, 4)),
    ("mtime", Time(0x2c, 0x275)),
    ("wtime", Time(0x30, 0x274)),
    ("mnt_count", Number(0x34, 2)),
    ("max_mnt_count", Signed(0x36, 2)),
    ("state", Number(0x3a, 2)),
    ("errors", Number(0x3c, 2)),
    ("minor_rev_level", Number(0x3e, 2)),
    ("lastcheck", Time(0x40, 0x277)),
    ("checkinterval", Number(0x44, 4)),
    ("creator_os", Number(0x48, 4)),
    ("rev_level", Number(0x4c, 4)),
    ("def_resuid", Number(0x50, 2)),
    ("def_resgid", Number(0x52, 2)),
    ("first_ino", Number(0x54, 4)),
    ("inode_size", Number(0x58, 2)),
    ("block_group_nr", Number(0x5a, 2)),
    ("feature_compat", Number(0x5c, 4)),
    ("feature_incompat", Number(0x60, 4)),
    ("feature_ro_compat", Number(0x64, 4)),
    ("uuid", Id(0x68)),
    ("volume_name", Text(0x78, 16)),
    ("last_mounted", Text(0x88, 64)),
    ("algorithm_usage_bitmap", Number(0xc8, 4)),
    ("prealloc_blocks", Number(0xcc, 1)),
    ("prealloc_dir_blocks", Number(0xcd, 1)),
    ("reserved_gdt_blocks", Number(0xce, 2)),
    ("journal_uuid", Id(0xd0)),
    ("journal_inum", Number(0xe0, 4)),
    ("journal_dev", Number(0xe4, 4)),
    ("last_orphan", Number(0xe8, 4)),
    ("hash_seed", Id(0xec)),
    ("def_hash_version", Hash(0xfc)),
    ("jnl_backup_type", Number(0xfd, 1)),
    ("desc_size", Number(0xfe, 2)),
    ("default_mount_opts", Number(0x100, 4)),
    ("first_meta_bg", Number(0x104, 4)),
    ("mkfs_time", Time(0x108, 0x276)),
    ("jnl_blocks", List(0x10c, 4, 17)),
    ("min_extra_isize", Number(0x15c, 2)),
    ("want_extra_isize", Number(0x15e, 2)),
    ("flags", Number(0x160, 4)),
    ("raid_stride", Number(0x164, 2)),
    ("mmp_interval", Number(0x166, 2)),
    ("mmp_block", Number(0x168, 8)),
    ("raid_stripe_width", Number(0x170, 4)),
    ("log_groups_per_flex", Number(0x174, 1)),
    ("kbytes_written", Number(0x178, 8)),
    ("snapshot_inum", Number(0x180, 4)),
    ("snapshot_id", Number(0x184, 4)),
    ("snapshot_r_blocks_count", Number(0x188, 8)),
    ("snapshot_list", Number(0x190, 4)),
    ("mount_opts", Text(0x200, 64)),
    ("usr_quota_inum", Number(0x240, 4)),
    ("grp_quota_inum", Number(0x244, 4)),
    ("prj_quota_inum", Number(0x26c, 4)),
    ("overhead_clusters", Number(0x248, 4)),
    ("backup_bgs", List(0x24c, 4, 2)),
    ("checksum", Number(1020, 4)),
    ("checksum_type", Number(0x175, 1)),
    ("encryption_level", Number(0x176, 1)),
    ("error_count", Number(0x194, 4)),
    ("first_error_time", Time(0x198, 0x278)),
    ("first_error_ino", Number(0x19c, 4)),
    ("first_error_block", Number(0x1a0, 8)),
    ("first_error_func", Text(0x1a8, 32)),
    ("first_error_line", Number(0x1c8, 4)),
    ("last_error_time", Time(0x1cc, 0x279)),
    ("last_error_ino", Number(0x1d0, 4)),
    ("last_error_block", Number(0x1d8, 8)),
    ("last_error_func", Text(0x1e0, 32)),
    ("last_error_line", Number(0x1d4, 4)),
    ("encrypt_algos", List(0x254, 1, 4)),
    ("encrypt_pw_salt", Id(0x258)),
    ("lpf_ino", Number(0x268, 4)),
    ("checksum_seed", Number(0x270, 4)),
    ("encoding", Letters(0x27c)),
    ("orphan_file_inum", Number(0x280, 4)),
];
/// The fields that count at once. The others say how the volume is laid out, and what follows in
/// the session still has it as it was.
const AT_ONCE: &[&str] = &[
    "free_blocks_count",
    "free_inodes_count",
    "mtime",
    "wtime",
    "mnt_count",
    "max_mnt_count",
    "state",
    "last_orphan",
    "volume_name",
    "last_mounted",
    "kbytes_written",
];
/// The fields of a descriptor, in the order of the original's list.
const GROUP: &[(&str, Field)] = &[
    ("block_bitmap", Halves(0, 32, 4)),
    ("inode_bitmap", Halves(4, 36, 4)),
    ("inode_table", Halves(8, 40, 4)),
    ("free_blocks_count", Halves(12, 44, 2)),
    ("free_inodes_count", Halves(14, 46, 2)),
    ("used_dirs_count", Halves(16, 48, 2)),
    ("flags", Number(18, 2)),
    ("exclude_bitmap", Halves(20, 52, 4)),
    ("block_bitmap_csum", Halves(24, 56, 2)),
    ("inode_bitmap_csum", Halves(26, 58, 2)),
    ("itable_unused", Halves(28, 50, 2)),
    ("checksum", Number(30, 2)),
];

/// Split `name[3]` into the name and the number.
pub(super) fn numbered(name: &[u8]) -> Option<(&[u8], usize)> {
    let open = name.iter().position(|&b| b == b'[')?;
    let number = natural(name[open + 1..].strip_suffix(b"]")?)?;
    Some((&name[..open], usize::try_from(number).ok()?))
}
fn invalid(name: &[u8]) -> Error {
    Error::other(format!("invalid field specifier: {}", show(name)))
}
/// Find a field by its name. The other two say which half of it is meant, and which one of a
/// list.
fn find<'a>(
    fields: &'a [(&'static str, Field)],
    name: &[u8],
) -> Option<(&'static str, &'a Field, Option<bool>, Option<usize>)> {
    let (plain, index) = match numbered(name) {
        Some((plain, index)) => (plain, Some(index)),
        None => (name, None),
    };
    fields.iter().find_map(|(field, how)| {
        let half = match plain.strip_prefix(field.as_bytes())? {
            b"" => None,
            b"_lo" => Some(false),
            b"_hi" => Some(true),
            _ => return None,
        };
        let halves = matches!(how, Halves(..) | Time(..));
        let fits = match how {
            List(_, _, count) => index.is_some_and(|i| i < *count),
            _ => index.is_none(),
        };
        (fits && (half.is_none() || halves)).then_some((*field, how, half, index))
    })
}
fn list(fields: &[(&str, Field)], out: &mut impl Write) -> Result<()> {
    for (name, how) in fields {
        let (more, kind) = match how {
            Number(..) => (String::new(), "unsigned integer"),
            Halves(..) => ("[_hi|_lo]".into(), "unsigned integer"),
            Signed(..) => (String::new(), "integer"),
            Time(..) => ("[_hi|_lo]".into(), "date/time"),
            Text(..) => (String::new(), "string"),
            Id(..) => (String::new(), "UUID"),
            Hash(..) => (String::new(), "hash algorithm"),
            Letters(..) => (String::new(), "encoding"),
            List(_, _, count) => (format!("[{count}]"), "unsigned integer"),
        };
        writeln!(out, "\t{:<25}\t{kind}", format!("{name}{more}"))?;
    }
    Ok(())
}
fn set_number(b: &mut [u8], at: usize, bytes: usize, value: u64) -> Result<()> {
    let place = b
        .get_mut(at..at + bytes)
        .ok_or_else(|| Error::other("there is no room for this field"))?;
    place.copy_from_slice(&value.to_le_bytes()[..bytes]);
    Ok(())
}
fn most(bytes: usize) -> u64 {
    u64::MAX >> (64 - 8 * bytes)
}
fn set(
    b: &mut [u8],
    (name, how, half, index): (&str, &Field, Option<bool>, Option<usize>),
    text: &[u8],
) -> Result<()> {
    let number = |bytes: usize| field_value(name, text, most(bytes)).map(|n| n as u64);
    match *how {
        Number(at, bytes) => set_number(b, at, bytes, number(bytes)?),
        List(at, bytes, _) => {
            let at = at + index.unwrap_or(0) * bytes;
            set_number(b, at, bytes, number(bytes)?)
        }
        Halves(low, high, bytes) => match half {
            Some(false) => set_number(b, low, bytes, number(bytes)?),
            Some(true) => set_number(b, high, bytes, number(bytes)?),
            None if high + bytes > b.len() => set_number(b, low, bytes, number(bytes)?),
            None => {
                let value = number(2 * bytes)?;
                set_number(b, low, bytes, value & most(bytes))?;
                set_number(b, high, bytes, value >> (8 * bytes))
            }
        },
        Signed(at, bytes) => {
            let least = 1u64 << (8 * bytes - 1);
            let value = match text.strip_prefix(b"-").and_then(natural) {
                Some(n) if n <= least => n.wrapping_neg(),
                _ => field_value(name, text, least - 1)? as u64,
            };
            set_number(b, at, bytes, value & most(bytes))
        }
        Time(low, high) => match half {
            Some(false) => set_number(b, low, 4, number(4)?),
            Some(true) => set_number(b, high, 1, number(1)?),
            None => {
                let seconds = time(name, text)?;
                if !(0..1 << 40).contains(&seconds) {
                    return Err(Error::other(Plain(format!(
                        "Value '{}' does not fit in field {name}.",
                        show(text)
                    ))));
                }
                set_number(b, low, 4, seconds as u64 & most(4))?;
                set_number(b, high, 1, seconds as u64 >> 32)
            }
        },
        Text(at, len) => {
            if text.len() > len {
                return Err(Error::other(Plain(format!(
                    "Error maximum size for {name} is {len}."
                ))));
            }
            store(&mut b[at..at + len], text);
            Ok(())
        }
        Id(at) => {
            let uuid = match text {
                b"clear" | b"null" => [0; 16],
                b"random" => Uuid::v4(random()?).0,
                b"time" => Uuid::v1(Duration::from_secs(now()? as u64), random()?).0,
                _ => {
                    let uuid = Uuid::parse(text).ok_or_else(|| {
                        let text = format!("Invalid UUID format: {}", show(text));
                        Error::other(Plain(text))
                    })?;
                    uuid.0
                }
            };
            b[at..at + 16].copy_from_slice(&uuid);
            Ok(())
        }
        Hash(at) => {
            let kinds = [
                "legacy",
                "half_md4",
                "tea",
                "legacy_unsigned",
                "half_md4_unsigned",
                "tea_unsigned",
                "siphash",
            ];
            let kind = match kinds.iter().position(|kind| kind.as_bytes() == text) {
                Some(kind) => kind as u64,
                None => natural(text).filter(|&n| n < 256).ok_or_else(|| {
                    let text = format!("Invalid hash algorithm: {}", show(text));
                    Error::other(Plain(text))
                })?,
            };
            set_number(b, at, 1, kind)
        }
        Letters(at) => {
            let kind = match text {
                b"utf8" | b"utf8-12.1" => 1,
                _ => field_value(name, text, most(2))? as u64,
            };
            set_number(b, at, 2, kind)
        }
    }
}

impl Session {
    pub(super) fn set_super(
        &mut self,
        ed: &mut Editor,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        if rest == [b"-l"] {
            writeln!(
                out,
                "Superblock fields supported by the set_super_value command:"
            )?;
            return list(SUPER, out);
        }
        let &[name, text] = rest else {
            return Err(usage());
        };
        self.writable(ed)?;
        let field = find(SUPER, name).ok_or_else(|| invalid(name))?;
        if AT_ONCE.contains(&field.0) {
            return ed.change(|ed| set(ed.superblock(), field, text));
        }
        if field.0 == "checksum" {
            return ed.ask_sum(field_value(field.0, text, most(4))?);
        }
        ed.ask_superblock(|sb| set(sb, field, text))
    }
    pub(super) fn set_group(
        &mut self,
        ed: &mut Editor,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        if rest == [b"-l"] {
            writeln!(
                out,
                "Block group descriptor fields supported by the set_block_group command:"
            )?;
            for (name, how) in GROUP {
                let name = match how {
                    Halves(..) => format!("{name}[_hi|_lo]"),
                    _ => (*name).into(),
                };
                let more = if name == "checksum" {
                    " OR \"calc\""
                } else {
                    ""
                };
                writeln!(out, "\t{name:<25}\tunsigned integer{more}")?;
            }
            return Ok(());
        }
        let &[number, name, text] = rest else {
            return Err(usage());
        };
        let Some(g) = natural(number).map(|g| g as usize) else {
            return refuse(format!("Bad block group number - {}", show(number)));
        };
        self.writable(ed)?;
        let d = ed.view().0;
        if g >= d.count {
            return refuse(format!("block group number too big: {g}"));
        }
        let (seed, uuid) = (d.seed, d.sb[104..120].to_vec());
        let sums = d.has_sums();
        let field = find(GROUP, name).ok_or_else(|| invalid(name))?;
        if field.0 == "checksum" && text == b"calc" {
            let sum = ed.ask_group(g, |b| {
                let sum = if sums {
                    group_sum(seed, g, b)
                } else {
                    group_sum_16(&uuid, g, b)
                };
                put(b, 30, sum);
                Ok(sum)
            })?;
            return writeln!(out, "Checksum set to 0x{sum:04x}");
        }
        ed.ask_group(g, |b| set(b, field, text))
    }
}
