//! The requests of debugfs. Edits are staged in memory, where every later
//! request of the session sees them, and are written when the session ends.
use super::*;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, IsTerminal};
use std::os::unix::fs::{fchown, PermissionsExt};
use std::time::Duration;

/// Requests by name, with the operands each one takes and what it does.
const REQUESTS: &[(&str, &str, &str)] = &[
    (
        "show_super_stats, stats",
        "stats [-h]",
        "Show the superblock, and without -h the groups",
    ),
    (
        "ncheck",
        "ncheck [-c] INODE...",
        "Find the names of inodes; -c checks their types",
    ),
    (
        "icheck",
        "icheck BLOCK...",
        "Find the inodes that use blocks",
    ),
    (
        "change_working_directory, cd",
        "cd DIRECTORY",
        "Enter a directory",
    ),
    (
        "list_directory, ls",
        "ls [-cdlpr] [DIRECTORY]",
        "List a directory",
    ),
    ("show_inode_info, stat", "stat FILE", "Show an inode"),
    ("blocks", "blocks FILE", "List the blocks of a file"),
    ("testi", "testi FILE", "Tell whether an inode is in use"),
    (
        "testb",
        "testb BLOCK [COUNT]",
        "Tell whether blocks are in use",
    ),
    (
        "print_working_directory, pwd",
        "pwd",
        "Show the current directory",
    ),
    (
        "dump_inode, dump",
        "dump [-p] FILE DEST",
        "Copy a file out; -p keeps its mode, owner, and times",
    ),
    ("cat", "cat FILE", "Write a file to standard output"),
    (
        "set_super_value, ssv",
        "ssv FIELD VALUE, or ssv -l to list the fields",
        "Change the superblock",
    ),
    (
        "set_inode_field, sif",
        "sif FILE FIELD VALUE, or sif -l to list the fields",
        "Change an inode",
    ),
    (
        "bmap",
        "bmap FILE NUMBER",
        "Find where a block of a file is stored",
    ),
    ("imap", "imap FILE", "Find where an inode is stored"),
    ("list_requests, lr, help, ?", "help", "List the requests"),
    ("quit, q, exit", "quit", "End the session"),
];
/// Requests of the original that are not here, so that each can be refused as
/// missing and not as misspelled.
const MISSING: &str = "show_debugfs_params params open_filesys open close_filesys close \
     freefrag e2freefrag feature features dirty_filesys dirty init_filesys \
     change_root_directory chroot dump_extents extents ex filefrag link ln unlink mkdir \
     rmdir rm kill_file copy_inode clri freei seti freeb setb modify_inode mi \
     find_free_block ffb find_free_inode ffi expand_dir expand mknod list_deleted_inodes \
     lsdel undelete undel write lcd rdump set_block_group set_bg logdump htree_dump htree \
     dx_hash hash dirsearch fallocate punch truncate symlink dump_unused set_current_time \
     supported_features dump_mmp set_mmp_value smmp extent_open eo zap_block zap \
     block_dump bdump bd ea_list ea_get ea_set ea_rm list_quota lq get_quota gq \
     inode_dump idump id journal_open jo journal_close jc journal_write jw journal_run jr \
     orphan_inodes orphan";

/// Split a request into words. Double quotes group, and two of them inside a
/// group stand for one.
fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut result = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quoted = false;
    let mut bytes = line.iter().copied().peekable();
    while let Some(c) = bytes.next() {
        if c == b'"' {
            if quoted && bytes.next_if_eq(&b'"').is_some() {
                word.get_or_insert_default().push(c);
                continue;
            }
            quoted = !quoted;
            word.get_or_insert_default();
        } else if !quoted && c.is_ascii_whitespace() {
            result.extend(word.take());
        } else {
            word.get_or_insert_default().push(c);
        }
    }
    result.extend(word);
    (!quoted).then_some(result)
}

/// A number as C writes it: hexadecimal after 0x, octal after 0.
fn natural(s: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(s).ok()?;
    if !s.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok();
    }
    if s.len() > 1 && s.starts_with('0') {
        return u64::from_str_radix(s, 8).ok();
    }
    s.parse().ok()
}
fn show(s: &[u8]) -> String {
    String::from_utf8_lossy(s).into_owned()
}
/// A name from the image. A terminal gets its control characters spelled out,
/// so that whoever made the image does not control the terminal.
fn displayed(name: &[u8]) -> Cow<'_, [u8]> {
    if io::stdout().is_terminal() {
        crate::visible(name).into_bytes().into()
    } else {
        name.into()
    }
}
fn refuse<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::other(message.into()))
}
/// The operands were wrong: the request answers with how it is used.
#[derive(Debug)]
struct Usage;
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("wrong operands")
    }
}
impl std::error::Error for Usage {}
fn usage() -> Error {
    Error::other(Usage)
}
/// Standard output could not be written, which ends the session.
#[derive(Debug)]
struct Closed(Error);
impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Closed {}
/// Marks every failure to write as one of standard output, so that it is told
/// apart from a failure to read the image or to write a file.
struct Screen<'a, W>(&'a mut W);
impl<W: Write> Write for Screen<'_, W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.0.write(data).map_err(|e| Error::other(Closed(e)))
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush().map_err(|e| Error::other(Closed(e)))
    }
}

/// One block an inode points at.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// The file's block with this number, counted from zero.
    Data(usize),
    /// A block of pointers, this many steps above the data.
    Pointers(usize),
}
struct Entry {
    inode: usize,
    name: Vec<u8>,
    length: usize,
    kind: u8,
    removed: bool,
}

fn uid(inode: &[u8]) -> usize {
    word(inode, 2) | word(inode, 120) << 16
}
fn gid(inode: &[u8]) -> usize {
    word(inode, 24) | word(inode, 122) << 16
}
fn length(inode: &[u8]) -> usize {
    let high = if word(inode, 0) >> 12 == 8 {
        long(inode, 108)
    } else {
        0
    };
    long(inode, 4) | high << 32
}
/// The type byte a directory entry carries for an inode's mode.
fn kind(mode: usize) -> u8 {
    match mode >> 12 {
        8 => 1,
        4 => 2,
        2 => 3,
        6 => 4,
        1 => 5,
        12 => 6,
        10 => 7,
        _ => 0,
    }
}
fn extra(inode: &[u8]) -> Result<usize> {
    let extra = if inode.len() > 128 {
        word(inode, 128)
    } else {
        0
    };
    if 128 + extra > inode.len() {
        return Err(bad());
    }
    Ok(extra)
}
/// Seconds of the time stored at `at`, with the two bits of its extra word at
/// `sub` that carry it past 2038.
fn seconds(inode: &[u8], at: usize, sub: usize) -> Result<i64> {
    let sec = long(inode, at);
    Ok(if sub + 4 <= 128 + extra(inode)? {
        sec as i32 as i64 + (((long(inode, sub) & 3) as i64) << 32)
    } else {
        sec as i64
    })
}

impl Disk {
    fn fast_link<'a>(&self, inode: &'a [u8]) -> Option<&'a [u8]> {
        let len = long(inode, 4);
        let acl_sectors = if long(inode, 104) == 0 {
            0
        } else {
            self.size / 512
        };
        (word(inode, 0) >> 12 == 10 && len <= 60 && long(inode, 28) == acl_sectors)
            .then(|| &inode[40..40 + len])
    }
    /// Every block the inode uses, each block of pointers before what it
    /// points at.
    fn map(&self, f: &mut File, inode: &[u8]) -> Result<Vec<(Use, usize)>> {
        let mut found = Vec::new();
        if matches!(word(inode, 0) >> 12, 1 | 2 | 6 | 12) || self.fast_link(inode).is_some() {
            return Ok(found);
        }
        for i in 0..12 {
            self.follow(f, long(inode, 40 + i * 4), 0, i, &mut found)?;
        }
        let per = self.size / 4;
        let mut first = 12;
        for depth in 1..4 {
            self.follow(f, long(inode, 84 + depth * 4), depth, first, &mut found)?;
            first += per.pow(depth as u32);
        }
        Ok(found)
    }
    fn follow(
        &self,
        f: &mut File,
        block: usize,
        depth: usize,
        first: usize,
        found: &mut Vec<(Use, usize)>,
    ) -> Result<()> {
        if block == 0 {
            return Ok(());
        }
        // A file cannot use more blocks than there are, unless a damaged
        // pointer leads back to where it came from.
        if block >= self.blocks || found.len() >= self.blocks {
            return Err(bad());
        }
        if depth == 0 {
            found.push((Use::Data(first), block));
            return Ok(());
        }
        found.push((Use::Pointers(depth), block));
        let span = (self.size / 4).pow(depth as u32 - 1);
        for (i, pointer) in self.block(f, block)?.chunks_exact(4).enumerate() {
            self.follow(f, long(pointer, 0), depth - 1, first + i * span, found)?;
        }
        Ok(())
    }
    /// The entries of a directory: those in use, those whose inode number is
    /// zero, and with `removed` those a later removal left between them.
    fn entries(&self, f: &mut File, n: usize, removed: bool) -> Result<Vec<Entry>> {
        let inode = self.inode(f, n)?;
        if word(&inode, 0) >> 12 != 4 {
            return refuse("Ext2 inode is not a directory ");
        }
        let mut result = Vec::new();
        let mut next = 0;
        for (place, block) in self.map(f, &inode)? {
            let Use::Data(index) = place else { continue };
            if index != next {
                return Err(bad());
            }
            next += 1;
            let b = self.block(f, block)?;
            let entry = |i: usize, end: usize| {
                if i + 8 > end {
                    return None;
                }
                let length = word(&b, i + 4);
                let name = b[i + 6] as usize;
                (length >= 8 + name && length.is_multiple_of(4) && i + length <= end).then(|| {
                    Entry {
                        inode: long(&b, i),
                        name: b[i + 8..i + 8 + name].to_vec(),
                        length,
                        kind: b[i + 7],
                        removed: false,
                    }
                })
            };
            let mut i = 0;
            while i < self.size {
                let live = entry(i, self.size).ok_or_else(bad)?;
                let end = i + live.length;
                let mut gap = i + (8 + live.name.len()).next_multiple_of(4);
                result.push(live);
                // What follows is no entry from the first bytes that cannot be
                // one, as in the index of a large directory.
                while let Some(old) = entry(gap, end).filter(|old| {
                    removed && !old.name.is_empty() && (1..=long(&self.sb, 0)).contains(&old.inode)
                }) {
                    gap += (8 + old.name.len()).next_multiple_of(4);
                    result.push(Entry {
                        removed: true,
                        ..old
                    });
                }
                i = end;
            }
        }
        Ok(result)
    }
    fn find(&self, f: &mut File, dir: usize, name: &[u8]) -> Result<Option<usize>> {
        let mut entries = self.entries(f, dir, false)?.into_iter();
        Ok(entries
            .find(|e| e.inode != 0 && e.name == name)
            .map(|e| e.inode))
    }
    /// The inode a word names, by its path or by its number in angle brackets.
    fn resolve(&self, f: &mut File, cwd: usize, s: &[u8]) -> Result<usize> {
        let missing = || refuse(format!("{}: File not found by ext2_lookup ", show(s)));
        if let Some(ino) = s.strip_prefix(b"<").and_then(|s| s.strip_suffix(b">")) {
            return match natural(ino) {
                Some(n) if n != 0 && n <= long(&self.sb, 0) as u64 => Ok(n as usize),
                _ => missing(),
            };
        }
        let mut n = if s.starts_with(b"/") { 2 } else { cwd };
        for name in s.split(|&v| v == b'/').filter(|v| !v.is_empty()) {
            if word(&self.inode(f, n)?, 0) >> 12 != 4 {
                return refuse(format!("{}: Ext2 inode is not a directory ", show(s)));
            }
            match self.find(f, n, name)? {
                Some(ino) => n = ino,
                None => return missing(),
            }
        }
        Ok(n)
    }
    /// The path of a directory, followed upward through its "..". A name that
    /// its parent does not hold is shown as three question marks.
    fn path(&self, f: &mut File, dir: usize) -> Result<Vec<u8>> {
        let mut names = Vec::new();
        let mut seen = BTreeSet::new();
        let mut n = dir;
        while n != 2 && seen.insert(n) {
            let Some(parent) = self.find(f, n, b"..").ok().flatten() else {
                names.push(b"???".to_vec());
                break;
            };
            let above = self.entries(f, parent, false).unwrap_or_default();
            names.push(
                above
                    .into_iter()
                    .find(|e| e.inode == n && e.name != b"." && e.name != b"..")
                    .map_or_else(|| b"???".to_vec(), |e| e.name),
            );
            n = parent;
        }
        if names.is_empty() {
            return Ok(b"/".to_vec());
        }
        let mut path = Vec::new();
        for name in names.iter().rev() {
            path.push(b'/');
            path.extend_from_slice(name);
        }
        Ok(path)
    }
    /// Visit every inode that something links to, in order.
    fn each(
        &self,
        f: &mut File,
        mut visit: impl FnMut(&mut File, usize, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let bytes = self.inode_bytes();
        for g in 0..self.count {
            let table = long(&self.descriptor(f, g)?, 8);
            for i in 0..self.table {
                let block = self.block(f, table + i)?;
                for (k, inode) in block.chunks_exact(bytes).enumerate() {
                    let n = i * (self.size / bytes) + k;
                    if n < self.ipg && word(inode, 26) != 0 {
                        visit(f, g * self.ipg + n + 1, inode)?;
                    }
                }
            }
        }
        Ok(())
    }
    /// Pass the bytes of a file to `sink`, a hole as nothing and its length.
    fn contents(
        &self,
        f: &mut File,
        inode: &[u8],
        mut sink: impl FnMut(Option<&[u8]>, usize) -> Result<()>,
    ) -> Result<()> {
        if let Some(target) = self.fast_link(inode) {
            return sink(Some(target), target.len());
        }
        if matches!(word(inode, 0) >> 12, 1 | 2 | 6 | 12) {
            return Ok(());
        }
        let size = length(inode);
        let mut at = 0;
        for (place, block) in self.map(f, inode)? {
            let Use::Data(index) = place else { continue };
            let start = index * self.size;
            if start >= size {
                break;
            }
            if start > at {
                sink(None, start - at)?;
            }
            let n = (size - start).min(self.size);
            sink(Some(&self.block(f, block)?[..n]), n)?;
            at = start + n;
        }
        if at < size {
            sink(None, size - at)?;
        }
        Ok(())
    }
    /// The totals and the group table that end the statistics.
    fn totals(&self, f: &mut File, table: bool, out: &mut impl Write) -> Result<()> {
        let mut lines = Vec::new();
        let mut directories = 0;
        let count =
            |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
        for g in 0..self.count {
            let d = self.descriptor(f, g)?;
            let used = word(&d, 16);
            directories += used;
            lines.push(format!(
                " Group {g:2}: block bitmap at {}, inode bitmap at {}, inode table at {}\n{:11}{}, {}, {}",
                long(&d, 0),
                long(&d, 4),
                long(&d, 8),
                "",
                count(word(&d, 12), "free block", "free blocks"),
                count(word(&d, 14), "free inode", "free inodes"),
                count(used, "used directory", "used directories")
            ));
        }
        writeln!(out, "Directories:              {directories}")?;
        if table {
            writeln!(out, "{}", lines.join("\n"))?;
        }
        Ok(())
    }
    fn stat(&self, f: &mut File, n: usize, out: &mut impl Write) -> Result<()> {
        let b = self.inode(f, n)?;
        let mode = word(&b, 0);
        let kind = match mode >> 12 {
            1 => "FIFO",
            2 => "character special",
            4 => "directory",
            6 => "block special",
            8 => "regular",
            10 => "symlink",
            12 => "socket",
            _ => "bad type",
        };
        writeln!(
            out,
            "Inode: {n}   Type: {kind}    Mode:  0{:03o}   Flags: 0x{:x}",
            mode & 4095,
            long(&b, 32)
        )?;
        let extra = extra(&b)?;
        write!(out, "Generation: {}    Version: 0x", long(&b, 100))?;
        if extra >= 28 {
            write!(out, "{:08x}:", long(&b, 152))?;
        }
        writeln!(out, "{:08x}", long(&b, 36))?;
        write!(out, "User: {:5}   Group: {:5}", uid(&b), gid(&b))?;
        if extra >= 32 {
            write!(out, "   Project: {:5}", long(&b, 156))?;
        }
        writeln!(out, "   Size: {}", length(&b))?;
        writeln!(
            out,
            "File ACL: {}\nLinks: {}   Blockcount: {}",
            long(&b, 104),
            word(&b, 26),
            long(&b, 28)
        )?;
        writeln!(
            out,
            "Fragment:  Address: {}    Number: {}    Size: {}",
            long(&b, 112),
            b[116],
            b[117]
        )?;
        let zone = zone();
        for (key, at, sub) in [
            ("ctime", 12, 132),
            ("atime", 8, 140),
            ("mtime", 16, 136),
            ("crtime", 144, 148),
        ] {
            if at + 4 > 128 + extra {
                continue;
            }
            let sec = long(&b, at);
            if sub + 4 <= 128 + extra {
                write!(out, "{key:>6}: 0x{sec:08x}:{:08x}", long(&b, sub))?;
            } else {
                write!(out, "{key}: 0x{sec:08x}")?;
            }
            let date = Timestamp::new(seconds(&b, at, sub)?, 0)
                .and_then(|t| zone.format(t, "%a %b %e %T %Y"))
                .map_err(|_| bad())?;
            writeln!(out, " -- {date}")?;
        }
        if b.len() > 128 {
            writeln!(out, "Size of extra inode fields: {extra}")?;
        }
        if let Some(target) = self.fast_link(&b) {
            out.write_all(b"Fast link dest: \"")?;
            out.write_all(target)?;
            return writeln!(out, "\"");
        }
        if matches!(mode >> 12, 2 | 6) {
            // The first pointer holds an old number of 16 bits, or the
            // second a new one of 32.
            let (old, new) = (long(&b, 40), long(&b, 44));
            let (major, minor) = if old != 0 {
                (old >> 8 & 255, old & 255)
            } else {
                (new >> 8 & 0xfff, new & 255 | new >> 12 & 0xfff00)
            };
            return writeln!(
                out,
                "Device major/minor number: {major:02}:{minor:02} (hex {major:02x}:{minor:02x})"
            );
        }
        let blocks = self.map(f, &b)?;
        let mut list = Vec::new();
        let mut i = 0;
        while i < blocks.len() {
            let start = blocks[i];
            i += 1;
            let first = match start.0 {
                Use::Data(first) => first,
                Use::Pointers(depth) => {
                    let name = ["IND", "DIND", "TIND"][depth - 1];
                    list.push(format!("({name}):{}", start.1));
                    continue;
                }
            };
            let mut run = 1;
            while blocks.get(i) == Some(&(Use::Data(first + run), start.1 + run)) {
                run += 1;
                i += 1;
            }
            list.push(if run == 1 {
                format!("({first}):{}", start.1)
            } else {
                let (last, end) = (first + run - 1, start.1 + run - 1);
                format!("({first}-{last}):{}-{end}", start.1)
            });
        }
        writeln!(out, "BLOCKS:\n{}", list.join(", "))?;
        if !blocks.is_empty() {
            writeln!(out, "TOTAL: {}\n", blocks.len())?;
        }
        Ok(())
    }
}

/// Split the leading options off a request. `known` holds the letters it
/// takes; a word that is not an option may come first.
fn options<'a>(name: &str, known: &str, rest: &[&'a [u8]]) -> Result<(String, Vec<&'a [u8]>)> {
    let mut set = String::new();
    let mut operands = Vec::new();
    let mut words = rest.iter();
    while let Some(&word) = words.next() {
        if word == b"--" {
            operands.extend(words);
            break;
        }
        match word.strip_prefix(b"-") {
            Some(letters) if !letters.is_empty() => {
                for &c in letters {
                    if !known.as_bytes().contains(&c) {
                        writeln!(io::stderr(), "{name}: invalid option -- '{}'", show(&[c]))?;
                        return Err(usage());
                    }
                    set.push(c as char);
                }
            }
            _ => operands.push(word),
        }
    }
    Ok((set, operands))
}

/// The number for a field no larger than `limit`.
fn field_value(name: &str, text: &[u8], limit: u64) -> Result<usize> {
    let digits = text.strip_prefix(b"-").unwrap_or(text);
    let Some(value) = natural(digits) else {
        return Err(Error::other(Plain(format!(
            "Couldn't parse '{}' for field {name}.",
            show(text)
        ))));
    };
    if value > limit || digits.len() != text.len() && value != 0 {
        return Err(Error::other(Plain(format!(
            "Value '{}' exceeds field {name} maximum {limit}.",
            show(text)
        ))));
    }
    Ok(value as usize)
}
/// A message that the original prints without the request's name before it.
#[derive(Debug)]
struct Plain(String);
impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Plain {}

struct Session {
    cwd: usize,
    writable: bool,
    /// Whether the superblock changed.
    super_changed: bool,
    /// Requests that do not exist here, which set the exit status.
    unknown: usize,
}
impl Session {
    fn writable(&self) -> Result<()> {
        if self.writable {
            Ok(())
        } else {
            refuse("Filesystem opened read/only")
        }
    }
    fn list(
        &self,
        d: &Disk,
        f: &mut File,
        name: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (set, operands) = options(name, "cdlpr", rest)?;
        let path = match operands.as_slice() {
            [] => &b""[..],
            [path] => path,
            _ => return Err(usage()),
        };
        let n = d.resolve(f, self.cwd, path)?;
        if word(&d.inode(f, n)?, 0) >> 12 != 4 {
            writeln!(out)?;
            return refuse(format!("{}: Ext2 inode is not a directory ", show(path)));
        }
        let zone = zone();
        let mut column = 0;
        for e in d.entries(f, n, set.contains('d'))? {
            let (open, close) = if e.removed { ('<', '>') } else { (' ', ' ') };
            let detailed = set.contains('l') || set.contains('p');
            // What a removed entry named may belong to another file by now.
            let node = if detailed && !e.removed && e.inode != 0 {
                Some(d.inode(f, e.inode)?)
            } else {
                None
            };
            let shown = if node.is_some() { e.inode } else { 0 };
            let blank = [0; 128];
            let b = node.as_deref().unwrap_or(&blank);
            let mode = word(b, 0);
            if set.contains('p') {
                write!(out, "/{shown}/{mode:06o}/{}/{}/", uid(b), gid(b))?;
                out.write_all(&displayed(&e.name))?;
                write!(out, "/")?;
                if mode >> 12 != 4 {
                    write!(out, "{}", length(b))?;
                }
                writeln!(out, "/")?;
            } else if set.contains('l') {
                let date = match node {
                    Some(_) => Timestamp::new(seconds(b, 16, 136)?, 0)
                        .and_then(|t| zone.format(t, "%e-%b-%Y %H:%M"))
                        .map_err(|_| bad())?,
                    None => " ".repeat(17),
                };
                write!(
                    out,
                    "{open}{shown:6}{close} {mode:6o} ({})  {:5}  {:5}   {:5} {date} ",
                    e.kind,
                    uid(b),
                    gid(b),
                    length(b)
                )?;
                out.write_all(&displayed(&e.name))?;
                writeln!(out)?;
            } else {
                let prefix = format!("{open}{}{close} ({}) ", e.inode, e.length);
                let name = displayed(&e.name);
                let width = prefix.len() + name.len() + 3;
                if column != 0 && column + width > 80 {
                    writeln!(out)?;
                    column = 0;
                }
                column += width;
                out.write_all(prefix.as_bytes())?;
                out.write_all(&name)?;
                write!(out, "   ")?;
            }
        }
        writeln!(out)
    }
    fn dump(&self, d: &Disk, f: &mut File, rest: &[&[u8]]) -> Result<()> {
        let (set, operands) = options("dump", "p", rest)?;
        let [path, dest] = operands.as_slice() else {
            return Err(usage());
        };
        let n = d.resolve(f, self.cwd, path)?;
        let b = d.inode(f, n)?;
        let to = show(dest);
        // Read it all once, so that a damaged file costs no older copy.
        d.contents(f, &b, |_, _| Ok(())).map_err(|e| {
            let why = bu_diag::file_error(&e);
            Error::other(format!("{why} while reading ext2 file"))
        })?;
        let mut file = destination(f, OsStr::from_bytes(dest), 0o666).map_err(|e| {
            let why = bu_diag::file_error(&e);
            Error::other(format!("{why} while opening {to} for dump_inode"))
        })?;
        let mut copy = || -> Result<()> {
            file.set_len(0)?;
            let mut at = 0;
            d.contents(f, &b, |data, n| {
                if let Some(data) = data {
                    super::write(&mut file, at, data)?;
                }
                at += n;
                Ok(())
            })?;
            file.set_len(at as u64)
        };
        copy().map_err(|e| {
            let why = bu_diag::file_error(&e);
            Error::other(format!("{why} while writing {to}"))
        })?;
        if set.contains('p') {
            let failed = |what: &str, e: &Error| {
                writeln!(
                    io::stderr(),
                    "dump_file: {} while changing {what} of {to}",
                    bu_diag::file_error(e)
                )
            };
            let mut mode = word(&b, 0) as u32 & 0o7777;
            if let Err(e) = fchown(&file, Some(uid(&b) as u32), Some(gid(&b) as u32)) {
                failed("ownership", &e)?;
                // Nobody asked for the file to run as the one who copies it.
                mode &= 0o1777;
            }
            if let Err(e) = file.set_permissions(fs::Permissions::from_mode(mode)) {
                failed("permissions", &e)?;
            }
            let moment = |at, sub| -> Result<SystemTime> {
                let s = seconds(&b, at, sub)?;
                let span = Duration::from_secs(s.unsigned_abs());
                let moment = if s < 0 {
                    UNIX_EPOCH.checked_sub(span)
                } else {
                    UNIX_EPOCH.checked_add(span)
                };
                moment.ok_or_else(bad)
            };
            let times = fs::FileTimes::new()
                .set_accessed(moment(8, 140)?)
                .set_modified(moment(16, 136)?);
            if let Err(e) = file.set_times(times) {
                failed("times", &e)?;
            }
        }
        Ok(())
    }
    fn names(&self, d: &Disk, f: &mut File, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        let (set, operands) = options("ncheck", "c", rest)?;
        if operands.is_empty() {
            return Err(usage());
        }
        let mut wanted = Vec::new();
        for word in operands {
            let digits = word
                .strip_prefix(b"<")
                .and_then(|w| w.strip_suffix(b">"))
                .unwrap_or(word);
            let Some(n) = natural(digits) else {
                return refuse(format!("Invalid inode number - '{}'", show(word)));
            };
            if n == 0 || n > long(&d.sb, 0) as u64 {
                return Err(Error::other(Plain(format!(
                    "{n}: Illegal inode number while reading inode {n}"
                ))));
            }
            wanted.push(n as usize);
        }
        writeln!(out, "Inode\tPathname")?;
        d.each(f, |f, dir, b| {
            if word(b, 0) >> 12 != 4 {
                return Ok(());
            }
            let entries = match d.entries(f, dir, false) {
                Ok(entries) => entries,
                Err(e) => {
                    return writeln!(
                        io::stderr(),
                        "ncheck: directory <{dir}>: {}",
                        bu_diag::file_error(&e)
                    )
                }
            };
            for e in entries {
                if e.name == b"." || e.name == b".." {
                    continue;
                }
                for _ in wanted.iter().filter(|&&n| n == e.inode) {
                    write!(out, "{}\t", e.inode)?;
                    out.write_all(&displayed(&d.path(f, dir)?))?;
                    write!(out, "/")?;
                    out.write_all(&displayed(&e.name))?;
                    if set.contains('c')
                        && long(&d.sb, 96) & 2 != 0
                        && kind(word(&d.inode(f, e.inode)?, 0)) != e.kind
                    {
                        write!(out, "  <--- BAD FILETYPE")?;
                    }
                    writeln!(out)?;
                }
            }
            Ok(())
        })
    }
    fn owners(&self, d: &Disk, f: &mut File, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        if rest.is_empty() {
            return Err(usage());
        }
        let mut wanted = Vec::new();
        for word in rest {
            match natural(word) {
                Some(n) => wanted.push(n),
                None => return refuse(format!("Bad block number - {}", show(word))),
            }
        }
        let mut owner: BTreeMap<u64, Option<usize>> = wanted.iter().map(|&n| (n, None)).collect();
        d.each(f, |f, n, b| {
            let mut note = |block: usize| {
                if let Some(slot) = owner.get_mut(&(block as u64)) {
                    slot.get_or_insert(n);
                }
            };
            if long(b, 104) != 0 {
                note(long(b, 104));
            }
            match d.map(f, b) {
                Ok(blocks) => blocks.iter().for_each(|&(_, block)| note(block)),
                Err(e) => writeln!(
                    io::stderr(),
                    "icheck: inode <{n}>: {}",
                    bu_diag::file_error(&e)
                )?,
            }
            Ok(())
        })?;
        writeln!(out, "Block\tInode number")?;
        for n in wanted {
            match owner.get(&n).copied().flatten() {
                Some(inode) => writeln!(out, "{n}\t{inode}")?,
                None => writeln!(out, "{n}\t<block not found>")?,
            }
        }
        Ok(())
    }
    fn blocks_in_use(
        &self,
        d: &Disk,
        f: &mut File,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (first, count) = match *rest {
            [first] => (first, None),
            [first, count] => (first, Some(count)),
            _ => return Err(usage()),
        };
        let Some(first) = natural(first) else {
            return refuse(format!("Bad block number - {}", show(first)));
        };
        let count = match count.map(|c| (c, natural(c))) {
            None => 1,
            Some((_, Some(n))) => n,
            Some((c, None)) => return refuse(format!("Bad count - {}", show(c))),
        };
        for n in (first..first.saturating_add(count)).map(|n| usize::try_from(n).unwrap_or(0)) {
            if n < d.first || n == 0 || n >= d.blocks {
                return refuse(format!("Invalid block number {n}"));
            }
            let desc = d.descriptor(f, (n - d.first) / d.per)?;
            let used = bit(&d.block(f, long(&desc, 0))?, (n - d.first) % d.per);
            writeln!(
                out,
                "Block {n} {} use",
                if used { "marked in" } else { "not in" }
            )?;
        }
        Ok(())
    }
    fn set_inode(
        &self,
        d: &mut Disk,
        f: &mut File,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        if rest == [b"-l"] {
            return writeln!(
                out,
                "uid           0 to 4294967295\n\
                 gid           0 to 4294967295\n\
                 links_count   0 to 65535\n\
                 generation    0 to 4294967295"
            );
        }
        let &[path, field, text] = rest else {
            return Err(usage());
        };
        self.writable()?;
        let n = d.resolve(f, self.cwd, path)?;
        let name = show(field);
        let (low, high, limit) = match field {
            b"uid" => (2, Some(120), u32::MAX),
            b"gid" => (24, Some(122), u32::MAX),
            b"links_count" => (26, None, u32::from(u16::MAX)),
            b"generation" => (100, None, u32::MAX),
            _ => return refuse(format!("cannot set the field {name}")),
        };
        let value = field_value(&name, text, u64::from(limit))?;
        let offset = d.inode_offset(f, n)?;
        let (block, at) = (offset / d.size, offset % d.size);
        let mut data = d.block(f, block)?;
        if field == b"generation" {
            put32(&mut data, at + low, value);
        } else {
            put(&mut data, at + low, value & 0xffff);
        }
        if let Some(high) = high {
            put(&mut data, at + high, value >> 16);
        }
        d.staged.insert(block, data);
        Ok(())
    }
    fn set_super(&mut self, d: &mut Disk, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        if rest == [b"-l"] {
            return writeln!(
                out,
                "mnt_count       0 to 65535\n\
                 max_mnt_count   -32768 to 32767\n\
                 volume_name     at most 16 bytes\n\
                 last_mounted    at most 64 bytes"
            );
        }
        let &[field, text] = rest else {
            return Err(usage());
        };
        self.writable()?;
        match field {
            b"volume_name" | b"last_mounted" => {
                let range = if field == b"volume_name" {
                    120..136
                } else {
                    136..200
                };
                if text.len() > range.len() {
                    return Err(Error::other(Plain(format!(
                        "Error maximum size for {} is {}.",
                        show(field),
                        range.len()
                    ))));
                }
                store(&mut d.sb[range], text)
            }
            b"mnt_count" => {
                let value = field_value("mnt_count", text, u64::from(u16::MAX))?;
                put(&mut d.sb, 52, value)
            }
            b"max_mnt_count" => {
                let value = match text.strip_prefix(b"-").and_then(natural) {
                    Some(n @ 0..=0x8000) => (n as usize).wrapping_neg() & 0xffff,
                    _ => field_value("max_mnt_count", text, i16::MAX as u64)?,
                };
                put(&mut d.sb, 54, value)
            }
            _ => return refuse(format!("cannot set the field {}", show(field))),
        }
        self.super_changed = true;
        Ok(())
    }
    /// Carry out the request `name`, one of the first names in `REQUESTS`.
    /// `cmd` is what was typed. The answer is false when the session is over.
    fn request(
        &mut self,
        d: &mut Disk,
        f: &mut File,
        (name, cmd): (&str, &str),
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        let one = || match rest {
            [path] => Ok(*path),
            _ => Err(usage()),
        };
        match name {
            "quit" => return Ok(false),
            "list_requests" => {
                for (names, form, text) in REQUESTS {
                    writeln!(out, "{form}\n    {text} ({names}).")?;
                }
            }
            "print_working_directory" => {
                if !rest.is_empty() {
                    return Err(usage());
                }
                write!(out, "[pwd]   INODE: {:6}  PATH: ", self.cwd)?;
                out.write_all(&displayed(&d.path(f, self.cwd)?))?;
                writeln!(out, "\n[root]  INODE:      2  PATH: /")?;
            }
            "change_working_directory" => {
                let path = one()?;
                let n = d.resolve(f, self.cwd, path)?;
                if word(&d.inode(f, n)?, 0) >> 12 != 4 {
                    return refuse(format!("{}: Ext2 inode is not a directory ", show(path)));
                }
                self.cwd = n;
            }
            "list_directory" => self.list(d, f, cmd, rest, out)?,
            "show_super_stats" => {
                let (set, operands) = options(cmd, "h", rest)?;
                if !operands.is_empty() {
                    return Err(usage());
                }
                d.header(out)?;
                d.totals(f, set.is_empty(), out)?;
            }
            "show_inode_info" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                d.stat(f, n, out)?;
            }
            "testi" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let desc = d.descriptor(f, (n - 1) / d.ipg)?;
                let used = bit(&d.block(f, long(&desc, 4))?, (n - 1) % d.ipg);
                let state = if used { "marked" } else { "not" };
                writeln!(out, "Inode {n} is {state} in use")?;
            }
            "imap" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let offset = d.inode_offset(f, n)?;
                writeln!(
                    out,
                    "Inode {n} is part of block group {}\n\tlocated at block {}, offset 0x{:04x}",
                    (n - 1) / d.ipg,
                    offset / d.size,
                    offset % d.size
                )?;
            }
            "bmap" => {
                let &[path, index] = rest else {
                    return Err(usage());
                };
                let n = d.resolve(f, self.cwd, path)?;
                let Some(index) = natural(index) else {
                    return refuse(format!("Bad logical block - {}", show(index)));
                };
                let inode = d.inode(f, n)?;
                let block = d
                    .map(f, &inode)?
                    .into_iter()
                    .find(|(place, _)| matches!(place, Use::Data(n) if *n as u64 == index))
                    .map_or(0, |(_, block)| block);
                writeln!(out, "{block}")?;
            }
            "blocks" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let inode = d.inode(f, n)?;
                for (_, block) in d.map(f, &inode)? {
                    write!(out, "{block} ")?;
                }
                writeln!(out)?;
            }
            "cat" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let inode = d.inode(f, n)?;
                d.contents(f, &inode, |data, mut n| {
                    if let Some(data) = data {
                        return out.write_all(data);
                    }
                    let zeros = [0; 4096];
                    while n > 0 {
                        let step = n.min(zeros.len());
                        out.write_all(&zeros[..step])?;
                        n -= step;
                    }
                    Ok(())
                })?;
            }
            "dump_inode" => self.dump(d, f, rest)?,
            "ncheck" => self.names(d, f, rest, out)?,
            "icheck" => self.owners(d, f, rest, out)?,
            "testb" => self.blocks_in_use(d, f, rest, out)?,
            "set_inode_field" => self.set_inode(d, f, rest, out)?,
            "set_super_value" => self.set_super(d, rest, out)?,
            _ => return refuse("not a request"),
        }
        Ok(true)
    }
    /// Carry out one line, and report on standard error what went wrong.
    fn line(
        &mut self,
        d: &mut Disk,
        f: &mut File,
        line: &[u8],
        out: &mut impl Write,
    ) -> Result<bool> {
        let mut err = io::stderr();
        let Some(parts) = words(line) else {
            writeln!(err, "debugfs: Unbalanced quotes in command line")?;
            return Ok(true);
        };
        let args: Vec<_> = parts.iter().map(Vec::as_slice).collect();
        let Some((&typed, rest)) = args.split_first() else {
            return Ok(true);
        };
        let cmd = show(typed);
        let Some((names, form, _)) = REQUESTS
            .iter()
            .find(|(names, _, _)| names.split(", ").any(|n| n == cmd))
        else {
            self.unknown += 1;
            if MISSING.split_whitespace().any(|n| n == cmd) {
                writeln!(err, "debugfs: the request {cmd} is not supported")?;
            } else {
                writeln!(err, "debugfs: Command not found {cmd}")?;
            }
            return Ok(true);
        };
        let name = names.split(", ").next().unwrap_or(names);
        let mut screen = Screen(out);
        let e = match self.request(d, f, (name, &cmd), rest, &mut screen) {
            Ok(more) => return Ok(more),
            Err(e) => e,
        };
        // What went wrong comes after what was already shown.
        screen.flush()?;
        let text = e.to_string();
        let inner = e.get_ref();
        if inner.is_some_and(|e| e.is::<Closed>()) {
            return Err(e);
        } else if inner.is_some_and(|e| e.is::<Usage>()) {
            writeln!(err, "Usage: {form}")?;
        } else if inner.is_some_and(|e| e.is::<Plain>()) || text.ends_with(' ') {
            writeln!(err, "{text}")?;
        } else {
            writeln!(err, "{cmd}: {text}")?;
        }
        Ok(true)
    }
}

/// Run the session, and return the exit status: the number of requests in a
/// script or an argument that do not exist here.
pub(super) fn run(d: &mut Disk, f: &mut File, p: &Parsed<'_>, out: &mut impl Write) -> Result<u8> {
    let mut session = Session {
        cwd: 2,
        writable: flag(p, "w") && !flag(p, "c"),
        super_changed: false,
        unknown: 0,
    };
    let script = value(p, "f");
    if let Some(request) = value(p, "R") {
        session.line(d, f, request.as_bytes(), out)?;
    } else {
        let input: Box<dyn Read> = match script {
            Some(s) if s != "-" => Box::new(File::open(s).map_err(|e| {
                let mut text = s.as_bytes().to_vec();
                text.extend_from_slice(format!(": {}\n", bu_diag::file_error(&e)).as_bytes());
                reported(text, 1)
            })?),
            _ => Box::new(io::stdin()),
        };
        let mut input = io::BufReader::new(input);
        loop {
            if script.is_none() {
                write!(out, "debugfs:  ")?;
                out.flush()?
            }
            let mut line = Vec::new();
            if input.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if script.is_some() {
                let comment = line.starts_with(b"#");
                if !comment {
                    write!(out, "debugfs: ")?;
                }
                out.write_all(&line)?;
                if !line.ends_with(b"\n") {
                    writeln!(out)?;
                }
                if comment {
                    continue;
                }
            }
            // A script goes on to its end, as the original's does.
            if !session.line(d, f, &line, out)? && script.is_none() {
                break;
            }
        }
    }
    if session.super_changed {
        put32(&mut d.sb, 48, now()?);
        let block = 1024 / d.size;
        let mut sb = d.block(f, block)?;
        let start = 1024 % d.size;
        sb[start..start + 1024].copy_from_slice(&d.sb);
        d.staged.insert(block, sb);
    }
    if !d.staged.is_empty() {
        if let Some(log) = value(p, "z") {
            undo::save(log, f, d.size, &d.staged, &d.sb)?
        }
        for (block, data) in std::mem::take(&mut d.staged).into_iter().rev() {
            write(f, block * d.size, &data)?
        }
        f.sync_all()?;
    }
    let scripted = script.is_some() || value(p, "R").is_some();
    Ok(if scripted {
        u8::try_from(session.unknown).unwrap_or(u8::MAX)
    } else {
        0
    })
}

#[test]
fn a_dump_of_a_damaged_file_leaves_the_destination() {
    let (mut f, node, _) = crate::check::tests::volume("dump");
    let dest = std::env::temp_dir().join(format!("bu-ext2-dest-{}", std::process::id()));
    fs::write(&dest, "older").unwrap();
    let session = Session {
        cwd: 2,
        writable: false,
        super_changed: false,
        unknown: 0,
    };
    let dump = |f: &mut File| {
        let disk = Disk::load(f).unwrap();
        let done = session.dump(&disk, f, &[b"file", dest.as_os_str().as_bytes()]);
        (done.is_ok(), fs::read(&dest).unwrap())
    };
    assert_eq!(dump(&mut f), (true, vec![b'x'; 2000]));
    fs::write(&dest, "older").unwrap();
    // The second block lies outside the volume.
    super::write(&mut f, node + 44, &999999u32.to_le_bytes()).unwrap();
    assert_eq!(dump(&mut f), (false, b"older".to_vec()));
    fs::remove_file(dest).unwrap();
}
