//! GNU tar 1.35, Informative Output, Interactive Operation, and Modifying
//! File and Member Names. Keep the listing separate from archive data.
use super::*;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::fs::File;
use std::io::{BufRead, IsTerminal};

#[derive(Default)]
pub struct Display {
    pub quote: reporting::Quoting,
    pub blocks: bool,
    pub transformed: bool,
    pub utc: bool,
    pub full_time: bool,
    pub detailed: bool,
    pub interactive: bool,
    pub stdin_used: bool,
    pub index: Option<Vec<u8>>,
    file: Option<File>,
    tty: RefCell<Option<io::BufReader<File>>>,
    /// Lines for standard output that wait for more.
    lines: RefCell<Vec<u8>>,
    zone: OnceCell<bu_time::Zone>,
    time_width: Cell<usize>,
    /// The columns from the owner to the size, which a long owner or size widens for good.
    owner_width: Cell<usize>,
    terminal: OnceCell<bool>,
    /// The prefixes already reported as removed, from names and from link targets.
    removed: RefCell<std::collections::BTreeSet<(bool, Vec<u8>)>>,
}

impl Display {
    pub(super) fn has_index(&self) -> bool {
        self.file.is_some()
    }
}

pub(crate) fn open_error(name: &[u8], err: io::Error) -> io::Error {
    let mut out = io::stderr().lock();
    let _ = out.write_all(&[b"tar: ", &reporting::tar_name(name)[..]].concat());
    let _ = writeln!(out, ": Cannot open: {}", bu_diag::file_error(&err));
    bad("Error is not recoverable: exiting now")
}

impl Options {
    /// An archive that cannot be opened.
    pub fn unopened(&self, err: io::Error) -> io::Error {
        if self.tar {
            return open_error(&self.archive, err);
        }
        let _ = io::stderr().write_all(b"cpio: Cannot open ");
        report(&[
            &self.archive,
            b": ",
            bu_diag::file_error(&err).as_bytes(),
            b"\n",
        ])
    }

    pub fn verbose(&mut self) {
        self.display.detailed = self.tar && self.verbose;
        self.verbose = true;
    }

    pub fn start_display(&mut self) -> Result<()> {
        if let Some(name) = self.display.index.take() {
            self.display.file = Some(File::create(path(&name)).map_err(|e| open_error(&name, e))?);
        }
        self.progress.start()
    }

    /// Write the lines that wait, if there are enough of them, or ALL.
    pub fn show_lines(&self, all: bool) -> Result<()> {
        const ENOUGH: usize = 1 << 15;
        let mut lines = self.display.lines.borrow_mut();
        if lines.is_empty() || !all && lines.len() < ENOUGH {
            return Ok(());
        }
        let written = Stdout::text(self.tar).write_all(&lines);
        lines.clear();
        written
    }

    pub fn messages(&self) -> Box<dyn Write + '_> {
        if let Some(file) = &self.display.file {
            Box::new(file)
        } else if self.messages_on_stderr() {
            Box::new(io::stderr().lock())
        } else {
            Box::new(Stdout::text(self.tar))
        }
    }

    fn messages_on_stderr(&self) -> bool {
        self.op == b'c' && self.archive == b"-"
            || !self.tar && self.op != b't'
            || self.tar && self.extraction.stdout
    }

    /// The time zone of listings.
    pub(super) fn zone(&self) -> &bu_time::Zone {
        self.display.zone.get_or_init(|| {
            if self.display.utc {
                return bu_time::Zone::utc();
            }
            bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc())
        })
    }

    /// An unquoted name in the message stream.
    pub(super) fn plain<'a>(&self, name: &'a [u8]) -> Cow<'a, [u8]> {
        bu_quote::shown(name, self.on_terminal())
    }
    fn on_terminal(&self) -> bool {
        *self.display.terminal.get_or_init(|| {
            if let Some(file) = &self.display.file {
                file.is_terminal()
            } else if self.messages_on_stderr() {
                io::stderr().is_terminal()
            } else {
                io::stdout().is_terminal()
            }
        })
    }

    pub fn confirm(&self, action: &str, name: &[u8]) -> Result<bool> {
        if !self.display.interactive {
            return Ok(true);
        }
        let mut tty = self.display.tty.borrow_mut();
        if (self.display.stdin_used || self.op != b'c' && self.archive == b"-") && tty.is_none() {
            let file = File::open("/dev/tty").map_err(|e| open_error(b"/dev/tty", e))?;
            *tty = Some(io::BufReader::new(file));
        }
        let mut out = self.messages();
        write!(out, "{action} ")?;
        out.write_all(&reporting::in_marks(&self.plain(name)))?;
        write!(out, "?")?;
        out.flush()?;
        match tty.as_mut() {
            Some(reader) => answer(reader, &mut out),
            None => answer(&mut io::stdin().lock(), &mut out),
        }
    }

    pub fn marker(&self, block: u64, what: &str) -> Result<()> {
        if self.display.blocks {
            writeln!(self.messages(), "block {block}: ** {what} **")?;
        }
        Ok(())
    }

    pub fn block_number(&self, block: u64) -> Result<()> {
        if self.display.blocks {
            write!(self.messages(), "block {block}: ")?;
        }
        Ok(())
    }

    /// The length of the leading slashes of a name, or of the prefix through its
    /// last parent component. Without -P the archive or the file system does not get
    /// this part, and the first removal of each prefix is reported.
    pub fn unrooted(&self, name: &[u8], link: bool) -> Result<usize> {
        let mut cut = 0;
        if self.absolute || extract::is_straight(name) {
            return Ok(cut);
        }
        let mut offset = 0;
        for part in name.split_inclusive(|&b| b == b'/') {
            if matches!(part, b".." | b"../") || (offset == cut && part == b"/") {
                cut = offset + part.len();
            }
            offset += part.len();
        }
        let prefix = &name[..cut];
        if cut != 0
            && self
                .display
                .removed
                .borrow_mut()
                .insert((link, prefix.to_vec()))
        {
            let what = if link {
                "hard link targets"
            } else {
                "member names"
            };
            let mut err = io::stderr().lock();
            err.write_all(if self.tar { b"tar" } else { b"cpio" })?;
            err.write_all(b": Removing leading `")?;
            err.write_all(&reporting::named(prefix))?;
            writeln!(err, "' from {what}")?;
        }
        Ok(cut)
    }

    // A preview is only a listing. Drop the prefix through the last parent
    // component before stripping, even if that leaves a blank listing line.
    // Extraction separately validates each destination with extract::clean.
    pub fn preview_name(&self, name: &mut Vec<u8>, kind: usize) -> Result<()> {
        *name = self.rewrite(std::mem::take(name), kind)?;
        let mut cut = self.unrooted(name, kind != 0)?;
        for _ in 0..self.strip {
            let Some(slash) = name[cut..].iter().position(|&b| b == b'/') else {
                name.clear();
                return Ok(());
            };
            cut += slash + 1;
        }
        name.drain(..cut);
        Ok(())
    }

    pub fn preview(&self, e: &mut Entry) -> Result<()> {
        if self.display.transformed {
            self.preview_name(&mut e.name, 0)?;
            if e.hard {
                self.preview_name(&mut e.link, 2)?;
            } else if e.kind() == SYM {
                e.link = self.rewrite(std::mem::take(&mut e.link), 1)?;
            }
        } else if self.tar {
            self.unrooted(&self.rewrite(e.name.clone(), 0)?, false)?;
            if e.hard {
                let link = self.rewrite(e.link.clone(), 2)?;
                e.link = link[self.unrooted(&link, true)?..].to_vec();
            }
        }
        listing(self, e, e.header_block, &e.name)
    }
}

// Keep only the first byte, even on an unbounded input line.
fn answer(input: &mut impl BufRead, out: &mut impl Write) -> Result<bool> {
    // A totals signal can interrupt a blocking terminal or pipe read.
    let first = loop {
        match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => break result?.first().copied(),
        }
    };
    if first.is_none() {
        writeln!(out)?;
    } else {
        input.skip_until(b'\n')?;
    }
    Ok(matches!(first, Some(b'y' | b'Y')))
}

#[test]
fn interrupted_reply() {
    struct Reply(bool);
    impl Read for Reply {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            if !std::mem::replace(&mut self.0, true) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            b"yes\nno\n".as_slice().read(buf)
        }
    }
    let mut input = io::BufReader::new(Reply(false));
    assert!(answer(&mut input, &mut io::sink()).unwrap());
    assert!(!answer(&mut input, &mut io::sink()).unwrap());
}

fn mode(e: &Entry, hard: bool) -> Vec<u8> {
    let mut s = b"----------".to_vec();
    s[0] = match e.kind() {
        _ if hard => b'h',
        DIR => b'd',
        SYM => b'l',
        BLOCK => b'b',
        CHAR => b'c',
        FIFO => b'p',
        SOCKET => b's',
        _ => match e.letter {
            None => b'-',
            Some(b'M') => b'M',
            Some(b'7') => b'C',
            Some(_) => b'?',
        },
    };
    s[1..].copy_from_slice(&permissions(e.mode));
    s
}
/// The nine letters of a mode, as ls(1) shows them.
pub(crate) fn permissions(mode: u32) -> [u8; 9] {
    let mut s = [b'-'; 9];
    for (i, letter) in s.iter_mut().enumerate() {
        if mode & (256 >> i) != 0 {
            *letter = b"rwx"[i % 3]
        }
    }
    for (bit, i, c) in [(0o4000, 2, b's'), (0o2000, 5, b's'), (0o1000, 8, b't')] {
        if mode & bit != 0 {
            s[i] = if s[i] == b'-' {
                c.to_ascii_uppercase()
            } else {
                c
            }
        }
    }
    s
}
/// Whether a cpio listing shows this time of day rather than the year:
/// measured, for times within half an average Gregorian year before now,
/// and not for times after now.
fn recent(mtime: i64) -> bool {
    const HALF_YEAR: i64 = 31_556_952 / 2;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    mtime <= now && mtime > now.saturating_sub(HALF_YEAR)
}

pub fn listing(o: &Options, e: &Entry, block: u64, name: &[u8]) -> Result<()> {
    describe(o, e, block, name, false)
}
pub(super) fn describe(
    o: &Options,
    e: &Entry,
    block: u64,
    name: &[u8],
    volume: bool,
) -> Result<()> {
    o.block_number(block)?;
    // As the reference does, cpio holds its list back until there is more of it. tar does not.
    let held = !o.tar && o.op == b't' && !o.display.blocks && !o.on_terminal();
    let mut lines = o.display.lines.borrow_mut();
    let mut own = Vec::new();
    let out = if held { &mut *lines } else { &mut own };
    // A listing of cpio shows no hard links.
    let hard = e.hard && o.tar;
    let detail = if o.op == b't' {
        o.verbose
    } else {
        o.display.detailed
    };
    if detail {
        let mut user = e.user.clone();
        let mut group = e.group.clone();
        if !o.tar {
            user = o.metadata.known.user(e.uid);
            group = o.metadata.known.group(e.gid)
        }
        if o.numeric || user.is_empty() {
            user = e.uid.to_string().into_bytes()
        }
        if o.numeric || group.is_empty() {
            group = e.gid.to_string().into_bytes()
        }
        let mtime = e.own_time.unwrap_or(e.mtime);
        let format = |t| {
            o.zone().format(
                t,
                if o.display.full_time {
                    "%Y-%m-%d %H:%M:%S"
                } else if o.tar {
                    "%Y-%m-%d %H:%M"
                } else if recent(mtime.0) {
                    "%b %e %H:%M"
                } else {
                    "%b %e  %Y"
                },
            )
        };
        // A time that is no date is shown as its number.
        let mut time = bu_time::Timestamp::new(mtime.0, 0)
            .and_then(format)
            .unwrap_or_else(|_| mtime.0.to_string());
        if o.display.full_time && mtime.1 != 0 {
            // GNU tar 1.35, fraction capture: omit insignificant zeros.
            time.push_str(format!(".{:09}", mtime.1).trim_end_matches('0'));
        }
        if volume {
            out.write_all(&[b"V", &mode(e, hard)[1..]].concat())?;
        } else {
            out.write_all(&mode(e, hard))?;
        }
        if o.xattrs.enabled || o.labels.acls || o.labels.selinux {
            let xattr = if e.xattrs.is_empty() { b' ' } else { b'*' };
            out.write_all(&[e.labels.mark().unwrap_or(xattr)])?;
        }
        let (user, group) = (o.plain(&user), o.plain(&group));
        if o.tar {
            out.write_all(&[b" ", &user[..], b"/", &group[..]].concat())?;
            let size = if matches!(e.kind(), CHAR | BLOCK) {
                let (major, minor) = cpio::parts(e.rdev);
                format!("{major},{minor}")
            } else {
                e.size.to_string()
            };
            // The list golden places the units digit in column 30.
            let owner = user.len() + group.len() + 2;
            let whole = (owner + size.len())
                .max(o.display.owner_width.get())
                .max(19);
            o.display.owner_width.set(whole);
            let width = whole - owner;
            // GNU 1.35 interleave keeps the width of earlier fractional times.
            let time_width = o.display.time_width.get().max(time.len());
            o.display.time_width.set(time_width);
            write!(out, " {size:>width$} {time:time_width$} ")?
        } else {
            write!(out, " {:3} ", e.nlink)?;
            out.write_all(&user)?;
            write!(
                out,
                "{:width$}",
                "",
                width = 9usize.saturating_sub(user.len())
            )?;
            out.write_all(&group)?;
            // A cpio record's size field holds a symbolic link's target,
            // which the reader moves into the entry's link.
            let size = match e.kind() {
                SYM if e.tar_format.is_empty() => e.link.len().to_string(),
                CHAR | BLOCK => {
                    let (major, minor) = cpio::parts(e.rdev);
                    format!("{major},{minor:4}")
                }
                _ => e.size.to_string(),
            };
            write!(
                out,
                " {:>width$} {time} ",
                size,
                width = 16usize.saturating_sub(group.len())
            )?
        }
    }
    out.write_all(&o.quoted(name))?;
    if detail && volume {
        out.write_all(b"--Volume Header--")?;
    }
    if o.tar && e.kind() == DIR && !name.ends_with(b"/") {
        out.write_all(b"/")?;
    }
    if detail && (e.kind() == SYM || hard) {
        out.write_all(if hard { b" link to " } else { b" -> " })?;
        out.write_all(&o.quoted(&e.link))?
    }
    match e.letter {
        Some(b'M') if detail => write!(out, "--Continued at byte {}--", e.offset)?,
        None | Some(b'M' | b'7') => {}
        Some(letter) if detail => {
            let letter = reporting::in_marks(&reporting::tar_name(&[letter]));
            out.write_all(&[b" unknown file type ", &letter[..]].concat())?
        }
        Some(_) => {}
    }
    // With -0, the names of cpio alone end as those that it reads.
    let bare = !o.tar && o.null && !detail;
    out.write_all(if bare { b"\0" } else { b"\n" })?;
    if o.op == b't' && o.display.detailed {
        for (mark, text) in [("s", e.labels.context.clone()), ("a", e.labels.line())] {
            if let Some(text) = text {
                write!(out, "  {mark}: ")?;
                out.write_all(&o.plain(&text))?;
                out.write_all(b"\n")?;
            }
        }
        for attr in &e.xattrs {
            write!(out, "  x: {} ", attr.value.len())?;
            out.write_all(&o.plain(&attr.name))?;
            out.write_all(b"\n")?;
        }
    }
    if held {
        drop(lines);
        return o.show_lines(false);
    }
    o.messages().write_all(&own)
}
