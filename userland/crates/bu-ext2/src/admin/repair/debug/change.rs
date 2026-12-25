//! The requests that change the image.
use super::super::super::check::Editor;
use super::*;

/// How a field of an inode is set.
enum Field {
    /// A number, by the places and the bytes of its two halves.
    Number((usize, usize), Option<(usize, usize)>),
    /// Seconds, with the place of the word that holds what goes beyond 32 bits.
    Time(usize, Option<usize>),
}
use Field::{Number, Time};

/// The fields of an inode in the order of the original's list, by the kernel.org
/// ext4 documentation.
const FIELDS: &[(&str, Field)] = &[
    ("mode", Number((0, 2), None)),
    ("uid", Number((2, 2), Some((120, 2)))),
    ("size", Number((4, 4), Some((108, 4)))),
    ("atime", Time(8, Some(140))),
    ("ctime", Time(12, Some(132))),
    ("mtime", Time(16, Some(136))),
    ("dtime", Time(20, None)),
    ("gid", Number((24, 2), Some((122, 2)))),
    ("links_count", Number((26, 2), None)),
    ("blocks", Number((28, 4), Some((116, 2)))),
    ("flags", Number((32, 4), None)),
    ("version", Number((36, 4), Some((152, 4)))),
    ("translator", Number((36, 4), None)),
    ("block[IND]", Number((88, 4), None)),
    ("block[DIND]", Number((92, 4), None)),
    ("block[TIND]", Number((96, 4), None)),
    ("generation", Number((100, 4), None)),
    ("file_acl", Number((104, 4), Some((118, 2)))),
    ("faddr", Number((112, 4), None)),
    ("frag", Number((116, 1), None)),
    ("fsize", Number((117, 1), None)),
    ("extra_isize", Number((128, 2), None)),
    ("ctime_extra", Number((132, 4), None)),
    ("mtime_extra", Number((136, 4), None)),
    ("atime_extra", Number((140, 4), None)),
    ("crtime", Time(144, Some(148))),
    ("crtime_extra", Number((148, 4), None)),
    ("projid", Number((156, 4), None)),
];
/// Set a number of up to four bytes.
fn set(inode: &mut [u8], (at, bytes): (usize, usize), value: u64) -> Result<()> {
    // What lies behind the first 128 bytes is there as far as the inode says.
    let end = match at {
        128 => inode.len(),
        _ => (128 + extra(inode)?).max(128),
    };
    if at + bytes > end {
        return refuse("the inode has no room for this field");
    }
    inode[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
    Ok(())
}
/// A time as a request gives it: now, seconds after an @, or a date in UTC of 8, 10,
/// 12, or 14 digits. Any other number is one of seconds as well.
fn time(field: &str, text: &[u8]) -> Result<i64> {
    let failed = || {
        Err(Error::other(Plain(format!(
            "Couldn't parse '{}' for field {field}.",
            show(text)
        ))))
    };
    if text == b"now" {
        return Ok(now()? as i64);
    }
    let (digits, plain) = match text.strip_prefix(b"@") {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    if !plain && matches!(digits.len(), 8 | 10 | 12 | 14) && digits.iter().all(u8::is_ascii_digit) {
        let part = |range: std::ops::Range<usize>| match digits.get(range) {
            Some(part) => std::str::from_utf8(part).unwrap_or_default(),
            None => "00",
        };
        let date = format!(
            "{}-{}-{} {}:{}:{}",
            part(0..4),
            part(4..6),
            part(6..8),
            part(8..10),
            part(10..12),
            part(12..14)
        );
        let start = Timestamp::new(0, 0).map_err(|_| bad())?;
        return match Zone::utc().parse(&date, start) {
            Ok(t) => Ok(t.seconds()),
            Err(_) => failed(),
        };
    }
    let (number, sign) = match digits.strip_prefix(b"-") {
        Some(rest) => (rest, -1),
        None => (digits, 1),
    };
    match natural(number).and_then(|n| i64::try_from(n).ok()) {
        Some(n) => Ok(sign * n),
        None => failed(),
    }
}
fn set_field(inode: &mut [u8], name: &[u8], text: &[u8]) -> Result<()> {
    let shown = show(name);
    let number = |name: &str, bytes: usize| {
        let most = u64::MAX >> (64 - 8 * bytes);
        field_value(name, text, most).map(|n| n as u64)
    };
    if let Some(i) = name
        .strip_prefix(b"block[")
        .and_then(|rest| rest.strip_suffix(b"]"))
        .and_then(natural)
        .filter(|&i| i < 12)
    {
        return set(inode, (40 + 4 * i as usize, 4), number("block", 4)?);
    }
    for (field, how) in FIELDS {
        let half = match name.strip_prefix(field.as_bytes()) {
            Some(b"") => None,
            Some(b"_lo") => Some(false),
            Some(b"_hi") => Some(true),
            _ => continue,
        };
        let field = field.split('[').next().unwrap_or(field);
        return match (how, half) {
            (&Number(_, None) | &Time(_, None), Some(_)) => break,
            (&Number(low, None), None) | (&Number(low, Some(_)), Some(false)) => {
                set(inode, low, number(field, low.1)?)
            }
            (&Number(_, Some(high)), Some(true)) => set(inode, high, number(field, high.1)?),
            (&Number(low, Some(high)), None) => {
                let value = number(field, low.1 + high.1)?;
                set(inode, low, value & u64::MAX >> (64 - 8 * low.1))?;
                match value >> (8 * low.1) {
                    // A small inode has no room for that half of its version.
                    0 if set(inode, high, 0).is_err() => Ok(()),
                    more => set(inode, high, more),
                }
            }
            (&Time(at, _), Some(false)) => set(inode, (at, 4), number(field, 4)?),
            (&Time(_, Some(more)), Some(true)) => set(inode, (more, 4), number(field, 4)?),
            (&Time(at, more), None) => {
                let seconds = time(field, text)?;
                let more = more.filter(|more| more + 4 <= 128 + extra(inode).unwrap_or(0));
                let fits = match more {
                    // Two bits of the other word carry a time past 2038.
                    Some(_) => (-(1 << 31)..(1 << 31) + (3 << 32)).contains(&seconds),
                    None if at == 20 => (0..1 << 32).contains(&seconds),
                    None => i32::try_from(seconds).is_ok(),
                };
                if !fits {
                    return Err(Error::other(Plain(format!(
                        "Value '{}' does not fit in field {field}.",
                        show(text)
                    ))));
                }
                set(inode, (at, 4), seconds as u32 as u64)?;
                if let Some(more) = more {
                    let epoch = (seconds - i64::from(seconds as u32 as i32)) >> 32;
                    let kept = long(inode, more) as u64 & !3;
                    set(inode, (more, 4), kept | epoch as u64 & 3)?;
                }
                Ok(())
            }
        };
    }
    refuse(format!("invalid field specifier: {shown}"))
}

impl Session {
    /// Carry out a request that changes the image, if it is one.
    pub(super) fn change(
        &mut self,
        ed: &mut Editor,
        name: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        let one = || match rest {
            [path] => Ok(*path),
            _ => Err(usage()),
        };
        match name {
            "set_inode_field" => self.set_inode(ed, rest, out)?,
            "set_super_value" => self.set_super(ed, rest, out)?,
            "write" => {
                let &[from, to] = rest else {
                    return Err(usage());
                };
                self.writable(ed)?;
                self.write(ed, from, to, out)?;
            }
            "mkdir" => {
                let path = one()?;
                self.writable(ed)?;
                let exists = |name: &[u8]| {
                    format!(
                        "ext2fs_mkdir: Ext2 directory already exists while creating directory \"{}\"\nmkdir: Ext2 directory already exists ",
                        show(name)
                    )
                };
                let (dir, name) = self.new_name(ed, "mkdir", path, exists)?;
                ed.change(|ed| ed.make_directory(dir, name))?;
            }
            "symlink" => {
                let &[path, target] = rest else {
                    return Err(usage());
                };
                self.writable(ed)?;
                let exists = |name: &[u8]| {
                    format!(
                        "ext2fs_symlink: Ext2 file already exists while creating symlink \"{}\"\nsymlink: Ext2 file already exists ",
                        show(name)
                    )
                };
                let (dir, name) = self.new_name(ed, "symlink", path, exists)?;
                if target.is_empty() || target.len() >= ed.view().0.size {
                    return refuse("this cannot be the target of a symbolic link");
                }
                ed.change(|ed| {
                    if target.len() < 60 {
                        ed.make_node(dir, name, 0o120777, target, target.len())
                    } else {
                        ed.make_file(dir, name, 0o120777, &mut &*target)
                    }
                })?;
            }
            "mknod" => self.make_device(ed, rest, out)?,
            "link" => {
                let &[from, to] = rest else {
                    return Err(usage());
                };
                self.writable(ed)?;
                self.link(ed, from, to)?;
            }
            "unlink" | "rm" | "rmdir" => {
                let path = one()?;
                self.writable(ed)?;
                self.remove(ed, name, path, out)?;
            }
            "kill_file" => {
                let path = one()?;
                self.writable(ed)?;
                let (d, f) = ed.view();
                let n = d.resolve(f, self.cwd, path)?;
                ed.change(|ed| ed.release(n))?;
                writeln!(out)?;
            }
            "undelete" => {
                let (path, name) = match *rest {
                    [path] => (path, None),
                    [path, name] => (path, Some(name)),
                    _ => return Err(usage()),
                };
                self.writable(ed)?;
                let (d, f) = ed.view();
                let n = d.resolve(f, self.cwd, path)?;
                let inode = ed.inode(n)?;
                if word(&inode, 26) != 0 || long(&inode, 20) == 0 {
                    let text = format!("{}: Inode is not marked as deleted", show(path));
                    return Err(Error::other(Plain(text)));
                }
                let exists = |_: &[u8]| "undelete: Ext2 file already exists ".into();
                let place = name
                    .map(|name| self.new_name(ed, "undelete", name, exists))
                    .transpose()?;
                ed.change(|ed| ed.restore(n, place))?;
            }
            "clri" => {
                let path = one()?;
                self.writable(ed)?;
                let (d, f) = ed.view();
                let n = d.resolve(f, self.cwd, path)?;
                ed.change(|ed| {
                    let mut inode = ed.inode(n)?;
                    inode[..128].fill(0);
                    ed.stage_inode(n, inode)
                })?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The directory of a name that is to be made, and the name. `exists` is what to
    /// say if something has it.
    fn new_name<'a>(
        &self,
        ed: &mut Editor,
        cmd: &str,
        path: &'a [u8],
        exists: impl Fn(&[u8]) -> String,
    ) -> Result<(usize, &'a [u8])> {
        let (d, f) = ed.view();
        let (above, name) = match path.iter().rposition(|&c| c == b'/') {
            Some(0) => (&path[..1], &path[1..]),
            Some(at) => (&path[..at], &path[at + 1..]),
            None => (&b""[..], path),
        };
        let dir = d.resolve(f, self.cwd, above).map_err(|e| {
            let text = e.to_string();
            let why = text.rsplit(": ").next().unwrap_or(&text);
            Error::other(Plain(format!(
                "{}while looking up \"{}\"\n{cmd}: {why}",
                text,
                show(above)
            )))
        })?;
        let taken = name.is_empty()
            || d.find(f, dir, name)
                .map_err(|e| Error::other(format!("{cmd}: {} ", reason(&e).trim_end())))?
                .is_some();
        if taken {
            return Err(Error::other(Plain(exists(name))));
        }
        Ok((dir, name))
    }
    fn write(&self, ed: &mut Editor, from: &[u8], to: &[u8], out: &mut impl Write) -> Result<()> {
        let opened = File::open(OsStr::from_bytes(from)).and_then(|file| {
            let meta = file.metadata()?;
            Ok((file, meta))
        });
        let (mut file, meta) = opened.map_err(|e| {
            let why = reason(&e);
            Error::other(Plain(format!(
                "do_write_internal: {why} while opening \"{}\" to copy\nwrite: {why} ",
                show(from)
            )))
        })?;
        if meta.is_dir() {
            return refuse(format!("{} is a directory", show(from)));
        }
        let exists = |_: &[u8]| "write: Ext2 file already exists ".into();
        let (dir, name) = self.new_name(ed, "write", to, exists)?;
        let mode = 0o100000 | meta.mode() as usize & 0o7777;
        let n = ed
            .change(|ed| ed.make_file(dir, name, mode, &mut file))
            .map_err(|e| match reason(&e) {
                text if text.ends_with(' ') => Error::other(format!("write: {text}")),
                _ => e,
            })?;
        writeln!(out, "Allocated inode: {n}")
    }
    fn make_device(&self, ed: &mut Editor, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
        let (path, mode, numbers) = match *rest {
            [path, b"p"] => (path, 0o010000, None),
            [path, kind @ (b"b" | b"c"), major, minor] => {
                let number = |text: &[u8], limit: u64| {
                    natural(text)
                        .filter(|&n| n <= limit)
                        .ok_or_else(|| Error::other(format!("Bad device number - {}", show(text))))
                };
                let mode = if kind == b"b" { 0o060000 } else { 0o020000 };
                (
                    path,
                    mode,
                    Some((number(major, 0xfff)?, number(minor, 0xf_ffff)?)),
                )
            }
            _ => return Err(usage()),
        };
        self.writable(ed)?;
        let exists = |_: &[u8]| "mknod: Ext2 file already exists ".into();
        let (dir, name) = self.new_name(ed, "mknod", path, exists)?;
        // The first pointer holds a number of 16 bits, or the second one of 32.
        let data = match numbers {
            None => [0; 8],
            Some((major, minor)) if major < 256 && minor < 256 => {
                (major << 8 | minor).to_le_bytes()
            }
            Some((major, minor)) => {
                let number = minor & 255 | major << 8 | (minor & !255) << 12;
                (number << 32).to_le_bytes()
            }
        };
        let n = ed.change(|ed| ed.make_node(dir, name, mode, &data, 0))?;
        writeln!(out, "Allocated inode: {n}")
    }
    fn link(&self, ed: &mut Editor, from: &[u8], to: &[u8]) -> Result<()> {
        let (d, f) = ed.view();
        let n = d.resolve(f, self.cwd, from)?;
        let exists = |_: &[u8]| "make_link: Ext2 file already exists ".into();
        // A directory gets the name that the file has already.
        let (dir, name) = match d.resolve(f, self.cwd, to) {
            Ok(dir) => {
                if !is_directory(&d.load_inode(f, dir)?) {
                    let text = "make_link: Ext2 inode is not a directory ";
                    return Err(Error::other(Plain(text.into())));
                }
                let name = from.rsplit(|&c| c == b'/').next().unwrap_or(from);
                if name.is_empty() || d.find(f, dir, name)?.is_some() {
                    return Err(Error::other(Plain(exists(name))));
                }
                (dir, name)
            }
            Err(_) => self.new_name(ed, "make_link", to, exists)?,
        };
        ed.change(|ed| ed.name(dir, name, n))
    }
    fn remove(&self, ed: &mut Editor, cmd: &str, path: &[u8], out: &mut impl Write) -> Result<()> {
        let (d, f) = ed.view();
        let lost = |e: Error| match e.to_string() {
            text if text.ends_with("File not found by ext2_lookup ") => {
                Error::other("File not found by ext2_lookup while trying to resolve filename")
            }
            _ => e,
        };
        let n = d.resolve(f, self.cwd, path).map_err(lost)?;
        let folder = is_directory(&d.load_inode(f, n)?);
        let (above, name) = match path.iter().rposition(|&c| c == b'/') {
            Some(0) => (&path[..1], &path[1..]),
            Some(at) => (&path[..at], &path[at + 1..]),
            None => (&b""[..], path),
        };
        match cmd {
            "rm" if folder => return refuse("file is a directory"),
            "rmdir" if !folder => return refuse("file is not a directory"),
            "rmdir" => {
                let mut entries = d.entries(f, n, false)?.into_iter();
                if n == 2 || entries.any(|e| e.inode != 0 && e.name != b"." && e.name != b"..") {
                    return refuse("directory not empty");
                }
                if n == self.cwd {
                    return refuse("this is the current directory of the session");
                }
            }
            _ => {}
        }
        let dir = d.resolve(f, self.cwd, above)?;
        if matches!(name, b"" | b"." | b"..") || d.find(f, dir, name)? != Some(n) {
            return refuse("this is not the name of a file");
        }
        let freed = ed.change(|ed| {
            ed.unname(dir, name)?;
            match cmd {
                "rm" => ed.unlink(n),
                "rmdir" => ed.remove_directory(dir, n).map(|()| true),
                _ => Ok(false),
            }
        })?;
        if freed {
            writeln!(out)?;
        }
        Ok(())
    }
    pub(super) fn set_inode(
        &self,
        ed: &mut Editor,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        if rest == [b"-l"] {
            writeln!(out, "Inode fields supported by the set_inode command:")?;
            for (name, how) in FIELDS {
                let (halves, kind) = match how {
                    Number(_, more) => (more.is_some(), "unsigned integer"),
                    Time(_, more) => (more.is_some(), "date/time"),
                };
                let name = format!("{name}{}", if halves { "[_hi|_lo]" } else { "" });
                writeln!(out, "\t{name:<25}\t{kind}")?;
                if *name == *"translator" {
                    writeln!(out, "\t{:<25}\tunsigned integer", "block[12]")?;
                }
            }
            return Ok(());
        }
        let &[path, field, text] = rest else {
            return Err(usage());
        };
        self.writable(ed)?;
        let (d, f) = ed.view();
        let n = d.resolve(f, self.cwd, path)?;
        ed.change(|ed| {
            let mut inode = ed.inode(n)?;
            set_field(&mut inode, field, text)?;
            ed.stage_inode(n, inode)
        })
    }
    fn set_super(&self, ed: &mut Editor, rest: &[&[u8]], out: &mut impl Write) -> Result<()> {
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
        self.writable(ed)?;
        ed.change(|ed| set_super_field(ed.superblock(), field, text))
    }
}
fn set_super_field(sb: &mut [u8], field: &[u8], text: &[u8]) -> Result<()> {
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
            store(&mut sb[range], text)
        }
        b"mnt_count" => put(sb, 52, field_value("mnt_count", text, u64::from(u16::MAX))?),
        b"max_mnt_count" => {
            let value = match text.strip_prefix(b"-").and_then(natural) {
                Some(n @ 0..=0x8000) => (n as usize).wrapping_neg() & 0xffff,
                _ => field_value("max_mnt_count", text, i16::MAX as u64)?,
            };
            put(sb, 54, value)
        }
        _ => return refuse(format!("cannot set the field {}", show(field))),
    }
    Ok(())
}
