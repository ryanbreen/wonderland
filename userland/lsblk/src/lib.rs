#![forbid(unsafe_code)]
mod device;
use bu_diag::Diagnostics;
use bu_mount::columns;
use bu_opt::{Arg, Parsed, Spec};
use device::{Device, System};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("ascii", Some('i'), Arg::Flag),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("dedup", Some('E'), Arg::Required),
    Spec::new("discard", Some('D'), Arg::Flag),
    Spec::new("exclude", Some('e'), Arg::Required),
    Spec::new("fs", Some('f'), Arg::Flag),
    Spec::new("include", Some('I'), Arg::Required),
    Spec::new("inverse", Some('s'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("list-columns", Some('H'), Arg::Flag),
    Spec::new("nodeps", Some('d'), Arg::Flag),
    Spec::new("noempty", Some('A'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("nvme", Some('N'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", Some('O'), Arg::Flag),
    Spec::new("pairs", Some('P'), Arg::Flag),
    Spec::new("paths", Some('p'), Arg::Flag),
    Spec::new("perms", Some('m'), Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("scsi", Some('S'), Arg::Flag),
    Spec::new("shell", Some('y'), Arg::Flag),
    Spec::new("sort", Some('x'), Arg::Required),
    Spec::new("sysroot", None, Arg::Required),
    Spec::new("topology", Some('t'), Arg::Flag),
    Spec::new("tree", Some('T'), Arg::Optional),
    Spec::new("virtio", Some('v'), Arg::Flag),
    Spec::new("zoned", Some('z'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: lsblk [OPTIONS] [DEVICE ...]
List disks, partitions, and the devices built on them.
  -A, --noempty        Leave out devices without a size
  -a, --all            Show RAM disks and unused loop devices too
  -b, --bytes          Show sizes in bytes
  -D, --discard        Show discard capabilities
  -d, --nodeps         Omit dependent devices
  -E, --dedup COLUMN   Show only the first device with each value
  -e, --exclude LIST   Leave out these major numbers instead of RAM disks
  -f, --fs             Show filesystem identity, usage, and mount points
  -H, --list-columns   List the columns
  -I, --include LIST   Show only these major numbers
  -i, --ascii          Use ASCII tree branches
  -J, --json           Print JSON
  -l, --list           Print a flat list
  -m, --perms          Show owners and permissions
  -N, --nvme           Show NVMe disks
  -n, --noheadings     Hide the column labels
  -O, --output-all     Show every column
  -o, --output LIST    Select columns, or add them after a +
  -P, --pairs          Print KEY=\"value\" pairs
  -p, --paths          Prefix names with /dev/
  -r, --raw            Escape separators and omit alignment
  -S, --scsi           Show SCSI disks
  -s, --inverse        Show what each device is built on
  -T, --tree[=COLUMN]  Print a tree, drawn in this column
  -t, --topology       Show I/O limits and schedulers
  -v, --virtio         Show virtio disks
  -x, --sort COLUMN    Sort by a column
  -y, --shell          Use column names that a shell takes as variables
  -z, --zoned          Show zones
      --sysroot DIR    Read an alternate system tree
  -h, --help           Show this guide
  -V, --version        Show the version
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("lsblk");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = io::stdout().lock();
    match run(&p, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => match columns::unknown_column("lsblk", &e) {
            Some(line) => {
                let _ = io::stderr().write_all(&line);
                ExitCode::from(1)
            }
            None => diag.error(e, 1),
        },
    }
}

/// What a column holds: text, a size that --bytes shows in full, a number, or
/// a yes or no that JSON gives as such.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    /// Text that is aligned to the right.
    Right,
    Size,
    Number,
    Flag,
    /// One line for each mount.
    Lines,
}
use Kind::{Flag, Lines, Number, Right, Size, Text};

#[rustfmt::skip]
const COLUMNS: &[(&str, Kind, &str)] = &[
    ("ALIGNMENT", Number, "alignment offset"),
    ("DISC-ALN", Number, "discard alignment offset"),
    ("DAX", Flag, "dax-capable device"),
    ("DISC-GRAN", Size, "discard granularity"),
    ("DISK-SEQ", Number, "disk sequence number"),
    ("DISC-MAX", Size, "discard max bytes"),
    ("DISC-ZERO", Flag, "discard zeroes data"),
    ("FSAVAIL", Size, "filesystem size available for unprivileged users"),
    ("FSROOTS", Lines, "mounted filesystem roots"),
    ("FSSIZE", Size, "filesystem size"),
    ("FSTYPE", Text, "filesystem type"),
    ("FSUSED", Size, "filesystem size used"),
    ("FSUSE%", Right, "filesystem use percentage"),
    ("FSVER", Text, "filesystem version"),
    ("GROUP", Text, "group name"),
    ("HCTL", Text, "Host:Channel:Target:Lun for SCSI"),
    ("HOTPLUG", Flag, "removable or hotplug device"),
    ("KNAME", Text, "internal kernel device name"),
    ("LABEL", Text, "filesystem LABEL"),
    ("LOG-SEC", Number, "logical sector size"),
    ("MAJ:MIN", Text, "major:minor device number"),
    ("MAJ", Text, "major device number"),
    ("MIN", Text, "minor device number"),
    ("MIN-IO", Number, "minimum I/O size"),
    ("MODE", Text, "device node permissions"),
    ("MODEL", Text, "device identifier"),
    ("MQ", Right, "device queues"),
    ("NAME", Text, "device name"),
    ("OPT-IO", Number, "optimal I/O size"),
    ("OWNER", Text, "user name"),
    ("PARTFLAGS", Text, "partition flags"),
    ("PARTLABEL", Text, "partition LABEL"),
    ("PARTN", Number, "partition number"),
    ("PARTTYPE", Text, "partition type code or UUID"),
    ("PARTTYPENAME", Text, "partition type name"),
    ("PARTUUID", Text, "partition UUID"),
    ("PATH", Text, "path to the device node"),
    ("PHY-SEC", Number, "physical sector size"),
    ("PKNAME", Text, "internal parent kernel device name"),
    ("PTTYPE", Text, "partition table type"),
    ("PTUUID", Text, "partition table identifier"),
    ("RA", Number, "read-ahead of the device"),
    ("RAND", Flag, "adds randomness"),
    ("REV", Text, "device revision"),
    ("RM", Flag, "removable device"),
    ("RO", Flag, "read-only device"),
    ("ROTA", Flag, "rotational device"),
    ("RQ-SIZE", Number, "request queue size"),
    ("SCHED", Text, "I/O scheduler name"),
    ("SERIAL", Text, "disk serial number"),
    ("SIZE", Size, "size of the device"),
    ("START", Number, "partition start offset (in 512-byte sectors)"),
    ("STATE", Text, "state of the device"),
    ("SUBSYSTEMS", Text, "de-duplicated chain of subsystems"),
    ("MOUNTPOINT", Text, "where the device is mounted"),
    ("MOUNTPOINTS", Lines, "all locations where the device is mounted"),
    ("TRAN", Text, "device transport type"),
    ("TYPE", Text, "device type"),
    ("UUID", Text, "filesystem UUID"),
    ("VENDOR", Text, "device vendor"),
    ("WSAME", Size, "write same max bytes"),
    ("WWN", Text, "unique storage identifier"),
    ("ZONED", Text, "zone model"),
    ("ZONE-SZ", Size, "zone size"),
    ("ZONE-WGRAN", Size, "zone write granularity"),
    ("ZONE-APP", Size, "zone append max bytes"),
    ("ZONE-NR", Number, "number of zones"),
    ("ZONE-OMAX", Number, "maximum number of open zones"),
    ("ZONE-AMAX", Number, "maximum number of active zones"),
];
type Column = (&'static str, Kind);

fn column(name: &[u8]) -> io::Result<Column> {
    COLUMNS
        .iter()
        .find(|c| c.0.as_bytes().eq_ignore_ascii_case(name))
        .map(|c| (c.0, c.1))
        .ok_or_else(|| io::Error::other(columns::UnknownColumn(name.to_vec())))
}

fn human(n: u64) -> String {
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 {
        value /= 1024.;
        unit += 1;
    }
    let tenths = (value * 10.).round() / 10.;
    format!("{tenths}{}", "BKMGTPE".as_bytes()[unit] as char)
}

#[derive(Clone, Default)]
struct Cell {
    /// The value, or the lines of a column that has several.
    lines: Vec<Vec<u8>>,
    number: Option<u64>,
}
fn cell(value: impl Into<Vec<u8>>) -> Cell {
    let value = value.into();
    Cell {
        lines: if value.is_empty() {
            Vec::new()
        } else {
            vec![value]
        },
        number: None,
    }
}

struct Row {
    device: usize,
    cells: Vec<Cell>,
    key: Cell,
    children: Vec<Row>,
}

struct Report<'a> {
    system: &'a System,
    columns: Vec<Column>,
    bytes: bool,
    paths: bool,
    json: bool,
}

impl Report<'_> {
    fn value(&self, d: &Device, above: Option<usize>, column: Column) -> Cell {
        let system = self.system;
        let name = column.0;
        let amount = |n: Option<u64>| {
            let Some(n) = n else {
                return Cell::default();
            };
            let text = if column.1 != Size || self.bytes {
                n.to_string()
            } else {
                human(n)
            };
            Cell {
                number: Some(n),
                ..cell(text)
            }
        };
        let queue = |name: &str| amount(Some(d.disk_number(&format!("queue/{name}")).unwrap_or(0)));
        let mapped = |property: &[&str], attributes: &[&str]| {
            if d.partition {
                return Cell::default();
            }
            let mut value = system.property(d, property);
            for attribute in attributes {
                if value.is_empty() {
                    value = d.text(attribute);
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
        let entry = |field: fn(&bu_probe::entry::Entry) -> String, property: &str| {
            let value = system.property(d, &[property]);
            if value.is_empty() {
                cell(system.entry(d).map(field).unwrap_or_default())
            } else {
                cell(value)
            }
        };
        match name {
            "NAME" => shown(d, true),
            "KNAME" => shown(d, false),
            "PATH" => cell(d.path().into_os_string().into_encoded_bytes()),
            "PKNAME" => match above.or(d.parents.first().copied()) {
                Some(i) => shown(&system.devices[i], false),
                None => Cell::default(),
            },
            "MAJ:MIN" => {
                let text = format!("{}:{}", d.major, d.minor);
                let text = if self.json {
                    text
                } else {
                    format!("{:>3}:{:<3}", d.major, d.minor)
                };
                Cell {
                    number: Some(d.order()),
                    ..cell(text)
                }
            }
            "MAJ" => cell(d.major.to_string()),
            "MIN" => cell(d.minor.to_string()),
            "RM" => amount(Some(d.disk_number("removable").unwrap_or(0))),
            "RO" => amount(Some(d.number("ro").or(d.disk_number("ro")).unwrap_or(0))),
            "SIZE" => amount(Some(d.bytes())),
            "TYPE" => cell(d.kind()),
            "MOUNTPOINT" | "MOUNTPOINTS" => {
                let mut lines: Vec<_> = targets()
                    .iter()
                    .map(|m| m.target.as_bytes().to_vec())
                    .collect();
                if lines.is_empty() && system.swapped(d) {
                    lines.push(b"[SWAP]".to_vec())
                }
                if name == "MOUNTPOINT" {
                    lines.truncate(1)
                }
                Cell {
                    lines,
                    number: None,
                }
            }
            "FSROOTS" => Cell {
                lines: targets()
                    .iter()
                    .map(|m| m.root.as_bytes().to_vec())
                    .collect(),
                number: None,
            },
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
                    .and_then(|s| {
                        let used = u128::from(s.f_blocks.saturating_sub(s.f_bfree));
                        let total = used + u128::from(s.f_bavail);
                        // The reference rounds down, so 0% is possible.
                        (total > 0).then(|| format!("{}%", used * 100 / total))
                    })
                    .unwrap_or_default(),
            ),
            "PTTYPE" | "PTUUID" => {
                let disk = match d.parents.first() {
                    Some(&i) if d.partition => &system.devices[i],
                    _ => d,
                };
                let found = system.contents(disk);
                cell(
                    if name == "PTTYPE" {
                        &found.table
                    } else {
                        &found.table_uuid
                    }
                    .clone(),
                )
            }
            "PARTUUID" => entry(|e| e.uuid.clone(), "ID_PART_ENTRY_UUID"),
            "PARTTYPE" => entry(|e| e.kind.clone(), "ID_PART_ENTRY_TYPE"),
            "PARTFLAGS" => entry(
                |e| {
                    if e.flags == 0 {
                        String::new()
                    } else {
                        format!("0x{:x}", e.flags)
                    }
                },
                "ID_PART_ENTRY_FLAGS",
            ),
            "PARTLABEL" => {
                let value = system.property(d, &["ID_PART_ENTRY_NAME_ENC"]);
                if value.is_empty() {
                    cell(system.entry(d).map(|e| e.name.clone()).unwrap_or_default())
                } else {
                    cell(value)
                }
            }
            "PARTTYPENAME" => cell(
                system
                    .entry(d)
                    .and_then(|e| {
                        let code = e.kind.trim_start_matches("0x");
                        bu_part::types::name(e.scheme == "gpt", code)
                    })
                    .unwrap_or_default(),
            ),
            "PARTN" => amount(d.number("partition")),
            "START" => amount(d.partition.then(|| d.number("start")).flatten()),
            "MODEL" => mapped(&["ID_MODEL_ENC", "ID_MODEL"], &["device/model"]),
            "SERIAL" => mapped(
                &["ID_SCSI_SERIAL", "ID_SERIAL_SHORT"],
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
            "STATE" => {
                if d.text("dm/suspended").is_empty() {
                    return cell(if d.partition {
                        Vec::new()
                    } else {
                        d.text("device/state")
                    });
                }
                let running = d.text("dm/suspended") == b"0";
                cell(if running { "running" } else { "suspended" })
            }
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
            "ALIGNMENT" => amount(Some(d.number("alignment_offset").unwrap_or(0))),
            "DISC-ALN" => amount(Some(d.number("discard_alignment").unwrap_or(0))),
            "MIN-IO" => queue("minimum_io_size"),
            "OPT-IO" => queue("optimal_io_size"),
            "PHY-SEC" => queue("physical_block_size"),
            "LOG-SEC" => queue("logical_block_size"),
            "ROTA" => queue("rotational"),
            "RQ-SIZE" => queue("nr_requests"),
            "RA" => queue("read_ahead_kb"),
            "WSAME" => queue("write_same_max_bytes"),
            "DISC-GRAN" => queue("discard_granularity"),
            "DISC-MAX" => queue("discard_max_bytes"),
            "DISC-ZERO" => queue("discard_zeroes_data"),
            "RAND" => queue("add_random"),
            "DAX" => queue("dax"),
            "ZONE-NR" => queue("nr_zones"),
            "ZONE-OMAX" => queue("max_open_zones"),
            "ZONE-AMAX" => queue("max_active_zones"),
            "ZONE-WGRAN" => queue("zone_write_granularity"),
            "ZONE-APP" => queue("zone_append_max_bytes"),
            "ZONE-SZ" => {
                let zoned = !matches!(d.disk_text("queue/zoned").as_slice(), b"" | b"none");
                let sectors = d.disk_number("queue/chunk_sectors").unwrap_or(0);
                amount(Some(if zoned { sectors * 512 } else { 0 }))
            }
            "ZONED" => cell(d.disk_text("queue/zoned")),
            "SCHED" => {
                let all = d.disk_text("queue/scheduler");
                let open = all.iter().position(|&b| b == b'[').map_or(0, |i| i + 1);
                let end = all.iter().position(|&b| b == b']').unwrap_or(all.len());
                cell(all.get(open..end).unwrap_or_default())
            }
            "HOTPLUG" => {
                let removable = d.disk_number("removable") == Some(1);
                let plugged = d
                    .subsystems()
                    .iter()
                    .any(|s| matches!(s.as_str(), "usb" | "ieee1394" | "pcmcia" | "mmc" | "ccw"));
                amount(Some((removable || plugged).into()))
            }
            "MQ" => Cell {
                number: Some(d.queues() as u64),
                ..cell(format!("{:>3}", d.queues()))
            },
            "DISK-SEQ" => amount(d.disk_number("diskseq")),
            _ => Cell::default(),
        }
    }
}

/// How the devices are walked.
struct Walk<'a> {
    report: Report<'a>,
    inverse: bool,
    alone: bool,
    dedup: Option<Column>,
    seen: HashSet<Vec<Vec<u8>>>,
    sort: Option<Column>,
    path: Vec<usize>,
}
impl Walk<'_> {
    fn visit(&mut self, i: usize, above: Option<usize>) -> io::Result<Option<Row>> {
        if self.path.len() > 32 || self.path.contains(&i) {
            return Err(io::Error::other("cyclic device tree"));
        }
        let d = &self.report.system.devices[i];
        if let Some(column) = self.dedup {
            let value = self.report.value(d, above, column).lines;
            // A partition that shares its disk's value stays under it.
            let with_disk = d.partition
                && above.is_some_and(|i| {
                    let disk = &self.report.system.devices[i];
                    self.report.value(disk, None, column).lines == value
                });
            if !value.is_empty() && !with_disk && !self.seen.insert(value) {
                return Ok(None);
            }
        }
        let cells = self
            .report
            .columns
            .iter()
            .map(|&c| self.report.value(d, above, c))
            .collect();
        let key = self.sort.map(|c| self.report.value(d, above, c));
        let next = if self.inverse {
            &d.parents
        } else {
            &d.children
        };
        let mut children = Vec::new();
        if !self.alone {
            self.path.push(i);
            for &j in next {
                children.extend(self.visit(j, Some(i))?)
            }
            self.path.pop();
        }
        self.arrange(&mut children);
        Ok(Some(Row {
            device: i,
            cells,
            key: key.unwrap_or_default(),
            children,
        }))
    }
    fn arrange(&self, rows: &mut [Row]) {
        if self.sort.is_some() {
            rows.sort_by(|a, b| {
                let key = |r: &Row| (r.key.number, r.key.lines.clone());
                key(a).cmp(&key(b))
            })
        }
    }
}

/// The rows of a flat list, in the order of the tree. `once` keeps the first
/// row of each device.
fn flatten(rows: Vec<Row>, once: &mut Option<HashSet<usize>>, flat: &mut Vec<Row>) {
    for mut row in rows {
        let children = std::mem::take(&mut row.children);
        if once.as_mut().is_none_or(|seen| seen.insert(row.device)) {
            flat.push(row)
        }
        flatten(children, once, flat)
    }
}

fn majors(list: &OsStr) -> Option<Vec<u64>> {
    let list = list.to_str()?;
    list.split(',').map(|n| n.parse().ok()).collect()
}

fn complain(text: String) -> io::Result<u8> {
    writeln!(io::stderr(), "lsblk: {text}")?;
    Ok(1)
}

const DEFAULT: &str = "NAME,MAJ:MIN,RM,SIZE,RO,TYPE,MOUNTPOINTS";

fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let has = |key: &str| p.options.iter().any(|o| o.name == key);
    let val = |key: &str| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == key)
            .and_then(|o| o.value)
    };
    if has("list-columns") {
        for (name, kind, text) in COLUMNS {
            let (kind, note) = match kind {
                Size => ("<string|number>", ", use <number> if --bytes is given"),
                Number => ("<integer>", ""),
                Flag => ("<boolean>", ""),
                _ => ("<string>", ""),
            };
            writeln!(out, "{name:>12} {kind:<15} {text}{note}")?;
        }
        return Ok(0);
    }
    if has("include") && has("exclude") {
        return complain("mutually exclusive arguments: --include --exclude".into());
    }
    let (mut include, mut exclude) = (None, vec![1]);
    if let Some(list) = val("include").or(val("exclude")) {
        let Some(numbers) = majors(list) else {
            let text = list.to_string_lossy();
            return complain(format!("failed to parse list '{text}'"));
        };
        if has("include") {
            include = Some(numbers);
            exclude.clear();
        } else {
            exclude = numbers;
        }
    }
    let root = Path::new(val("sysroot").unwrap_or(OsStr::new("/")));
    let copy = has("sysroot");
    if cfg!(target_os = "macos") && !copy {
        return Err(io::Error::other("not supported on macOS"));
    }
    let preset = [
        (
            "fs",
            "NAME,FSTYPE,FSVER,LABEL,UUID,FSAVAIL,FSUSE%,MOUNTPOINTS",
        ),
        ("perms", "NAME,SIZE,OWNER,GROUP,MODE"),
        ("discard", "NAME,DISC-ALN,DISC-GRAN,DISC-MAX,DISC-ZERO"),
        (
            "topology",
            "NAME,ALIGNMENT,MIN-IO,OPT-IO,PHY-SEC,LOG-SEC,ROTA,SCHED,RQ-SIZE,RA,WSAME",
        ),
        (
            "zoned",
            "NAME,ZONED,ZONE-SZ,ZONE-NR,ZONE-AMAX,ZONE-OMAX,ZONE-APP,ZONE-WGRAN",
        ),
        ("scsi", "NAME,HCTL,TYPE,VENDOR,MODEL,REV,SERIAL,TRAN"),
        ("nvme", "NAME,TYPE,MODEL,SERIAL,REV,TRAN,RQ-SIZE,MQ"),
        ("virtio", "NAME,TYPE,TRAN,SIZE,RQ-SIZE,MQ"),
    ];
    let default = preset
        .iter()
        .find(|(o, _)| has(o))
        .map_or(DEFAULT, |(_, list)| list);
    let list = val("output").unwrap_or(OsStr::new(default)).as_bytes();
    let mut chosen = Vec::new();
    if has("output-all") {
        chosen.extend(COLUMNS.iter().map(|c| (c.0, c.1)))
    } else {
        let (list, extra) = match list.strip_prefix(b"+") {
            Some(extra) => (default.as_bytes(), Some(extra)),
            None => (list, None),
        };
        for name in list
            .split(|&b| b == b',')
            .chain(extra.into_iter().flat_map(|e| e.split(|&b| b == b',')))
        {
            chosen.push(column(name)?)
        }
    }
    let sort = match val("sort") {
        Some(name) => match column(name.as_bytes()) {
            Ok(column) => Some(column),
            Err(_) => {
                complain(format!("unknown column: {}", name.to_string_lossy()))?;
                writeln!(io::stderr(), "Try 'lsblk --help' for more information.")?;
                return Ok(1);
            }
        },
        None => None,
    };
    let dedup = val("dedup").map(|c| column(c.as_bytes())).transpose()?;
    let json = has("json");
    let flat = !json && (has("raw") || has("pairs"));
    // A sorted list has no branches, unless they are asked for.
    let by_disk = ["scsi", "nvme", "virtio"].into_iter().find(|o| has(o));
    let listed = has("list") || (sort.is_some() || by_disk.is_some()) && !has("tree");
    let stem = match val("tree") {
        Some(name) => column(name.as_bytes())?.0,
        None => "NAME",
    };
    let stem = chosen
        .iter()
        .position(|c| c.0 == stem)
        .filter(|_| !listed && !flat);

    let system = System::read(root, copy)?;
    let mut roots = Vec::new();
    let mut failed = false;
    for path in &p.operands {
        match system.find(path) {
            Some(i) => roots.push(i),
            None => {
                Diagnostics("lsblk").plain_operand(path, "not a block device");
                failed = true;
            }
        }
    }
    if failed && roots.is_empty() {
        return Ok(32);
    }
    let inverse = has("inverse");
    if p.operands.is_empty() {
        let hidden = |d: &Device| {
            if has("noempty") && d.bytes() == 0 {
                return true;
            }
            if has("all") {
                return false;
            }
            exclude.contains(&d.major)
                || include
                    .as_ref()
                    .is_some_and(|list| !list.contains(&d.major))
                || d.is_empty_loop()
        };
        let wanted = |d: &Device| match by_disk {
            Some("scsi") => !d.scsi_address().is_empty(),
            Some(bus) => d.transport() == bus,
            None => true,
        };
        for (i, d) in system.devices.iter().enumerate() {
            let end = if inverse { &d.children } else { &d.parents };
            if end.is_empty() && !hidden(d) && wanted(d) {
                roots.push(i)
            }
        }
    }
    roots.sort_unstable();
    roots.dedup();
    let mut walk = Walk {
        report: Report {
            system: &system,
            columns: chosen,
            bytes: has("bytes"),
            paths: has("paths"),
            json,
        },
        inverse,
        // The reference shows the disks above a partition in spite of --nodeps.
        alone: has("nodeps") && !inverse || by_disk.is_some(),
        dedup,
        seen: HashSet::new(),
        sort,
        path: Vec::new(),
    };
    let mut rows = Vec::new();
    for i in roots {
        rows.extend(walk.visit(i, None)?)
    }
    walk.arrange(&mut rows);
    // Without a column to draw the tree in, there is only a list.
    if stem.is_none() {
        // As in the reference, only --list shows a device once, and not where
        // --inverse puts the same disk below each of its partitions.
        let mut once = (listed && !inverse && !flat).then(HashSet::new);
        let mut all = Vec::new();
        flatten(rows, &mut once, &mut all);
        rows = all;
        if !(flat || listed && inverse) {
            rows.sort_by_key(|r| system.devices[r.device].order());
        }
        if !flat && !inverse {
            walk.arrange(&mut rows);
        }
    }
    let cols = &walk.report.columns;
    let titles: Vec<String> = cols
        .iter()
        .map(|c| {
            if !has("shell") {
                return c.0.to_owned();
            }
            c.0.replace('%', "_PCT").replace([':', '-'], "_")
        })
        .collect();
    let printer = Printer {
        out,
        cols,
        titles: &titles,
    };
    if json {
        print_json(printer, &rows, has("bytes"))?;
    } else if !rows.is_empty() {
        if has("pairs") {
            print_pairs(printer, &rows)?;
        } else if has("raw") {
            print_raw(printer, &rows, !has("noheadings"))?;
        } else {
            let ascii = has("ascii") || !utf8_locale();
            print_table(printer, &rows, stem, !has("noheadings"), ascii)?;
        }
    }
    Ok(if failed { 64 } else { 0 })
}

fn utf8_locale() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .is_some_and(|v| {
            let name = v.to_string_lossy().to_lowercase();
            name.contains("utf-8") || name.contains("utf8")
        })
}

struct Printer<'a, W> {
    out: &'a mut W,
    cols: &'a [Column],
    titles: &'a [String],
}

/// Write a value with the bytes that would break the format as `\xNN`.
fn escaped(out: &mut impl Write, lines: &[Vec<u8>], unsafe_bytes: &[u8]) -> io::Result<()> {
    for &b in &lines.join(&b'\n') {
        if b.is_ascii_control() || unsafe_bytes.contains(&b) {
            write!(out, "\\x{b:02x}")?
        } else {
            out.write_all(&[b])?
        }
    }
    Ok(())
}

fn print_pairs(p: Printer<'_, impl Write>, rows: &[Row]) -> io::Result<()> {
    for row in rows {
        for (i, value) in row.cells.iter().enumerate() {
            let space = if i > 0 { " " } else { "" };
            write!(p.out, "{space}{}=\"", p.titles[i])?;
            let trimmed: Vec<_> = value
                .lines
                .iter()
                .map(|l| l.trim_ascii().to_vec())
                .collect();
            escaped(p.out, &trimmed, b"\"\\`$")?;
            write!(p.out, "\"")?;
        }
        writeln!(p.out)?;
    }
    Ok(())
}

fn print_raw(p: Printer<'_, impl Write>, rows: &[Row], headings: bool) -> io::Result<()> {
    if headings {
        writeln!(p.out, "{}", p.titles.join(" "))?;
    }
    for row in rows {
        for (i, value) in row.cells.iter().enumerate() {
            if i > 0 {
                write!(p.out, " ")?;
            }
            let trimmed: Vec<_> = value
                .lines
                .iter()
                .map(|l| l.trim_ascii().to_vec())
                .collect();
            escaped(p.out, &trimmed, b" \\")?;
        }
        writeln!(p.out)?;
    }
    Ok(())
}

fn string(out: &mut impl Write, value: &[u8]) -> io::Result<()> {
    write!(out, "\"")?;
    for c in String::from_utf8_lossy(value).chars() {
        match c {
            '"' | '\\' => write!(out, "\\{c}")?,
            c if c < ' ' => write!(out, "\\u{:04x}", c as u32)?,
            c => write!(out, "{c}")?,
        }
    }
    write!(out, "\"")
}

fn print_json(mut p: Printer<'_, impl Write>, rows: &[Row], bytes: bool) -> io::Result<()> {
    write!(p.out, "{{\n   \"blockdevices\": [")?;
    objects(&mut p, rows, bytes, 6)?;
    writeln!(p.out, "\n   ]\n}}")
}
fn objects(
    p: &mut Printer<'_, impl Write>,
    rows: &[Row],
    bytes: bool,
    indent: usize,
) -> io::Result<()> {
    for (i, row) in rows.iter().enumerate() {
        if i == 0 {
            write!(p.out, "\n{:indent$}{{", "")?;
        } else {
            write!(p.out, ",{{")?;
        }
        let inner = indent + 3;
        for (j, value) in row.cells.iter().enumerate() {
            let comma = if j > 0 { "," } else { "" };
            let name = p.titles[j].to_lowercase();
            write!(p.out, "{comma}\n{:inner$}\"{name}\": ", "")?;
            let first = value.lines.first();
            match (p.cols[j].1, first) {
                (Lines, None) => write!(p.out, "[]")?,
                (Lines, _) => {
                    write!(p.out, "[\n{:1$}", "", inner + 4)?;
                    for (k, line) in value.lines.iter().enumerate() {
                        if k > 0 {
                            write!(p.out, ", ")?;
                        }
                        string(p.out, line)?;
                    }
                    write!(p.out, "\n{:inner$}]", "")?;
                }
                (_, None) => write!(p.out, "null")?,
                (Flag, _) => write!(p.out, "{}", value.number.is_some_and(|n| n != 0))?,
                (Number, Some(text)) => p.out.write_all(text)?,
                (Size, Some(text)) if bytes => p.out.write_all(text)?,
                (_, Some(text)) => string(p.out, text)?,
            }
        }
        if !row.children.is_empty() {
            write!(p.out, ",\n{:inner$}\"children\": [", "")?;
            objects(p, &row.children, bytes, indent + 6)?;
            write!(p.out, "\n{:inner$}]", "")?;
        }
        write!(p.out, "\n{:indent$}}}", "")?;
    }
    Ok(())
}

/// A row as printed: the tree's branch before its first line and before the
/// others, and its cells.
type Line<'a> = (String, String, &'a [Cell]);

fn branches<'a>(rows: &'a [Row], prefix: Option<&str>, ascii: bool, lines: &mut Vec<Line<'a>>) {
    let (end, branch, bar) = if ascii {
        ("`-", "|-", "| ")
    } else {
        ("└─", "├─", "│ ")
    };
    for (i, row) in rows.iter().enumerate() {
        let last = i + 1 == rows.len();
        let (first, rest) = match prefix {
            None => (String::new(), String::new()),
            Some(p) => (
                format!("{p}{}", if last { end } else { branch }),
                format!("{p}{}", if last { "  " } else { bar }),
            ),
        };
        let more = if row.children.is_empty() {
            ""
        } else {
            bar.trim_end()
        };
        lines.push((first, format!("{rest}{more}"), &row.cells));
        branches(&row.children, Some(&rest), ascii, lines);
    }
}

fn width(s: &[u8]) -> usize {
    std::str::from_utf8(s).map_or(s.len(), |u| u.chars().count())
}

fn print_table(
    p: Printer<'_, impl Write>,
    rows: &[Row],
    stem: Option<usize>,
    headings: bool,
    ascii: bool,
) -> io::Result<()> {
    let mut lines = Vec::new();
    if stem.is_some() {
        branches(rows, None, ascii, &mut lines);
    } else {
        lines.extend(
            rows.iter()
                .map(|r| (String::new(), String::new(), &r.cells[..])),
        );
    }
    let widths: Vec<usize> = (0..p.cols.len())
        .map(|i| {
            let tree = if stem == Some(i) { 1 } else { 0 };
            let data = lines
                .iter()
                .flat_map(|(first, _, cells)| {
                    let first = first.chars().count() * tree;
                    cells[i].lines.iter().map(move |l| first + width(l))
                })
                .max()
                .unwrap_or(0);
            let title = if headings { p.titles[i].len() } else { 0 };
            // Columns of sizes keep room for five characters, unless their
            // values are shorter than their heading.
            let hint = match p.cols[i] {
                ("FSUSE%", _) => 3,
                (_, Size) => 5,
                _ => 1,
            };
            if data < title {
                title
            } else {
                data.max(hint)
            }
        })
        .collect();
    let mut show = |row: Vec<Vec<u8>>, title: bool| -> io::Result<()> {
        for (i, value) in row.iter().enumerate() {
            if i > 0 {
                write!(p.out, " ")?;
            }
            let pad = widths[i].saturating_sub(width(value));
            let right = !matches!(p.cols[i].1, Text | Lines);
            if right {
                write!(p.out, "{:pad$}", "")?;
            }
            for &b in value {
                // A name may not move the cursor.
                if b.is_ascii_control() && !title {
                    write!(p.out, "\\x{b:02x}")?
                } else {
                    p.out.write_all(&[b])?
                }
            }
            if !right && i + 1 < row.len() {
                write!(p.out, "{:pad$}", "")?;
            }
        }
        writeln!(p.out)
    };
    if headings {
        show(
            p.titles.iter().map(|t| t.clone().into_bytes()).collect(),
            true,
        )?;
    }
    for (first, rest, cells) in &lines {
        let height = cells
            .iter()
            .map(|c| c.lines.len())
            .max()
            .unwrap_or(1)
            .max(1);
        for n in 0..height {
            let row = cells
                .iter()
                .enumerate()
                .map(|(i, cell)| {
                    let value = cell.lines.get(n).cloned().unwrap_or_default();
                    if stem != Some(i) {
                        return value;
                    }
                    let mut start = if n == 0 { first } else { rest }.clone().into_bytes();
                    start.extend(value);
                    start
                })
                .collect();
            show(row, false)?;
        }
    }
    Ok(())
}

#[test]
fn sizes_and_major_lists() {
    let shown: Vec<_> = [0, 512, 4096, 568406016, 1 << 41]
        .into_iter()
        .map(human)
        .collect();
    assert_eq!(shown, ["0B", "512B", "4K", "542.1M", "2T"]);
    assert_eq!(majors(OsStr::new("7,254")), Some(vec![7, 254]));
    assert_eq!(majors(OsStr::new("x")), None);
}
