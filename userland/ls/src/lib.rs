//! The three entry points differ only in their initial format and quoting.
#![forbid(unsafe_code)]
mod options;
mod render;
use bu_collate::Collation;
use bu_diag::Diagnostics;
use bu_nls::Numbers;
use bu_time::{TimeStyle, Times, Timestamp, Zone};
use bu_walk::Follow;
use options::*;
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs::{self, FileType, Metadata},
    io::{self, Write},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::SystemTime,
};

struct Entry {
    path: PathBuf,
    name: OsString,
    /// None when the file cannot be looked at. Its row then holds ?.
    meta: Option<Metadata>,
    /// The mode, or the kind alone as its directory gives it.
    mode: u32,
    grouped_dir: bool,
    link: Option<Box<Link>>,
    /// Whether an access control list adds to what the mode says.
    acl: bool,
}

struct Link {
    target: Option<PathBuf>,
    meta: Option<Metadata>,
}

const KIND: u32 = 0o170000;
const DIRECTORY: u32 = 0o040000;
const REGULAR: u32 = 0o100000;
const SYMLINK: u32 = 0o120000;

/// The kind bits of a mode, for a file that only its directory describes.
fn mode_of(kind: FileType) -> u32 {
    let kinds = [
        (kind.is_dir(), DIRECTORY),
        (kind.is_symlink(), SYMLINK),
        (kind.is_file(), REGULAR),
        (kind.is_fifo(), 0o010000),
        (kind.is_socket(), 0o140000),
        (kind.is_char_device(), 0o020000),
        (kind.is_block_device(), 0o060000),
    ];
    kinds.into_iter().find(|k| k.0).map_or(0, |k| k.1)
}

fn groups_as_directory(path: &Path, mode: u32) -> bool {
    mode & KIND == DIRECTORY || (mode & KIND == SYMLINK && path.is_dir())
}

#[test]
fn group_directory_link_without_following_it_for_recursion() {
    let link = env::temp_dir().join(format!("ls-dir-link-{}", std::process::id()));
    std::os::unix::fs::symlink(".", &link).unwrap();
    let meta = fs::symlink_metadata(&link).unwrap();
    let grouped = groups_as_directory(&link, meta.mode());
    fs::remove_file(link).unwrap();
    assert!(grouped);
    assert!(!meta.is_dir());
}

impl Listing<'_> {
    /// Whether the listing shows or sorts by something that only a look at a
    /// file of this kind tells.
    fn needs_look(&self, mode: u32) -> bool {
        let o = self.o;
        let (link, file, dir) = match mode & KIND {
            SYMLINK => (true, false, false),
            REGULAR => (false, true, false),
            DIRECTORY => (false, false, true),
            _ => (false, false, false),
        };
        let followed = o.follow == Some(Follow::Logical);
        o.format == Format::Long
            || o.show_blocks
            || o.inode
            || o.context
            || matches!(o.sort, Order::Time | Order::Size)
            || o.color && (link || file || dir)
            || o.mark == Indicator::Classify && file
            || link && (o.group_dirs || followed && (o.recurse || o.mark != Indicator::None))
    }
    /// `kind` is what the directory says about one of its names. An operand
    /// that cannot be looked at is an error. A name in a directory is listed.
    fn read_entry(
        &mut self,
        path: PathBuf,
        name: OsString,
        kind: Option<FileType>,
    ) -> io::Result<Entry> {
        let o = self.o;
        let operand = kind.is_none();
        let followed =
            o.follow == Some(Follow::Logical) || operand && o.follow == Some(Follow::Arguments);
        let meta = if followed {
            fs::metadata(&path)
        } else {
            fs::symlink_metadata(&path).map(|m| {
                if operand
                    && m.is_symlink()
                    && (o.follow == Some(Follow::Physical)
                        || (!o.directory
                            && o.format != Format::Long
                            && o.mark != Indicator::Classify))
                {
                    fs::metadata(&path)
                        .ok()
                        .filter(Metadata::is_dir)
                        .unwrap_or(m)
                } else {
                    m
                }
            })
        };
        let (meta, mode) = match (meta, kind) {
            (Ok(m), _) => {
                let mode = m.mode();
                (Some(m), mode)
            }
            (Err(e), None) => return Err(e),
            (Err(e), Some(kind)) => {
                let mode = mode_of(kind);
                if self.needs_look(mode) {
                    // A name in the directory . is shown without it.
                    let shown = if path.parent() == Some(Path::new(".")) {
                        Path::new(&name)
                    } else {
                        &path
                    };
                    self.fail("access", shown, &e, 1);
                }
                (None, mode)
            }
        };
        // The directory iterator owns a link in /proc/self/fd. Resolve its
        // display data while it is open and diagnose readlink in scan order,
        // before sorting. Plain -l needs the link text alone.
        let long = o.format == Format::Long;
        let need_type = self.check_links || (long && (o.color || o.mark != Indicator::None));
        let link = (mode & KIND == SYMLINK && (long || need_type)).then(|| {
            let target = if long && meta.is_some() {
                fs::read_link(&path)
                    .inspect_err(|e| self.fail("read symbolic link", &path, e, 1))
                    .ok()
            } else {
                None
            };
            let meta = if need_type {
                fs::metadata(&path).ok()
            } else {
                None
            };
            Box::new(Link { target, meta })
        });
        let grouped_dir = o.group_dirs
            && match &link {
                Some(link) if need_type => link.meta.as_ref().is_some_and(Metadata::is_dir),
                _ => groups_as_directory(&path, mode),
            };
        // A link that is shown itself has no list.
        let holds = |default| matches!(bu_sys::acl::get(&path, default, true), Ok(Some(_)));
        let acl = long
            && meta.as_ref().is_some_and(|m| !m.is_symlink())
            && (holds(false) || mode & KIND == DIRECTORY && holds(true));
        Ok(Entry {
            path,
            name,
            meta,
            mode,
            grouped_dir,
            link,
            acl,
        })
    }
}

impl Entry {
    fn timestamp(&self, time: Time) -> Option<Timestamp> {
        let m = self.meta.as_ref()?;
        let (s, n) = match time {
            Time::Modified => (m.mtime(), m.mtime_nsec()),
            Time::Access => (m.atime(), m.atime_nsec()),
            Time::Change => (m.ctime(), m.ctime_nsec()),
            Time::Birth => {
                return m
                    .created()
                    .ok()
                    .and_then(instant)
                    .or_else(|| self.timestamp(Time::Modified))
            }
        };
        Timestamp::new(s, n.try_into().ok()?).ok()
    }
}
fn instant(t: SystemTime) -> Option<Timestamp> {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Timestamp::new(d.as_secs().try_into().ok()?, d.subsec_nanos()).ok()
}

/// The end of a name from its last period, or nothing.
fn extension(name: &OsStr) -> &[u8] {
    let name = name.as_encoded_bytes();
    let at = name.iter().rposition(|&b| b == b'.').unwrap_or(name.len());
    &name[at..]
}

impl Options {
    fn sort_entries(&self, collation: &Collation, entries: &mut [Entry]) {
        if self.sort == Order::None {
            return;
        }
        entries.sort_by(|a, b| {
            let group = b.grouped_dir.cmp(&a.grouped_dir);
            let key = match self.sort {
                Order::Time => {
                    // An unknown time is the epoch, and an unknown size is 0.
                    let time = |e: &Entry| e.timestamp(self.time).or(Timestamp::new(0, 0).ok());
                    time(b).cmp(&time(a))
                }
                Order::Size => {
                    let size = |e: &Entry| e.meta.as_ref().map_or(0, Metadata::len);
                    size(b).cmp(&size(a))
                }
                Order::Version => bu_collate::version(
                    a.name.as_encoded_bytes().iter().copied(),
                    b.name.as_encoded_bytes().iter().copied(),
                ),
                Order::Extension => collation.compare(extension(&a.name), extension(&b.name)),
                Order::Width => render::width(a.name.as_encoded_bytes())
                    .cmp(&render::width(b.name.as_encoded_bytes())),
                _ => std::cmp::Ordering::Equal,
            }
            .then_with(|| {
                // Names that a locale has as equal stay as they came.
                collation.compare(a.name.as_encoded_bytes(), b.name.as_encoded_bytes())
            });
            group.then(if self.reverse { key.reverse() } else { key })
        })
    }
}

struct Listing<'a> {
    o: &'a Options,
    diag: Diagnostics<'a>,
    zone: Zone,
    now: Timestamp,
    style: TimeStyle<'a>,
    times: Times,
    /// The same with abbreviated months of one width, if they have several.
    aligned: Option<Times>,
    numbers: Numbers,
    collation: Collation,
    colors: bu_color::Stream<'a>,
    status: u8,
    position: usize,
    names: Vec<usize>,
    directories: Vec<usize>,
    host: OsString,
    /// Whether the color of a link depends on what it leads to.
    check_links: bool,
    link_target: bool,
    /// Whether a link that leads nowhere has a color of its own.
    orphan_color: bool,
}

impl Listing<'_> {
    fn fail(&mut self, what: &str, path: &Path, error: &io::Error, status: u8) {
        self.status = self.status.max(status);
        self.diag.error(
            format_args!(
                "cannot {what} {}: {}",
                bu_quote::diagnostic(path),
                bu_diag::file_error(error)
            ),
            status,
        );
    }
    fn entries(&mut self, dir: &Path, operand: bool) -> Option<Vec<Entry>> {
        let iter = match fs::read_dir(dir) {
            Ok(i) => i,
            Err(e) => {
                self.fail("open directory", dir, &e, if operand { 2 } else { 1 });
                return None;
            }
        };
        let mut entries = Vec::new();
        let dots = [".", ".."]
            .into_iter()
            .filter(|_| self.o.all)
            .map(|s| Ok((s.into(), None)));
        let names = iter.map(|r| r.map(|d| (d.file_name(), d.file_type().ok())));
        for item in dots.chain(names) {
            let (name, kind) = match item {
                Ok(n) => n,
                Err(e) => {
                    self.fail("read directory", dir, &e, 1);
                    continue;
                }
            };
            if !self.o.visible(&name) {
                continue;
            }
            let path = dir.join(&name);
            let kind = kind.or_else(|| fs::symlink_metadata(dir).ok().map(|m| m.file_type()));
            match self.read_entry(path.clone(), name, kind) {
                Ok(e) => entries.push(e),
                Err(e) => self.fail("access", &path, &e, 1),
            }
        }
        self.o.sort_entries(&self.collation, &mut entries);
        Some(entries)
    }
    fn list(&mut self, paths: Vec<PathBuf>, out: &mut impl Write) -> io::Result<()> {
        let headers = self.o.recurse || paths.len() > 1;
        let (mut files, mut dirs) = (vec![], vec![]);
        for p in paths {
            match self.read_entry(p.clone(), p.as_os_str().to_owned(), None) {
                Ok(e) if !self.o.directory && e.mode & KIND == DIRECTORY => dirs.push(e),
                Ok(e) => files.push(e),
                Err(e) => self.fail("access", &p, &e, 2),
            }
        }
        let mut separate = !files.is_empty();
        self.o.sort_entries(&self.collation, &mut files);
        self.render(&files, false, out)?;
        self.o.sort_entries(&self.collation, &mut dirs);
        // Retire an identity only after its last child. Aliases in other branches
        // remain visible, while -RL cannot descend through an ancestor twice.
        enum Step {
            Visit(Box<Entry>, bool),
            Leave(Option<(u64, u64)>),
        }
        let visit = |operand| move |dir| Step::Visit(Box::new(dir), operand);
        let mut stack: Vec<_> = dirs.into_iter().rev().map(visit(true)).collect();
        let mut active = HashSet::new();
        while let Some(step) = stack.pop() {
            let (dir, operand) = match step {
                Step::Visit(d, operand) => (d, operand),
                Step::Leave(id) => {
                    active.remove(&id);
                    continue;
                }
            };
            let id = dir.meta.as_ref().map(|m| (m.dev(), m.ino()));
            if id.is_some() && !active.insert(id) {
                self.status = 2;
                self.diag.error(
                    format_args!(
                        "{}: not listing already-listed directory",
                        bu_quote::diagnostic(&dir.path)
                    ),
                    2,
                );
                continue;
            }
            stack.push(Step::Leave(id));
            let Some(entries) = self.entries(&dir.path, operand) else {
                continue;
            };
            if headers {
                if separate {
                    self.position += 1;
                    out.write_all(self.end())?
                }
                // A recursive heading retains the operand prefix, including "./".
                let name = dir.path.as_os_str().as_encoded_bytes();
                let name = self.o.quote.quote_heading(name);
                if self.o.dired {
                    out.write_all(b"  ")?;
                    self.position += 2;
                    self.directories
                        .extend([self.position, self.position + name.len()]);
                }
                match self.link_start(&dir.path) {
                    None => out.write_all(&name)?,
                    Some(start) => out.write_all(&[&start, &name[..], b"\x1b]8;;\x07"].concat())?,
                }
                out.write_all(b":")?;
                self.position += name.len() + 2;
                out.write_all(self.end())?;
            }
            separate = true;
            self.render(&entries, true, out)?;
            if self.o.recurse {
                stack.extend(
                    entries
                        .into_iter()
                        .rev()
                        .filter(|e| e.mode & KIND == DIRECTORY && e.name != "." && e.name != "..")
                        .map(visit(false)),
                );
            }
        }
        if self.o.dired {
            for (tag, offsets) in [("DIRED", &self.names), ("SUBDIRED", &self.directories)] {
                if !offsets.is_empty() {
                    write!(out, "//{tag}//")?;
                    for n in offsets {
                        write!(out, " {n}")?
                    }
                    writeln!(out)?;
                }
            }
            let style = self.o.quote.name();
            writeln!(out, "//DIRED-OPTIONS// --quoting-style={style}")?;
        }
        Ok(())
    }
    fn end(&self) -> &'static [u8] {
        if self.o.zero {
            b"\0"
        } else {
            b"\n"
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("ls", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args = argv.skip(1).collect::<Vec<_>>();
    let parsed = match bu_opt::getopt_long(SPECS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 2),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(&HELP.replace("NAME", name), 0),
            "version" => return diag.version(version, 0),
            _ => {}
        }
    }
    let mut o = match Options::parse(name, &parsed.options) {
        Ok(o) => o,
        Err(e) if e.hint => return diag.usage(e.message, e.status),
        Err(e) => return diag.error(e.message, e.status),
    };
    let mut paths = parsed
        .operands
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if paths.is_empty() {
        paths.push(".".into())
    }
    let word = match o.style.as_deref().map(time_style).transpose() {
        Ok(word) => word,
        Err(_) if o.format != Format::Long => None,
        Err(e) => return diag.usage(e.message, e.status),
    };
    let Ok(style) = TimeStyle::resolve(None, word.as_deref().map(OsStr::as_encoded_bytes)) else {
        return diag.error(
            format_args!(
                "invalid time style format {}",
                bu_quote::diagnostic(word.unwrap_or_default())
            ),
            2,
        );
    };
    let zone = Zone::load(env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let raw = env::var_os("LS_COLORS").unwrap_or_default();
    let mut spec = String::new();
    for chunk in raw.as_encoded_bytes().utf8_chunks() {
        spec.push_str(chunk.valid());
        for byte in chunk.invalid() {
            use std::fmt::Write;
            let _ = write!(spec, "\\{byte:03o}");
        }
    }
    let colors = bu_color::Colors::parse(&spec);
    // Without LS_COLORS a terminal that says it has no color gets none.
    let set = |key| env::var_os(key).is_some_and(|v| !v.is_empty());
    let plain = !set("LS_COLORS")
        && !set("COLORTERM")
        && env::var_os("TERM").is_none_or(|t| t.is_empty() || t == "dumb");
    o.color &= !plain;
    if o.color && colors.is_err() {
        diag.error("unparsable value for LS_COLORS environment variable", 1);
        o.color = false;
    }
    let colors = colors.unwrap_or_else(|_| bu_color::Colors::parse("").unwrap());
    let orphan_color = colors.get("or").is_some_and(|code| !code.is_empty());
    let Some(now) = instant(SystemTime::now()) else {
        return diag.error("time out of range", 2);
    };
    let times = if o.format == Format::Long {
        Times::current()
    } else {
        bu_nls::times::C.clone()
    };
    let numbers = match o.size.numbers() {
        numbers if numbers.is_plain() => o.blocks.numbers(),
        numbers => numbers,
    };
    let mut listing = Listing {
        o: &o,
        diag,
        zone,
        now,
        style,
        aligned: render::aligned(&times),
        numbers,
        collation: match o.sort {
            Order::None => Collation::default(),
            _ => Collation::current(),
        },
        times,
        colors: colors.stream(o.color),
        status: 0,
        position: 0,
        names: vec![],
        directories: vec![],
        host: if o.hyperlink {
            bu_sys::system_fields()
                .map(|[_, node, ..]| node)
                .unwrap_or_default()
        } else {
            OsString::new()
        },
        check_links: o.color && (colors.link_target() || orphan_color),
        link_target: colors.link_target(),
        orphan_color,
    };
    let result = bu_diag::stdout(|out| listing.list(paths, out));
    if let Err(e) = &result {
        if bu_diag::is_write_error(e) {
            return listing.diag.error(e, bu_diag::TROUBLE);
        }
    }
    listing.diag.finish(result, listing.status)
}
