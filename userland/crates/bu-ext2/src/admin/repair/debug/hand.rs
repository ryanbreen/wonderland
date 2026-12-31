//! The requests that change attributes, single blocks, bitmaps, and other parts of the image.
use super::super::super::check::{Editor, Zap};
use super::super::super::header::{feature, names as feature_names};
use super::change::time;
use super::look::place_of;
use super::*;
use crate::crc::crc32c;
use crate::make::source::{access_list, numbered};

/// The fields that modify_inode asks for: what each is called, its place, and its bytes.
const ASKED: &[(&str, usize, usize)] = &[
    ("Mode", 0, 2),
    ("User ID", 2, 2),
    ("Group ID", 24, 2),
    ("Size", 4, 4),
    ("Creation time", 12, 4),
    ("Modification time", 16, 4),
    ("Access time", 8, 4),
    ("Deletion time", 20, 4),
    ("Link count", 26, 2),
    ("Block count high", 116, 2),
    ("Block count", 28, 4),
    ("File flags", 32, 4),
    ("Generation", 100, 4),
    ("File acl", 104, 4),
    ("High 32bits of size", 108, 4),
    ("Fragment address", 112, 4),
];

/// A number that goes with what it is, for a message.
fn number(text: &[u8], what: &str) -> Result<usize> {
    natural(text)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| Error::other(format!("Bad {what} - {}", show(text))))
}
/// The request goes on with an empty line after what went wrong.
fn failed(e: &Error, what: &str) -> Error {
    Error::other(format!("{} while {what}\n", reason(e).trim_end()))
}

impl Session {
    /// The inode of a file for a request that changes it.
    fn file(&self, ed: &mut Editor, path: &[u8]) -> Result<usize> {
        let (d, f) = ed.view();
        d.resolve(f, self.here, path)
    }
    /// Carry out a request that changes something, if it is one of these.
    pub(super) fn edit(
        &mut self,
        ed: &mut Editor,
        (name, cmd): (&str, &str),
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        match name {
            "ea_set" => {
                let (set, values, operands) = letters(cmd, "r", "f", rest, false)?;
                let (path, name, value) = match (operands.as_slice(), values.last()) {
                    (&[path, name, value], None) => (path, name, value.to_vec()),
                    (&[path, name], Some((_, from))) => {
                        let name_of = |e: Error| {
                            let text = format!("{}: {}", show(from), reason(&e));
                            Error::other(Plain(text))
                        };
                        let mut value = Vec::new();
                        File::open(OsStr::from_bytes(from))
                            .and_then(|file| file.take(1 << 20).read_to_end(&mut value))
                            .map_err(name_of)?;
                        (path, name, value)
                    }
                    _ => return Err(usage()),
                };
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                let what = "setting extended attribute";
                let list = name.starts_with(b"system.posix_acl_") && !set.contains('r');
                let value = if list {
                    access_list(&value).ok_or_else(|| {
                        during(&Error::other("This is not an access control list"), what)
                    })?
                } else {
                    value
                };
                let short = numbered(name).unwrap_or((0, name));
                ed.change(|ed| ed.set_attribute(n, short, Some(&value)))
                    .map_err(|e| during(&e, what))?;
            }
            "ea_rm" => {
                let [path, names @ ..] = rest else {
                    return Err(usage());
                };
                if names.is_empty() {
                    return Err(usage());
                }
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                ed.change(|ed| {
                    for name in names {
                        ed.set_attribute(n, numbered(name).unwrap_or((0, name)), None)?;
                    }
                    Ok(())
                })
                .map_err(|e| during(&e, "removing extended attribute"))?;
            }
            "punch" | "fallocate" => {
                let (path, start, end) = match *rest {
                    [path, start] => (path, start, None),
                    [path, start, end] => (path, start, Some(end)),
                    _ => return Err(usage()),
                };
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                let start = number(start, "logical block")?;
                let end = end.map(|end| number(end, "logical block")).transpose()?;
                let what = format!(
                    "{} inode {n} from {start} to {}",
                    if name == "punch" {
                        "truncating"
                    } else {
                        "fallocating"
                    },
                    end.map_or(u64::MAX, |end| end as u64)
                );
                if end.is_some_and(|end| end < start) {
                    let e = Error::other("Invalid argument");
                    return Err(failed(&e, &what));
                }
                let end = end.map(|end| end.saturating_add(1));
                ed.change(|ed| match name {
                    "punch" => ed.punch(n, start..end.unwrap_or(usize::MAX)),
                    _ => ed.reserve(n, start, end),
                })
                .map_err(|e| failed(&e, &what))?;
            }
            "freeb" | "setb" => {
                let (first, count) = match *rest {
                    [first] => (first, 1),
                    [first, count] => (first, number(count, "count")?),
                    _ => return Err(usage()),
                };
                self.mapped()?;
                self.writable(ed)?;
                let first = number(first, "block number")?;
                let d = ed.view().0;
                let end = first.saturating_add(count);
                if first < d.first.max(1) || first >= d.blocks {
                    return refuse(format!("Invalid block number {first}"));
                }
                if end > d.blocks {
                    return refuse(format!("Invalid block number {}", d.blocks));
                }
                let used = name == "setb";
                let state = if used { "set" } else { "clear" };
                for n in ed.change(|ed| ed.set_blocks(first..end, used))? {
                    writeln!(
                        bu_sys::messages(),
                        "{cmd}: Warning: block {n} already {state}"
                    )?;
                }
            }
            "freei" | "seti" => {
                let (path, count) = match *rest {
                    [path] => (path, 1),
                    [path, count] => (path, number(count, "length")?),
                    _ => return Err(usage()),
                };
                self.mapped()?;
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                let last = long(&ed.view().0.sb, 0);
                let end = n.saturating_add(count);
                if end > last + 1 {
                    return refuse(format!("Bad length - {count}"));
                }
                let used = name == "seti";
                let state = if used { "set" } else { "clear" };
                for _ in ed.change(|ed| ed.set_inodes(n..end, used))? {
                    writeln!(bu_sys::messages(), "{cmd}: Warning: inode already {state}")?;
                }
            }
            "zap_block" => self.zap(ed, cmd, rest)?,
            "feature" => {
                if !rest.is_empty() {
                    self.writable(ed)?;
                }
                for word in rest {
                    let (clear, name) = match word.split_first() {
                        Some((b'-' | b'^', name)) => (true, name),
                        Some((b'+', name)) => (false, name),
                        _ => (false, *word),
                    };
                    let Some((i, bit)) = feature(&String::from_utf8_lossy(name)) else {
                        writeln!(
                            bu_sys::messages(),
                            "{cmd}: Unknown feature: {}\n",
                            show(name)
                        )?;
                        continue;
                    };
                    ed.ask_superblock(|sb| {
                        let was = long(sb, 92 + 4 * i);
                        put32(sb, 92 + 4 * i, if clear { was & !bit } else { was | bit });
                        if i == 2 && bit == METADATA_SUMS && !clear {
                            // The only kind of checksum there is.
                            sb[0x175] = 1;
                        }
                        Ok(())
                    })?;
                }
                let sb = ed.asked_superblock();
                let names = feature_names([92, 96, 100].map(|at| long(&sb, at)));
                let names = if names.is_empty() {
                    "(none)".into()
                } else {
                    names.join(" ")
                };
                writeln!(out, "Filesystem features: {names}")?;
            }
            "dirty_filesys" => {
                let clean = match rest {
                    [] => false,
                    [b"-clean"] => true,
                    _ => return Err(usage()),
                };
                self.writable(ed)?;
                ed.change(|ed| {
                    let sb = ed.superblock();
                    let state = word(sb, 58) & !1 | usize::from(clean);
                    put(sb, 58, state);
                    Ok(())
                })?;
            }
            "set_block_group" => self.set_group(ed, rest, out)?,
            "expand_dir" => {
                let &[path] = rest else {
                    return Err(usage());
                };
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                ed.change(|ed| ed.expand_directory(n))
                    .map_err(|e| match reason(&e).as_str() {
                        text if text.ends_with(' ') => {
                            Error::other(Plain(format!("ext2fs_expand_dir: {text}")))
                        }
                        _ => e,
                    })?;
            }
            "copy_inode" => {
                let &[from, to] = rest else {
                    return Err(usage());
                };
                let (from, to) = (self.file(ed, from)?, self.file(ed, to)?);
                self.writable(ed)?;
                let inode = ed.inode(from)?;
                ed.change(|ed| ed.stage_inode(to, inode))?;
            }
            "modify_inode" => {
                let &[path] = rest else {
                    return Err(usage());
                };
                self.writable(ed)?;
                let n = self.file(ed, path)?;
                let mut inode = ed.inode(n)?;
                self.ask_fields(cmd, &mut inode, out)?;
                ed.change(|ed| ed.stage_inode(n, inode))?;
            }
            "set_mmp_value" => self.set_mmp(ed, rest, out)?,
            "bmap" => self.bmap(ed, cmd, rest, out)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn zap(&mut self, ed: &mut Editor, cmd: &str, rest: &[&[u8]]) -> Result<()> {
        let (_, values, operands) = letters(cmd, "", "folpb", rest, false)?;
        let &[block] = operands.as_slice() else {
            return Err(usage());
        };
        let given = |c: char| {
            let found = values.iter().rev().find(|(name, _)| *name == c);
            found.map(|(_, text)| *text)
        };
        let value = |c: char, what: &str| given(c).map(|text| number(text, what)).transpose();
        let (offset, bit) = (value('o', "offset")?, value('b', "bit")?);
        let (len, pattern) = (value('l', "length")?, value('p', "pattern")?);
        let file = given('f').map(|path| self.file(ed, path)).transpose()?;
        let size = ed.view().0.size;
        if pattern.is_some_and(|p| p > 255) {
            return refuse("The fill pattern must be an 8-bit value\n");
        }
        if offset.is_some() && bit.is_some() {
            return refuse("The -o and -b options can not be mixed.\n");
        }
        if bit.is_some_and(|bit| bit >= 8 * size) {
            return refuse(format!("The bit to flip must be within a {size} block\n"));
        }
        if offset.is_some_and(|offset| offset >= size) {
            return refuse(format!("The offset must be within a {size} block\n"));
        }
        let start = offset.or(bit.map(|bit| bit / 8)).unwrap_or(0);
        let len = match (len.filter(|&len| len != 0), bit) {
            (Some(len), _) => len,
            (None, Some(_)) => 1,
            (None, None) => size - start,
        };
        if len > size - start {
            return refuse("The specified length is too bug\n");
        }
        self.writable(ed)?;
        let mut at = number(block, "block")?;
        if let Some(n) = file {
            let (d, f) = ed.view();
            let inode = d.load_inode(f, n)?;
            at = place_of(d, f, (n, &inode), at)?.map_or(0, |(block, _)| block);
        }
        if at >= ed.view().0.blocks {
            return refuse(format!(
                "Attempt to read block from filesystem resulted in short read while reading block {at}\n"
            ));
        }
        let how = match (bit, pattern) {
            (Some(bit), _) => Zap::Flip(1 << (bit % 8)),
            (None, with) => Zap::Fill(with.unwrap_or(0) as u8),
        };
        ed.change(|ed| ed.zap(at, start..start + len, how))
    }
    /// Ask for new values of the fields of an inode, on standard input. An empty answer keeps
    /// what there is, and so does the end of the answers.
    fn ask_fields(&mut self, cmd: &str, inode: &mut [u8], out: &mut impl Write) -> Result<()> {
        let pointers = (0..15).map(|i| {
            let name = match i {
                12 => "Indirect Block".into(),
                13 => "Double Indirect Block".into(),
                14 => "Triple Indirect Block".into(),
                i => format!("Direct Block #{i}"),
            };
            (name, 40 + 4 * i, 4)
        });
        let fields = ASKED
            .iter()
            .map(|&(name, at, bytes)| (name.into(), at, bytes));
        for (i, (name, at, bytes)) in fields
            .chain(pointers)
            .collect::<Vec<_>>()
            .into_iter()
            .enumerate()
        {
            let now = if bytes == 2 {
                word(inode, at)
            } else {
                long(inode, at)
            };
            // The mode is in octal, and the flags are in hexadecimal.
            let shown = match i {
                0 => format!("0{now:o}"),
                11 | 12 => format!("0x{now:x}"),
                _ => now.to_string(),
            };
            write!(out, "{name:>30}    [{shown}] ")?;
            out.flush()?;
            let mut line = Vec::new();
            io::Read::take(&mut *self.answers, 4096).read_until(b'\n', &mut line)?;
            let text = line.trim_ascii();
            if text.is_empty() {
                continue;
            }
            let (digits, below) = match text.strip_prefix(b"-") {
                Some(digits) => (digits, true),
                None => (text, false),
            };
            let Some(value) = natural(digits) else {
                writeln!(bu_sys::messages(), "{cmd}: Bad value - {}", show(text))?;
                continue;
            };
            let value = if below { value.wrapping_neg() } else { value };
            inode[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
        }
        Ok(())
    }
    fn set_mmp(&mut self, ed: &mut Editor, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        const FIELDS: [(&str, usize, usize); 8] = [
            ("clear", 0, 0),
            ("magic", 0, 4),
            ("seq", 4, 4),
            ("time", 8, 8),
            ("nodename", 16, 64),
            ("bdevname", 80, 32),
            ("check_interval", 112, 2),
            ("checksum", 1020, 4),
        ];
        if rest == [b"-l"] {
            writeln!(out, "MMP fields supported by the set_mmp_value command:")?;
            for (name, _, bytes) in FIELDS {
                let kind = match name {
                    "clear" => "set all values to clean defaults",
                    "time" => "date/time",
                    _ if bytes > 8 => "string",
                    _ => "unsigned integer",
                };
                writeln!(out, "\t{name:<25}\t{kind}")?;
            }
            return Ok(());
        }
        let (name, text) = match *rest {
            [b"clear"] => (&b"clear"[..], &b""[..]),
            [name, text] => (name, text),
            _ => return Err(usage()),
        };
        self.writable(ed)?;
        let Some(&(name, at, bytes)) = FIELDS.iter().find(|field| field.0.as_bytes() == name)
        else {
            return refuse(format!("invalid field specifier: {}", show(name)));
        };
        let path = self.path.clone();
        let (d, f) = ed.view();
        let Some(place) = d.protected() else {
            return refuse("no MMP block allocated\n");
        };
        let mut b = if name == "clear" {
            super::super::super::sign::fresh(d, &path)?
        } else {
            let mut b = d.block(f, place)?;
            match name {
                "time" => {
                    let time = time(name, text)?;
                    b[at..at + 8].copy_from_slice(&time.to_le_bytes());
                }
                _ if bytes > 8 => {
                    if text.len() > bytes {
                        return Err(Error::other(Plain(format!(
                            "Error maximum size for {name} is {bytes}."
                        ))));
                    }
                    store(&mut b[at..at + bytes], text);
                }
                _ => {
                    let most = u64::MAX >> (64 - 8 * bytes);
                    let value = field_value(name, text, most)?;
                    b[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
                }
            }
            b
        };
        let now = now()?;
        put32(&mut b, 8, now);
        put32(&mut b, 12, now >> 32);
        if d.has_sums() {
            let sum = crc32c(d.seed, &b[..1020]);
            put32(&mut b, 1020, sum as usize);
        }
        let size = d.size;
        ed.change(|ed| ed.put_block(place, 0..size, &b))
    }
    fn bmap(
        &mut self,
        ed: &mut Editor,
        cmd: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (set, _, operands) = letters(cmd, "a", "", rest, false)?;
        let (path, index, block) = match *operands.as_slice() {
            [path, index] => (path, index, None),
            [path, index, block] => (path, index, Some(block)),
            _ => return Err(usage()),
        };
        let n = self.file(ed, path)?;
        let index = number(index, "logical block")?;
        let block = block.map(|b| number(b, "physical block")).transpose()?;
        let what = format!("mapping logical block {index}\n");
        let failed = |e: Error| during(&e, &what);
        if set.contains('a') && block.is_some() {
            return refuse("Can't set and allocate a block");
        }
        if let Some(block) = block {
            self.writable(ed)?;
            ed.change(|ed| ed.lead_block(n, index, block))
                .map_err(failed)?;
        } else if set.contains('a') {
            self.writable(ed)?;
            ed.change(|ed| ed.add_block(n, index)).map_err(failed)?;
        }
        let (d, f) = ed.view();
        let inode = d.inode(f, n).map_err(failed)?;
        if is_inline(&inode) {
            return Err(failed(Error::other(
                "No block for an inode with inline data",
            )));
        }
        let found = place_of(d, f, (n, &inode), index).map_err(failed)?;
        let (block, unwritten) = found.unwrap_or_default();
        let mark = if unwritten { " (uninit)" } else { "" };
        writeln!(out, "{block}{mark}")
    }
}
