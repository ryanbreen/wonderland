//! The disk reports, from the counters of proc_diskstats(5).
use crate::{write_row, Heading};
use bu_proc::Proc;
use std::io::{self, Write};

pub(crate) struct Disk {
    name: Vec<u8>,
    /// A device of its own, rather than a partition of one.
    whole: bool,
    /// Requests, merged requests, sectors, and milliseconds, for reads and then for
    /// writes, the requests in flight, and the busy and the weighted milliseconds.
    counts: [u64; 11],
}

fn unusable(why: &str) -> io::Error {
    io::Error::other(format!("Unable to create diskstat structure{why}"))
}

/// Every device that the kernel lists, in its order.
pub(crate) fn read(proc: &Proc) -> io::Result<Vec<Disk>> {
    let stats = proc
        .read("diskstats")
        .map_err(|e| unusable(&format!(": {}", bu_diag::file_error(&e))))?;
    let mut disks = parse(&stats).ok_or_else(|| unusable(""))?;
    // sysfs(5) has a directory for each device in /sys/block, and none for a partition.
    let block = proc.procfs().with_file_name("sys").join("block");
    if !proc.native() && block.is_dir() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        for disk in &mut disks {
            disk.whole = block.join(OsStr::from_bytes(&disk.name)).exists();
        }
    } else {
        let names: Vec<_> = disks.iter().map(|disk| disk.name.clone()).collect();
        for disk in &mut disks {
            disk.whole = !names.iter().any(|name| part_of(&disk.name, name));
        }
    }
    Ok(disks)
}

pub(crate) fn parse(stats: &[u8]) -> Option<Vec<Disk>> {
    let disks = stats
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line
                .split(u8::is_ascii_whitespace)
                .filter(|field| !field.is_empty())
                .skip(2);
            let name = fields.next()?.to_vec();
            let mut counts = [0; 11];
            for count in &mut counts {
                *count = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
            }
            Some(Disk {
                name,
                whole: true,
                counts,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!disks.is_empty()).then_some(disks)
}

/// Whether `name` is `disk` with the number of a partition, as in sda1 and nvme0n1p1.
fn part_of(name: &[u8], disk: &[u8]) -> bool {
    let Some(rest) = name.strip_prefix(disk) else {
        return false;
    };
    let number = if disk.last().is_some_and(u8::is_ascii_digit) {
        rest.strip_prefix(b"p").unwrap_or_default()
    } else {
        rest
    };
    !number.is_empty() && number.iter().all(u8::is_ascii_digit)
}

pub(crate) fn table(
    out: &mut dyn Write,
    disks: &[Disk],
    heading: &Heading,
    wide: bool,
    stamp: Option<&(String, String)>,
) -> io::Result<()> {
    let widths = if wide {
        [9, 9, 11, 11, 9, 9, 11, 11, 7, 7]
    } else {
        [6, 6, 7, 7, 6, 6, 7, 7, 6, 6]
    };
    let mut first = true;
    // The place of a device in the kernel's list, partitions included, decides where the
    // headings are repeated.
    for (place, disk) in disks.iter().enumerate().filter(|(_, disk)| disk.whole) {
        if (first && !heading.shown) || heading.due(place) {
            first = false;
            out.write_all(if wide {
                b"disk- -------------------reads------------------- -------------------writes------------------ ------IO-------"
            } else {
                b"disk- ------------reads------------ ------------writes----------- -----IO------"
            })?;
            if stamp.is_some() {
                out.write_all(b" -----timestamp-----")?;
            }
            write!(out, "\n{:5}", "")?;
            write_row(
                out,
                &widths,
                [
                    "total", "merged", "sectors", "ms", "total", "merged", "sectors", "ms", "cur",
                    "sec",
                ],
            )?;
            if let Some((zone, _)) = stamp {
                write!(out, " {zone:>19}")?;
            }
            writeln!(out)?;
        }
        out.write_all(&disk.name)?;
        write!(out, "{:1$}", "", 5usize.saturating_sub(disk.name.len()))?;
        let mut counts = disk.counts;
        // The reference shows thousands of requests in flight, and whole seconds.
        counts[8] /= 1000;
        counts[9] /= 1000;
        write_row(out, &widths, counts)?;
        if let Some((_, time)) = stamp {
            write!(out, " {time}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub(crate) fn sum(out: &mut dyn Write, disks: &[Disk]) -> io::Result<()> {
    let mut sums = [0u64; 11];
    let whole = disks.iter().filter(|disk| disk.whole);
    for disk in whole.clone() {
        for (i, (sum, &count)) in sums.iter_mut().zip(&disk.counts).enumerate() {
            // The last three are in thousands and seconds, whatever their labels say.
            *sum = sum.wrapping_add(if i < 8 { count } else { count / 1000 });
        }
    }
    let disks_seen = whole.count();
    writeln!(out, "{disks_seen:>13} disks")?;
    writeln!(out, "{:>13} partitions", disks.len() - disks_seen)?;
    for (n, label) in sums.iter().zip([
        "total reads",
        "merged reads",
        "read sectors",
        "milli reading",
        "writes",
        "merged writes",
        "written sectors",
        "milli writing",
        "inprogress IO",
        "milli spent IO",
        "milli weighted IO",
    ]) {
        writeln!(out, "{n:>13} {label}")?;
    }
    Ok(())
}

/// The device called `name`, or the reference's words for one that is not there.
pub(crate) fn find<'a>(disks: &'a [Disk], name: &[u8]) -> Result<&'a Disk, Vec<u8>> {
    disks
        .iter()
        .find(|disk| disk.name == name)
        .ok_or_else(|| [b"Disk/Partition ", name, b" not found"].concat())
}

pub(crate) fn partition(
    out: &mut dyn Write,
    disk: &Disk,
    heading: bool,
    row: bool,
) -> io::Result<()> {
    if heading {
        out.write_all(&disk.name)?;
        write!(out, "{:1$}", "", 10usize.saturating_sub(disk.name.len()))?;
        writeln!(out, "      reads      read sectors      writes  requested writes")?;
    }
    if !row {
        return Ok(());
    }
    let [reads, _, read, _, writes, _, written, ..] = disk.counts;
    writeln!(out, "{reads:>21} {read:>17} {writes:>11} {written:>17}")
}
