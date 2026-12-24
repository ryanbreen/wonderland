//! unzip(1), short listing, binary output, and directory extraction.
//! Geometry and compression live in separate modules so even an unselected
//! entry participates in the physical overlap check.
mod crypt;
mod decode;
mod directory;
pub mod tools;

use super::{bad, bytes, extract, path, reason, DIR, FILE, PATH_LIMIT, SYM, TYPE};
use bu_time::{Timestamp, Zone};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal, Read, Result, Seek, Write},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
};

struct Member {
    creator: u16,
    needed: u16,
    attr: u16,
    external: u32,
    extra: Vec<u8>,
    local_extra: (u64, u16),
    name: Vec<u8>,
    comment: Vec<u8>,
    flags: u16,
    method: u16,
    // Local record start during indexing, then first byte of compressed data.
    offset: u64,
    compressed: u64,
    size: u64,
    crc: u32,
    kind: u32,
    mode: u32,
    modified: Option<i64>,
    dos: u32,
}

impl Member {
    fn timestamp(&self, zone: &Zone) -> Option<Timestamp> {
        if let Some(s) = self.modified {
            return Timestamp::new(s, 0).ok();
        }
        // APPNOTE §4.4.6, MS-DOS local date and time, in two-second units.
        let d = self.dos;
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            1980 + (d >> 25),
            (d >> 21) & 15,
            (d >> 16) & 31,
            (d >> 11) & 31,
            (d >> 5) & 63,
            (d & 31) * 2
        );
        zone.parse(&date, Timestamp::new(0, 0).ok()?).ok()
    }

    /// The permissions to give the file, and whether the umask limits them.
    fn permissions(&self) -> (u32, bool) {
        // APPNOTE §4.4.2 and §4.4.15. These hosts have Unix permissions in the
        // high half of the attributes. An MS-DOS host has them if the owner's bits
        // agree with its own attributes. Captures of each host fix the list.
        let high = self.external >> 16;
        let writable = self.external & 1 == 0;
        let directory = self.kind == DIR;
        let owner = 0o400 | u32::from(writable) << 7 | u32::from(directory) << 6;
        match self.creator >> 8 {
            2 | 3 | 5 | 12 | 13 | 16 | 17 | 18 | 30 => return (high, false),
            0 if high & 0o700 == owner => return (high, false),
            _ => (),
        }
        let all = if directory { 0o777 } else { 0o666 };
        (if writable { all } else { all & 0o555 }, true)
    }

    fn destination(&self, junk: bool) -> Result<Vec<u8>> {
        // APPNOTE §4.4.17 uses forward slashes. Refuse rooted names even
        // with -j, and check parents before dropping directory components.
        if self.name.starts_with(b"/")
            || self.name.starts_with(b"\\")
            || self.name.get(1) == Some(&b':') && self.name[0].is_ascii_alphabetic()
        {
            return Err(bad("absolute ZIP member name"));
        }
        let mut name = extract::clean(&self.name, 0, false)?;
        if junk {
            if self.kind == DIR {
                return Ok(Vec::new());
            }
            if let Some(i) = name.iter().rposition(|&b| b == b'/') {
                name.drain(..=i);
            }
        }
        if name.is_empty() && self.kind != DIR {
            return Err(bad("empty ZIP member name"));
        }
        Ok(name)
    }
}

struct Work {
    limit: u64,
    steps: u64,
}
impl Work {
    fn left(&self) -> u64 {
        self.limit.saturating_sub(self.steps)
    }
    fn charge(&mut self, n: u64) -> Result<()> {
        self.steps = self.steps.saturating_add(n);
        if self.steps > self.limit {
            return Err(bad("ZIP decoder step limit exceeded"));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Options {
    archive: Vec<u8>,
    dir: Vec<u8>,
    patterns: Vec<Vec<u8>>,
    list: bool,
    pipe: bool,
    quiet: usize,
    junk: bool,
    replace: bool,
    password: Option<Vec<u8>>,
}

const HELP: &str = "Usage: unzip [-l | -p] [-joq] [-P PASSWORD] [-d DIR] ARCHIVE [PATTERN ...]
Extract ZIP members selected by name. Quote shell patterns.
  -l  list lengths, dates, and names
  -p  write member bytes to standard output
  -d  extract under DIR
  -j  discard directory components
  -o  replace existing files after verification
  -P  password of encrypted members; without it, a terminal is asked
  -q  omit progress messages";

impl Options {
    fn parse(version: &str, argv: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut opts = Self::default();
        let mut args = argv.skip(1).map(|s| s.into_vec());
        let mut options = true;
        while let Some(arg) = args.next() {
            if options && arg == b"--" {
                options = false;
                continue;
            }
            if options && (arg == b"--help" || arg == b"-h") {
                bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
                return Ok(None);
            }
            if options && arg == b"--version" {
                bu_diag::print_version("unzip", version)?;
                return Ok(None);
            }
            if options && arg.starts_with(b"-") && arg.len() > 1 {
                // Treating -x as a pattern would select the files meant for exclusion.
                if !opts.archive.is_empty() && !arg.starts_with(b"-d") {
                    return Err(bad("unknown option (see --help)"));
                }
                for (i, b) in arg.iter().enumerate().skip(1) {
                    match b {
                        b'l' => opts.list = true,
                        b'p' => opts.pipe = true,
                        b'q' => opts.quiet += 1,
                        b'j' => opts.junk = true,
                        b'o' => opts.replace = true,
                        b'P' => {
                            let value = match &arg[i + 1..] {
                                [] => args.next(),
                                rest => Some(rest.to_vec()),
                            };
                            let value = value.ok_or_else(|| bad("-P requires a password"))?;
                            opts.password = Some(value);
                            break;
                        }
                        b'd' => {
                            opts.dir = if i + 1 < arg.len() {
                                arg[i + 1..].to_vec()
                            } else {
                                args.next().unwrap_or_default()
                            };
                            if opts.dir.is_empty() {
                                return Err(bad("-d requires a directory"));
                            }
                            break;
                        }
                        _ => return Err(bad("unknown option (see --help)")),
                    }
                }
            } else if opts.archive.is_empty() {
                opts.archive = arg;
            } else {
                opts.patterns.push(arg);
            }
        }
        if opts.archive.is_empty() || opts.list && opts.pipe {
            return Err(bad("expected an archive and at most one of -l and -p"));
        }
        Ok(Some(opts))
    }

    /// Ask for the password that a member needs, if there is a terminal.
    fn unlock(&mut self, r: &mut (impl Read + Seek), entries: &[Member]) -> Result<()> {
        let locked = entries.iter().find(|e| e.flags & crypt::ENCRYPTED != 0);
        let Some(e) = locked.filter(|_| self.password.is_none()) else {
            return Ok(());
        };
        let name = shown(&e.name, true);
        let mut prompt = [b"[", &self.archive[..], b"] ", &name, b" password: "].concat();
        for _ in 0..3 {
            let Ok(password) = crypt::ask(&prompt) else {
                break;
            };
            r.seek(io::SeekFrom::Start(e.offset))?;
            let good = crypt::Opened::new(&mut *r, e, Some(&password)).is_ok();
            self.password = Some(password);
            if good {
                break;
            }
            prompt = b"password incorrect--reenter: ".to_vec();
        }
        Ok(())
    }

    fn run(mut self, work: &mut Work) -> Result<()> {
        if self.archive == b"-" {
            // stdin is not seekable. Bound the spool separately from the
            // streaming file path, including for the seeded btest inputs.
            const SPOOL: u64 = 8 << 20;
            let mut data = Vec::new();
            io::stdin().lock().take(SPOOL + 1).read_to_end(&mut data)?;
            work.charge(data.len() as u64)?;
            if data.len() as u64 > SPOOL {
                return Err(bad("ZIP stdin exceeds limit"));
            }
            return self.process(&mut io::Cursor::new(data), work);
        }
        let mut file = match File::open(path(&self.archive)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && !self.archive.ends_with(b".zip") => {
                self.archive.extend_from_slice(b".zip");
                File::open(path(&self.archive))?
            }
            result => result?,
        };
        self.process(&mut file, work)
    }

    fn process(&mut self, r: &mut (impl Read + Seek), work: &mut Work) -> Result<()> {
        let mut directory = directory::Directory::read(r, work)?;
        if !self.patterns.is_empty() {
            directory.entries.retain(|e| {
                self.patterns
                    .iter()
                    .any(|p| bu_walk::matches_bytes(p, &e.name, false))
            });
            if directory.entries.is_empty() {
                return Err(bad("no matching ZIP member"));
            }
        }
        let mut out = io::stdout().lock();
        if self.pipe {
            self.unlock(r, &directory.entries)?;
            let password = self.password.as_deref();
            for entry in directory.entries {
                entry.decode(r, &mut out, work, password)?;
            }
            return out.flush();
        }
        let terminal = out.is_terminal();
        if self.quiet == 0 {
            out.write_all(b"Archive:  ")?;
            line(&mut out, &self.archive)?;
            if !directory.comment.is_empty() {
                line(&mut out, &remark(&directory.comment, terminal))?;
            }
        }
        let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        if self.list {
            self.listing(&mut out, &directory.entries, &zone, terminal)?;
        } else {
            out.flush()?;
            self.unlock(r, &directory.entries)?;
            self.extract(&mut out, directory.entries, r, &zone, work)?;
        }
        out.flush()
    }

    fn listing(
        &self,
        out: &mut impl Write,
        entries: &[Member],
        zone: &Zone,
        terminal: bool,
    ) -> Result<()> {
        // Columns and quiet levels from the Linux list and quiet captures.
        if self.quiet < 2 {
            writeln!(
                out,
                "  Length      Date    Time    Name\n---------  ---------- -----   ----"
            )?;
        }
        let mut total = 0;
        for e in entries {
            let date = e
                .timestamp(zone)
                .and_then(|t| zone.format(t, "%Y-%m-%d %H:%M").ok())
                .unwrap_or_else(|| "1980-00-00 00:00".into());
            write!(out, "{:9}  {date}   ", e.size)?;
            line(out, &shown(&e.name, terminal))?;
            if self.quiet == 0 && !e.comment.is_empty() {
                line(out, &remark(&e.comment, terminal))?;
            }
            total += e.size;
        }
        if self.quiet < 2 {
            let n = entries.len();
            let suffix = if n == 1 { "" } else { "s" };
            writeln!(out,"---------                     -------\n{total:9}                     {n} file{suffix}")?;
        }
        Ok(())
    }

    fn extract(
        &self,
        out: &mut impl Write,
        entries: Vec<Member>,
        r: &mut (impl Read + Seek),
        zone: &Zone,
        work: &mut Work,
    ) -> Result<()> {
        let mut links = BTreeSet::new();
        let mut selected = Vec::new();
        for e in entries {
            let name = e.destination(self.junk)?;
            if e.kind == SYM {
                links.insert(name.clone());
            }
            selected.push((name, e));
        }
        for (name, _) in &selected {
            if name
                .iter()
                .enumerate()
                .any(|(i, &b)| b == b'/' && links.contains(&name[..i]))
            {
                return Err(bad("symbolic link in ZIP member path"));
            }
        }
        let password = self.password.as_deref();
        let mut dest = extract::zip::Destination::new(&self.dir, self.replace)?;
        // Defer symbolic links until the second pass. Chmod directories only
        // after their last child, so a read-only directory can have files.
        let loud = self.quiet == 0;
        for symlinks in [false, true] {
            if symlinks && loud && !links.is_empty() {
                writeln!(out, "finishing deferred symbolic links:")?;
            }
            for (name, e) in &selected {
                if e.kind == SYM {
                    if !symlinks && !loud {
                        continue;
                    }
                    let mut target = Vec::new();
                    e.decode(r, &mut target, work, password)?;
                    if symlinks {
                        let time = e.timestamp(zone).map(Timestamp::seconds);
                        dest.add(name, SYM, (0, false), time, |w| w.write_all(&target))?;
                    }
                    if loud {
                        self.report(out, name, e, Some((&target, symlinks)))?;
                    }
                    continue;
                }
                if symlinks {
                    continue;
                }
                if name.is_empty() {
                    e.decode(r, io::sink(), work, password)?;
                    continue;
                }
                let time = e.timestamp(zone).map(Timestamp::seconds);
                let new = dest.add(name, e.kind, e.permissions(), time, |w| {
                    e.decode(r, w, work, password)
                })?;
                if loud && new {
                    self.report(out, name, e, None)?;
                }
            }
        }
        dest.finish()
    }

    /// Name one member. A symbolic link has its target, and whether it is made now.
    fn report(
        &self,
        out: &mut impl Write,
        name: &[u8],
        e: &Member,
        link: Option<(&[u8], bool)>,
    ) -> Result<()> {
        let action = match (e.kind, e.method) {
            (DIR, _) => "creating",
            (SYM, _) => "linking",
            (_, 0) => "extracting",
            (_, 8) => "inflating",
            (_, 12) => "bunzip2",
            _ => "unpacking",
        };
        match link {
            Some((_, true)) => write!(out, "  ")?,
            _ => write!(out, " {action:>10}: ")?,
        }
        let terminal = io::stdout().is_terminal();
        let name = shown(name, terminal);
        let mut len = name.len();
        if !self.dir.is_empty() {
            out.write_all(&self.dir)?;
            len += self.dir.len();
            if !self.dir.ends_with(b"/") {
                out.write_all(b"/")?;
                len += 1;
            }
        }
        out.write_all(&name)?;
        if e.kind == DIR {
            out.write_all(b"/")?;
        } else {
            // At least 22 columns, and then two spaces, whatever follows.
            write!(out, "{:width$}", "", width = 22usize.saturating_sub(len))?;
            match link {
                Some((_, true)) => out.write_all(b" -> ")?,
                Some((_, false)) => out.write_all(b"  -> ")?,
                None => out.write_all(b"  ")?,
            }
        }
        if let Some((target, made)) = link {
            out.write_all(&shown(target, terminal))?;
            out.write_all(if made { b"" } else { b" " })?;
        }
        writeln!(out)
    }
}

/// A member name as the reference lists it, with ASCII controls as ^X. A
/// terminal also gets an escape for DEL and for U+0080 to U+009F.
fn shown(name: &[u8], terminal: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    for &b in name {
        if b < b' ' {
            out.extend([b'^', b ^ 0x40]);
        } else {
            out.push(b);
        }
    }
    bu_quote::shown(&out, terminal).into_owned()
}

/// A comment can have several lines. The reference drops its carriage
/// returns and writes only ESC as ^[. A terminal gets no other control.
fn remark(text: &[u8], terminal: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for part in text.split_inclusive(|b| b"\r\n\t\x1b".contains(b)) {
        let (last, rest) = part.split_last().expect("a split part has a byte");
        let (body, end): (_, &[u8]) = match last {
            b'\r' => (rest, b""),
            b'\n' => (rest, b"\n"),
            b'\t' => (rest, b"\t"),
            b'\x1b' => (rest, b"^["),
            _ => (part, b""),
        };
        out.extend_from_slice(&bu_quote::shown(body, terminal));
        out.extend_from_slice(end);
    }
    out
}

#[test]
fn comments_keep_their_lines_and_lose_controls() {
    let text = b"one\r\ntwo\tx\x1b[2K\x7f\x9b\xc2\x9b\x01";
    assert_eq!(remark(text, false), b"one\ntwo\tx^[[2K\x7f\x9b\xc2\x9b\x01");
    assert_eq!(
        remark(text, true),
        b"one\ntwo\tx^[[2K\\177\x9b\\302\\233\\001"
    );
    assert_eq!(shown(b"a\nb\x7f", false), b"a^Jb\x7f");
    assert_eq!(shown(b"a\nb\x7f", true), b"a^Jb\\177");
}

fn line(out: &mut impl Write, data: &[u8]) -> Result<()> {
    out.write_all(data)?;
    writeln!(out)
}

/// unzip; `version` is the command's own.
pub fn run_with_args(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let limit = std::env::var("BTEST_STEP_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok());
    let mut work = Work {
        limit: limit.unwrap_or(u64::MAX),
        steps: 0,
    };
    let result =
        Options::parse(version, argv).and_then(|opts| opts.map_or(Ok(()), |o| o.run(&mut work)));
    let status = match result {
        Ok(()) => ExitCode::SUCCESS,
        // Say nothing when the reader, such as head(1), has enough.
        Err(err) => match reason(&err).filter(|_| err.kind() != io::ErrorKind::BrokenPipe) {
            Some(text) => bu_diag::Diagnostics("unzip").error(text, bu_diag::TROUBLE),
            None => bu_diag::TROUBLE.into(),
        },
    };
    if limit.is_some() {
        eprintln!("BTEST_STEPS={}", work.steps);
    }
    status
}
