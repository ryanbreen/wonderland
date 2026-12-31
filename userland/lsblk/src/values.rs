//! The columns, and what a device shows in each of them.
use crate::device::{Device, System};
use bu_part::Scheme;
use bu_table::{Column, Format, Kind};
use std::{
    ffi::OsString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const fn text(name: &'static str) -> Column {
    Column::text(name)
}
const fn wide(name: &'static str, least: usize) -> Column {
    Column {
        least,
        ..text(name)
    }
}
const fn cut(name: &'static str) -> Column {
    Column {
        cut: true,
        ..text(name)
    }
}
const fn spill(name: &'static str) -> Column {
    Column {
        spill: true,
        ..text(name)
    }
}
/// Text that is aligned to the right.
const fn right(name: &'static str, least: usize) -> Column {
    Column {
        right: true,
        ..wide(name, least)
    }
}
const fn number(name: &'static str, least: usize) -> Column {
    Column::number(name, least)
}
const fn flag(name: &'static str) -> Column {
    Column::flag(name)
}
/// One line for each mount.
const fn lines(column: Column) -> Column {
    Column {
        kind: Kind::Lines,
        ..column
    }
}

/// Every column with what it is. The least widths, the columns that are cut
/// on a narrow terminal, and those that run over are util-linux 2.41.5's,
/// observed as a black box.
#[rustfmt::skip]
pub const COLUMNS: &[(Column, &str)] = &[
    (number("ALIGNMENT", 6), "alignment offset"),
    (spill("ID-LINK"), "the shortest udev /dev/disk/by-id link name"),
    (spill("ID"), "udev ID (based on ID-LINK)"),
    (number("DISC-ALN", 6), "discard alignment offset"),
    (flag("DAX"), "dax-capable device"),
    (right("DISC-GRAN", 6), "discard granularity"),
    (number("DISK-SEQ", 1), "disk sequence number"),
    (right("DISC-MAX", 6), "discard max bytes"),
    (flag("DISC-ZERO"), "discard zeroes data"),
    (right("FSAVAIL", 5), "filesystem size available for unprivileged users"),
    (lines(text("FSROOTS")), "mounted filesystem roots"),
    (right("FSSIZE", 5), "filesystem size"),
    (cut("FSTYPE"), "filesystem type"),
    (right("FSUSED", 5), "filesystem size used"),
    (right("FSUSE%", 3), "filesystem use percentage"),
    (cut("FSVER"), "filesystem version"),
    (cut("GROUP"), "group name"),
    (wide("HCTL", 10), "Host:Channel:Target:Lun for SCSI"),
    (flag("HOTPLUG"), "removable or hotplug device (usb, pcmcia, ...)"),
    (text("KNAME"), "internal kernel device name"),
    (text("LABEL"), "filesystem LABEL"),
    (number("LOG-SEC", 7), "logical sector size"),
    (wide("MAJ:MIN", 6), "major:minor device number"),
    (wide("MAJ", 3), "major device number"),
    (wide("MIN", 3), "minor device number"),
    (number("MIN-IO", 6), "minimum I/O size"),
    (wide("MODE", 10), "device node permissions"),
    (cut("MODEL"), "device identifier"),
    (right("MQ", 3), "device queues"),
    (spill("NAME"), "device name"),
    (number("OPT-IO", 6), "optimal I/O size"),
    (cut("OWNER"), "user name"),
    (wide("PARTFLAGS", 36), "partition flags"),
    (text("PARTLABEL"), "partition LABEL"),
    (number("PARTN", 2), "partition number as read from the partition table"),
    (wide("PARTTYPE", 36), "partition type code or UUID"),
    (text("PARTTYPENAME"), "partition type name"),
    (wide("PARTUUID", 36), "partition UUID"),
    (text("PATH"), "path to the device node"),
    (number("PHY-SEC", 7), "physical sector size"),
    (text("PKNAME"), "internal parent kernel device name"),
    (text("PTTYPE"), "partition table type"),
    (wide("PTUUID", 36), "partition table identifier (usually UUID)"),
    (number("RA", 3), "read-ahead of the device"),
    (flag("RAND"), "adds randomness"),
    (right("REV", 4), "device revision"),
    (flag("RM"), "removable device"),
    (flag("RO"), "read-only device"),
    (flag("ROTA"), "rotational device"),
    (number("RQ-SIZE", 5), "request queue size"),
    (text("SCHED"), "I/O scheduler name"),
    (cut("SERIAL"), "disk serial number"),
    (right("SIZE", 5), "size of the device"),
    (number("START", 5), "partition start offset (in 512-byte sectors)"),
    (Column { least: 7, ..cut("STATE") }, "state of the device"),
    (spill("SUBSYSTEMS"), "de-duplicated chain of subsystems"),
    (Column { cut: true, ..spill("MOUNTPOINT") }, "where the device is mounted"),
    (lines(spill("MOUNTPOINTS")), "all locations where device is mounted"),
    (wide("TRAN", 6), "device transport type"),
    (wide("TYPE", 4), "device type"),
    (wide("UUID", 36), "filesystem UUID"),
    (cut("VENDOR"), "device vendor"),
    (right("WSAME", 6), "write same max bytes"),
    (wide("WWN", 18), "unique storage identifier"),
    (text("ZONED"), "zone model"),
    (right("ZONE-SZ", 9), "zone size"),
    (right("ZONE-WGRAN", 10), "zone write granularity"),
    (right("ZONE-APP", 11), "zone append max bytes"),
    (number("ZONE-NR", 8), "number of zones"),
    (number("ZONE-OMAX", 10), "maximum number of open zones"),
    (number("ZONE-AMAX", 10), "maximum number of active zones"),
];

pub fn find(name: &[u8]) -> Option<Column> {
    let mut all = COLUMNS.iter().map(|(column, _)| *column);
    all.find(|column| column.name.as_bytes().eq_ignore_ascii_case(name))
}

/// Whether a column holds a size, which --bytes shows in full.
pub fn is_size(name: &str) -> bool {
    let zone = matches!(name, "ZONE-SZ" | "ZONE-WGRAN" | "ZONE-APP");
    let limit = matches!(name, "DISC-GRAN" | "DISC-MAX" | "WSAME");
    zone || limit || matches!(name, "SIZE" | "FSAVAIL" | "FSSIZE" | "FSUSED")
}

pub fn human(n: u64) -> String {
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 {
        value /= 1024.;
        unit += 1;
    }
    let tenths = (value * 10.).round() / 10.;
    format!("{tenths}{}", "BKMGTPE".as_bytes()[unit] as char)
}

/// A value, and the number it stands for.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cell {
    pub number: Option<u64>,
    /// The mounts of a column that lists them each have a line.
    pub text: Vec<u8>,
}
impl Cell {
    /// The value without what makes it easier to read.
    pub fn plain(self) -> Vec<u8> {
        match self.number {
            Some(n) => n.to_string().into_bytes(),
            None => self.text.trim_ascii().to_vec(),
        }
    }
}
/// How much of the file system is in use, to the nearest percent. Unlike df's, the size
/// has the blocks that only the superuser can fill.
fn share(used: u64, size: u64) -> Option<String> {
    (size > 0).then(|| format!("{:.0}%", used as f64 * 100. / size as f64))
}

fn cell(value: impl Into<Vec<u8>>) -> Cell {
    Cell {
        text: value.into(),
        number: None,
    }
}

pub struct Report<'a> {
    pub system: &'a System,
    /// Show sizes in bytes, and full paths instead of names.
    pub bytes: bool,
    pub paths: bool,
    pub format: Format,
}

impl Report<'_> {
    /// What a device shows in a column. `above` is the device that it hangs
    /// from in the tree.
    pub fn value(&self, d: &Device, above: Option<usize>, name: &str) -> Cell {
        let system = self.system;
        let amount = |n: Option<u64>| {
            let Some(n) = n else {
                return Cell::default();
            };
            let text = if !is_size(name) || self.bytes {
                n.to_string()
            } else {
                human(n)
            };
            Cell {
                number: Some(n),
                text: text.into(),
            }
        };
        let queue = |name: &str| d.disk_number(&format!("queue/{name}"));
        // Some attributes that are not there show nothing, and some a zero.
        let known = |name: &str| amount(queue(name));
        let or_zero = |name: &str| amount(Some(queue(name).unwrap_or(0)));
        let mapped = |property: &[&str], attributes: &[&str]| {
            if d.partition {
                return Cell::default();
            }
            let mut value = system.property(d, property);
            for attribute in attributes {
                if value.is_empty() {
                    value = d.padded(attribute);
                }
            }
            cell(value)
        };
        let shown = |dev: &Device, given: bool| {
            let kernel = || Path::new("/dev").join(&dev.name).into_os_string();
            cell(match (self.paths, given) {
                (true, true) => dev.path().into_os_string().into_encoded_bytes(),
                (true, false) => kernel().into_encoded_bytes(),
                (false, true) => dev.shown().into_encoded_bytes(),
                (false, false) => dev.name.clone().into_encoded_bytes(),
            })
        };
        let targets = || system.targets(d);
        let usage = || {
            let first = targets().first().map(|m| m.target.clone())?;
            (!system.copy).then(|| bu_sys::statfs(Path::new(&first)).ok())?
        };
        let blocks = |n: u64, s: &bu_sys::FsStatus| Some(n.saturating_mul(s.f_bsize as u64));
        match name {
            "NAME" => shown(d, true),
            "KNAME" => shown(d, false),
            "PATH" => cell(d.path().into_os_string().into_encoded_bytes()),
            "PKNAME" => match above.or(d.parents.first().copied()) {
                Some(i) => shown(&system.devices[i], false),
                None => Cell::default(),
            },
            "ID-LINK" => cell(system.id_link(d)),
            "ID" => {
                let link = system.id_link(d);
                let start = link.iter().position(|&b| b == b'-').map_or(0, |i| i + 1);
                cell(&link[start..])
            }
            "MAJ:MIN" => cell(match self.format {
                Format::Table => format!("{:>3}:{:<3}", d.major, d.minor),
                _ => format!("{}:{}", d.major, d.minor),
            }),
            "MAJ" => cell(d.major.to_string()),
            "MIN" => cell(d.minor.to_string()),
            "RM" => amount(Some(d.disk_number("removable").unwrap_or(0))),
            "RO" => amount(Some(system.read_only(d))),
            "SIZE" => amount(Some(d.bytes())),
            "TYPE" => cell(d.kind()),
            "MOUNTPOINT" | "MOUNTPOINTS" => {
                let mut lines: Vec<_> = targets().iter().map(|m| one_line(&m.target)).collect();
                if lines.is_empty() && system.swapped(d) {
                    lines.push(b"[SWAP]".to_vec())
                }
                if name == "MOUNTPOINT" {
                    lines.truncate(1)
                }
                cell(lines.join(&b'\n'))
            }
            "FSROOTS" => {
                let roots: Vec<_> = targets().iter().map(|m| one_line(&m.root)).collect();
                cell(roots.join(&b'\n'))
            }
            "FSTYPE" => cell(system.contents(d).kind.clone()),
            "FSVER" => cell(system.contents(d).version.clone()),
            "LABEL" => cell(system.contents(d).label.clone()),
            "UUID" => cell(system.contents(d).uuid.clone()),
            "FSAVAIL" => amount(usage().and_then(|s| blocks(s.f_bavail, &s))),
            "FSSIZE" => amount(usage().and_then(|s| blocks(s.f_blocks, &s))),
            "FSUSED" => {
                amount(usage().and_then(|s| blocks(s.f_blocks.saturating_sub(s.f_bfree), &s)))
            }
            "FSUSE%" => cell(
                usage()
                    .and_then(|s| share(s.f_blocks.saturating_sub(s.f_bfree), s.f_blocks))
                    .unwrap_or_default(),
            ),
            "PTTYPE" | "PTUUID" => {
                let disk = match d.parents.first() {
                    Some(&i) if d.partition => &system.devices[i],
                    _ => d,
                };
                let found = system.contents(disk);
                let field = if name == "PTTYPE" {
                    &found.table
                } else {
                    &found.table_uuid
                };
                cell(field.clone())
            }
            "PARTUUID" => cell(system.entry(d, "ID_PART_ENTRY_UUID", |e| e.uuid.clone())),
            "PARTTYPE" => cell(system.entry(d, "ID_PART_ENTRY_TYPE", |e| e.kind.clone())),
            "PARTFLAGS" => cell(system.entry(d, "ID_PART_ENTRY_FLAGS", |e| match e.flags {
                0 => String::new(),
                flags => format!("0x{flags:x}"),
            })),
            "PARTLABEL" => cell(system.entry(d, "ID_PART_ENTRY_NAME_ENC", |e| e.name.clone())),
            "PARTTYPENAME" => {
                let kind = system.entry(d, "ID_PART_ENTRY_TYPE", |e| e.kind.clone());
                let kind = String::from_utf8_lossy(&kind);
                // Only GPT gives its types a UUID.
                let code = kind.trim_start_matches("0x");
                let scheme = if code.contains('-') { Scheme::Gpt } else { Scheme::Dos };
                cell(bu_part::types::name(scheme, code).unwrap_or_default())
            }
            "PARTN" => amount(d.number("partition")),
            "START" => amount(d.partition.then(|| d.number("start")).flatten()),
            "MODEL" => mapped(&["ID_MODEL_ENC", "ID_MODEL"], &["device/model"]),
            "SERIAL" => mapped(
                &["ID_SCSI_SERIAL", "ID_SERIAL_SHORT", "ID_SERIAL"],
                &["device/serial", "serial"],
            ),
            "VENDOR" => mapped(&["ID_VENDOR_ENC", "ID_VENDOR"], &["device/vendor"]),
            "REV" => mapped(&["ID_REVISION"], &["device/rev", "device/firmware_rev"]),
            "WWN" => {
                let mut found = system.property(d, &["ID_WWN_WITH_EXTENSION", "ID_WWN"]);
                if found.is_empty() {
                    found = [d.disk_text("wwid"), d.disk_text("device/wwid")]
                        .into_iter()
                        .find(|v| v.starts_with(b"naa.") || v.starts_with(b"eui."))
                        .unwrap_or_default();
                    if let Some(number) = found.strip_prefix(b"naa.") {
                        found = [b"0x", number].concat()
                    }
                }
                cell(found)
            }
            "HCTL" => cell(d.scsi_address()),
            "TRAN" => cell(d.transport()),
            "SUBSYSTEMS" => cell(d.subsystems().join(":")),
            "STATE" => match d.text("dm/suspended").as_slice() {
                b"" if d.partition => Cell::default(),
                b"" => cell(d.text("device/state")),
                b"0" => cell("running"),
                _ => cell("suspended"),
            },
            "OWNER" | "GROUP" | "MODE" => {
                let Some(m) = fs::metadata(system.node(d)).ok() else {
                    return Cell::default();
                };
                match name {
                    "OWNER" => cell(bu_sys::owner_name(m.uid()).map_or(
                        m.uid().to_string().into_bytes(),
                        OsString::into_encoded_bytes,
                    )),
                    "GROUP" => cell(bu_sys::group_name(m.gid()).map_or(
                        m.gid().to_string().into_bytes(),
                        OsString::into_encoded_bytes,
                    )),
                    _ => {
                        let mut text = String::from("b");
                        for shift in [6, 3, 0] {
                            for (bit, letter) in [(4, 'r'), (2, 'w'), (1, 'x')] {
                                text.push(if m.mode() >> shift & bit != 0 {
                                    letter
                                } else {
                                    '-'
                                })
                            }
                        }
                        cell(text)
                    }
                }
            }
            "ALIGNMENT" => amount(d.number("alignment_offset")),
            "DISC-ALN" => amount(Some(d.number("discard_alignment").unwrap_or(0))),
            "MIN-IO" => known("minimum_io_size"),
            "OPT-IO" => known("optimal_io_size"),
            "PHY-SEC" => known("physical_block_size"),
            "LOG-SEC" => known("logical_block_size"),
            "ROTA" => known("rotational"),
            "RQ-SIZE" => known("nr_requests"),
            "RA" => known("read_ahead_kb"),
            "WSAME" => match queue("write_same_max_bytes") {
                None => Cell {
                    number: Some(0),
                    text: b"0".into(),
                },
                size => amount(size),
            },
            "DISC-GRAN" => or_zero("discard_granularity"),
            "DISC-MAX" => known("discard_max_bytes"),
            "DISC-ZERO" => or_zero("discard_zeroes_data"),
            "RAND" => or_zero("add_random"),
            "DAX" => known("dax"),
            "ZONE-NR" => known("nr_zones"),
            "ZONE-OMAX" => or_zero("max_open_zones"),
            "ZONE-AMAX" => or_zero("max_active_zones"),
            "ZONE-WGRAN" => known("zone_write_granularity"),
            "ZONE-APP" => known("zone_append_max_bytes"),
            "ZONE-SZ" => {
                let zoned = !matches!(d.disk_text("queue/zoned").as_slice(), b"" | b"none");
                let size = |sectors: u64| {
                    if zoned {
                        sectors.saturating_mul(512)
                    } else {
                        0
                    }
                };
                amount(queue("chunk_sectors").map(size))
            }
            "ZONED" => cell(d.disk_text("queue/zoned")),
            "SCHED" => {
                let all = d.disk_text("queue/scheduler");
                let open = all.iter().position(|&b| b == b'[').map_or(0, |i| i + 1);
                let end = all.iter().position(|&b| b == b']').unwrap_or(all.len());
                cell(all.get(open..end).unwrap_or_default())
            }
            "HOTPLUG" => amount(Some(d.hot_plugged().into())),
            "MQ" => cell(match self.format {
                Format::Raw | Format::Pairs => d.queues().unwrap_or(1).to_string(),
                _ => d.queues().map_or("1".into(), |n| format!("{n:>3}")),
            }),
            "DISK-SEQ" => amount(d.disk_number("diskseq")),
            _ => Cell::default(),
        }
    }
}

/// A path as one line of a cell that may have several.
fn one_line(path: &std::ffi::OsStr) -> Vec<u8> {
    let mut line = Vec::with_capacity(path.len());
    for &b in path.as_bytes() {
        if b == b'\n' {
            line.extend(b"\\x0a")
        } else {
            line.push(b)
        }
    }
    line
}

#[cfg(test)]
mod tests {
    // What the reference printed for an ext4 file system of 56037 blocks with 40% of them
    // reserved.
    #[test]
    fn the_share_in_use_is_of_all_blocks() {
        for (used, share) in [(46, "0%"), (2646, "5%"), (13046, "23%"), (35146, "63%")] {
            assert_eq!(super::share(used, 56037).as_deref(), Some(share));
        }
    }
}
