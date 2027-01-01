//! The three entry points differ only in their initial format and quoting.
#![forbid(unsafe_code)]
mod options;
mod order;
mod render;
use bu_collate::Collation;
use bu_diag::Diagnostics;
use bu_messages::{text, tr, Message};
use bu_nls::Numbers;
use bu_time::{TimeStyle, Times, Timestamp, Zone};
use bu_walk::Follow;
use options::*;
use std::{
    borrow::Cow,
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::ExitCode,
    time::SystemTime,
};

struct Entry<'n> {
    /// As it is shown: an operand, or a name in the directory that is listed.
    name: &'n OsStr,
    /// None when the file cannot be looked at, and then its row holds ?, or
    /// when nothing in the listing needs a look.
    look: Option<Look>,
    /// The mode, or the kind alone as its directory gives it.
    mode: u32,
    grouped_dir: bool,
    link: Option<Box<Link>>,
    /// Whether an access control list adds to what the mode says.
    acl: bool,
    /// Whether it has capabilities, where those have a color.
    capable: bool,
}

/// What a listing shows of a file. The whole of what the system tells takes
/// three times the memory.
struct Look {
    inode: u64,
    links: u64,
    size: u64,
    /// The bytes of its blocks.
    space: u128,
    owner: u32,
    group: u32,
    device: u64,
    time: Option<Timestamp>,
}

impl Look {
    fn new(m: &Metadata, time: Time) -> Self {
        Self {
            inode: m.ino(),
            links: m.nlink(),
            size: m.len(),
            space: u128::from(m.blocks()) * 512,
            owner: m.uid(),
            group: m.gid(),
            device: m.rdev(),
            time: timestamp(m, time),
        }
    }
    /// The same for a file looked at in its open directory, which does not say when the file
    /// was made.
    fn within(m: &bu_sys::Status, time: Time) -> Self {
        let (seconds, rest) = match time {
            Time::Access => (m.st_atime, m.st_atime_nsec),
            Time::Change => (m.st_ctime, m.st_ctime_nsec),
            Time::Modified | Time::Birth => (m.st_mtime, m.st_mtime_nsec),
        };
        let rest = u32::try_from(rest).ok();
        Self {
            inode: m.st_ino,
            links: m.st_nlink,
            size: m.st_size as u64,
            space: u128::from(m.st_blocks as u64) * 512,
            owner: m.st_uid,
            group: m.st_gid,
            device: m.st_rdev,
            time: rest.and_then(|rest| Timestamp::new(seconds, rest).ok()),
        }
    }
}

fn timestamp(m: &Metadata, time: Time) -> Option<Timestamp> {
    let (s, n) = match time {
        Time::Modified => (m.mtime(), m.mtime_nsec()),
        Time::Access => (m.atime(), m.atime_nsec()),
        Time::Change => (m.ctime(), m.ctime_nsec()),
        Time::Birth => {
            let birth = m.created().ok().and_then(instant);
            return birth.or_else(|| timestamp(m, Time::Modified));
        }
    };
    Timestamp::new(s, n.try_into().ok()?).ok()
}

struct Link {
    target: Option<PathBuf>,
    /// None where the file is missing, or nothing asks what it is.
    meta: Option<Metadata>,
}

const KIND: u32 = 0o170000;
const DIRECTORY: u32 = 0o040000;
const REGULAR: u32 = 0o100000;
const SYMLINK: u32 = 0o120000;
const CHARACTERS: u32 = 0o020000;
const BLOCKS: u32 = 0o060000;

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

impl Options {
    /// Whether the listing shows or sorts by something that only a look at a
    /// file of this kind tells. The kind is 0 if it is not known.
    fn needs_look(&self, kind: u32) -> bool {
        let (link, file, dir) = match kind {
            0 => (true, true, true),
            SYMLINK => (true, false, false),
            REGULAR => (false, true, false),
            DIRECTORY => (false, false, true),
            _ => (false, false, false),
        };
        // The kind of what a link leads to matters as that of a file does.
        let followed = self.follow == Some(Follow::Logical);
        self.format == Format::Long
            || self.show_blocks
            || self.inode
            || self.context
            || matches!(self.sort, Order::Time | Order::Size)
            || self.color && (link || file || dir)
            || self.mark == Indicator::Classify && file
            || link && (self.group_dirs || self.hyperlink)
            || (kind == 0 || link && followed) && (self.recurse || self.mark != Indicator::None)
    }
}

#[test]
fn names_alone_need_no_kinds() {
    // ls in a directory without search permission, on a file system without
    // kinds. That of Debian 13 has an error for each file, or none.
    for (option, expected) in [
        ("-1", false),
        ("all", false),
        ("-X", false),
        ("dereference", false),
        ("-p", true),
        ("-F", true),
        ("file-type", true),
        ("recursive", true),
        ("group-directories-first", true),
        ("-S", true),
        ("size", true),
        ("-l", true),
    ] {
        let value = bu_opt::OptionValue {
            name: option,
            value: None,
        };
        let options = Options::parse("ls", &[value]).unwrap_or_else(|_| panic!());
        assert_eq!(options.needs_look(0), expected, "{option}");
    }
}

impl Listing<'_> {
    /// `kind` is what the directory says about one of its names, or 0 if it
    /// says nothing. An operand that cannot be looked at is an error. A name
    /// in a directory, which is open, is listed.
    fn read_entry<'n>(
        &mut self,
        path: &Path,
        name: &'n OsStr,
        within: Option<(&File, u32)>,
    ) -> io::Result<Entry<'n>> {
        let o = self.o;
        let kind = within.map(|(_, kind)| kind);
        let operand = kind.is_none();
        let followed =
            o.follow == Some(Follow::Logical) || operand && o.follow == Some(Follow::Arguments);
        // To look at each file takes longer than to read the directory.
        let known = kind.filter(|&kind| !o.needs_look(kind));
        let seen = |m: Metadata| (Look::new(&m, o.time), m.mode());
        let looked = if known.is_some() {
            None
        } else if followed {
            Some(fs::metadata(path).map(seen))
        } else if let Some((dir, _)) = within.filter(|_| o.time != Time::Birth) {
            // The system finds the name at once, and not every directory above it again.
            let (parent, name) = (Some(dir), Path::new(name));
            let status = bu_sys::Entry { parent, name }.status();
            Some(status.map(|m| (Look::within(&m, o.time), m.st_mode)))
        } else {
            let m = fs::symlink_metadata(path).and_then(|m| {
                let is_led = operand
                    && m.is_symlink()
                    && (o.follow == Some(Follow::Physical)
                        || (!o.directory
                            && o.format != Format::Long
                            && o.mark != Indicator::Classify));
                if !is_led {
                    return Ok(m);
                }
                // A link that leads nowhere is listed itself. Where something is in the way,
                // nobody can say whether it leads to a directory.
                match fs::metadata(path) {
                    Ok(target) if target.is_dir() => Ok(target),
                    Err(e)
                        if e.kind() != io::ErrorKind::NotFound
                            && e.raw_os_error() != Some(bu_sys::errno::ELOOP) =>
                    {
                        Err(e)
                    }
                    _ => Ok(m),
                }
            });
            Some(m.map(seen))
        };
        let (look, mode) = match (looked, kind) {
            (None, _) => (None, known.unwrap_or(0)),
            (Some(Ok((look, mode))), _) => (Some(look), mode),
            (Some(Err(e)), None) => return Err(e),
            (Some(Err(e)), Some(kind)) => {
                // A name in the directory . is shown without it.
                let shown = if path.parent() == Some(Path::new(".")) {
                    Path::new(name)
                } else {
                    path
                };
                self.fail(tr!("cannot access %s", bu_quote::diagnostic(shown)), &e, 1);
                (None, kind)
            }
        };
        // Resolve what a link shows while its directory is open, which matters
        // in /proc/self/fd, and diagnose readlink before sorting. Plain -l
        // needs the link text alone, and so does -p.
        let long = o.format == Format::Long;
        let is_marked = matches!(o.mark, Indicator::Type | Indicator::Classify);
        let need_type = self.check_links || long && is_marked || o.group_dirs;
        let link = (mode & KIND == SYMLINK && (long || need_type)).then(|| {
            let target = if long && look.is_some() {
                fs::read_link(path)
                    .inspect_err(|e| {
                        let message = tr!("cannot read symbolic link %s", bu_quote::diagnostic(path));
                        self.fail(message, e, 1 + u8::from(operand))
                    })
                    .ok()
            } else {
                None
            };
            let meta = if need_type {
                fs::metadata(path).ok()
            } else {
                None
            };
            Box::new(Link { target, meta })
        });
        let grouped_dir = o.group_dirs
            && match &link {
                Some(link) if need_type => link.meta.as_ref().is_some_and(Metadata::is_dir),
                _ => groups_as_directory(path, mode),
            };
        // A link that is shown itself has no list.
        let holds = |default| bu_sys::acl::is_present(path, default);
        let acl = long
            && look.is_some()
            && mode & KIND != SYMLINK
            && (holds(false) || mode & KIND == DIRECTORY && holds(true));
        let capable = self.capable_color && mode & KIND == REGULAR && {
            let name = b"security.capability";
            bu_sys::xattr::path::get(path, !followed, name, &mut []).is_ok_and(|size| size > 0)
        };
        Ok(Entry {
            name,
            look,
            mode,
            grouped_dir,
            link,
            acl,
            capable,
        })
    }
}

impl Entry<'_> {
    #[cfg(test)]
    fn named(name: &OsStr) -> Entry<'_> {
        Entry {
            name,
            look: None,
            mode: REGULAR,
            grouped_dir: false,
            link: None,
            acl: false,
            capable: false,
        }
    }
}
fn instant(t: SystemTime) -> Option<Timestamp> {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Timestamp::new(d.as_secs().try_into().ok()?, d.subsec_nanos()).ok()
}

/// The names in a directory that a listing shows, and their kinds.
#[derive(Default)]
struct Names {
    bytes: Vec<u8>,
    /// Where each name ends.
    ends: Vec<(usize, u32)>,
}

impl Names {
    fn push(&mut self, name: &OsStr, kind: u32) {
        self.bytes.extend_from_slice(name.as_bytes());
        self.ends.push((self.bytes.len(), kind));
    }
    fn iter(&self) -> impl Iterator<Item = (&OsStr, u32)> {
        let mut start = 0;
        self.ends.iter().map(move |&(end, kind)| {
            let name = &self.bytes[start..end];
            start = end;
            (OsStr::from_bytes(name), kind)
        })
    }
}

/// The path of a name in a directory, or of an operand.
fn path_of<'n>(dir: Option<&Path>, name: &'n OsStr) -> Cow<'n, Path> {
    match dir {
        Some(dir) => dir.join(name).into(),
        None => Path::new(name).into(),
    }
}

/// The memory of a list, for the entries of another directory.
fn emptied<'n>(mut entries: Vec<Entry<'_>>) -> Vec<Entry<'n>> {
    entries.clear();
    // The standard library collects in the place of the list that it reads.
    entries.into_iter().filter_map(|_| None).collect()
}

struct Listing<'a> {
    o: &'a Options,
    ranks: Vec<order::Rank>,
    fields: render::Fields,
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
    all_colors: &'a bu_color::Colors,
    status: u8,
    /// Messages that wait for what goes before them.
    errors: Vec<Message>,
    position: usize,
    names: Vec<usize>,
    directories: Vec<usize>,
    host: OsString,
    /// Whether a file with capabilities has a color of its own.
    capable_color: bool,
    /// Whether the color of a link, or of what it leads to, depends on that.
    check_links: bool,
    link_target: bool,
    /// Whether a link that leads nowhere has a color of its own.
    orphan_color: bool,
    /// The same for the file that is not there.
    missing_color: bool,
}

impl Listing<'_> {
    fn fail(&mut self, message: Message, error: &io::Error, status: u8) {
        self.status = self.status.max(status);
        self.errors.push(text!("%s: %s", message, error));
    }
    /// Write the messages so far, after all that was listed before them.
    fn report(&mut self, out: &mut impl Write) -> io::Result<()> {
        if !self.errors.is_empty() {
            out.flush()?;
        }
        for error in self.errors.drain(..) {
            self.diag.error(error, self.status);
        }
        Ok(())
    }
    fn open(&mut self, dir: &Path, operand: bool) -> Option<File> {
        let entry = bu_sys::Entry {
            parent: None,
            name: dir,
        };
        let open = entry.open_read(true, true);
        open.inspect_err(|e| {
                let message = tr!("cannot open directory %s", bu_quote::diagnostic(dir));
                self.fail(message, e, if operand { 2 } else { 1 });
            })
            .ok()
    }
    /// Read the names of a directory. It stays open with them, because one of
    /// the files in /proc/self/fd is this one.
    fn names(&mut self, dir: &Path, open: &File, names: &mut Names) {
        names.bytes.clear();
        names.ends.clear();
        let read = bu_sys::visit_names(open, |name, kind, _| {
            let is_dot = name == "." || name == "..";
            if (self.o.all || !is_dot) && self.o.visible(name) {
                names.push(name, kind);
            }
            Ok(true)
        });
        if let Err(e) = read {
            self.fail(tr!("reading directory %s", bu_quote::diagnostic(dir)), &e, 1);
        }
    }
    fn entries<'n>(
        &mut self,
        dir: &Path,
        open: &File,
        names: &'n Names,
        entries: &mut Vec<Entry<'n>>,
    ) {
        entries.reserve(names.ends.len());
        // One buffer has the path of each file in turn.
        let mut path = dir.join("").into_os_string().into_vec();
        let start = path.len();
        for (name, kind) in names.iter() {
            path.truncate(start);
            path.extend_from_slice(name.as_bytes());
            let path = Path::new(OsStr::from_bytes(&path));
            match self.read_entry(path, name, Some((open, kind))) {
                Ok(e) => entries.push(e),
                Err(e) => self.fail(tr!("cannot access %s", bu_quote::diagnostic(path)), &e, 1),
            }
        }
        self.sort(entries);
    }
    fn sort(&mut self, entries: &mut [Entry<'_>]) {
        self.o
            .sort_entries(&self.collation, entries, &mut self.ranks);
    }
    fn list(&mut self, paths: &[PathBuf], out: &mut impl Write) -> io::Result<()> {
        let headers = self.o.recurse || paths.len() > 1;
        let (mut files, mut dirs) = (vec![], vec![]);
        for p in paths {
            match self.read_entry(p, p.as_os_str(), None) {
                Ok(e) if !self.o.directory && e.mode & KIND == DIRECTORY => dirs.push(e),
                Ok(e) => files.push(e),
                Err(e) => self.fail(tr!("cannot access %s", bu_quote::diagnostic(p)), &e, 2),
            }
        }
        self.report(out)?;
        // The line after the files comes even if no directory can be opened.
        let mut separate = false;
        let is_split = headers && !files.is_empty() && !dirs.is_empty();
        self.sort(&mut files);
        self.sort(&mut dirs);
        self.render(&files, &dirs, None, out)?;
        if is_split {
            self.position += 1;
            out.write_all(b"\n")?;
        }
        // Retire an identity only after its last child. Aliases in other branches
        // remain visible, while -RL cannot descend through an ancestor twice.
        enum Step {
            Visit(PathBuf, bool),
            Leave((u64, u64)),
        }
        let operands = dirs.iter().rev();
        let mut stack: Vec<_> = operands
            .map(|dir| Step::Visit(dir.name.into(), true))
            .collect();
        let mut active = HashSet::new();
        let mut names = Names::default();
        let mut room = Vec::new();
        while let Some(step) = stack.pop() {
            let (dir, operand) = match step {
                Step::Visit(dir, operand) => (dir, operand),
                Step::Leave(id) => {
                    active.remove(&id);
                    continue;
                }
            };
            let Some(open) = self.open(&dir, operand) else {
                self.report(out)?;
                continue;
            };
            if self.o.recurse {
                let id = open.metadata().map(|m| (m.dev(), m.ino()));
                if let Ok(id) = id {
                    if !active.insert(id) {
                        self.status = 2;
                        let name = bu_quote::Style::ShellEscape;
                        let name = name.quote_heading(dir.as_os_str().as_bytes());
                        let name = String::from_utf8_lossy(&name);
                        let text = tr!("%s: not listing already-listed directory", name);
                        self.errors.push(text);
                        self.report(out)?;
                        continue;
                    }
                    stack.push(Step::Leave(id));
                }
            }
            if headers {
                if separate {
                    self.position += 1;
                    out.write_all(b"\n")?
                }
                // A recursive heading retains the operand prefix, including "./".
                let name = dir.as_os_str().as_encoded_bytes();
                let name = render::masked(self.o, self.o.quote.quote_heading(name).into());
                if self.o.dired {
                    out.write_all(b"  ")?;
                    self.position += 2;
                    self.directories
                        .extend([self.position, self.position + name.len()]);
                }
                match self.link_start(&dir) {
                    None => out.write_all(&name)?,
                    Some(start) => out.write_all(&[&start, &name[..], b"\x1b]8;;\x07"].concat())?,
                }
                out.write_all(b":\n")?;
                self.position += name.len() + 2;
            }
            separate = true;
            self.names(&dir, &open, &mut names);
            let mut entries = emptied(room);
            self.entries(&dir, &open, &names, &mut entries);
            drop(open);
            self.report(out)?;
            self.render(&entries, &[], Some(&dir), out)?;
            if self.o.recurse {
                let inner = entries.iter().rev();
                stack.extend(
                    inner
                        .filter(|e| e.mode & KIND == DIRECTORY && e.name != "." && e.name != "..")
                        .map(|e| Step::Visit(dir.join(e.name), false)),
                );
            }
            room = emptied(entries);
        }
        let mut last = Vec::new();
        self.colors.finish(&mut last);
        out.write_all(&last)?;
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
    bu_messages::begin(&["coreutils"]);
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args = argv.skip(1).collect::<Vec<_>>();
    let (parsed, rest) = bu_opt::getopt(SPECS, &args);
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
    if let Err(e) = rest {
        let shown = |word: &[u8], out: &mut Vec<u8>| out.extend_from_slice(String::from_utf8_lossy(word).as_bytes());
        return diag.usage(e.with_plain(shown), 2);
    }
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
    let own = match &word {
        Some(word) if word != "locale" => None,
        _ if o.format == Format::Long => options::own_time_style(),
        _ => None,
    };
    let style = own.as_deref().or(word.as_deref().map(OsStr::as_encoded_bytes));
    let Ok(style) = TimeStyle::resolve(None, style) else {
        return diag.error(
            tr!("invalid time style format %s", bu_quote::diagnostic(word.unwrap_or_default())),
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
        if let Err(bu_color::Error::UnknownKey(key)) = &colors {
            diag.error(tr!("unrecognized prefix: %s", bu_quote::marked(OsStr::from_bytes(key))), 1);
        }
        diag.error(tr!("unparsable value for LS_COLORS environment variable"), 1);
        o.color = false;
    }
    if o.color {
        o.tab = 0;
    }
    let colors = colors.unwrap_or_else(|_| bu_color::Colors::parse("").unwrap());
    let has_color = |key| o.color && colors.is_set(key);
    let (orphan_color, missing_color) = (has_color("or"), has_color("mi"));
    let Some(now) = instant(SystemTime::now()) else {
        return diag.error(tr!("time out of range"), 2);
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
        ranks: Vec::new(),
        fields: render::Fields::default(),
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
        all_colors: &colors,
        status: 0,
        errors: vec![],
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
        // The original looks at the target for its color only if these can matter.
        check_links: has_color("ex") && colors.link_target()
            || orphan_color
            || missing_color && o.format == Format::Long,
        link_target: colors.link_target(),
        orphan_color,
        missing_color,
        capable_color: has_color("ca"),
    };
    let result = bu_diag::stdout(|out| listing.list(&paths, out));
    if let Err(e) = &result {
        if bu_diag::is_write_error(e) {
            return listing.diag.error(e, bu_diag::TROUBLE);
        }
    }
    listing.diag.finish(result, listing.status)
}
