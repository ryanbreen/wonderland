//! The groups as dumpe2fs lists them, and the free space that e2freefrag
//! measures.
use super::layout::*;
use super::*;

/// The runs of bits that are not set, among the first `count`.
fn extent_ranges(map: &[u8], count: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < count && bit(map, i) {
            i += 1
        }
        let start = i;
        while i < count && !bit(map, i) {
            i += 1
        }
        (i > start).then_some((start, i))
    })
}
type List = fn(&Disk, &mut File, usize, &Group) -> Result<Vec<(usize, usize)>>;
const LISTS: [(&str, List); 2] = [("blocks", Disk::free), ("inodes", Disk::free_inodes)];

impl Disk {
    /// The free blocks of a group, as the first of each run and the one after
    /// its last.
    fn free(&self, f: &mut File, g: usize, group: &Group) -> Result<Vec<(usize, usize)>> {
        let map = self.block_map(f, g, group)?;
        let span = self.span(g);
        Ok(extent_ranges(&map, span.len().div_ceil(self.ratio))
            .map(|(a, b)| {
                let end = (span.start + b * self.ratio).min(span.end);
                (span.start + a * self.ratio, end)
            })
            .collect())
    }
    /// The inodes of a group that are not in use, in the same way.
    fn free_inodes(&self, f: &mut File, g: usize, group: &Group) -> Result<Vec<(usize, usize)>> {
        let map = self.inode_map(f, g, group)?;
        let first = g * self.ipg + 1;
        Ok(extent_ranges(&map, self.ipg)
            .map(|(a, b)| (first + a, first + b))
            .collect())
    }
    /// List the groups. A bitmap that cannot be used is left out, and what is
    /// wrong with the first one comes back.
    pub(super) fn groups(
        &self,
        f: &mut File,
        out: &mut impl Write,
        compact: bool,
        hex: bool,
    ) -> Result<Option<Error>> {
        let mut wrong = None;
        // The checksums in a copy of the descriptors are out of date once a bitmap
        // changes. That is an error, and the bitmap is shown all the same.
        let loose = self.given.is_some().then(|| Self {
            unchecked: true,
            ..self.clone()
        });
        if compact {
            writeln!(out, "group:block:super:gdt:bbitmap:ibitmap:itable")?
        }
        let num = |v: usize| match hex {
            true if self.incompat() & WIDE != 0 => format!("0x{v:08x}"),
            true => format!("0x{v:04x}"),
            false => v.to_string(),
        };
        for g in 0..self.count {
            let d = self.group(f, g)?;
            let copies = self.copies(g);
            let span = self.span(g);
            let gdt = copies
                .descriptors
                .map(|(first, count)| match copies.single {
                    true if compact => first.to_string(),
                    true => num(first),
                    false => format!("{}-{}", num(first), num(first + count - 1)),
                });
            if compact {
                let superblock = copies
                    .superblock
                    .map_or_else(|| "-1".into(), |n| n.to_string());
                writeln!(
                    out,
                    "{g}:{}:{superblock}:{}:{}:{}:{}",
                    span.start,
                    gdt.unwrap_or_else(|| "-1".into()),
                    d.block_map,
                    d.inode_map,
                    d.table
                )?;
                continue;
            }
            if g == 0 {
                writeln!(out)?;
            }
            write!(
                out,
                "Group {g}: (Blocks {}-{})",
                num(span.start),
                num(span.end - 1)
            )?;
            if let Some(expected) = d.expected {
                write!(out, " csum 0x{:04x}", d.sum)?;
                if expected != d.sum {
                    write!(out, " (EXPECTED 0x{expected:04x})")?;
                }
                let names: Vec<_> = [
                    (INODES_UNUSED, "INODE_UNINIT"),
                    (BLOCKS_UNUSED, "BLOCK_UNINIT"),
                    (TABLE_ZEROED, "ITABLE_ZEROED"),
                ]
                .into_iter()
                .filter_map(|(bit, name)| (d.flags & bit != 0).then_some(name))
                .collect();
                if !names.is_empty() {
                    write!(out, " [{}]", names.join(", "))?;
                }
            }
            writeln!(out)?;
            let mut place = String::new();
            if let Some(block) = copies.superblock {
                let which = if g == 0 { "Primary" } else { "Backup" };
                place = format!("{which} superblock at {}", num(block));
            }
            if let Some(gdt) = gdt {
                let more = if place.is_empty() { "" } else { ", " };
                let noun = if copies.single {
                    "descriptor"
                } else {
                    "descriptors"
                };
                place.push_str(&format!("{more}Group {noun} at {gdt}"));
            }
            if !place.is_empty() {
                writeln!(out, "  {place}")?;
            }
            if let (Some((first, count)), 1..) = (copies.descriptors, copies.reserved) {
                writeln!(
                    out,
                    "  Reserved GDT blocks at {}-{}",
                    num(first + count),
                    num(first + count + copies.reserved - 1)
                )?
            }
            // A block may lie in another group, whose number is then shown.
            let from = |block: usize| {
                if span.contains(&block) {
                    format!(" (+{})", block - span.start)
                } else if self.incompat() & FLEX != 0 && block >= self.first {
                    let other = (block - self.first) / self.per;
                    format!(" (bg #{other} + {})", block - self.base(other))
                } else {
                    String::new()
                }
            };
            for (name, block, sum) in [
                ("Block", d.block_map, d.block_map_sum),
                ("Inode", d.inode_map, d.inode_map_sum),
            ] {
                write!(out, "  {name} bitmap at {}{}", num(block), from(block))?;
                if self.has_sums() {
                    write!(out, ", csum 0x{sum:08x}")?;
                }
                writeln!(out)?;
            }
            // Of a bitmap that a group starts with this shows +0, and of a table nothing.
            let place = Some(d.table).filter(|&at| at != span.start);
            writeln!(
                out,
                "  Inode table at {}-{}{}",
                num(d.table),
                num(d.table.wrapping_add(self.table - 1)),
                place.map(from).unwrap_or_default()
            )?;
            let unit = if self.restrict() & BIGALLOC != 0 {
                "clusters"
            } else {
                "blocks"
            };
            write!(
                out,
                "  {} free {unit}, {} free inodes, {} directories",
                d.free_blocks, d.free_inodes, d.directories
            )?;
            if d.unused > 0 {
                write!(out, ", {} unused inodes", d.unused)?;
            }
            writeln!(out)?;
            for (name, list) in LISTS {
                let mut ranges = list(self, f, g, &d);
                if let Err(e) = ranges {
                    wrong.get_or_insert(e);
                    let Some(loose) = &loose else {
                        continue;
                    };
                    ranges = list(loose, f, g, &d);
                }
                let Ok(ranges) = ranges else {
                    continue;
                };
                let shown: Vec<_> = ranges
                    .into_iter()
                    .map(|(a, b)| match b - a {
                        1 => num(a),
                        _ => format!("{}-{}", num(a), num(b - 1)),
                    })
                    .collect();
                writeln!(out, "  Free {name}: {}", shown.join(", "))?
            }
        }
        Ok(wrong)
    }
    pub(super) fn fragmentation(
        &self,
        f: &mut File,
        out: &mut impl Write,
        path: &OsStr,
        kib: Option<usize>,
    ) -> Result<()> {
        let scale = self.size / 1024;
        if kib.is_some_and(|k| !k.is_power_of_two() || k < scale || k > u32::MAX as usize) {
            return Err(Error::other("invalid chunk size"));
        }
        let chunk = kib.unwrap_or(scale) / scale;
        write!(out, "Device: ")?;
        out.write_all(path.as_bytes())?;
        writeln!(out, "\nBlocksize: {} bytes", self.size)?;
        let failed = |text: &str| {
            let mut line = path.as_bytes().to_vec();
            line.extend_from_slice(format!(": {text} while reading block bitmap\n").as_bytes());
            reported(line, 1)
        };
        if self.incompat() & JOURNAL_DEVICE != 0 {
            return Err(failed("Operation not supported on an external journal"));
        }
        let (mut min, mut max, mut sum, mut extents, mut chunks) = (self.blocks, 0, 0, 0, 0);
        let mut hist = std::collections::BTreeMap::new();
        let mut count = |a: usize, b: usize| {
            let n = b - a;
            min = min.min(n);
            max = max.max(n);
            extents += 1;
            sum += n;
            chunks += (b / chunk).saturating_sub(a.div_ceil(chunk));
            let row = hist.entry((n * scale).ilog2()).or_insert((0, 0));
            row.0 += 1;
            row.1 += n;
        };
        // A free extent can go on in the next group.
        let mut last = None;
        for g in 0..self.count {
            let d = self.group(f, g)?;
            let ranges = self
                .free(f, g, &d)
                .map_err(|e| failed(&bu_diag::file_error(&e)))?;
            for (a, b) in ranges {
                last = match last {
                    Some((start, end)) if end == a => Some((start, b)),
                    _ => {
                        last.inspect(|&(a, b)| count(a, b));
                        Some((a, b))
                    }
                };
            }
        }
        last.inspect(|&(a, b)| count(a, b));
        // The superblock has its own count.
        let free = self.wide(12, 0x158);
        writeln!(
            out,
            "Total blocks: {}\nFree blocks: {free} ({:.1}%)\n",
            self.blocks,
            100. * free as f64 / self.blocks as f64
        )?;
        if kib.is_some() {
            let total = self.blocks / chunk + 1;
            writeln!(out,"Chunksize: {} bytes ({chunk} blocks)\nTotal chunks: {total}\nFree chunks: {chunks} ({:.1}%)\n",chunk*self.size,100.*chunks as f64/total as f64)?
        }
        if extents == 0 {
            return Ok(());
        }
        writeln!(out,"Min. free extent: {} KB \nMax. free extent: {} KB\nAvg. free extent: {} KB\nNum. free extent: {extents}\n",min*scale,max*scale,sum/extents*scale)?;
        writeln!(out,"HISTOGRAM OF FREE EXTENT SIZES:\nExtent Size Range :  Free extents   Free Blocks  Percent")?;
        for (k, (n, blocks)) in hist {
            let unit = ["K", "M", "G", "T", "P", "E"][k as usize / 10];
            writeln!(
                out,
                "{:5}{unit}...{:5}{unit}-  :{n:14}{blocks:14}{:8.2}%",
                1 << (k % 10),
                2 << (k % 10),
                100. * blocks as f64 / free as f64
            )?
        }
        Ok(())
    }
}
