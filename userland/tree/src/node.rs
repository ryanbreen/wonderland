//! The entries of a listing: from the disk, or from a list of paths.
use crate::{
    options::{Format, Options, Sort, Source},
    rules::{self, Rules},
};
use bu_collate::Collation;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs, io,
    os::unix::{ffi::OsStrExt, ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

pub const KIND: u32 = 0o170000;
pub const DIRECTORY: u32 = 0o040000;
pub const LINK: u32 = 0o120000;

#[derive(Clone, Default)]
pub struct Meta {
    pub ino: u64,
    pub dev: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub modified: (i64, i64),
    pub changed: (i64, i64),
}
impl From<&fs::Metadata> for Meta {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            ino: m.ino(),
            dev: m.dev(),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}
impl From<bu_sys::Status> for Meta {
    fn from(m: bu_sys::Status) -> Self {
        Self {
            ino: m.st_ino,
            dev: m.st_dev,
            mode: m.st_mode,
            uid: m.st_uid,
            gid: m.st_gid,
            size: m.st_size as u64,
            modified: (m.st_mtime, m.st_mtime_nsec),
            changed: (m.st_ctime, m.st_ctime_nsec),
        }
    }
}

pub struct Target {
    pub text: Vec<u8>,
    /// What the link leads to, unless that is missing.
    pub meta: Option<Meta>,
}

pub enum Contents {
    /// Nothing below is shown.
    Closed,
    Entries(Vec<Node>),
    Problem(String),
}

#[derive(Default)]
pub struct Node {
    pub name: Vec<u8>,
    pub path: PathBuf,
    /// The path from the root of the listing.
    pub inside: Vec<u8>,
    pub meta: Meta,
    pub target: Option<Target>,
    /// The contents where they were read ahead.
    pub ready: Option<Contents>,
    /// A list names something below it, which it may also do for a link.
    holds: bool,
    rules: Option<Rc<Rules>>,
}

impl Node {
    pub fn is(&self, kind: u32) -> bool {
        self.meta.mode & KIND == kind
    }
    /// Counted, and sorted, as a directory: links to one are too.
    pub fn directory(&self) -> bool {
        self.is(DIRECTORY) || self.holds || self.leads_to_directory()
    }
    fn leads_to_directory(&self) -> bool {
        let meta = self.target.as_ref().and_then(|t| t.meta.as_ref());
        meta.is_some_and(|m| m.mode & KIND == DIRECTORY)
    }

    fn read(path: PathBuf, name: Vec<u8>) -> io::Result<Self> {
        let meta = Meta::from(&fs::symlink_metadata(&path)?);
        let mut node = Self {
            name,
            path,
            meta,
            ..Self::default()
        };
        node.find_target();
        Ok(node)
    }

    /// Read where it leads, if it is a link.
    fn find_target(&mut self) {
        let path = &self.path;
        self.target = self.is(LINK).then(|| Target {
            text: fs::read_link(path)
                .map(|t| t.into_os_string().into_vec())
                .unwrap_or_default(),
            meta: fs::metadata(path).ok().as_ref().map(Meta::from),
        });
    }
}

pub struct Reader<'a> {
    pub options: &'a Options,
    collation: Collation,
    /// Directories opened so far, so that no link leads into one twice.
    seen: HashSet<(u64, u64)>,
    device: u64,
    /// Directories that could not be read.
    pub errors: usize,
}

impl<'a> Reader<'a> {
    pub fn new(options: &'a Options) -> Self {
        Self {
            options,
            collation: Collation::current(),
            seen: HashSet::new(),
            device: 0,
            errors: 0,
        }
    }

    /// The top entry and what is in it.
    pub fn root(&mut self, name: &Path) -> io::Result<(Node, Contents)> {
        let o = self.options;
        let bytes = name.as_os_str().as_bytes().to_vec();
        if o.source != Source::Disk {
            return Ok(self.listed(name, bytes));
        }
        let rules = if o.git_ignore {
            Rules::root(name, &o.git_files)?
        } else {
            None
        };
        let Ok(mut root) = Node::read(name.to_owned(), bytes) else {
            return Ok((self.missing(name), self.unreadable()));
        };
        root.rules = rules;
        // Only links below the root are held against what was opened.
        self.seen.insert((root.meta.dev, root.meta.ino));
        self.device = fs::metadata(name).map_or(root.meta.dev, |m| m.dev());
        if !root.directory() {
            let problem = Contents::Problem("error opening dir".into());
            return Ok((root, problem));
        }
        let mut contents = self.entries(&root, 0, false);
        if o.usage || o.prune {
            self.fill(&mut root, &mut contents, 0);
        }
        Ok((root, contents))
    }

    fn missing(&self, name: &Path) -> Node {
        Node {
            name: name.as_os_str().as_bytes().to_vec(),
            path: name.to_owned(),
            ..Node::default()
        }
    }

    fn unreadable(&mut self) -> Contents {
        self.errors += 1;
        Contents::Problem("error opening dir".into())
    }

    /// Whether the name itself is one that -P asks for.
    fn wanted(&self, node: &Node) -> bool {
        let o = self.options;
        rules::any(&o.patterns, &node.name, node.directory(), o.fold)
    }

    /// What is below an entry other than the root.
    pub fn open(&mut self, node: &mut Node, depth: usize) -> Contents {
        let o = self.options;
        if let Some(ready) = node.ready.take() {
            // Links in a list are followed only on request, too.
            if node.target.is_some() && !o.follow {
                return Contents::Closed;
            }
            return self.within(ready, depth);
        }
        let link = !node.is(DIRECTORY);
        if o.level == Some(depth) || link && !(o.follow && node.leads_to_directory()) {
            return Contents::Closed;
        }
        let target = node.target.as_ref().and_then(|t| t.meta.as_ref());
        let meta = target.unwrap_or(&node.meta);
        if o.one_file_system && meta.dev != self.device {
            return Contents::Closed;
        }
        if !self.seen.insert((meta.dev, meta.ino)) && link {
            return Contents::Problem("recursive, not followed".into());
        }
        let shown = o.match_directories && self.wanted(node);
        self.entries(node, depth, shown)
    }

    /// A list holds everything, so the level is applied here.
    fn within(&self, contents: Contents, depth: usize) -> Contents {
        if self.options.level == Some(depth) {
            Contents::Closed
        } else {
            contents
        }
    }

    fn entries(&mut self, node: &Node, depth: usize, shown: bool) -> Contents {
        let o = self.options;
        let (mut names, mut own_rules) = (Vec::new(), false);
        let folder = bu_sys::Entry {
            parent: None,
            name: &node.path,
        };
        let folder = folder.open_read(true, true).and_then(|folder| {
            bu_sys::visit_names(&folder, |name, kind, _| {
                own_rules |= name == ".gitignore";
                if name != "." && name != ".." && (o.all || !name.as_bytes().starts_with(b".")) {
                    names.push((name.to_owned(), kind));
                }
                Ok(true)
            })?;
            Ok(folder)
        });
        let Ok(folder) = folder else {
            return self.unreadable();
        };
        let rules = if o.git_ignore && own_rules {
            Rules::enter(&node.path, &node.inside, &node.rules)
        } else {
            node.rules.clone()
        };
        let inside = o.git_ignore || o.format == Format::Html;
        let mut list = Vec::new();
        for (name, kind) in names {
            let mut child = Node {
                name: name.as_bytes().to_vec(),
                rules: rules.clone(),
                ..Node::default()
            };
            if inside {
                child.inside = if node.inside.is_empty() {
                    child.name.clone()
                } else {
                    [&node.inside, &b"/"[..], &child.name].concat()
                };
            }
            // The kind is enough to leave it out, unless it is a link, or not known.
            child.meta.mode = kind;
            let known = !matches!(kind, 0 | LINK);
            if known && !self.keeps(&child, shown) {
                continue;
            }
            let entry = bu_sys::Entry {
                parent: Some(&folder),
                name: Path::new(&name),
            };
            // A name can disappear after it was read.
            let Ok(status) = entry.status() else {
                continue;
            };
            child.path = node.path.join(&name);
            child.meta = status.into();
            child.find_target();
            if known && child.is(kind) || self.keeps(&child, shown) {
                list.push(child);
            }
        }
        debug_assert!(o.level.is_none_or(|level| depth < level));
        self.limited(list)
    }

    fn limited(&self, mut list: Vec<Node>) -> Contents {
        let o = self.options;
        if o.file_limit != 0 && list.len() > o.file_limit {
            return Contents::Problem(format!(
                "{} entries exceeds filelimit, not opening dir",
                list.len()
            ));
        }
        self.sort(&mut list);
        Contents::Entries(list)
    }

    fn keeps(&self, node: &Node, shown: bool) -> bool {
        let o = self.options;
        let directory = node.directory();
        if o.directories && !directory || rules::any(&o.ignore, &node.name, directory, o.fold) {
            return false;
        }
        if let Some(rules) = &node.rules {
            if rules.hides(&node.inside, node.is(DIRECTORY), o.fold) {
                return false;
            }
        }
        let open = node.is(DIRECTORY) || o.follow && directory;
        shown || o.patterns.is_empty() || open || self.wanted(node)
    }

    /// Read everything below first: sizes and empty directories depend on it.
    fn fill(&mut self, node: &mut Node, contents: &mut Contents, depth: usize) {
        let o = self.options;
        let Contents::Entries(list) = contents else {
            return;
        };
        for child in list.iter_mut() {
            let mut below = self.open(child, depth + 1);
            self.fill(child, &mut below, depth + 1);
            child.ready = Some(below);
        }
        if o.prune && !o.directories {
            list.retain(|child| {
                let empty = !matches!(&child.ready, Some(Contents::Entries(l)) if !l.is_empty());
                let kept = o.match_directories && self.wanted(child);
                !(child.directory() && empty) || kept
            });
        }
        if o.usage {
            node.meta.size += list.iter().map(|child| child.meta.size).sum::<u64>();
            // The order may be by size, which has changed.
            self.sort(list);
        }
    }

    /// The tree that a file of paths describes.
    fn listed(&mut self, name: &Path, bytes: Vec<u8>) -> (Node, Contents) {
        let mut text = Vec::new();
        let read = if bytes == b"." {
            bu_io::stdin().and_then(|mut input| input.read_to_end(&mut text))
        } else {
            fs::File::open(name).and_then(|mut f| io::Read::read_to_end(&mut f, &mut text))
        };
        if read.is_err() {
            return (self.missing(name), self.unreadable());
        }
        let mut root = Node::read(name.to_owned(), bytes).unwrap_or_else(|_| self.missing(name));
        root.meta.size = 0;
        root.target = None;
        let lines = text.split(|&b| b == b'\n').filter(|l| !l.is_empty());
        let mut list = Vec::new();
        if self.options.source == Source::Tabs {
            tabs(self.options, lines, &mut list);
        } else {
            let mut names = Names::default();
            for line in lines {
                names.add(self.options, line);
            }
            list = names.nodes();
        }
        let list = self.shaped(&mut root, list, false);
        (root, list)
    }

    /// Filter, limit, and sort what a list holds, as for a directory.
    fn shaped(&mut self, node: &mut Node, list: Vec<Node>, shown: bool) -> Contents {
        let o = self.options;
        let mut kept = Vec::new();
        for mut child in list {
            if !o.all && child.name.starts_with(b".") && child.name != b"." && child.name != b".." {
                continue;
            }
            child.path = node.path.join(std::ffi::OsStr::from_bytes(&child.name));
            if !self.keeps(&child, shown) {
                continue;
            }
            if let Some(Contents::Entries(below)) = child.ready.take() {
                let wanted = o.match_directories && self.wanted(&child);
                let below = self.shaped(&mut child, below, wanted);
                let empty = matches!(&below, Contents::Entries(l) if l.is_empty());
                if empty && o.prune && !o.directories && !wanted {
                    continue;
                }
                child.ready = Some(below);
            }
            kept.push(child);
        }
        self.limited(kept)
    }

    /// Names are in the order of the locale.
    fn sort(&self, list: &mut [Node]) {
        let o = self.options;
        if o.sort == Sort::None {
            return;
        }
        let first = |n: &Node| {
            o.directories_first && !n.directory()
                || o.files_first && !o.directories_first && n.directory()
        };
        list.sort_unstable_by(|a, b| {
            let order = match o.sort {
                Sort::Size => b.meta.size.cmp(&a.meta.size),
                // Within one second the names decide, as in the reference.
                Sort::Modified => a.meta.modified.0.cmp(&b.meta.modified.0),
                Sort::Changed => a.meta.changed.0.cmp(&b.meta.changed.0),
                Sort::Version => version(&a.name, &b.name),
                Sort::Name | Sort::None => Ordering::Equal,
            };
            let order = order.then_with(|| self.collation.compare(&a.name, &b.name));
            let order = order.then_with(|| a.name.cmp(&b.name));
            first(a)
                .cmp(&first(b))
                .then(if o.reverse { order.reverse() } else { order })
        });
    }
}

/// The order that strverscmp(3) describes: byte by byte, but numbers by
/// value, and those that start with a zero as if after a decimal point.
fn version(a: &[u8], b: &[u8]) -> Ordering {
    let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let digits = |s: &[u8]| s.iter().take_while(|b| b.is_ascii_digit()).count();
    let start = same - digits(&a[..same].iter().rev().copied().collect::<Vec<_>>());
    let (x, y) = (&a[start..], &b[start..]);
    let (long, short) = (digits(x), digits(y));
    if long == 0 || short == 0 || x[0] == b'0' || y[0] == b'0' {
        let zeros = |s: &[u8]| s.iter().take_while(|&&b| b == b'0').count();
        // 00 comes before 0, and 0 before 1.
        if long.min(short) > 0 && (zeros(x) == long) != (zeros(y) == short) {
            if zeros(x) == long && zeros(y) >= long {
                return Ordering::Greater;
            }
            if zeros(y) == short && zeros(x) >= short {
                return Ordering::Less;
            }
        } else if long.min(short) > 0 && zeros(x) == long && zeros(y) == short {
            return short.cmp(&long).then_with(|| a.cmp(b));
        }
        return a.cmp(b);
    }
    long.cmp(&short).then_with(|| a.cmp(b))
}

/// A line of a list without the target that --fflinks finds after the first arrow.
fn link<'t>(o: &Options, line: &'t [u8]) -> (&'t [u8], Option<Target>) {
    let arrow = line.windows(4).position(|w| w == b" -> ");
    match arrow.filter(|_| o.file_links) {
        Some(at) => {
            let text = line[at + 4..].to_vec();
            (&line[..at], Some(Target { text, meta: None }))
        }
        None => (line, None),
    }
}

/// One directory of a list of paths, while the list is read.
#[derive(Default)]
struct Names {
    list: Vec<(Node, Option<Self>)>,
    known: HashMap<Vec<u8>, usize>,
}
impl Names {
    /// What an entry is, its last line says.
    fn add(&mut self, o: &Options, line: &[u8]) {
        // The target can have slashes of its own.
        let (path, target) = link(o, line);
        let mut names = self;
        let mut parts = path
            .split(|&b| b == b'/')
            .filter(|p| !p.is_empty())
            .peekable();
        while let Some(part) = parts.next() {
            let at = *names.known.entry(part.to_vec()).or_insert(names.list.len());
            if at == names.list.len() {
                let name = part.to_vec();
                names.list.push((
                    Node {
                        name,
                        ..Node::default()
                    },
                    None,
                ));
            }
            let (node, below) = &mut names.list[at];
            if parts.peek().is_none() {
                if target.is_some() {
                    node.meta.mode = LINK;
                    node.target = target;
                    return;
                }
                if !path.ends_with(b"/") {
                    return;
                }
            }
            node.meta.mode = DIRECTORY;
            names = below.get_or_insert_default();
        }
    }

    fn nodes(self) -> Vec<Node> {
        let node = |(mut node, below): (Node, Option<Self>)| {
            node.holds = below.as_ref().is_some_and(|b| !b.list.is_empty());
            let open = below.filter(|_| node.directory());
            node.ready = open.map(|b| Contents::Entries(b.nodes()));
            node
        };
        self.list.into_iter().map(node).collect()
    }
}

fn tabs<'t>(o: &Options, lines: impl Iterator<Item = &'t [u8]>, top: &mut Vec<Node>) {
    let mut last = 0;
    for (at, line) in lines.enumerate() {
        let depth = line.iter().take_while(|&&b| b == b'\t').count();
        let name = &line[depth..];
        if at != 0 && depth > last + 1 || at == 0 && depth != 0 {
            let name = String::from_utf8_lossy(name);
            let line = at + 1;
            bu_diag::Diagnostics("tree").error(
                format!("Orphaned file [{name}] on line {line}, check tab depth in file."),
                0,
            );
            continue;
        }
        let mut list = &mut *top;
        for _ in 0..depth {
            let Some(node) = list.last_mut() else { return };
            if !matches!(node.ready, Some(Contents::Entries(_))) {
                node.meta.mode = DIRECTORY;
                node.holds = true;
                node.ready = Some(Contents::Entries(Vec::new()));
            }
            let Some(Contents::Entries(below)) = &mut node.ready else {
                return;
            };
            list = below;
        }
        let (name, target) = link(o, name);
        let mut node = Node {
            name: name.to_vec(),
            target,
            ..Node::default()
        };
        if node.target.is_some() {
            node.meta.mode = LINK;
        }
        list.push(node);
        last = depth;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        // The order that strverscmp(3) gives as its example, and names.
        let order = ["000", "00", "01", "010", "09", "0", "1", "9", "10"];
        let names = ["a&b", "a.c", "a1", "a9", "a10", "a10b", "b"];
        for list in [&order[..], &names] {
            for (i, a) in list.iter().enumerate() {
                for (j, b) in list.iter().enumerate() {
                    let found = version(a.as_bytes(), b.as_bytes());
                    assert_eq!(found, i.cmp(&j), "{a} {b}");
                }
            }
        }
    }
}
