//! sadf -c: the data files of sysstat 9 to 11 in the form of sysstat 12.
//!
//! No description of these is published either. The fields of an item come from files that
//! those versions wrote of made up systems, and from files where each byte of an item has a
//! value of its own, which the original converted.
use super::*;
use std::io::Read;
use store::COUNTED;
use sysstat::{read, u32_at, u64_at, Form, Listed, FORMAT, FORMS, MAGIC};

/// The forms that this program reads: that of 9.1.6 to 10.2, and that of 10.3 to 11.6.
const FORMATS: [u16; 2] = [0x2171, 0x2173];
/// The form of a report that has no other than the first.
const FIRST: u32 = 0x8a;

/// Where a part of an item is, where it goes, and how long it is. A counter of 4 bytes
/// that goes to one of 8 has zeros after it.
type Part = [usize; 3];
/// How the items of a report change.
struct Change {
    id: u32,
    magic: u32,
    parts: Vec<Part>,
}
impl Change {
    /// How a report of an old file with a number, a form, and items of a size changes.
    fn new(id: u32, magic: u32, size: usize, form: &Form) -> Option<Self> {
        // Counters of 8 bytes had a place of 16 each, and those of 4 bytes grew.
        let wide = |n: usize| (0..n).map(|k| [16 * k, 8 * k, 8]).collect::<Vec<Part>>();
        let grown = |n: usize| (0..n).map(|k| [4 * k, 8 * k, 4]).collect::<Vec<Part>>();
        let with = |mut parts: Vec<Part>, more: &[Part]| {
            parts.extend(more);
            parts
        };
        let parts = match (id, magic) {
            (1, FIRST) => wide(10),
            (2 | 35, FIRST) => wide(2),
            (3, FIRST | 0x8b) => vec![[0, 0, 4]],
            (6, FIRST) => grown(5),
            (8, FIRST) => grown(4),
            (9, FIRST) => vec![[0, 0, 8], [20, 16, 4], [8, 24, 12]],
            (9, 0x8b) => vec![[0, 0, 16], [28, 16, 4], [16, 24, 12]],
            (10, FIRST) => vec![[0, 0, 28]],
            (11, 0x8b) => vec![[0, 0, 8], [16, 24, 16], [32, 48, 24]],
            (12, FIRST) => vec![[0, 0, 56], [56, 60, 15]],
            (12, 0x8b) => with(wide(7), &[[112, 60, 15]]),
            (12, 0x8c) => with(wide(7), &[[112, 56, 4], [116, 60, 15], [132, 76, 1]]),
            (13, FIRST) => vec![[0, 0, 72], [72, 72, 15]],
            (13, 0x8b) => with(wide(9), &[[144, 72, 15]]),
            (17 | 18, 0x8b) => wide(8),
            (25, 0x8b) => wide(10),
            (26, 0x8b) => wide(11),
            (34, FIRST) => vec![[0, 0, 16]],
            (37, FIRST) => with(wide(5), &[[80, 40, 127], [208, 168, 127]]),
            // The others only had more fields at the end, or none that changed.
            (7 | 17 | 18 | 25 | 26, FIRST) => vec![[0, 0, size]],
            _ if magic == form.1 => vec![[0, 0, size]],
            _ => return None,
        };
        Some(Self { id, magic, parts })
    }
    fn item(&self, data: &[u8], form: &Form) -> Vec<u8> {
        let mut item = vec![0; form.2 as usize];
        for &[from, to, len] in &self.parts {
            // Some versions had fewer fields.
            let from = from.min(data.len());
            let len = len.min(data.len() - from).min(item.len() - to);
            item[to..to + len].copy_from_slice(&data[from..from + len]);
        }
        if (self.id, self.magic) == (10, FIRST) {
            // A line's number had one more, so that 0 stood for none.
            let line = u32_at(&item, 24).wrapping_sub(1);
            item[24..].copy_from_slice(&line.to_le_bytes());
        }
        item
    }
    /// Whether an item is one of those after the last that is used.
    fn blank(&self, item: &[u8]) -> bool {
        let none = |at: usize| item.get(at).is_none_or(|&b| b == 0);
        match self.id {
            10 => self.magic == FIRST && u32_at(item, 24) == u32::MAX,
            11 => u32_at(item, 64) == 0 && u32_at(item, 68) == 0,
            12 => none(60),
            13 => none(72),
            36 => u32_at(item, 0) == 0,
            37 => u64_at(item, 0) == 0,
            38 => none(32),
            _ => false,
        }
    }
}
/// A report of an old file.
struct Report {
    change: Change,
    form: Form,
    counted: bool,
    items: u32,
    parts: u32,
    size: usize,
}
impl Report {
    /// Reads the items of a sample, and writes them.
    fn sample(&self, r: &mut impl Read, w: &mut impl Write) -> Result<()> {
        let count = (self.items as usize).checked_mul(self.parts as usize);
        let most = sysstat::LIMIT / self.size.max(self.form.2 as usize);
        let count = count.filter(|n| *n <= most);
        let data = read(r, count.ok_or_else(invalid)? * self.size)?;
        let mut items: Vec<_> = data
            .chunks_exact(self.size)
            .map(|item| self.change.item(item, &self.form))
            .take_while(|item| !self.change.blank(item))
            .collect();
        if self.change.id == 3 {
            // The interrupts had no names: the first is their sum, and then come their numbers.
            for (n, item) in items.iter_mut().enumerate() {
                let name = n.checked_sub(1).map_or("sum".into(), |n| n.to_string());
                let len = name.len().min(8);
                item[4..4 + len].copy_from_slice(&name.as_bytes()[..len]);
            }
        }
        if self.counted {
            let items = match self.change.id {
                3 => 1,
                _ => items.len() as u32 / self.parts,
            };
            w.write_all(&items.to_le_bytes())?;
        }
        w.write_all(&items.concat())
    }
}
/// Which version of sysstat wrote a file that this program converts, if one did.
pub(super) fn version(start: &[u8]) -> Option<(u16, [u8; 4])> {
    let format = u16::from_le_bytes([*start.get(2)?, *start.get(3)?]);
    let version = start.get(4..8)?.try_into().ok()?;
    let format = match start.starts_with(&MAGIC) {
        true => format,
        false => format.swap_bytes(),
    };
    (format != FORMAT).then_some((format, version))
}
/// The day of such a file, such as 20261231, if its form is known.
pub(super) fn date(start: &[u8]) -> Option<String> {
    let format = u16::from_le_bytes([*start.get(2)?, *start.get(3)?]);
    if !start.starts_with(&MAGIC) || !FORMATS.contains(&format) {
        return None;
    }
    let at = if format == FORMATS[1] {
        76 + 20
    } else {
        8 + 12
    };
    let &[day, month, year] = start.get(at..at + 3)? else {
        return None;
    };
    let known = (1..=31).contains(&day) && month < 12;
    known.then(|| format!("{}{:02}{day:02}", 1900 + u16::from(year), month + 1))
}
/// Writes an old file in the form of now. `hertz` is how many ticks of the processors' clocks a
/// second of its system had, which it does not say.
pub(super) fn convert(r: &mut impl Read, hertz: u64, w: &mut impl Write) -> Result<()> {
    let mut head = read(r, 8)?;
    let format = u16::from_le_bytes([head[2], head[3]]);
    if head[..2] != MAGIC || !FORMATS.contains(&format) {
        return Err(io::Error::other(history::FileError::Strange));
    }
    let newer = format == FORMATS[1];
    let mut size = 280;
    if newer {
        head.extend(read(r, 68)?);
        size = u32_at(&head, 8) as usize;
    }
    let start = read(r, size)?;
    // The newer form also has the last count of processors, and how many of the reports can
    // have another number of items after a restart.
    let ([number, changing], date) = match newer {
        true => ([12, 16].map(|at| u32_at(&start, at)), 20),
        false => ([u32_at(&start, 8), 0], 12),
    };
    let names = date + 4;
    let names = start.get(names..names + 4 * 65).ok_or_else(invalid)?;
    if start[date + 3] != 8 {
        let why = "a file from a machine of 32 bits, which this program does not convert";
        return Err(io::Error::other(why));
    }
    if number > 256 || changing > number {
        return Err(invalid());
    }
    let table = read(r, 20 * number as usize)?;
    let mut reports = Vec::new();
    for line in table.chunks_exact(20) {
        let [id, magic, items, parts, size] = std::array::from_fn(|n| u32_at(line, 4 * n));
        let known = FORMS.iter().find(|((known, ..), ..)| *known == id);
        let size = size as usize;
        let change = known.and_then(|(form, ..)| Change::new(id, magic, size, form));
        let (Some((form, kind, _)), Some(change)) = (known, change) else {
            let why = format!("report {id} is in a form that is not known ({magic:#x})");
            return Err(io::Error::other(why));
        };
        if parts == 0 || size == 0 {
            return Err(invalid());
        }
        reports.push(Report {
            change,
            form: *form,
            counted: COUNTED.contains(kind),
            items,
            parts,
            size,
        });
    }
    // There is always a report of the processors, whose number is that of the file.
    let cpus = |reports: &[Report]| {
        let mut all = reports.iter().filter(|report| report.change.id == 1);
        all.next().map(|report| report.items).ok_or_else(invalid)
    };
    let listed = |report: &Report| Listed {
        form: report.form,
        count: match report.change.id {
            3 => [1, report.items],
            _ => [report.items, report.parts],
        },
        counted: report.counted,
    };
    let year = u32::from(start[date + 2]);
    let table: Vec<_> = reports.iter().map(listed).collect();
    let first = store::Start {
        converted: true,
        version: std::array::from_fn(|n| head[4 + n]),
        time: u64_at(&start, 0),
        hertz,
        numbers: [cpus(&reports)?, number, year],
        date: [start[date], start[date + 1]],
        names: names.chunks_exact(65).map(sysstat::text).collect(),
        zone: b"",
    };
    w.write_all(&first.bytes(&table))?;
    loop {
        let mut record = vec![0; 48];
        if r.read(&mut record[..1])? == 0 {
            return Ok(());
        }
        r.read_exact(&mut record[1..])?;
        let ticks = u128::from(u64_at(&record, 16)) * 100 / u128::from(hertz.max(1));
        let since = u64::try_from(ticks).map_err(|_| invalid())?;
        w.write_all(&since.to_le_bytes())?;
        w.write_all(&record[32..40])?;
        w.write_all(&[0; 4])?;
        w.write_all(&record[40..44])?;
        match record[40] {
            1 => {
                for report in &reports {
                    report.sample(r, w)?;
                }
            }
            2 => {
                // Each report that can change says how many items it has from now on.
                for line in read(r, 20 * changing as usize)?.chunks_exact(20) {
                    let id = u32_at(line, 0);
                    for report in reports.iter_mut().filter(|r| r.change.id == id) {
                        report.items = u32_at(line, 8);
                    }
                }
                w.write_all(&cpus(&reports)?.to_le_bytes())?;
            }
            4 => w.write_all(&read(r, store::COMMENT)?)?,
            _ => return Err(invalid()),
        }
    }
}
