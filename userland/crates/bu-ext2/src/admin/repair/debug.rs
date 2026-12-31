//! The requests of debugfs. Edits are staged in memory, where every later
//! request of the session sees them, and are written when the session ends.
use super::super::check::{kind_of, Editor};
use super::super::files::*;
use super::super::layout::*;
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::os::unix::fs::{fchown, lchown, symlink, PermissionsExt};
use std::time::Duration;
mod change;
mod index;
mod log;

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
    (
        "rdump",
        "rdump FILE... DIRECTORY",
        "Copy files and whole directories out",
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
        "write",
        "write SOURCE FILE",
        "Copy a file of the system into the image",
    ),
    ("mkdir", "mkdir DIRECTORY", "Make a directory"),
    ("symlink", "symlink FILE TARGET", "Make a symbolic link"),
    (
        "mknod",
        "mknod FILE p, or mknod FILE b|c MAJOR MINOR",
        "Make a pipe or a device",
    ),
    (
        "link, ln",
        "ln FILE NAME",
        "Give a file one more name, and leave its count of links",
    ),
    (
        "unlink",
        "unlink FILE",
        "Take a name away, and leave the file and its count of links",
    ),
    (
        "rm",
        "rm FILE",
        "Take a name away, and free the file with the last one",
    ),
    ("rmdir", "rmdir DIRECTORY", "Remove an empty directory"),
    (
        "kill_file",
        "kill_file FILE",
        "Free a file, and leave its names",
    ),
    ("clri", "clri FILE", "Fill an inode with zeros"),
    (
        "undelete, undel",
        "undel INODE [FILE]",
        "Bring a deleted file back, and give it a name",
    ),
    (
        "list_deleted_inodes, lsdel",
        "lsdel [SECONDS]",
        "List deleted files, or those of the last SECONDS",
    ),
    (
        "logdump",
        "logdump [-acsOS] [-n COUNT] [-b BLOCK] [-i FILE] [-f JOURNAL] [OUTPUT]",
        "Show what the journal holds",
    ),
    (
        "htree_dump, htree",
        "htree_dump DIRECTORY",
        "Show the index of a directory",
    ),
    (
        "dx_hash, hash",
        "dx_hash [-v] [-h half_md4|tea] [-s SEED] NAME",
        "Show the hash of a name, by which an index is in order",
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
     change_root_directory chroot dump_extents extents ex filefrag \
     copy_inode freei seti freeb setb modify_inode mi \
     find_free_block ffb find_free_inode ffi expand_dir expand \
     lcd set_block_group set_bg \
     dirsearch fallocate punch truncate dump_unused set_current_time \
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
/// A name in a message, which goes to standard error. A terminal gets its
/// control characters spelled out, because the image may have chosen it.
fn show(s: &[u8]) -> String {
    if io::stderr().is_terminal() {
        spelled(s)
    } else {
        String::from_utf8_lossy(s).into_owned()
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

fn uid(inode: &[u8]) -> usize {
    word(inode, 2) | word(inode, 120) << 16
}
fn gid(inode: &[u8]) -> usize {
    word(inode, 24) | word(inode, 122) << 16
}
/// What the statistics call the type of a file.
fn type_name(mode: usize) -> &'static str {
    match mode >> 12 {
        1 => "FIFO",
        2 => "character special",
        4 => "directory",
        6 => "block special",
        8 => "regular",
        10 => "symlink",
        12 => "socket",
        _ => "bad type",
    }
}
/// Seconds of the time stored at `at`, with the two bits of its extra word at
/// `sub` that carry it past 2038.
fn seconds(inode: &[u8], at: usize, sub: usize) -> Result<i64> {
    let sec = i64::from(long(inode, at) as u32 as i32);
    Ok(if sub + 4 <= 128 + extra(inode)? {
        sec + ((long(inode, sub) as i64 & 3) << 32)
    } else {
        sec
    })
}
/// The same as the original shows them, which in a large inode takes a time
/// before 1970 for one after 2038.
fn shown_seconds(inode: &[u8], at: usize, sub: usize) -> Result<i64> {
    let large = sub + 4 <= 128 + extra(inode)?;
    let sec = seconds(inode, at, sub)?;
    let before = large && long(inode, at) >> 31 != 0;
    Ok(sec + if before { 1 << 32 } else { 0 })
}
fn moment(seconds: i64) -> Result<SystemTime> {
    let span = Duration::from_secs(seconds.unsigned_abs());
    let moment = if seconds < 0 {
        UNIX_EPOCH.checked_sub(span)
    } else {
        UNIX_EPOCH.checked_add(span)
    };
    moment.ok_or_else(bad)
}
fn again(dest: &[u8]) -> String {
    format!("{} is a directory that was copied before", show(dest))
}
/// What a path or a name leads to, when it leads to nothing.
fn named(s: &[u8], e: &Error) -> Error {
    let reason = reason(e);
    let reason = reason.trim_end();
    Error::other(if s.is_empty() {
        format!("{reason} ")
    } else {
        format!("{}: {reason} ", show(s))
    })
}
/// Say what was being done when the image turned out to be damaged. Other
/// errors stay as they are.
fn scanning(e: Error, what: &str) -> Error {
    if Fault::of(&e).is_some() {
        during(&e, what)
    } else {
        e
    }
}

impl Disk {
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
            if !is_directory(&self.inode(f, n).map_err(|e| named(s, &e))?) {
                return refuse(format!("{}: Ext2 inode is not a directory ", show(s)));
            }
            match self.find(f, n, name).map_err(|e| named(s, &e))? {
                Some(ino) => n = ino,
                None => return missing(),
            }
        }
        Ok(n)
    }
    fn load_inode(&self, f: &mut File, n: usize) -> Result<Vec<u8>> {
        self.inode(f, n)
            .map_err(|e| during(&e, &format!("reading inode {n}")))
    }
    /// The totals and the group table that end the statistics.
    fn totals(&self, f: &mut File, table: bool, out: &mut impl Write) -> Result<()> {
        let mut lines = Vec::new();
        let mut directories = 0;
        let count =
            |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
        for g in 0..self.count {
            let d = self.group(f, g)?;
            directories += d.directories;
            let (one, many) = if self.restrict() & BIGALLOC != 0 {
                ("free cluster", "free clusters")
            } else {
                ("free block", "free blocks")
            };
            let mut line = format!(
                " Group {g:2}: block bitmap at {}, inode bitmap at {}, inode table at {}\n{:11}{}, {}, {}",
                d.block_map,
                d.inode_map,
                d.table,
                "",
                count(d.free_blocks, one, many),
                count(d.free_inodes, "free inode", "free inodes"),
                count(d.directories, "used directory", "used directories")
            );
            if d.unused > 0 {
                line.push_str(", ");
                line.push_str(&count(d.unused, "unused inode", "unused inodes"));
            }
            if d.expected.is_some() {
                line.push_str("\n           [");
                for (flag, name) in [
                    (INODES_UNUSED, "Inode not init, "),
                    (BLOCKS_UNUSED, "Block not init, "),
                ] {
                    if d.flags & flag != 0 {
                        line.push_str(name);
                    }
                }
                line.push_str(&format!("Checksum 0x{:04x}]", d.sum));
            }
            lines.push(line);
        }
        writeln!(out, "Directories:              {directories}")?;
        if table {
            writeln!(out, "{}", lines.join("\n"))?;
        }
        Ok(())
    }
    /// Show the fields of an inode, each line after `lead`.
    fn fields(
        &self,
        n: usize,
        b: &[u8],
        (lead, kind): (&str, String),
        out: &mut impl Write,
    ) -> Result<()> {
        let mode = mode(b);
        writeln!(
            out,
            "{lead}Inode: {n}   Type: {kind}Mode:  0{:03o}   Flags: 0x{:x}",
            mode & 4095,
            long(b, 32)
        )?;
        let extra = extra(b)?;
        write!(out, "{lead}Generation: {}    Version: 0x", long(b, 100))?;
        if extra >= 28 {
            write!(out, "{:08x}:", long(b, 152))?;
        }
        writeln!(out, "{:08x}", long(b, 36))?;
        write!(out, "{lead}User: {:5}   Group: {:5}", uid(b), gid(b))?;
        if extra >= 32 {
            write!(out, "   Project: {:5}", long(b, 156))?;
        }
        writeln!(out, "   Size: {}", length(b))?;
        // The Hurd uses some fields in its own way.
        let hurd = long(&self.sb, 72) == 1;
        write!(out, "{lead}File ACL: {}", attribute_block(b))?;
        if hurd {
            write!(out, " Translator: {}", long(b, 36))?;
        }
        let (number, size) = if hurd { (b[116], b[117]) } else { (0, 0) };
        writeln!(
            out,
            "\n{lead}Links: {}   Blockcount: {}\n{lead}Fragment:  Address: {}    Number: {number}    Size: {size}",
            word(b, 26),
            long(b, 28) | if hurd { 0 } else { word(b, 116) << 32 },
            long(b, 112),
        )?;
        let zone = zone();
        let date = |seconds| {
            Timestamp::new(seconds, 0)
                .and_then(|t| zone.format(t, "%a %b %e %T %Y"))
                .map_err(|_| bad())
        };
        for (key, at, sub) in [
            ("ctime", 12, 132),
            ("atime", 8, 140),
            ("mtime", 16, 136),
            ("crtime", 144, 148),
        ] {
            if at + 4 > 128 + extra {
                continue;
            }
            let sec = long(b, at);
            if sub + 4 <= 128 + extra {
                write!(out, "{lead}{key:>6}: 0x{sec:08x}:{:08x}", long(b, sub))?;
            } else {
                write!(out, "{lead}{key}: 0x{sec:08x}")?;
            }
            writeln!(out, " -- {}", date(shown_seconds(b, at, sub)?)?)?;
        }
        // The time of removal has no extra word, so that of the change of the
        // inode stands in for it.
        let removed = long(b, 20);
        if removed != 0 {
            if 136 <= 128 + extra {
                let more = long(b, 132);
                write!(out, "{lead} dtime: 0x{removed:08x}:({more:08x})")?;
            } else {
                write!(out, "{lead}dtime: 0x{removed:08x}")?;
            }
            let shown = date(shown_seconds(b, 20, 132)?)?;
            writeln!(out, " -- {shown}")?;
        }
        if b.len() > 128 {
            writeln!(out, "Size of extra inode fields: {extra}")?;
        }
        Ok(())
    }
    fn stat(&self, f: &mut File, n: usize, out: &mut impl Write) -> Result<()> {
        let b = self.load_inode(f, n)?;
        let mode = mode(&b);
        self.fields(n, &b, ("", format!("{}    ", type_name(mode))), out)?;
        let attributes = self.attributes(f, &b)?;
        if !attributes.is_empty() {
            writeln!(out, "Extended attributes:")?;
        }
        for a in &attributes {
            out.write_all(b"  ")?;
            out.write_all(&displayed(&a.name))?;
            write!(out, " ({})", a.size)?;
            // The rest of an inline file is not a value to show.
            if !a.value.is_empty() && a.size < 40 && a.name != b"system.data" {
                if a.value.iter().all(|c| matches!(c, b' '..=b'~')) {
                    write!(out, " = \"{}\"", show(&a.value))?;
                } else {
                    write!(out, " = ")?;
                    for byte in &a.value {
                        write!(out, "{byte:02x} ")?;
                    }
                }
            }
            writeln!(out)?;
        }
        if self.has_sums() {
            writeln!(out, "Inode checksum: 0x{:08x}", stored_sum(&b))?;
        }
        let inner = if is_inline(&b) {
            self.inline(&b)?
        } else {
            Vec::new()
        };
        let target = if mode >> 12 == 10 && is_inline(&b) {
            Some(&inner[..length(&b).min(inner.len())])
        } else {
            self.fast_link(&b)
        };
        if let Some(target) = target {
            out.write_all(b"Fast link dest: \"")?;
            out.write_all(&displayed(target))?;
            return writeln!(out, "\"");
        }
        if matches!(mode >> 12, 2 | 6) {
            // The first pointer holds an old number of 16 bits, or the
            // second a new one of 32.
            let (old, new) = (long(&b, 40), long(&b, 44));
            let (style, major, minor) = if old != 0 {
                ("", old >> 8 & 255, old & 255)
            } else {
                let minor = new & 255 | new >> 12 & 0xfff00;
                ("(New-style) ", new >> 8 & 0xfff, minor)
            };
            return writeln!(
                out,
                "{style}Device major/minor number: {major:02}:{minor:02} (hex {major:02x}:{minor:02x})"
            );
        }
        if is_inline(&b) {
            return writeln!(out, "Size of inline data: {}", inner.len());
        }
        let mut runs = Vec::new();
        let walked = self.walk(f, n, &b, &mut runs);
        let list: Vec<_> = runs
            .iter()
            .map(|run| {
                let first = match run.place {
                    Use::Data(first) => first,
                    Use::Pointers(depth) => {
                        let name = ["IND", "DIND", "TIND"][depth - 1];
                        return format!("({name}):{}", run.block);
                    }
                    Use::Node(level) => return format!("(ETB{level}):{}", run.block),
                };
                let mark = if run.unwritten { "[u]" } else { "" };
                match run.count - 1 {
                    0 => format!("({first}{mark}):{}", run.block),
                    more => format!(
                        "({first}-{}{mark}):{}-{}",
                        first + more,
                        run.block,
                        run.block + more
                    ),
                }
            })
            .collect();
        if has_extents(&b) {
            writeln!(out, "EXTENTS:")?;
            if !list.is_empty() {
                writeln!(out, "{}", list.join(", "))?;
            }
        } else {
            writeln!(out, "BLOCKS:\n{}", list.join(", "))?;
            if !runs.is_empty() {
                let total: usize = runs.iter().map(|run| run.count).sum();
                writeln!(out, "TOTAL: {total}\n")?;
            }
        }
        walked.map_err(|e| during(&e, &format!("reading the blocks of inode {n}")))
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
                        writeln!(
                            bu_sys::messages(),
                            "{name}: invalid option -- '{}'",
                            show(&[c])
                        )?;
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

/// Report what went wrong with one of several files.
fn complain(cmd: &str, e: &Error) -> Result<()> {
    let text = reason(e);
    if text.ends_with(' ') {
        writeln!(bu_sys::messages(), "{text}")
    } else {
        writeln!(bu_sys::messages(), "{cmd}: {text}")
    }
}
/// How much of a file is kept in memory while it is copied.
const SMALL_COPY: usize = 1 << 20;
/// Copy the contents of an inode to the file that `open` gives.
fn copy_out(
    d: &Disk,
    f: &mut File,
    (n, inode): (usize, &[u8]),
    dest: &[u8],
    open: impl FnOnce(&File) -> Result<File>,
) -> Result<File> {
    // Read it all once, so that a damaged file costs no older copy. A small one is kept.
    let (mut parts, mut held, mut len) = (Vec::new(), 0, 0);
    d.contents(f, n, inode, |data, n| {
        if let Some(data) = data {
            held += data.len();
            if held <= SMALL_COPY {
                parts.push((len, data.to_vec()));
            } else {
                parts.clear();
            }
        }
        len += n;
        Ok(())
    })
    .map_err(|e| during(&e, "reading ext2 file"))?;
    let file =
        open(f).map_err(|e| during(&e, &format!("opening {} for dump_inode", show(dest))))?;
    let mut copy = || -> Result<()> {
        file.set_len(0)?;
        let (mut at, mut end) = (0, 0);
        for (at, data) in &parts {
            file.write_all_at(data, *at as u64)?;
            end = at + data.len();
        }
        if held > SMALL_COPY {
            d.contents(f, n, inode, |data, n| {
                if let Some(data) = data {
                    file.write_all_at(data, at as u64)?;
                    end = at + n;
                }
                at += n;
                Ok(())
            })?;
        }
        if end < len {
            file.set_len(len as u64)?;
        }
        Ok(())
    };
    copy().map_err(|e| during(&e, &format!("writing {}", show(dest))))?;
    Ok(file)
}
fn not_kept(what: &str, dest: &[u8], e: &Error) -> Result<()> {
    writeln!(
        bu_sys::messages(),
        "dump_file: {} while changing {what} of {}",
        bu_diag::file_error(e),
        show(dest)
    )
}
/// Give a copied link the owner and the times of its inode.
fn keep_link(path: &OsStr, b: &[u8]) -> Result<()> {
    if let Err(e) = lchown(path, Some(uid(b) as u32), Some(gid(b) as u32)) {
        not_kept("ownership", path.as_bytes(), &e)?;
    }
    let accessed = (seconds(b, 8, 140)?, 0);
    let modified = (seconds(b, 16, 136)?, 0);
    if let Err(e) = bu_sys::set_file_times(Path::new(path), accessed, modified, true) {
        not_kept("times", path.as_bytes(), &e)?;
    }
    Ok(())
}
/// Give a copy the owner, the times, and the mode of its inode, as far as the
/// bits of `mask` go.
fn keep(file: &File, b: &[u8], mask: u32, dest: &[u8]) -> Result<()> {
    let failed = |what: &str, e: &Error| not_kept(what, dest, e);
    let mut mode = mode(b) as u32 & mask;
    if let Err(e) = fchown(file, Some(uid(b) as u32), Some(gid(b) as u32)) {
        failed("ownership", &e)?;
        // Nobody asked for the file to run as the one who copies it.
        mode &= 0o1777;
    }
    if let Err(e) = file.set_permissions(fs::Permissions::from_mode(mode)) {
        failed("permissions", &e)?;
    }
    let times = fs::FileTimes::new()
        .set_accessed(moment(seconds(b, 8, 140)?)?)
        .set_modified(moment(seconds(b, 16, 136)?)?);
    if let Err(e) = file.set_times(times) {
        failed("times", &e)?;
    }
    Ok(())
}
/// Open an image for a session. One whose superblock has a wrong checksum is
/// read without checksums, and otherwise every bitmap has to be sound unless
/// -c leaves them out.
pub(super) fn open(
    f: &mut File,
    p: &Parsed<'_>,
    path: &OsStr,
    out: &mut impl Write,
) -> Result<Disk> {
    let mut how = How {
        unchecked: flag(p, "n"),
        ..How::default()
    };
    let mut opened = Disk::open(f, how);
    if let Err(e) = &opened {
        if Fault::of(e) == Some(SUM) {
            writeln!(out, "Checksum errors in superblock!  Retrying...")?;
            how.unchecked = true;
            opened = Disk::open(f, how);
        }
    }
    let disk = opened
        .and_then(|disk| disk.complete(f).map(|_| disk))
        .map_err(|e| open_failure("debugfs", (path, Some(f)), e, out))?;
    if flag(p, "c") {
        return Ok(disk);
    }
    for g in 0..disk.count {
        let group = disk.group(f, g)?;
        if let Err(e) = disk
            .block_map(f, g, &group)
            .and_then(|_| disk.inode_map(f, g, &group))
        {
            let mut line = path.as_bytes().to_vec();
            let text = format!(": {} while reading allocation bitmaps\n", reason(&e));
            line.extend_from_slice(text.as_bytes());
            return Err(reported(line, 1));
        }
    }
    Ok(disk)
}

/// How many blocks of a range a bitmap has as free, where a bit stands for `ratio`
/// of them.
fn clear(map: &[u8], blocks: std::ops::Range<usize>, ratio: usize) -> usize {
    let (mut at, mut free) = (blocks.start, 0);
    while at < blocks.end {
        let i = at / ratio;
        // Eight clusters at once, where they are all wanted.
        let whole = i.is_multiple_of(8) && at.is_multiple_of(ratio) && at + 8 * ratio <= blocks.end;
        let end = if whole { i + 8 } else { i + 1 } * ratio;
        let end = end.min(blocks.end);
        free += if whole {
            map[i / 8].count_zeros() as usize * ratio
        } else if bit(map, i) {
            0
        } else {
            end - at
        };
        at = end;
    }
    free
}
/// What a request to copy a tree made so far.
#[derive(Default)]
struct Copied {
    /// The directories of the image that a source led to. A sound image has
    /// one way to each, so that a second one could go on for ever.
    directories: BTreeSet<usize>,
    /// The files that hold a copy, by device and inode.
    files: BTreeSet<(u64, u64)>,
}
struct Session {
    cwd: usize,
    writable: bool,
    /// Whether the bitmaps were read.
    bitmaps: bool,
    /// Requests that do not exist here, which set the exit status.
    unknown: usize,
}
impl Session {
    fn writable(&self, ed: &Editor) -> Result<()> {
        if !self.writable {
            return refuse("Filesystem opened read/only");
        }
        match ed.refused() {
            Some(why) => refuse(format!("cannot change this file system: {why}")),
            None => Ok(()),
        }
    }
    fn mapped(&self) -> Result<()> {
        if self.bitmaps {
            Ok(())
        } else {
            refuse("Filesystem bitmaps not loaded")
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
        let zone = zone();
        let mut column = 0;
        let encrypted = is_encrypted(&d.load_inode(f, n)?) && !set.contains('r');
        let mut entries = Vec::new();
        let read = d.gather(f, n, set.contains('d'), &mut entries);
        for e in entries {
            if e.sum.is_some() && !set.contains('c') {
                continue;
            }
            let sum = e.sum.map(|sum| format!("(dirblock checksum: 0x{sum:08x})"));
            let (open, close) = if e.removed { ('<', '>') } else { (' ', ' ') };
            let detailed = set.contains('l') || set.contains('p');
            // What a removed entry named may belong to another file by now.
            let node = if detailed && !e.removed && e.inode != 0 {
                match d.load_inode(f, e.inode) {
                    Ok(inode) => Some(inode),
                    Err(e) => {
                        out.flush()?;
                        complain(name, &e)?;
                        continue;
                    }
                }
            } else {
                None
            };
            let shown = if node.is_some() { e.inode } else { 0 };
            let title = if encrypted && !matches!(e.name.as_slice(), b"" | b"." | b"..") {
                format!("<encrypted ({})>", e.name.len()).into_bytes()
            } else {
                displayed(&e.name).into()
            };
            let blank = [0; 128];
            let b = node.as_deref().unwrap_or(&blank);
            let mode = mode(b);
            if set.contains('p') {
                write!(out, "/{shown}/{mode:06o}/{}/{}/", uid(b), gid(b))?;
                out.write_all(&displayed(&e.name))?;
                write!(out, "/")?;
                if mode >> 12 != 4 {
                    write!(out, "{}", length(b))?;
                }
                writeln!(out, "/")?;
            } else if let (true, Some(sum)) = (set.contains('l'), &sum) {
                writeln!(out, "{open}{shown:6}{close} {mode:6o} {sum}")?;
            } else if set.contains('l') {
                let date = match node {
                    // The extra word of the time does not count here.
                    Some(_) => Timestamp::new(long(b, 16) as i64, 0)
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
                out.write_all(&title)?;
                writeln!(out)?;
            } else {
                let mut prefix = format!("{open}{}{close} ", e.inode);
                match sum {
                    Some(sum) => prefix.push_str(&sum),
                    None => prefix.push_str(&format!("({}) ", e.length)),
                }
                let width = prefix.len() + title.len() + 3;
                if column != 0 && column + width > 80 {
                    writeln!(out)?;
                    column = 0;
                }
                column += width;
                out.write_all(prefix.as_bytes())?;
                out.write_all(&title)?;
                write!(out, "   ")?;
            }
        }
        writeln!(out)?;
        read.map_err(|e| named(path, &e))
    }
    fn dump(&self, d: &Disk, f: &mut File, rest: &[&[u8]]) -> Result<()> {
        let (set, operands) = options("dump", "p", rest)?;
        let [path, dest] = operands.as_slice() else {
            return Err(usage());
        };
        let n = d.resolve(f, self.cwd, path)?;
        let b = d.load_inode(f, n)?;
        let file = copy_out(d, f, (n, &b), dest, |f| {
            destination(&[f], OsStr::from_bytes(dest), 0o666)
        })?;
        if set.contains('p') {
            keep(&file, &b, 0o7777, dest)?;
        }
        Ok(())
    }
    /// Copy files, and directories with all they hold, into a directory.
    fn dump_tree(&self, d: &Disk, f: &mut File, rest: &[&[u8]]) -> Result<()> {
        let [sources @ .., dest] = rest else {
            return Err(usage());
        };
        if sources.is_empty() {
            return Err(usage());
        }
        let meta = fs::metadata(OsStr::from_bytes(dest))
            .map_err(|e| during(&e, &format!("statting {}", show(dest))))?;
        if !meta.is_dir() {
            return refuse(format!("{} is not a directory", show(dest)));
        }
        let mut copied = Copied::default();
        for source in sources {
            copied.directories.clear();
            let name = source.rsplit(|&c| c == b'/').next().unwrap_or_default();
            let done = d.resolve(f, self.cwd, source).and_then(|n| {
                if name.is_empty() || matches!(name, b"." | b"..") {
                    self.tree(d, f, n, dest, &mut copied)
                } else {
                    self.branch(d, f, n, dest, name, &mut copied)
                }
            });
            if let Err(e) = done {
                complain("rdump", &e)?;
            }
        }
        Ok(())
    }
    /// Copy one inode into the directory `into`, under a name that nothing uses
    /// yet, except for a file, which a new one replaces. Devices, sockets, and
    /// pipes are left out.
    fn branch(
        &self,
        d: &Disk,
        f: &mut File,
        n: usize,
        into: &[u8],
        name: &[u8],
        copied: &mut Copied,
    ) -> Result<()> {
        let b = d.load_inode(f, n)?;
        let dest = &[into, name].join(&b'/')[..];
        let path = OsStr::from_bytes(dest);
        match mode(&b) >> 12 {
            4 => {
                if copied.directories.contains(&n) {
                    return refuse(again(dest));
                }
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(path)
                    .map_err(|e| during(&e, &format!("making directory {}", show(dest))))?;
                self.tree(d, f, n, dest, copied)?;
                keep(&File::open(path)?, &b, 0o777, dest)
            }
            8 => {
                let older = match fs::symlink_metadata(path) {
                    // The image chose the name, and could have made this link
                    // too.
                    Ok(meta) if meta.is_symlink() => {
                        return refuse(format!("{} is a symbolic link", show(dest)))
                    }
                    Ok(meta) if copied.files.contains(&(meta.dev(), meta.ino())) => {
                        return refuse(format!("{} holds another copy already", show(dest)))
                    }
                    found => found.is_ok(),
                };
                // An older file may have other names, which keep what it holds.
                let part = if older {
                    let name = format!(".rdump-{}", std::process::id());
                    Path::new(OsStr::from_bytes(into)).join(name)
                } else {
                    path.into()
                };
                let mut made = false;
                let done = copy_out(d, f, (n, &b), dest, |f| {
                    if older {
                        destination(&[f], path, 0o600)?;
                    }
                    let file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&part)?;
                    made = older;
                    Ok(file)
                })
                .and_then(|file| {
                    keep(&file, &b, 0o777, dest)?;
                    if older {
                        fs::rename(&part, path)
                            .map_err(|e| during(&e, &format!("replacing {}", show(dest))))?;
                    }
                    file.metadata()
                });
                match done {
                    Ok(meta) => copied.files.insert((meta.dev(), meta.ino())),
                    Err(e) => {
                        if made {
                            let _ = fs::remove_file(part);
                        }
                        return Err(e);
                    }
                };
                Ok(())
            }
            10 => {
                let failed = |e| during(&e, &format!("reading the link of inode {n}"));
                // The kernel's ext4 documentation has a block hold a target.
                if length(&b) > d.size {
                    return Err(failed(bad()));
                }
                let mut target = Vec::new();
                d.contents(f, n, &b, |data, _| {
                    target.extend_from_slice(data.ok_or_else(bad)?);
                    Ok(())
                })
                .map_err(failed)?;
                symlink(OsStr::from_bytes(&target), path).map_err(|e| {
                    let what = format!("creating symlink {} -> {}", show(&target), show(dest));
                    during(&e, &what)
                })?;
                keep_link(path, &b)
            }
            _ => Ok(()),
        }
    }
    /// Copy what a directory holds. A failure is reported, and the rest goes
    /// on.
    fn tree(
        &self,
        d: &Disk,
        f: &mut File,
        n: usize,
        dest: &[u8],
        copied: &mut Copied,
    ) -> Result<()> {
        if !copied.directories.insert(n) {
            return refuse(again(dest));
        }
        let entries = d
            .entries(f, n, false)
            .map_err(|e| during(&e, &format!("dumping {}", show(dest))))?;
        for e in entries {
            if e.inode == 0 || matches!(e.name.as_slice(), b"." | b"..") {
                continue;
            }
            let done = if e.name.is_empty() || e.name.iter().any(|c| matches!(c, 0 | b'/')) {
                refuse(format!("{} is not the name of a file", show(&e.name)))
            } else {
                self.branch(d, f, e.inode, dest, &e.name, copied)
            };
            if let Err(e) = done {
                complain("rdump", &e)?;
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
        let mut entries = Vec::new();
        let scan = d.each(f, ("ncheck", true), |f, dir, b| {
            if !is_directory(b) {
                return Ok(true);
            }
            if let Err(e) = d.gather_of(f, (dir, b), false, &mut entries) {
                writeln!(
                    bu_sys::messages(),
                    "ncheck: directory <{dir}>: {}",
                    reason(&e)
                )?;
            }
            for e in entries.drain(..) {
                if e.name == b"." || e.name == b".." {
                    continue;
                }
                for _ in wanted.iter().filter(|&&n| n == e.inode) {
                    write!(out, "{}\t", e.inode)?;
                    out.write_all(&displayed(&d.path(f, dir)?))?;
                    write!(out, "/")?;
                    out.write_all(&displayed(&e.name))?;
                    let mut damaged = None;
                    if set.contains('c') && d.incompat() & FILETYPE != 0 {
                        match d.inode(f, e.inode) {
                            Ok(b) if kind_of(&b) != e.kind => write!(out, "  <--- BAD FILETYPE")?,
                            Ok(_) => {}
                            Err(e) => damaged = Some(e),
                        }
                    }
                    writeln!(out)?;
                    if let Some(wrong) = damaged {
                        let text = reason(&wrong);
                        writeln!(bu_sys::messages(), "ncheck: inode <{}>: {text}", e.inode)?;
                    }
                }
            }
            Ok(true)
        });
        scan.map_err(|e| scanning(e, "doing inode scan"))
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
        d.each(f, ("icheck", true), |f, n, b| {
            let mut note = |block: usize, count: usize| {
                for (_, slot) in owner.range_mut(block as u64..(block + count) as u64) {
                    slot.get_or_insert(n);
                }
            };
            if attribute_block(b) != 0 {
                note(attribute_block(b), 1);
            }
            let mut runs = Vec::new();
            let walked = d.walk(f, n, b, &mut runs);
            runs.iter().for_each(|run| note(run.block, run.count));
            if let Err(e) = walked {
                writeln!(bu_sys::messages(), "icheck: inode <{n}>: {}", reason(&e))?;
            }
            Ok(owner.values().any(Option::is_none))
        })
        .map_err(|e| scanning(e, "doing inode scan"))?;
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
        self.mapped()?;
        for n in (first..first.saturating_add(count)).map(|n| usize::try_from(n).unwrap_or(0)) {
            if n < d.first || n == 0 || n >= d.blocks {
                return refuse(format!("Invalid block number {n}"));
            }
            let g = (n - d.first) / d.per;
            let group = d.group(f, g)?;
            let used = bit(&d.block_map(f, g, &group)?, (n - d.first) % d.per / d.ratio);
            writeln!(
                out,
                "Block {n} {} use",
                if used { "marked in" } else { "not in" }
            )?;
        }
        Ok(())
    }
    /// List the files that were deleted and still say which blocks they had, with how
    /// many of these are free.
    fn deleted(&self, d: &Disk, f: &mut File, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        let since = match *rest {
            [] => 0,
            [text] => match natural(text) {
                Some(n) => now()?.saturating_sub(n as usize),
                None => return refuse(format!("Bad time - {}", show(text))),
            },
            _ => return Err(usage()),
        };
        self.mapped()?;
        // The bitmaps of the groups that the files before had blocks in.
        const MAPS: usize = 1024;
        let mut maps = BTreeMap::new();
        let mut found = Vec::new();
        d.each(f, ("lsdel", false), |f, n, inode| {
            let time = long(inode, 20);
            if time == 0 || time < since {
                return Ok(true);
            }
            let mut runs = Vec::new();
            // What comes before a damaged place still counts.
            let _ = d.walk(f, n, inode, &mut runs);
            let (mut all, mut free) = (0, 0);
            for run in &runs {
                all += run.count;
                let end = run.block + run.count;
                let mut at = run.block.max(d.first);
                while at < end {
                    let g = (at - d.first) / d.per;
                    let span = d.span(g);
                    let stop = span.end.min(end);
                    if !maps.contains_key(&g) {
                        if maps.len() == MAPS {
                            maps.clear();
                        }
                        let group = d.group(f, g)?;
                        maps.insert(g, d.block_map(f, g, &group)?);
                    }
                    free += clear(&maps[&g], at - span.start..stop - span.start, d.ratio);
                    at = stop;
                }
            }
            if all > 0 {
                let line = format!(
                    "{n:6} {:6} {:6o} {:6} {free:6}/{all:6} ",
                    uid(inode),
                    mode(inode),
                    length(inode)
                );
                found.push((time, n, line));
            }
            Ok(true)
        })
        .map_err(|e| scanning(e, "doing inode scan"))?;
        found.sort();
        writeln!(
            out,
            " Inode  Owner  Mode    Size      Blocks   Time deleted"
        )?;
        let zone = zone();
        for (time, _, line) in &found {
            writeln!(out, "{line}{}", super::super::header::date(&zone, *time)?)?;
        }
        writeln!(out, "{} deleted inodes found.", found.len())
    }
    /// Carry out the request `name`, one of the first names in `REQUESTS`.
    /// `cmd` is what was typed. The answer is false when the session is over.
    fn request(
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
        if self.change(ed, name, rest, out)? {
            return Ok(true);
        }
        let (d, f) = ed.view();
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
                if !is_directory(&d.inode(f, n).map_err(|e| named(path, &e))?) {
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
                let expected = superblock_sum(&d.sb);
                if d.has_sums() && expected != long(&d.sb, 1020) {
                    writeln!(out, "Expected Checksum:        0x{expected:08x}")?;
                }
                d.totals(f, set.is_empty(), out)?;
            }
            "show_inode_info" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                d.stat(f, n, out)?;
            }
            "testi" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                self.mapped()?;
                d.inode_offset(f, n)?;
                let g = (n - 1) / d.ipg;
                let group = d.group(f, g)?;
                let used = bit(&d.inode_map(f, g, &group)?, (n - 1) % d.ipg);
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
                let failed = |e| during(&e, &format!("mapping logical block {index}\n"));
                let inode = d.inode(f, n).map_err(failed)?;
                if is_inline(&inode) {
                    let e = Error::other("No block for an inode with inline data");
                    return Err(failed(e));
                }
                let block = d
                    .map(f, n, &inode)
                    .map_err(failed)?
                    .into_iter()
                    .find_map(|run| match run.place {
                        Use::Data(first) => (index as usize)
                            .checked_sub(first)
                            .filter(|&i| i < run.count)
                            .map(|i| (run.block + i, run.unwritten)),
                        _ => None,
                    });
                let (block, unwritten) = block.unwrap_or_default();
                let mark = if unwritten { " (uninit)" } else { "" };
                writeln!(out, "{block}{mark}")?;
            }
            "blocks" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let inode = d.load_inode(f, n)?;
                let mut runs = Vec::new();
                let walked = d.walk(f, n, &inode, &mut runs);
                for block in runs.iter().flat_map(|run| run.block..run.block + run.count) {
                    write!(out, "{block} ")?;
                }
                writeln!(out)?;
                walked.map_err(|e| during(&e, &format!("reading the blocks of inode {n}")))?;
            }
            "cat" => {
                let n = d.resolve(f, self.cwd, one()?)?;
                let inode = d.load_inode(f, n)?;
                d.contents(f, n, &inode, |data, mut n| {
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
                })
                .map_err(|e| scanning(e, "reading ext2 file"))?;
            }
            "rdump" => self.dump_tree(d, f, rest)?,
            "dump_inode" => self.dump(d, f, rest)?,
            "ncheck" => self.names(d, f, rest, out)?,
            "icheck" => self.owners(d, f, rest, out)?,
            "testb" => self.blocks_in_use(d, f, rest, out)?,
            "list_deleted_inodes" => self.deleted(d, f, rest, out)?,
            "logdump" => self.dump_log(d, f, rest, out)?,
            "dx_hash" => self.hash(d, cmd, rest, out)?,
            "htree_dump" => self.dump_index(d, f, one()?, out)?,
            _ => return refuse("not a request"),
        }
        Ok(true)
    }
    /// Carry out one line, and report on standard error what went wrong.
    fn line(&mut self, ed: &mut Editor, line: &[u8], out: &mut impl Write) -> Result<bool> {
        let mut err = bu_sys::messages();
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
        let e = match self.request(ed, (name, &cmd), rest, &mut screen) {
            Ok(more) => return Ok(more),
            Err(e) => e,
        };
        // What went wrong comes after what was already shown.
        screen.flush()?;
        let text = Fault::of(&e).map_or_else(|| e.to_string(), |fault| fault.to_string());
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
pub(super) fn run(d: Disk, f: &mut File, p: &Parsed<'_>, out: &mut impl Write) -> Result<u8> {
    let writable = flag(p, "w") && !flag(p, "c");
    let mut log = None;
    if let Some(path) = value(p, "z").filter(|_| writable) {
        log = Some(Undo::begin("debugfs", path, p.operands[0], out)?);
    }
    let ed = Editor::new(f, d, writable, log.as_mut())?;
    let done = session(ed, writable, p, out);
    let kept = log.map_or(Ok(()), |log| log.finish(f));
    done.and_then(|status| kept.map(|()| status))
}
fn session(mut ed: Editor, writable: bool, p: &Parsed<'_>, out: &mut impl Write) -> Result<u8> {
    let mut session = Session {
        cwd: 2,
        writable,
        bitmaps: !flag(p, "c"),
        unknown: 0,
    };
    let script = value(p, "f");
    if let Some(request) = value(p, "R") {
        session.line(&mut ed, request.as_bytes(), out)?;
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
            if !session.line(&mut ed, &line, out)? && script.is_none() {
                break;
            }
        }
    }
    if writable {
        ed.finish()?;
    }
    let scripted = script.is_some() || value(p, "R").is_some();
    Ok(if scripted {
        u8::try_from(session.unknown).unwrap_or(u8::MAX)
    } else {
        0
    })
}

#[cfg(test)]
fn reader() -> Session {
    Session {
        cwd: 2,
        writable: false,
        bitmaps: true,
        unknown: 0,
    }
}
#[test]
fn a_dump_of_a_damaged_file_leaves_the_destination() {
    let (mut f, node, _) = crate::admin::check::tests::volume("dump");
    let dest = std::env::temp_dir().join(format!("bu-ext2-dest-{}", std::process::id()));
    fs::write(&dest, "older").unwrap();
    let dump = |f: &mut File| {
        let disk = Disk::open(f, How::default()).unwrap();
        let done = reader().dump(&disk, f, &[b"file", dest.as_os_str().as_bytes()]);
        (done.is_ok(), fs::read(&dest).unwrap())
    };
    assert_eq!(dump(&mut f), (true, vec![b'x'; 2000]));
    fs::write(&dest, "older").unwrap();
    // The second block lies outside the volume.
    super::write(&mut f, node + 44, &999999u32.to_le_bytes()).unwrap();
    assert_eq!(dump(&mut f), (false, b"older".to_vec()));
    fs::remove_file(dest).unwrap();
}
#[test]
fn a_copied_tree_stays_inside_its_destination() {
    let (mut f, _, kind) = crate::admin::check::tests::volume("tree");
    let top = std::env::temp_dir().join(format!("bu-ext2-tree-{}", std::process::id()));
    let dest = top.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let copy = |f: &mut File| {
        let disk = Disk::open(f, How::default()).unwrap();
        reader()
            .dump_tree(&disk, f, &[b"/", dest.as_os_str().as_bytes()])
            .unwrap();
    };
    // A link that waits where the file goes leads elsewhere.
    fs::write(top.join("else"), "older").unwrap();
    symlink("../else", dest.join("file")).unwrap();
    copy(&mut f);
    assert_eq!(fs::read(top.join("else")).unwrap(), b"older");
    fs::remove_file(dest.join("file")).unwrap();
    copy(&mut f);
    assert_eq!(fs::read(dest.join("file")).unwrap(), [b'x'; 2000]);
    // The image names the file "../x".
    super::write(&mut f, kind + 1, b"../x").unwrap();
    copy(&mut f);
    assert!(!top.join("x").exists());
    fs::remove_dir_all(top).unwrap();
}
#[test]
fn a_copied_tree_replaces_and_repeats_nothing_it_should_not() {
    let (mut f, node, kind) = crate::admin::check::tests::volume("names");
    let top = std::env::temp_dir().join(format!("bu-ext2-names-{}", std::process::id()));
    let dest = top.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let copy = |f: &mut File, sources: &[&[u8]]| {
        let disk = Disk::open(f, How::default()).unwrap();
        let words = [sources, &[dest.as_os_str().as_bytes()]].concat();
        reader().dump_tree(&disk, f, &words).unwrap();
        fs::read_dir(&dest).unwrap().count()
    };
    // An older file has a second name elsewhere.
    fs::write(top.join("other"), "older").unwrap();
    fs::hard_link(top.join("other"), dest.join("file")).unwrap();
    assert_eq!(copy(&mut f, &[b"file"]), 1);
    assert_eq!(fs::read(dest.join("file")).unwrap(), [b'x'; 2000]);
    assert_eq!(fs::read(top.join("other")).unwrap(), b"older");
    // A second name of lost+found is not a second directory.
    super::write(&mut f, kind - 7, &[11]).unwrap();
    fs::remove_file(dest.join("file")).unwrap();
    assert_eq!(copy(&mut f, &[b"/"]), 1);
    // Two sources with one name: the first copy stays.
    fs::remove_dir(dest.join("lost+found")).unwrap();
    super::write(&mut f, kind - 7, &[12]).unwrap();
    super::write(&mut f, node + 4, &1000u32.to_le_bytes()).unwrap();
    assert_eq!(copy(&mut f, &[b"file", b"/file"]), 1);
    assert_eq!(fs::metadata(dest.join("file")).unwrap().len(), 1000);
    fs::remove_dir_all(top).unwrap();
}
#[test]
fn an_edit_stays_in_the_table_of_inodes() {
    let (mut f, _, _) = crate::admin::check::tests::volume("table");
    let set = |f: &mut File, change: fn(&mut Disk)| {
        let mut disk = Disk::open(f, How::default()).unwrap();
        change(&mut disk);
        let mut ed = Editor::new(f, disk, true, None).unwrap();
        let mut session = reader();
        session.writable = true;
        let words: [&[u8]; 3] = [b"<12>", b"links_count", b"2"];
        let done = session.set_inode(&mut ed, &words, &mut Vec::new());
        done.is_ok() && !ed.view().0.staged.is_empty()
    };
    assert!(set(&mut f, |_| ()));
    // The table lies in the group before its own.
    let first = |disk: &mut Disk| (disk.first, disk.blocks) = (1025, 5120);
    assert!(!set(&mut f, first));
    // It covers the superblock.
    super::write(&mut f, 2048 + 8, &1u32.to_le_bytes()).unwrap();
    assert!(!set(&mut f, |_| ()));
}
#[test]
fn an_entry_can_name_an_impossible_inode() {
    let (mut f, _, kind) = crate::admin::check::tests::volume("impossible");
    super::write(&mut f, kind - 7, &5000u32.to_le_bytes()).unwrap();
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let mut ed = Editor::new(&mut f, disk, true, None).unwrap();
    let mut session = reader();
    session.writable = true;
    for (name, rest) in [
        ("set_inode_field", &["file", "links_count", "2"][..]),
        ("clri", &["file"]),
        ("kill_file", &["file"]),
        ("undelete", &["file", "new"]),
        ("rm", &["file"]),
        ("link", &["file", "new"]),
        ("testi", &["file"]),
        ("imap", &["file"]),
    ] {
        let rest: Vec<_> = rest.iter().map(|word| word.as_bytes()).collect();
        let done = session.request(&mut ed, (name, name), &rest, &mut Vec::new());
        assert!(done.is_err(), "{name}");
    }
    assert!(ed.view().0.staged.is_empty());
}
#[test]
fn a_journal_is_not_written_over_by_what_it_holds() {
    let (mut f, _, _) = crate::admin::check::tests::volume("own-output");
    let disk = Disk::open(&mut f, How::default()).unwrap();
    let top = std::env::temp_dir().join(format!("bu-ext2-log-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    let (log, link) = (top.join("log"), top.join("link"));
    fs::write(&log, [7; 4096]).unwrap();
    fs::hard_link(&log, &link).unwrap();
    for dest in [&log, &link] {
        let words = [Path::new("-f"), &log, dest].map(|word| word.as_os_str().as_bytes());
        let done = reader().dump_log(&disk, &mut f, &words, &mut Vec::new());
        assert!(done.is_err());
        assert_eq!(fs::read(&log).unwrap(), [7; 4096]);
    }
    fs::remove_dir_all(top).unwrap();
}

#[test]
fn free_blocks_are_counted_by_the_range() {
    let mut map = vec![0b0000_0001, 0xff, 0, 0b1000_0000];
    assert_eq!(clear(&map, 0..32, 1), 22);
    assert_eq!(clear(&map, 3..27, 1), 16);
    // Four blocks for each bit.
    assert_eq!(clear(&map, 2..7, 4), 3);
    map.fill(0);
    assert_eq!(clear(&map, 3..100, 4), 97);
}
