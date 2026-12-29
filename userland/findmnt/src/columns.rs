//! The columns of the list, and how each one shows a mount.
use crate::options;
use bu_mount::Mount;
use bu_probe::tags;
use bu_table::Column;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

const fn right(name: &'static str, least: usize) -> Column {
    Column {
        right: true,
        least,
        ..Column::text(name)
    }
}

const fn uuid(name: &'static str) -> Column {
    Column {
        least: 36,
        ..Column::text(name)
    }
}

/// Text that is cut where the terminal is too narrow.
const fn cut(name: &'static str) -> Column {
    Column {
        cut: true,
        ..Column::text(name)
    }
}

/// Text that runs over there, and takes the rest of its row to the next line.
const fn spill(name: &'static str) -> Column {
    Column {
        spill: true,
        ..Column::text(name)
    }
}

/// The columns that only --poll fills.
pub const POLLED: [&str; 3] = ["ACTION", "OLD-TARGET", "OLD-OPTIONS"];

/// The columns in the order of -H, and what each one holds.
pub const COLUMNS: &[(Column, &str)] = &[
    (Column::text("ACTION"), "what --poll saw happen"),
    (right("AVAIL", 5), "size that is free for users"),
    (Column::number("FREQ", 1), "days between dumps, from fstab"),
    (spill("FSROOT"), "root of the mount in its file system"),
    (cut("FSTYPE"), "type of the file system"),
    (cut("FS-OPTIONS"), "options of the file system"),
    (Column::number("ID", 2), "number of the mount"),
    (right("INO.AVAIL", 5), "number of free inodes"),
    (right("INO.TOTAL", 5), "number of inodes"),
    (right("INO.USED", 5), "number of used inodes"),
    (right("INO.USE%", 3), "used inodes in percent"),
    (Column::text("LABEL"), "label of the file system"),
    (Column::text("MAJ:MIN"), "numbers of the device"),
    (
        cut("OLD-OPTIONS"),
        "options before the change that --poll saw",
    ),
    (
        Column::text("OLD-TARGET"),
        "mount point before the change that --poll saw",
    ),
    (cut("OPTIONS"), "all options"),
    (cut("OPT-FIELDS"), "peer group and master of the mount"),
    (Column::number("PARENT", 2), "number of the mount above"),
    (Column::text("PARTLABEL"), "label of the partition"),
    (uuid("PARTUUID"), "UUID of the partition"),
    (
        Column::number("PASSNO", 1),
        "order of the check at startup, from fstab",
    ),
    (Column::text("PROPAGATION"), "how mounts below spread"),
    (right("SIZE", 5), "size of the file system"),
    (spill("SOURCE"), "device, or other source"),
    (
        Column {
            kind: bu_table::Kind::Lines,
            ..Column::text("SOURCES")
        },
        "every device that fits the source",
    ),
    (spill("TARGET"), "mount point"),
    (Column::number("TID", 4), "process whose mounts these are"),
    (
        Column::number("UNIQ-ID", 10),
        "number that no other mount gets, which stays empty here",
    ),
    (right("USED", 5), "size in use"),
    (right("USE%", 3), "size in use, in percent"),
    (uuid("UUID"), "UUID of the file system"),
    (cut("VFS-OPTIONS"), "options of the mount"),
];

/// Whether a column asks the file system at the mount point how full it is.
pub fn measured(name: &str) -> bool {
    matches!(name, "SIZE" | "USED" | "AVAIL" | "USE%") || name.starts_with("INO.")
}

pub fn find(name: &[u8]) -> Option<Column> {
    let same = |c: &&(Column, &str)| c.0.name.as_bytes().eq_ignore_ascii_case(name);
    COLUMNS.iter().find(same).map(|(column, _)| *column)
}

/// How the cells are written.
#[derive(Default)]
pub struct Show {
    pub bytes: bool,
    /// Pad the device numbers for a table.
    pub padded: bool,
    pub no_root: bool,
    pub canonical: bool,
    pub evaluate: bool,
    /// The process whose mounts the kernel tells.
    pub task: Option<u64>,
    /// Name every option of the mount, those with their usual value too.
    pub every: bool,
}

impl Show {
    pub fn cell(&self, column: &str, m: &Mount) -> Vec<u8> {
        let number = |n: Option<u64>| n.map(|n| n.to_string().into_bytes());
        match column {
            "TARGET" => m.target.as_bytes().to_vec(),
            "SOURCE" => self.source(m),
            "FSTYPE" => m.kind.as_bytes().to_vec(),
            "OPTIONS" => m.options.as_bytes().to_vec(),
            "VFS-OPTIONS" if self.every => {
                options::every(if m.id.is_none() { &m.options } else { &m.vfs }.as_bytes())
            }
            "VFS-OPTIONS" if m.id.is_none() => options::vfs(m.options.as_bytes()),
            "FS-OPTIONS" if m.id.is_none() => options::fs(m.options.as_bytes()),
            "VFS-OPTIONS" => m.vfs.as_bytes().to_vec(),
            "FS-OPTIONS" => m.super_options.as_bytes().to_vec(),
            "FSROOT" if m.id.is_none() => Vec::new(),
            "FSROOT" => m.root.as_bytes().to_vec(),
            "PROPAGATION" => m.propagation.into(),
            "ID" => number(m.id).unwrap_or_default(),
            "PARENT" => number(m.parent).unwrap_or_default(),
            "PASSNO" if m.id.is_none() => m.pass.to_string().into(),
            "FREQ" if m.id.is_none() => m.dump.to_string().into(),
            "TID" if m.id.is_some() => number(self.task).unwrap_or_default(),
            "OPT-FIELDS" => m.optional.as_bytes().to_vec(),
            "SOURCES" => self.sources(m),
            "MAJ:MIN" => match m.device {
                Some((major, minor)) if self.padded => format!("{major:>3}:{minor:<3}").into(),
                Some((major, minor)) => format!("{major}:{minor}").into(),
                None => Vec::new(),
            },
            "LABEL" | "UUID" | "PARTLABEL" | "PARTUUID" => {
                tags::of(&m.source, column).unwrap_or_default()
            }
            _ if !measured(column) => Vec::new(),
            _ if column.starts_with("INO.") => inodes(column, m),
            _ => self.space(column, m),
        }
    }

    fn path(&self, path: &OsStr) -> Vec<u8> {
        let path = Path::new(path);
        let full = (self.canonical && path.is_absolute()).then(|| path.canonicalize().ok());
        let full = full.flatten();
        let path = full.as_deref().unwrap_or(path);
        path.as_os_str().as_bytes().to_vec()
    }

    fn source(&self, m: &Mount) -> Vec<u8> {
        let mut source = match tags::split(&m.source) {
            Some(_) if self.evaluate => {
                let device = tags::device(&m.source);
                device.map_or(Vec::new(), |d| d.into_os_string().into_encoded_bytes())
            }
            _ => self.path(&m.source),
        };
        if !self.no_root && !m.root.is_empty() && m.root != "/" {
            source = [&source[..], b"[", m.root.as_bytes(), b"]"].concat();
        }
        source
    }

    fn sources(&self, m: &Mount) -> Vec<u8> {
        if tags::split(&m.source).is_none() || !self.evaluate {
            return self.path(&m.source);
        }
        let devices = tags::devices(&m.source);
        let names: Vec<_> = devices.iter().map(|d| d.as_os_str().as_bytes()).collect();
        names.join(&b'\n')
    }

    fn space(&self, column: &str, m: &Mount) -> Vec<u8> {
        let Ok(s) = bu_sys::statfs(Path::new(&m.target)) else {
            return Vec::new();
        };
        let unit = u64::try_from(s.f_frsize).ok().filter(|&n| n > 0);
        let unit = unit.unwrap_or(s.f_bsize.max(1) as u64);
        let used = s.f_blocks.saturating_sub(s.f_bfree);
        let blocks = match column {
            "SIZE" => s.f_blocks,
            "USED" => used,
            "AVAIL" => s.f_bavail,
            // Blocks kept for root count as free, unlike in df.
            _ => return percent(used, s.f_blocks),
        };
        let bytes = blocks.saturating_mul(unit);
        if self.bytes {
            bytes.to_string().into()
        } else {
            human(bytes).into()
        }
    }
}

fn inodes(column: &str, m: &Mount) -> Vec<u8> {
    let Ok(s) = bu_sys::statfs(Path::new(&m.target)) else {
        return Vec::new();
    };
    let used = s.f_files.saturating_sub(s.f_ffree);
    match column {
        "INO.TOTAL" => s.f_files.to_string().into(),
        "INO.USED" => used.to_string().into(),
        "INO.AVAIL" => s.f_ffree.to_string().into(),
        _ => percent(used, s.f_files),
    }
}

fn percent(part: u64, of: u64) -> Vec<u8> {
    if of == 0 {
        return b"-".to_vec();
    }
    format!("{:.0}%", part as f64 * 100. / of as f64).into()
}

/// A size in the largest unit it reaches, with a decimal that is not zero.
fn human(bytes: u64) -> String {
    let Some(unit) = (1..7).rev().find(|unit| bytes >> (10 * unit) > 0) else {
        return if bytes == 0 {
            "0".into()
        } else {
            format!("{bytes}B")
        };
    };
    let size = bytes as f64 / (1u64 << (10 * unit)) as f64;
    let tenths = (size * 10.).round() / 10.;
    format!("{tenths}{}", ["", "K", "M", "G", "T", "P", "E"][unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_root_stays_empty_and_leaves_the_source_bare() {
        let mut rows =
            bu_mount::parse(b"1 0 0:1 /sub /mnt rw - apfs /dev/disk3s1 rw\n", true).unwrap();
        let mut m = rows.remove(0);
        let show = Show::default();
        assert_eq!(show.cell("SOURCE", &m), b"/dev/disk3s1[/sub]");
        m.root = std::ffi::OsString::new();
        assert_eq!(show.cell("SOURCE", &m), b"/dev/disk3s1");
        assert_eq!(show.cell("FSROOT", &m), b"");
    }

    #[test]
    fn sizes_and_percentages() {
        for (bytes, shown) in [
            (0, "0"),
            (1000, "1000B"),
            (1024, "1K"),
            (190_191_575_040, "177.1G"),
            (2_163_349_569_536, "2T"),
            (u64::MAX, "16E"),
        ] {
            assert_eq!(human(bytes), shown);
        }
        assert_eq!(percent(0, 0), b"-");
        assert_eq!(percent(2_520_679, 134_217_728), b"2%");
    }

    #[test]
    fn fstab_options_split() {
        let list = b"defaults,ro,size=1g,noauto,x-a.b,nosuid,acl";
        assert_eq!(options::vfs(list), b"ro,nosuid");
        assert_eq!(options::fs(list), b"size=1g,acl");
        assert_eq!(options::user(list), b"noauto,x-a.b");
    }

    /// What findmnt 2.41.5 (Debian 13) prints for the same options.
    #[test]
    fn every_option_has_a_name() {
        for (given, shown) in [
            (
                "defaults",
                "rw,exec,suid,dev,async,loud,nomand,atime,noiversion,diratime,norelatime,\
                 nostrictatime,nolazytime,symfollow",
            ),
            (
                "ro,nosuid,nodev,noexec,noatime,nodiratime,nosymfollow,size=1m",
                "ro,noexec,nosuid,nodev,async,loud,nomand,noatime,noiversion,nodiratime,\
                 norelatime,nostrictatime,nolazytime,nosymfollow",
            ),
            (
                "users,exec,sync,dirsync,silent,bind,relatime,lazytime,move",
                "rw,exec,nosuid,nodev,sync,dirsync,bind,silent,nomand,atime,noiversion,\
                 diratime,relatime,nostrictatime,lazytime,symfollow,move",
            ),
            (
                "owner,suid",
                "rw,exec,suid,nodev,async,loud,nomand,atime,noiversion,diratime,norelatime,\
                 nostrictatime,nolazytime,symfollow",
            ),
        ] {
            let every = options::every(given.as_bytes());
            assert_eq!(String::from_utf8(every).unwrap(), shown, "{given}");
        }
    }
}
