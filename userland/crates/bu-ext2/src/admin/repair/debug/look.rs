//! The requests that show attributes, trees of extents, single blocks, and what is free.
use super::super::super::check::Editor;
use super::super::super::header::{date, feature, names as feature_names};
use super::*;

/// How many bytes a row of a dump has.
const ROW: usize = 16;

/// A feature that no volume here can have.
fn is_unknown(name: &str) -> bool {
    let rare = [
        "lazy_bg",
        "snapshot_bitmap",
        "compression",
        "dirdata",
        "replica",
    ];
    name.starts_with("FEATURE_") || rare.contains(&name)
}
/// Show bytes in rows, by where they are, as octal numbers. Rows that are the same as the one
/// before are left out.
pub(super) fn rows(data: &[u8], out: &mut impl Write) -> Result<()> {
    let (mut last, mut left_out) = (None, false);
    for (i, row) in data.chunks(ROW).enumerate() {
        if last.is_some_and(|last: &[u8]| last.starts_with(row)) {
            if !left_out {
                writeln!(out, "*")?;
            }
            left_out = true;
            continue;
        }
        (last, left_out) = (Some(row), false);
        write!(out, "{:04o}  ", i * ROW)?;
        for k in 0..ROW {
            match row.get(k) {
                Some(b) => write!(out, "{b:02x}")?,
                None => write!(out, "  ")?,
            }
            if k % 2 == 1 {
                write!(out, " ")?;
            }
        }
        let text: String = row
            .iter()
            .map(|b| match b {
                b' '..=b'~' => *b as char,
                _ => '.',
            })
            .collect();
        writeln!(out, " {text}")?;
    }
    writeln!(out)
}
/// Whether a value is shown as text: less than an eighth of it cannot be printed.
fn is_text(value: &[u8]) -> bool {
    let strange = value.iter().filter(|c| !matches!(c, b' '..=b'~')).count();
    strange == 0 || 8 * strange < value.len()
}
fn hex(value: &[u8], out: &mut impl Write) -> Result<()> {
    value.iter().try_for_each(|byte| write!(out, "{byte:02x} "))
}
/// The names and the values of a list of attributes as they are stored, where `base` is where
/// the list begins, and `first` where its first entry does.
fn show_entries(data: &[u8], first: usize, base: usize, out: &mut impl Write) -> Result<()> {
    let mut at = first;
    while let Some(entry) = data.get(at..at + 16).filter(|e| long(e, 0) != 0) {
        let (len, start) = (usize::from(entry[0]), word(entry, 2));
        let (inode, size) = (long(entry, 4), long(entry, 8));
        writeln!(
            out,
            "offset = {at} ({at:04o}), hash = {}, name_len = {len}, name_index = {}\n\
             value_offset = {start} ({:04o}), value_inum = {inode}, value_size = {size}",
            long(entry, 12),
            entry[1],
            base + start
        )?;
        let Some(name) = data.get(at + 16..at + 16 + len) else {
            return writeln!(out, "the name goes past the end");
        };
        write!(out, "name = ")?;
        write!(out, "{}\nvalue = ", spelled(name))?;
        let value = (base + start)..(base + start).saturating_add(size);
        if inode != 0 {
            write!(out, "<ino {inode}>")?;
        } else if size == 0 {
        } else if let Some(value) = data.get(value) {
            let strange = value.iter().filter(|c| !matches!(c, b' '..=b'~')).count();
            if strange <= 3 {
                write!(out, "{}", spelled(value))?;
            } else {
                writeln!(out, "<hexdump>")?;
                rows(value, out)?;
            }
        } else {
            write!(out, "<it goes past the end>")?;
        }
        writeln!(out, "\n")?;
        at += (16 + len).next_multiple_of(4);
    }
    writeln!(out, "last entry found at offset {at} ({at:04o})")
}
/// Show a block as one of attributes.
fn show_attributes(block: &[u8], out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "magic = {:08x}, length = {}",
        long(block, 0),
        block.len()
    )?;
    if long(block, 0) != ATTRIBUTES {
        return Ok(());
    }
    writeln!(
        out,
        "refcount = {}, blocks = {}\nhash = {:08x}, checksum = {:08x}\n\
         reserved: {:08x} {:08x} {:08x}\n",
        long(block, 4),
        long(block, 8),
        long(block, 12),
        long(block, 16),
        long(block, 20),
        long(block, 24),
        long(block, 28)
    )?;
    show_entries(block, 32, 0, out)
}
/// An access list as the system gives it to programs, of one as ext4 stores it: see acl(5) and
/// "POSIX ACLs" in the kernel.org ext4 documentation. An entry for all of its kind has no
/// number there.
fn long_list(list: &[u8]) -> Option<Vec<u8>> {
    if list.len() < 4 || long(list, 0) != 1 {
        return None;
    }
    let mut full = 2u32.to_le_bytes().to_vec();
    let mut at = 4;
    while at < list.len() {
        let named = matches!(word(list.get(at..at + 2)?, 0), 2 | 8);
        let len = if named { 8 } else { 4 };
        full.extend_from_slice(list.get(at..at + len)?);
        if !named {
            full.extend_from_slice(&[0xff; 4]);
        }
        at += len;
    }
    Some(full)
}
/// How the original has the bytes of a value that are not letters in quotes.
fn escaped(value: &[u8]) -> String {
    let mut text = String::new();
    for &b in value {
        match b {
            7 => text += "\\a",
            8 => text += "\\b",
            9 => text += "\\t",
            10 => text += "\\n",
            11 => text += "\\v",
            12 => text += "\\f",
            b'\\' => text += "\\\\",
            b'"' => text += "\\\"",
            b'\'' => text += "\\'",
            b' '..=b'~' => text.push(b as char),
            _ => text += &format!("\\{b:03o}"),
        }
    }
    text
}
/// An entry of a node of a tree of extents.
struct Branch {
    level: usize,
    /// Which one of its node it is, and how many that has.
    number: (usize, usize),
    first: usize,
    /// The last block of the file that it leads to.
    last: usize,
    block: usize,
    /// How many blocks it has, if it is one of data.
    count: Option<usize>,
    unwritten: bool,
}
/// Follow a tree of extents that was found to be sound.
fn branches(
    d: &Disk,
    f: &mut File,
    (node, level, end): (&[u8], usize, usize),
    found: &mut Vec<Branch>,
) -> Result<()> {
    let (count, depth) = (word(node, 2), word(node, 6));
    // No tree is deeper, and each level has a number of its own.
    if word(node, 0) != 0xf30a || depth > 5 {
        return refuse("Corrupt extent header");
    }
    let entries: Vec<_> = node[12..].chunks_exact(12).take(count).collect();
    for (i, entry) in entries.iter().enumerate() {
        let first = long(entry, 0);
        let mut branch = Branch {
            level,
            number: (i + 1, count),
            first,
            last: 0,
            block: 0,
            count: None,
            unwritten: false,
        };
        if depth == 0 {
            let len = word(entry, 4);
            branch.unwritten = len > 0x8000;
            let len = if branch.unwritten { len - 0x8000 } else { len };
            branch.block = long(entry, 8) | word(entry, 6) << 32;
            branch.last = (first + len).saturating_sub(1);
            branch.count = Some(len);
            found.push(branch);
            continue;
        }
        let next = entries.get(i + 1).map_or(end, |next| long(next, 0));
        branch.block = long(entry, 4) | word(entry, 8) << 32;
        branch.last = next.saturating_sub(1).max(first);
        let child = d.block(f, branch.block)?;
        if word(&child, 6) + 1 != depth {
            return refuse("Corrupt extent header");
        }
        found.push(branch);
        branches(d, f, (&child, level + 1, next), found)?;
    }
    Ok(())
}

impl Disk {
    /// The attributes of a file, or why they cannot be read.
    fn list_attributes(&self, f: &mut File, n: usize) -> Result<Vec<Attribute>> {
        let inode = self.load_inode(f, n)?;
        self.attributes(f, &inode)
    }
    fn dump_extents(
        &self,
        f: &mut File,
        (n, title): (usize, &[u8]),
        (set, cmd): (&str, &str),
        out: &mut impl Write,
    ) -> Result<()> {
        let inode = self.load_inode(f, n)?;
        if !has_extents(&inode) {
            return Err(Error::other(Plain(format!(
                "{}: does not uses extent block maps",
                show(title)
            ))));
        }
        let failed = |e| during(&e, &format!("reading the extents of inode {n}"));
        self.map(f, n, &inode).map_err(failed)?;
        let blocks = length(&inode).div_ceil(self.size);
        let mut found = Vec::new();
        branches(self, f, (&inode[40..100], 0, blocks), &mut found).map_err(failed)?;
        let depth = word(&inode, 46);
        let wide = |n: usize| n.to_string().len().max(5);
        let (lw, pw) = (wide(blocks), wide(self.blocks));
        writeln!(
            out,
            "Level Entries {:>w$} {:>p$} Length Flags",
            "Logical",
            "Physical",
            w = 2 * lw + 3,
            p = 2 * pw + 3
        )?;
        let _ = cmd;
        for b in found {
            let hidden = if b.count.is_some() { 'n' } else { 'l' };
            let only = set.contains('n') || set.contains('l');
            if only && set.contains(hidden) && !(set.contains('n') && set.contains('l')) {
                continue;
            }
            write!(
                out,
                "{:2}/{depth:2} {:3}/{:3} {:lw$} - {:lw$} {:pw$}",
                b.level, b.number.0, b.number.1, b.first, b.last, b.block
            )?;
            match b.count {
                Some(count) => writeln!(
                    out,
                    " - {:pw$} {count:6} {}",
                    b.block + count - 1,
                    if b.unwritten { "Uninit" } else { "" }
                )?,
                None => writeln!(out, " {:pw$}   {:6}", "", b.last + 1 - b.first)?,
            }
        }
        Ok(())
    }
    /// Say in how many pieces a file lies.
    fn pieces(
        &self,
        f: &mut File,
        (n, title): (usize, &[u8]),
        detailed: bool,
        out: &mut impl Write,
    ) -> Result<()> {
        let inode = self.load_inode(f, n)?;
        let runs = self
            .map(f, n, &inode)
            .map_err(|e| during(&e, &format!("reading the blocks of inode {n}")))?;
        let mut parts: Vec<(usize, usize, usize, Option<usize>)> = Vec::new();
        for run in &runs {
            let Use::Data(first) = run.place else {
                continue;
            };
            let expected = parts
                .last()
                .map(|&(at, block, count, _)| (at + count, block + count));
            match (parts.last_mut(), expected) {
                (Some(last), Some(next)) if next == (first, run.block) => last.2 += run.count,
                (_, next) => {
                    let next = next.filter(|next| next.0 == first).map(|next| next.1);
                    parts.push((first, run.block, run.count, next));
                }
            }
        }
        let title = displayed(title);
        if detailed {
            writeln!(out)?;
            out.write_all(&title)?;
            writeln!(
                out,
                " has {} block(s), i_size is {}\n ext logical physical expected  length",
                self.held(&inode),
                length(&inode)
            )?;
            for (i, (first, block, count, expected)) in parts.iter().enumerate() {
                let expected = expected.map(|n| n.to_string()).unwrap_or_default();
                writeln!(out, "{i:4} {first:7} {block:8} {expected:>8} {count:7}")?;
            }
        }
        out.write_all(&title)?;
        writeln!(
            out,
            ": {} contiguous extents{}",
            parts.len(),
            if is_directory(&inode) { " (dir)" } else { "" }
        )
    }
}

impl Session {
    /// Carry out a request that shows something, if it is one of these.
    pub(super) fn look(
        &mut self,
        ed: &mut Editor,
        (name, cmd): (&str, &str),
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        let one = || match rest {
            [path] => Ok(*path),
            _ => Err(usage()),
        };
        match name {
            "ea_list" => {
                let path = one()?;
                let (d, f) = ed.view();
                let n = d.resolve(f, self.here, path)?;
                let list = d.list_attributes(f, n)?;
                show_list(&list, out)?;
            }
            "ea_get" => self.get_attribute(ed, rest, out)?,
            "dump_extents" => {
                let (set, _, operands) = letters(cmd, "nl", "", rest, true)?;
                let &[path] = operands.as_slice() else {
                    return Err(usage());
                };
                let (d, f) = ed.view();
                let n = d.resolve(f, self.here, path)?;
                d.dump_extents(f, (n, path), (&set, cmd), out)?;
            }
            "filefrag" => self.fragments(ed, cmd, rest, out)?,
            "freefrag" => {
                let (_, values, operands) = letters(cmd, "", "c", rest, false)?;
                if !operands.is_empty() {
                    return Err(usage());
                }
                let kib = match values.last() {
                    None => None,
                    Some((_, text)) => {
                        let kib = natural(text).filter(|&n| n > 0);
                        Some(kib.ok_or_else(|| {
                            Error::other(format!("Bad chunk size - {}", show(text)))
                        })? as usize)
                    }
                };
                self.mapped()?;
                let path = self.path.clone();
                let (d, f) = ed.view();
                d.fragmentation(f, out, &path, kib)?;
            }
            "block_dump" => self.dump_block(ed, cmd, rest, out)?,
            "inode_dump" => {
                let (set, _, operands) = letters(cmd, "bex", "", rest, false)?;
                let &[path] = operands.as_slice() else {
                    return Err(usage());
                };
                if set.len() > 1 {
                    return Err(usage());
                }
                let (d, f) = ed.view();
                let n = d.resolve(f, self.here, path)?;
                let inode = d.load_inode(f, n)?;
                let start = 128 + extra(&inode)?;
                match set.as_str() {
                    "" => rows(&inode, out)?,
                    "b" => rows(&inode[40..100], out)?,
                    _ if start + 4 > inode.len() => {
                        return refuse("No extra space in inode");
                    }
                    "e" => rows(&inode[start..], out)?,
                    _ => {
                        let list = &inode[start..];
                        writeln!(
                            out,
                            "magic = {:08x}, length = {}, value_start =4 \n",
                            long(list, 0),
                            list.len()
                        )?;
                        if long(list, 0) == ATTRIBUTES {
                            show_entries(list, 4, 4, out)?;
                        }
                    }
                }
            }
            "dirsearch" => {
                let &[path, sought] = rest else {
                    return Err(usage());
                };
                let (d, f) = ed.view();
                let n = d.resolve(f, self.here, path)?;
                let inode = d.load_inode(f, n)?;
                if !is_directory(&inode) {
                    return refuse(format!("{}: Ext2 inode is not a directory ", show(path)));
                }
                for run in d.map(f, n, &inode)? {
                    let Use::Data(first) = run.place else {
                        continue;
                    };
                    for i in 0..run.count {
                        let block = d.block(f, run.block + i)?;
                        let mut entries = Vec::new();
                        d.listed(&block, false, &mut entries)?;
                        let mut at = 0;
                        for e in entries {
                            if e.inode != 0 && e.sum.is_none() && e.name == sought {
                                writeln!(
                                    out,
                                    "Entry found at logical block {}, phys {}, offset {at}\noffset {at}",
                                    first + i,
                                    run.block + i
                                )?;
                                return Ok(true);
                            }
                            at += e.length;
                        }
                    }
                }
            }
            "find_free_block" => self.free_blocks(ed, rest, out)?,
            "find_free_inode" => {
                let near = match rest {
                    [] => self.here.dir,
                    [dir] | [dir, _] => {
                        let most = long(&ed.view().0.sb, 0) as u64;
                        natural(dir)
                            .filter(|n| (1..=most).contains(n))
                            .ok_or_else(|| Error::other(format!("Bad dir - {}", show(dir))))?
                            as usize
                    }
                    _ => return Err(usage()),
                };
                if let [_, mode] = rest {
                    if natural(mode).is_none() {
                        return refuse(format!("Bad mode - {}", show(mode)));
                    }
                }
                self.mapped()?;
                match ed.free_inode(near)? {
                    Some(n) => writeln!(out, "Free inode found: {n}")?,
                    None => return refuse("Could not allocate inode in ext2 filesystem"),
                }
            }
            "dump_unused" => {
                self.mapped()?;
                let (d, f) = ed.view();
                for g in 0..d.count {
                    let group = d.group(f, g)?;
                    let map = d.block_map(f, g, &group)?;
                    let span = d.span(g);
                    for n in span.clone() {
                        if bit(&map, (n - span.start) / d.ratio) {
                            continue;
                        }
                        let block = d.block(f, n)?;
                        if block.iter().any(|&b| b != 0) {
                            writeln!(out, "\nUnused block {n} contains non-zero data:\n")?;
                            out.write_all(&block)?;
                            writeln!(out)?;
                        }
                    }
                }
            }
            "orphan_inodes" => {
                let mut list = Vec::new();
                let mut n = long(&ed.view().0.sb, 0xe8);
                let mut seen = BTreeSet::new();
                while n != 0 && seen.insert(n) {
                    let (d, f) = ed.view();
                    let inode = d.load_inode(f, n)?;
                    list.push((n, inode.clone()));
                    n = long(&inode, 20);
                }
                for n in ed.listed_orphans()? {
                    let (d, f) = ed.view();
                    list.push((n, d.load_inode(f, n)?));
                }
                if list.is_empty() {
                    writeln!(out, "Orphan inode list empty")?;
                } else {
                    writeln!(out, "Orphan inode list:")?;
                }
                for (n, inode) in list {
                    writeln!(
                        out,
                        "ino {n:<7} links_count {:<4} size {:<11}",
                        word(&inode, 26),
                        length(&inode)
                    )?;
                }
            }
            "dump_mmp" => {
                let (d, f) = ed.view();
                let at = match rest {
                    [] if d.incompat() & MMP == 0 => {
                        return refuse("MMP: not active on this filesystem.");
                    }
                    [] => d.protected().unwrap_or(0) as u64,
                    [text] => match natural(text) {
                        Some(at) => at,
                        None => return refuse(format!("invalid MMP block '{}' given", show(text))),
                    },
                    _ => return Err(usage()),
                };
                let failed =
                    |what: &str| Error::other(format!("MMP: {what} reading MMP block {at}.\n"));
                if at < d.first as u64 || at >= d.blocks as u64 {
                    return Err(failed("block number beyond filesystem range"));
                }
                let b = d.block(f, at as usize)?;
                if long(&b, 0) != 0x4d_4d50 {
                    return Err(failed("invalid magic number"));
                }
                let time = long(&b, 8) | long(&b, 12) << 32;
                let [node, device] =
                    [&b[16..80], &b[80..112]].map(|text| spelled(super::super::field(text)));
                writeln!(
                    out,
                    "block_number: {at}\nupdate_interval: {}\ncheck_interval: {}\n\
                     sequence: {:08x}\ntime: {time} -- {}\nnode_name: {node}\n\
                     device_name: {device}\nmagic: 0x{:x}\nchecksum: 0x{:08x}",
                    word(&d.sb, 0x166),
                    word(&b, 112),
                    long(&b, 4),
                    date(&zone(), time)?,
                    long(&b, 0),
                    long(&b, 1020)
                )?;
            }
            "list_quota" | "get_quota" => self.show_quota(ed, name, rest, out)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn get_attribute(&self, ed: &mut Editor, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        let (set, values, operands) = letters("ea_get", "xVCr", "f", rest, false)?;
        let &[path, sought] = operands.as_slice() else {
            return Err(usage());
        };
        if !values.is_empty() && set.contains(['x', 'V', 'C']) {
            return Err(usage());
        }
        let (d, f) = ed.view();
        let n = d.resolve(f, self.here, path)?;
        let list = d.list_attributes(f, n)?;
        let what = "getting extended attribute";
        let Some(found) = list.into_iter().find(|a| a.name == sought) else {
            return refuse(format!("Extended attribute key not found while {what}"));
        };
        let mut value = found.value;
        if found.inode != 0 {
            value = d.value(f, found.inode, found.size)?;
        }
        if sought.starts_with(b"system.posix_acl_") && !set.contains('r') {
            value = long_list(&value)
                .ok_or_else(|| Error::other(format!("Invalid argument while {what}")))?;
        }
        if let Some((_, dest)) = values.last() {
            let mut file = destination(&[f], OsStr::from_bytes(dest), 0o666)
                .map_err(|e| Error::other(format!("{}: {}", show(dest), reason(&e))))?;
            file.set_len(0)?;
            return file.write_all(&value);
        }
        let bare = set.contains('V');
        if !bare {
            out.write_all(&displayed(&found.name))?;
            write!(out, " ({}) = ", value.len())?;
        }
        if set.contains('x') || !set.contains('C') && !bare && !is_text(&value) {
            hex(&value, out)?;
        } else if !bare {
            write!(out, "\"{}\"", escaped(&value))?;
        } else if set.contains('C') {
            write!(out, "{}", escaped(&value))?;
        } else {
            out.write_all(&displayed(&value))?;
        }
        writeln!(out)?;
        if !bare {
            writeln!(out)?;
        }
        Ok(())
    }
    fn fragments(
        &self,
        ed: &mut Editor,
        cmd: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (set, _, operands) = letters(cmd, "dvr", "", rest, false)?;
        let path = match operands.as_slice() {
            [] => &b"."[..],
            [path] => path,
            _ => return Err(usage()),
        };
        let (d, f) = ed.view();
        let n = d.resolve(f, self.here, path)?;
        let detailed = set.contains('v');
        if set.contains('d') || !is_directory(&d.load_inode(f, n)?) {
            d.pieces(f, (n, path), detailed, out)?;
            return writeln!(out);
        }
        let mut wait = std::collections::VecDeque::from([(n, path.to_vec())]);
        // A sound image has one way to each directory.
        let mut seen = BTreeSet::from([n]);
        while let Some((dir, path)) = wait.pop_front() {
            for e in d.entries(f, dir, false)? {
                if e.inode == 0 || e.sum.is_some() || matches!(&e.name[..], b"." | b"..") {
                    continue;
                }
                let title = [&path[..], &e.name].join(&b'/');
                d.pieces(f, (e.inode, &title), detailed, out)?;
                if set.contains('r')
                    && is_directory(&d.load_inode(f, e.inode)?)
                    && seen.insert(e.inode)
                {
                    wait.push_back((e.inode, title));
                }
            }
        }
        writeln!(out)
    }
    fn dump_block(
        &self,
        ed: &mut Editor,
        cmd: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (set, values, operands) = letters(cmd, "x", "f", rest, false)?;
        let &[number] = operands.as_slice() else {
            return Err(usage());
        };
        let (d, f) = ed.view();
        let file = match values.last() {
            Some((_, path)) => Some(d.resolve(f, self.here, path)?),
            None => None,
        };
        let Some(number) = natural(number) else {
            return refuse(format!("Bad block - {}", show(number)));
        };
        let mut at = number as usize;
        if let Some(n) = file {
            let inode = d.load_inode(f, n)?;
            if is_inline(&inode) {
                return refuse(format!(
                    "No block for an inode with inline data while mapping logical block {number}\n"
                ));
            }
            at = place_of(d, f, (n, &inode), at)?.map_or(0, |(block, _)| block);
        }
        let block = d
            .block(f, at)
            .map_err(|_| {
                Error::other(format!(
                    "Attempt to read block from filesystem resulted in short read while reading block {at}\n"
                ))
            })?;
        if set.contains('x') {
            show_attributes(&block, out)
        } else {
            rows(&block, out)
        }
    }
    fn free_blocks(&self, ed: &mut Editor, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        let number = |text: &[u8], what: &str| {
            natural(text)
                .map(|n| n as usize)
                .ok_or_else(|| Error::other(format!("Bad {what} - {}", show(text))))
        };
        let (count, goal) = match *rest {
            [] => (1, None),
            [count] => (number(count, "count")?, None),
            [count, goal] => (number(count, "count")?, Some(number(goal, "goal")?)),
            _ => return Err(usage()),
        };
        self.mapped()?;
        let (d, f) = ed.view();
        let goal = goal.filter(|n| (d.first..d.blocks).contains(n));
        let goal = goal.unwrap_or(d.first);
        write!(out, "Free blocks found: ")?;
        let start = (goal - d.first) / d.per;
        let mut left = count;
        // The group of the goal comes again at the end, for the blocks before that.
        for (i, g) in (start..d.count).chain(0..=start).enumerate() {
            if left == 0 {
                break;
            }
            let group = d.group(f, g)?;
            let map = d.block_map(f, g, &group)?;
            let span = d.span(g);
            for n in span.clone() {
                let again = i > 0 && g == start && n >= goal;
                if left == 0 || i == 0 && n < goal || again {
                    continue;
                }
                if !bit(&map, (n - span.start) / d.ratio) {
                    write!(out, "{n} ")?;
                    left -= 1;
                }
            }
        }
        writeln!(out)
    }
    fn show_quota(
        &self,
        ed: &mut Editor,
        name: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (kind, id) = match (name, rest) {
            ("list_quota", &[kind]) => (kind, None),
            ("get_quota", &[kind, id]) => (kind, Some(id)),
            _ => return Err(usage()),
        };
        if ed.view().0.restrict() & QUOTA == 0 {
            return refuse("quota feature not enabled");
        }
        let kinds = [
            (&b"user"[..], &b"usr"[..], "   user id"),
            (b"group", b"grp", "  group id"),
            (b"project", b"prj", "project id"),
        ];
        let Some(k) = kinds.iter().position(|k| k.0 == kind || k.1 == kind) else {
            return Err(Error::other(Plain(format!(
                "Invalid quota type: {}\nValid quota types are: user group project ",
                show(kind)
            ))));
        };
        let id = match id {
            Some(text) => match natural(text) {
                Some(id) => Some(id as usize),
                None => return refuse(format!("Bad id - {}", show(text))),
            },
            None => None,
        };
        let records = ed.quota(k)?;
        writeln!(
            out,
            "{:>10} {:>10} {:>8} {:>8}    {:>8} {:>8} {:>8}",
            kinds[k].2, "space", "quota", "limit", "inodes", "quota", "limit"
        )?;
        let shown: Vec<_> = match id {
            None => records,
            Some(id) => {
                let found = records.into_iter().find(|r| r.0 == id);
                vec![found.unwrap_or((id, [0; 6]))]
            }
        };
        for (id, [space, soft, hard, inodes, isoft, ihard]) in shown {
            writeln!(
                out,
                "{id:10} {space:10} {soft:8} {hard:8}    {inodes:8} {isoft:8} {ihard:8}"
            )?;
        }
        Ok(())
    }
}
/// Show the names, the lengths, and the short values of attributes.
pub(super) fn show_list(attributes: &[Attribute], out: &mut impl Write) -> Result<()> {
    if !attributes.is_empty() {
        writeln!(out, "Extended attributes:")?;
    }
    for a in attributes {
        out.write_all(b"  ")?;
        out.write_all(&displayed(&a.name))?;
        write!(out, " ({})", a.size)?;
        // The rest of an inline file is not a value to show.
        if !a.value.is_empty() && a.size < 40 && a.name != b"system.data" {
            if is_text(&a.value) {
                write!(out, " = \"{}\"", escaped(&a.value))?;
            } else {
                write!(out, " = ")?;
                hex(&a.value, out)?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}
/// Where a block of a file is stored, and whether it was never written.
pub(super) fn place_of(
    d: &Disk,
    f: &mut File,
    (n, inode): (usize, &[u8]),
    index: usize,
) -> Result<Option<(usize, bool)>> {
    if index >= d.reach(inode) {
        return refuse("Ext2 file too big");
    }
    let found = d
        .map(f, n, inode)?
        .into_iter()
        .find_map(|run| match run.place {
            Use::Data(first) => index
                .checked_sub(first)
                .filter(|&i| i < run.count)
                .map(|i| (run.block + i, run.unwritten)),
            _ => None,
        });
    Ok(found)
}
/// The features that are known, or whether one is.
pub(super) fn known_features(rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
    const OF_JOURNALS: &str = "journal_incompat_revoke journal_64bit journal_async_commit \
                               journal_checksum_v2 journal_checksum_v3 FEATURE_I5";
    match *rest {
        [] => {
            let all = feature_names([usize::MAX >> 32; 3]);
            let known: Vec<_> = all.into_iter().filter(|name| !is_unknown(name)).collect();
            writeln!(
                out,
                "Supported features: {}\n {OF_JOURNALS}",
                known.join(" ")
            )
        }
        [name] => {
            let text = String::from_utf8_lossy(name);
            if feature(&text).is_none() || is_unknown(&text) {
                return refuse(format!("Unknown feature: {}\n", show(name)));
            }
            writeln!(out, "Supported feature: {text}")
        }
        _ => Err(usage()),
    }
}
