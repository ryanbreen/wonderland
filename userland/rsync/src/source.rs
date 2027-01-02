//! What the sender has: the files that were named and those below them, and the lists that tell of them.
use crate::{
    debug::{self, tell},
    attrs::{self, Look},
    convert,
    files::{mark, Files},
    ids,
    info,
    link::Out,
    options::{Names, Options},
    rules::{Ask, Scope, Side},
    say::{Full, Quit, Say, Shown, IO_ANY, IO_VANISHED},
    tree::{below, path, Tree},
};
use bu_rsync::{
    attrs::{Xattr, LARGEST_VALUE, LONGEST_XATTR, SHORT_VALUE},
    frame::kind,
    list::{self, flag, Entry, Lists},
    plan::{can, Agreed, Sum},
    sums::Running,
    wire::{number, Indexes, Writer, LIST_OF, NO_MORE_LISTS},
};
use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    io::{self, Read},
    sync::{atomic::Ordering::Relaxed, Arc},
};

/// So many entries can be in lists behind the one that the receiver is at before further lists are held back.
const ENOUGH: usize = 1000;
/// The longest target of a link.
pub const TARGET: usize = list::LONGEST_TARGET;
/// What --munge-links puts ahead of a target.
pub const MUNGED: &[u8] = b"/rsyncd-munged/";

/// A folder that names begin at.
pub struct Root {
    pub tree: Tree,
    /// How the user wrote it, for `%f`.
    pub shown: Vec<u8>,
    scope: Option<Arc<Scope>>,
    /// What is in it is sent, and not only something below: its own rules count.
    inside: bool,
    dev: u64,
    /// The names begin with a slash.
    rooted: bool,
}
/// Something that is to be listed: a name below a root, and whether what it holds comes too.
#[derive(Clone)]
struct Wanted {
    root: u16,
    name: Vec<u8>,
    /// It is only on the way to another one.
    implied: bool,
    contents: bool,
}
/// The folders of --relative that were told because something in them was named.
#[derive(Default)]
struct Implied {
    /// The folder that a path beginning with `./` begins in.
    top: bool,
    /// The way to the last name that had one, and where that begins.
    last: Vec<u8>,
    root: u16,
}
/// A folder whose own list is still to send.
struct Pending {
    number: usize,
    own: (Vec<u8>, crate::files::File),
    extra: Option<crate::files::Extra>,
    /// Where its content is. The rules of the folders above it come along.
    from: Vec<(u16, Option<Arc<Scope>>)>,
}

pub struct Source<'a> {
    pub o: &'a Options,
    pub a: &'a Agreed,
    pub out: &'a Out,
    pub say: &'a Say,
    pub roots: Vec<Root>,
    pub lists: VecDeque<Files>,
    /// How the numbers of files are written.
    pub sent: Indexes,
    writer: Lists,
    pub parts: bool,
    users: ids::Names,
    groups: ids::Names,
    links: HashMap<(u64, u64), i32>,
    pending: Vec<Pending>,
    /// With --relative: what was named in a folder whose list comes later.
    named: HashMap<Vec<u8>, Vec<Wanted>>,
    folders: usize,
    pub count: usize,
    /// The size of all files.
    pub size: u64,
    /// How many entries came up to the end of the list that the receiver is at.
    at: usize,
    last_end: i32,
    told_all: bool,
    pub listed: Box<dyn FnMut(&crate::files::File) + 'a>,
    error: u32,
    /// The folder that the names of --files-from begin at.
    pub base: Vec<u8>,
    /// This folder, if the names came from the other side. No link leads out of it then.
    strict: Option<Tree>,
    bytes: Vec<u8>,
    /// All that the last entry tells of its file could be read.
    whole: bool,
    /// The files with rules that could not be read, as far as they were told.
    unread: std::collections::HashSet<Vec<u8>>,
}

/// Whether the target of a link at NAME leads out of what is copied. `..` is fine only at the beginning, and
/// only up to the top.
pub fn is_unsafe(target: &[u8], name: &[u8]) -> bool {
    if target.is_empty() || target.starts_with(b"/") {
        return true;
    }
    let depth = name.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b".")).count().saturating_sub(1);
    let mut parts = target.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b"."));
    let up = parts.by_ref().take_while(|part| *part == b"..").count();
    up > depth || parts.any(|part| part == b"..")
}
/// The TARGET of a link that is DEPTH folders below the one that it must not lead out of, without what would do that.
pub fn tamed(target: &[u8], mut depth: usize) -> Vec<u8> {
    let mut parts = Vec::new();
    for part in target.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b".")) {
        match (part, depth) {
            (b"..", 0) => continue,
            (b"..", _) => depth -= 1,
            _ => depth += 1,
        }
        parts.push(part);
    }
    let harmless = !target.starts_with(b"/") && !target.is_empty();
    let all = target.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b".")).count();
    match parts.is_empty() {
        _ if harmless && all == parts.len() => target.to_vec(),
        true => b".".to_vec(),
        false => parts.join(&b'/'),
    }
}
/// PATH from the root folder, for messages and rules.
pub fn absolute(path: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if !path.starts_with(b"/") {
        // A module's folder is where its paths begin.
        let here = if crate::wall::stands() { Default::default() } else { std::env::current_dir().unwrap_or_default() };
        out = here.into_os_string().into_encoded_bytes();
    }
    for part in path.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => out.truncate(out.iter().rposition(|b| *b == b'/').unwrap_or(0)),
            part => {
                if !out.ends_with(b"/") {
                    out.push(b'/');
                }
                out.extend_from_slice(part);
            }
        }
    }
    if out.is_empty() { b"/".to_vec() } else { out }
}
/// A NAME of --files-from without what says nothing. `..` leads back, but not above the folder that the names
/// begin at.
pub fn inside(name: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in name.split(|b| *b == b'/') {
        match part {
            b".." => drop(parts.pop()),
            b"" => {}
            part => parts.push(part),
        }
    }
    let mut clean = parts.join(&b'/');
    if clean.is_empty() || name.ends_with(b"/") {
        clean.extend_from_slice(if clean.is_empty() { b"." } else { b"/" });
    }
    clean
}
/// The sum of the content of a file for --checksum. BYTES is room for the parts of it, for all files.
pub fn content_sum(kind: Sum, mut file: impl Read, size: u64, bytes: &mut Vec<u8>) -> io::Result<Vec<u8>> {
    bytes.resize(1 << 17, 0);
    let mut done = 0;
    let mut sum = Running::new(kind);
    // Most files end where they should, which saves a call for each.
    while done < size {
        crate::link::go_on()?;
        match file.read(bytes) {
            Ok(0) => break,
            Ok(n) => {
                sum.add(&bytes[..n]);
                done += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(sum.finish())
}

impl<'a> Source<'a> {
    pub fn new(
        o: &'a Options, a: &'a Agreed, out: &'a Out, say: &'a Say, listed: Box<dyn FnMut(&crate::files::File) + 'a>,
    ) -> Self {
        Self {
            o,
            a,
            out,
            say,
            roots: Vec::new(),
            lists: VecDeque::new(),
            sent: Indexes::new(a.protocol),
            writer: Lists::new(),
            parts: a.has(can::PARTS) && a.options.recursive,
            users: ids::Names::default(),
            groups: ids::Names::default(),
            links: HashMap::new(),
            pending: Vec::new(),
            named: HashMap::new(),
            folders: 0,
            count: 0,
            size: 0,
            at: 0,
            last_end: 0,
            told_all: false,
            listed,
            bytes: Vec::new(),
            error: 0,
            base: Vec::new(),
            strict: None,
            whole: true,
            unread: Default::default(),
        }
    }
    fn failed(&self, bit: u32) {
        self.say.io_error.fetch_or(bit, Relaxed);
    }
    /// The number that a further root gets.
    fn next_root(&self) -> Result<u16, Quit> {
        let text = "rsync: the names begin in more folders than can be counted";
        u16::try_from(self.roots.len()).map_err(|_| Quit::saying(22, "flist.c(2905)", text))
    }
    /// Say that something could not be read, or that it is gone.
    pub fn lost(&self, what: &str, full: &[u8], e: &io::Error) {
        if e.kind() == io::ErrorKind::NotFound && what != "link_stat" {
            self.failed(IO_VANISHED);
            return self.say.warning(format!("file has vanished: {}\n", Full(full)).as_bytes());
        }
        if e.kind() != io::ErrorKind::NotFound {
            self.failed(IO_ANY);
        }
        // A name that the user gave and that is not there stops no deleting; it only counts for the status.
        self.say.lost("sender", what, Some(full), e);
    }
    /// The number of the root for DIR, which the user wrote so.
    fn root(&mut self, dir: &[u8], rooted: bool) -> Result<Option<u16>, Quit> {
        let full = absolute(dir);
        if let Some(at) = self.roots.iter().rposition(|root| root.tree.path == full && root.shown == dir && root.rooted == rooted) {
            return Ok(u16::try_from(at).ok());
        }
        let next = self.next_root()?;
        let (o, follow) = (self.o, self.o.copy_links || self.o.copy_dirlinks || self.o.copy_unsafe);
        let named = if dir.is_empty() { b"." } else { dir };
        let made = match (&mut self.strict, below(dir, &self.base)) {
            (Some(strict), Some(rest)) => strict.below(&rest[rest.iter().take_while(|b| **b == b'/').count()..], named.to_vec(), follow),
            _ => Tree::new(named.to_vec(), follow),
        };
        let tree = match made.and_then(|tree| tree.enter().map(|()| tree)) {
            Ok(mut tree) => {
                tell!(o, self.say, CHDIR 1, "[sender] change_dir({})", Shown(&full));
                crate::say::in_folder(&full);
                tree.path = full;
                tree.confined = o.files_from.is_some() && crate::trust::is_confined();
                tree
            }
            Err(e) => {
                let e = if o.only_readable && e.kind() == io::ErrorKind::PermissionDenied { crate::wall::nothing() } else { e };
                self.failed(IO_ANY);
                self.say.lost("sender", "change_dir", Some(&full), &e);
                return Ok(None);
            }
        };
        let dev = tree.top().metadata().map_or(0, |m| Look::from(m).dev);
        let scope = if o.rules.has_files() { o.rules.above(&tree.path)? } else { None };
        self.roots.push(Root { tree, shown: dir.to_vec(), scope, inside: false, dev, rooted });
        Ok(Some(next))
    }

    /// Take what the user has named: the paths of the command, or NAMES below the only one of them.
    pub fn first(&mut self, paths: &[Vec<u8>], names: Option<Vec<Vec<u8>>>) -> Result<(), Quit> {
        let mut wanted = Vec::new();
        let mut implied = Implied::default();
        match names {
            None => {
                for path in paths {
                    self.name(b"", path, &mut wanted, &mut implied)?;
                }
            }
            Some(names) => {
                let base = paths.first().cloned().unwrap_or_default();
                self.base = base.strip_suffix(b"/").unwrap_or(&base).to_vec();
                if self.root(&base, false)?.is_none() {
                    return Err(Quit::new(3, "flist.c(2791)"));
                }
                if matches!(self.o.files_from, Some(Names::There(..))) && !self.o.server {
                    let named = if base.is_empty() { b"." } else { &base[..] };
                    self.strict = Tree::new(named.to_vec(), false).ok();
                }
                for name in names {
                    let name = inside(&name);
                    if self.leads_astray(&name) {
                        let full = self.roots[0].tree.full(&name);
                        self.lost("link_stat", &full, &io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
                        continue;
                    }
                    self.name(&base, &name, &mut wanted, &mut implied)?;
                }
            }
        }
        let mut files = Files::new(i32::from(self.parts), 0, self.sum_size());
        for wanted in wanted {
            let scope = self.scope(wanted.root, &wanted.name)?;
            self.take(wanted, scope, &mut files)?;
        }
        self.end_list(files)?;
        if !self.parts {
            self.told_all = true;
            self.tell_ids();
        }
        tell!(self.o, self.say, FLIST 2, "send_file_list done");
        self.out.flush()
    }
    /// Whether PATH, which the other side has named, passes through a link. The user has named only the folder that it
    /// begins in, and a link there can lead anywhere.
    fn leads_astray(&mut self, path: &[u8]) -> bool {
        let Some(strict) = &mut self.strict else { return false };
        let way = if path.ends_with(b"/") || path.ends_with(b"/.") { path } else { Tree::split(path).0 };
        let mut here: Vec<u8> = Vec::new();
        for part in way.split(|b| *b == b'/').filter(|part| !matches!(*part, b"" | b".")) {
            here = Tree::join(&here, part);
            if strict.status(&here).is_ok_and(|status| Look::from(status).is_link()) {
                return true;
            }
        }
        false
    }
    fn sum_size(&self) -> usize {
        if self.o.checksum { self.a.list_sum.size() } else { 0 }
    }
    /// Find what PATH names below BASE.
    fn name(
        &mut self, base: &[u8], path: &[u8], wanted: &mut Vec<Wanted>, implied: &mut Implied,
    ) -> Result<(), Quit> {
        let join = |dir: &[u8]| match (base, dir) {
            (b"", dir) => dir.to_vec(),
            (base, b"" | b".") => base.to_vec(),
            (base, dir) => [base.strip_suffix(b"/").unwrap_or(base), b"/", dir].concat(),
        };
        let contents = path.is_empty() || path.ends_with(b"/") || path.rsplit(|b| *b == b'/').next().is_some_and(|last| matches!(last, b"." | b".."));
        if !self.o.is_relative() {
            let (dir, name) = match contents {
                true => (path, &b"."[..]),
                false => Tree::split(path),
            };
            let dir = if !contents && dir.is_empty() && path.starts_with(b"/") { b"/" } else { dir };
            let mut dir = dir.strip_suffix(b"/.").filter(|dir| contents && !dir.is_empty()).unwrap_or(dir).to_vec();
            while dir.len() > 1 && dir.ends_with(b"/") {
                dir.pop();
            }
            let Some(root) = self.root(&join(&dir), false)? else { return Ok(()) };
            self.roots[usize::from(root)].inside |= contents;
            wanted.push(Wanted { root, name: name.to_vec(), implied: false, contents: true });
            return Ok(());
        }
        // What is ahead of `/./` is not told.
        let (dir, rest, rooted) = match path.windows(3).position(|three| three == b"/./") {
            Some(at) => (if at == 0 { &b"/"[..] } else { &path[..at] }, &path[at + 3..], false),
            None if path.starts_with(b"/") && base.is_empty() => (&b"/"[..], path, true),
            None => (&b""[..], path, false),
        };
        let mut parts: Vec<&[u8]> = Vec::new();
        for part in rest.split(|b| *b == b'/') {
            match part {
                b"" | b"." => {}
                b".." => {
                    let text = format!("found \"..\" dir in relative path: {}", Shown(path));
                    return Err(Quit::usage(text, "flist.c(2905)"));
                }
                part => parts.push(part),
            }
        }
        let Some(root) = self.root(&join(dir), rooted)? else { return Ok(()) };
        if parts.is_empty() {
            self.roots[usize::from(root)].inside = true;
            wanted.push(Wanted { root, name: b".".to_vec(), implied: false, contents: true });
            return Ok(());
        }
        let name = parts.join(&b'/');
        // A link on the way is taken for the folder that it leads to, because the user has named it.
        for end in 1..parts.len() {
            let on_the_way = parts[..end].join(&b'/');
            if matches!(self.look(root, &on_the_way, true), Some(Ok(look)) if look.is_link()) {
                self.roots[usize::from(root)].tree.also(&on_the_way, true);
            }
        }
        // A slash after a link names the folder that it leads to.
        if contents && matches!(self.look(root, &name, true), Some(Ok(look)) if look.is_link()) {
            let tree = &mut self.roots[usize::from(root)].tree;
            let full = tree.full(&name);
            let there = if tree.confined { crate::trust::look_inside(&full) } else { crate::trust::look(&full).map(Ok) };
            if matches!(there, Ok(Ok(there)) if there.is_folder()) {
                tree.also(&name, true);
            }
        }
        // The folders on the way are listed only if the end of it is.
        let with_way = !self.o.no_implied || self.a.protocol >= 30;
        let look = self.look(root, &name, true);
        if let Some(Err(e)) = look.as_ref().filter(|look| look.as_ref().is_err_and(|e| e.kind() != io::ErrorKind::NotFound)) {
            let full = self.roots[usize::from(root)].tree.full(&name);
            self.lost("link_stat", &full, e);
            return Ok(());
        }
        let is_there = self.o.delete_missing || matches!(look, Some(Ok(_)));
        if !is_there {
            // The folder that it would be in may have no list, so what is wrong is told with the first one.
            wanted.push(Wanted { root, name, implied: false, contents: false });
            return Ok(());
        }
        // A path that begins with `./` has the folder it begins in on its way.
        let here = dir.is_empty() && !rooted && path.starts_with(b"./");
        if here || with_way && parts.len() > 1 {
            let folder = matches!(look, Some(Ok(look)) if look.is_folder());
            if self.takes(root, None, &name, folder) {
                if here && !std::mem::replace(&mut implied.top, true) {
                    wanted.push(Wanted { root, name: b".".to_vec(), implied: true, contents: false });
                }
                for end in if with_way { self.new_on_the_way(root, &parts, implied) } else { 0..0 } {
                    let here = Wanted { root, name: parts[..=end].join(&b'/'), implied: true, contents: false };
                    self.put(here, wanted);
                }
            }
        }
        self.put(Wanted { root, name, implied: false, contents: contents || self.o.recursive }, wanted);
        Ok(())
    }
    /// Which folders on the way to PARTS were not told with the name before. 
    fn new_on_the_way(&self, root: u16, parts: &[&[u8]], implied: &mut Implied) -> std::ops::Range<usize> {
        let way = &parts[..parts.len() - 1];
        let told: Vec<&[u8]> = implied.last.split(|b| *b == b'/').collect();
        let other = self.parts && implied.root != root;
        let same = if other { 0 } else { std::iter::zip(way, &told).take_while(|(a, b)| a == b).count() };
        if same == way.len() {
            return 0..0;
        }
        // In one list, the last folder of the way before is told again when the new way goes on below it.
        let again = usize::from(same == told.len() && !self.parts);
        (implied.last, implied.root) = (way.join(&b'/'), root);
        same - again..way.len()
    }
    /// Keep a name for the list of its folder.
    fn put(&mut self, it: Wanted, first: &mut Vec<Wanted>) {
        match it.name.iter().rposition(|b| *b == b'/') {
            Some(at) if self.parts => self.named.entry(it.name[..at].to_vec()).or_default().push(it),
            _ => first.push(it),
        }
    }
    /// The rules that count for what is in the folder of NAME.
    fn scope(&self, root: u16, name: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let at = &self.roots[usize::from(root)];
        let mut scope = at.scope.clone();
        if !self.o.rules.has_files() || name == b"." {
            return Ok(scope);
        }
        if at.inside {
            scope = self.o.rules.enter(scope.as_ref(), &at.tree.path, b".")?;
        }
        for (end, _) in name.iter().enumerate().filter(|(_, b)| **b == b'/') {
            scope = self.o.rules.enter(scope.as_ref(), &at.tree.full(&name[..end]), &name[..end])?;
        }
        Ok(scope)
    }
    fn takes(&self, root: u16, scope: Option<&Arc<Scope>>, name: &[u8], folder: bool) -> bool {
        let rooted = self.roots[usize::from(root)].rooted;
        let root = &self.roots[usize::from(root)].tree.path;
        let ask = Ask { side: Side::Sender, root, scope, dying: false, excluded: false };
        match self.o.debug.has(debug::FILTER, 1) {
            false => self.o.rules.takes(&ask, name, folder),
            true => {
                let shown = if rooted { [b"/", name].concat() } else { name.to_vec() };
                self.o.rules.takes_shown(&ask, name, &shown, folder, self.say, "sender")
            }
        }
    }

    /// The status of NAME as it is copied. Nothing if a link that is to be followed leads nowhere.
    fn look(&mut self, root: u16, name: &[u8], quiet: bool) -> Option<io::Result<Look>> {
        let o = self.o;
        let tree = &mut self.roots[usize::from(root)].tree;
        let look = if name == b"." { tree.top().metadata().map(Look::from) } else { tree.status(name).map(Look::from) };
        let look = match look {
            Ok(look) if look.is_link() && tree.is_named(name) => {
                return Some(tree.folder(name).and_then(std::fs::File::metadata).map(Look::from));
            }
            Ok(look) if look.is_link() => look,
            look => return Some(look),
        };
        let mut follow = o.copy_links;
        if o.copy_unsafe && !follow {
            let target = tree.at(name, |entry| entry.read_link(TARGET)).unwrap_or_default();
            follow = is_unsafe(&target, name);
            if follow && !quiet && o.info[info::SYMSAFE] > 0 {
                let (name, target) = (Shown(name), Shown(&target));
                self.say.line(format_args!("copying unsafe symlink \"{name}\" -> \"{target}\""));
            }
        }
        if !follow && !o.copy_dirlinks {
            return Some(Ok(look));
        }
        let full = tree.full(name);
        match if tree.confined { crate::trust::look_inside(&full) } else { crate::trust::look(&full).map(Ok) } {
            Ok(Ok(there)) if follow || there.is_folder() => Some(Ok(there)),
            Ok(Err(refused)) => Some(Err(refused)),
            Err(e) if follow && e.kind() == io::ErrorKind::NotFound => None,
            Err(e) if follow => Some(Err(e)),
            _ => Some(Ok(look)),
        }
    }

    /// Say that the link NAME leads nowhere, unless a rule leaves it out.
    fn no_referent(&self, root: u16, scope: Option<&Arc<Scope>>, name: &[u8]) {
        if self.takes(root, scope, name, false) {
            self.failed(IO_ANY);
            let full = self.roots[usize::from(root)].tree.full(name);
            self.say.error(format!("symlink has no referent: {}\n", Full(&full)).as_bytes());
        }
    }

    /// List something that was named, and in a list of one piece all that it holds.
    fn take(&mut self, it: Wanted, scope: Option<Arc<Scope>>, files: &mut Files) -> Result<(), Quit> {
        let Wanted { mut root, name, implied, contents } = it;
        if self.is_blind(scope.as_ref()) {
            return Ok(());
        }
        let full = self.roots[usize::from(root)].tree.full(&name);
        // With -L a name stands for what it leads to.
        let through = self.o.copy_links;
        let look = match self.look(root, &name, through).or_else(|| through.then(|| Err(io::Error::from_raw_os_error(2)))) {
            None => {
                self.no_referent(root, scope.as_ref(), &name);
                return Ok(());
            }
            Some(Err(e)) if !implied && e.kind() == io::ErrorKind::NotFound && (self.o.ignore_missing || self.o.delete_missing) => {
                if self.o.delete_missing {
                    let gone = Entry { name, ..Entry::default() };
                    if self.fits(&gone) {
                        self.write(&gone, root, files)?;
                    }
                }
                return Ok(());
            }
            Some(Err(e)) => {
                self.lost(if implied { "stat" } else { "link_stat" }, &full, &e);
                return Ok(());
            }
            // What the module leaves out if it cannot be read is not there for somebody who names it either.
            Some(Ok(look)) if self.o.only_readable && !implied && full != b"/" && !self.can_read(root, &name, &look) => {
                self.lost("link_stat", &full, &crate::wall::nothing());
                return Ok(());
            }
            Some(Ok(look)) => look,
        };
        if look.is_folder() && !implied && !self.o.takes_folders() {
            if self.o.info[info::NONREG] > 0 {
                self.say.line(format_args!("skipping directory {}", Shown(&name)));
            }
            return Ok(());
        }
        if !implied && name != b"." && !self.takes(root, scope.as_ref(), &name, look.is_folder()) {
            return Ok(());
        }
        let within = !implied && name == b"." || look.is_folder() && !implied && contents && (self.o.recursive || self.o.is_relative());
        let flags = match () {
            () if !look.is_folder() => 0,
            () if within => flag::TOP,
            () if implied => flag::TOP | flag::SAME_MAJOR,
            () => flag::SAME_MAJOR,
        };
        // The file system that -x keeps to is the one of what was named.
        if self.o.one_system > 0 && within && look.dev != self.roots[usize::from(root)].dev {
            let at = &self.roots[usize::from(root)];
            let tree = at.tree.again().map_err(|_| Quit::new(3, "flist.c(2905)"))?;
            let at = Root { tree, shown: at.shown.clone(), scope: at.scope.clone(), inside: at.inside, dev: look.dev, rooted: at.rooted };
            root = self.next_root()?;
            self.roots.push(at);
        }
        tell!(self.o, self.say, FLIST 2, "[sender] make_file({},*,0)", Shown(&name));
        let Some(entry) = self.entry(root, &name, &look, flags, files)? else { return Ok(()) };
        self.write(&entry, root, files)?;
        self.stamp(&look, files);
        // In parts, what a folder holds comes in its own list, but for the top itself.
        if within && (name == b"." || !self.parts) {
            let scope = self.enter(root, &name, scope)?;
            self.contents(root, &name, scope, files, !self.parts && self.o.recursive)?;
        }
        Ok(())
    }
    fn enter(&self, root: u16, name: &[u8], scope: Option<Arc<Scope>>) -> Result<Option<Arc<Scope>>, Quit> {
        if self.o.debug.has(debug::FILTER, 2) {
            let path = self.roots[usize::from(root)].tree.full(name);
            self.say.line(format_args!("[sender] pushing local filters for {}/", Shown(&path)));
        }
        if !self.o.rules.has_files() {
            return Ok(None);
        }
        let path = self.roots[usize::from(root)].tree.full(name);
        self.o.rules.enter(scope.as_ref(), &path, name)
    }
    /// Whether a file with rules that count here could not be read. It may keep something to itself, so nothing of
    /// what it counts for is sent.
    fn is_blind(&mut self, scope: Option<&Arc<Scope>>) -> bool {
        let mut blind = false;
        for (path, number) in scope.into_iter().flat_map(|scope| scope.unread()) {
            blind = true;
            if self.unread.insert(path.clone()) {
                self.failed(IO_ANY);
                self.say.lost("sender", "open filter file", Some(path), &io::Error::from_raw_os_error(*number));
            }
        }
        blind
    }
    /// List what is in the folder NAME, and if it is DEEP also what is in the folders there.
    fn contents(
        &mut self, root: u16, name: &[u8], scope: Option<Arc<Scope>>, files: &mut Files, deep: bool,
    ) -> Result<(), Quit> {
        if self.is_blind(scope.as_ref()) {
            return Ok(());
        }
        let tree = &mut self.roots[usize::from(root)].tree;
        let mut names: Vec<Vec<u8>> = Vec::new();
        let read = tree.folder(name).and_then(|dir| {
            let dir = bu_sys::Entry { parent: Some(dir), name: path(b".") }.open_read(true, true)?;
            bu_sys::Directory::new(dir)?.visit(|name, _, _| {
                if name != "." && name != ".." {
                    names.push(name.as_encoded_bytes().to_vec());
                }
                Ok(true)
            })
        });
        if let Err(e) = read {
            let full = tree.full(name);
            self.lost("opendir", &full, &e);
        }
        let mut below = Vec::new();
        let mut path = Vec::new();
        for base in names {
            path.clear();
            if name != b"." {
                path.extend_from_slice(name);
                path.push(b'/');
            }
            path.extend_from_slice(&base);
            let look = match self.look(root, &path, false) {
                None => {
                    self.no_referent(root, scope.as_ref(), &path);
                    continue;
                }
                Some(Err(e)) => {
                    let tree = &mut self.roots[usize::from(root)].tree;
                    if tree.hides(&path, false) || tree.hides(&path, true) {
                        continue;
                    }
                    if self.takes(root, scope.as_ref(), &path, false) {
                        let full = self.roots[usize::from(root)].tree.full(&path);
                        self.lost("readlink_stat(", &full, &e);
                    }
                    continue;
                }
                Some(Ok(look)) => look,
            };
            if !self.takes(root, scope.as_ref(), &path, look.is_folder()) {
                continue;
            }
            if self.o.only_readable && !self.can_read(root, &path, &look) {
                continue;
            }
            // Another file system begins here.
            let other = self.o.one_system > 0 && look.is_folder() && look.dev != self.roots[usize::from(root)].dev;
            if other && self.o.one_system > 1 {
                continue;
            }
            let flags = if other || look.is_folder() && !self.o.recursive { flag::SAME_MAJOR } else { 0 };
            tell!(self.o, self.say, FLIST 2, "[sender] make_file({},*,2)", Shown(&path));
            let Some(entry) = self.entry(root, &path, &look, flags, files)? else { continue };
            self.write(&entry, root, files)?;
            self.stamp(&look, files);
            if deep && look.is_folder() && !other {
                below.push(path.clone());
            }
        }
        for path in below {
            let scope = self.enter(root, &path, scope.clone())?;
            self.contents(root, &path, scope, files, deep)?;
        }
        self.out.bulk()
    }

    /// Whether this user may read NAME, a file or a folder.
    fn can_read(&mut self, root: u16, name: &[u8], look: &Look) -> bool {
        let tree = &mut self.roots[usize::from(root)].tree;
        let refused = |e: io::Error| e.kind() == io::ErrorKind::PermissionDenied;
        match () {
            () if look.is_file() => !open(tree, name, self.o).is_err_and(refused),
            () if look.is_folder() => !tree.at(name, |entry| entry.open_read(false, true)).is_err_and(refused),
            () => true,
        }
    }
    /// Describe a file as it is sent.
    fn entry(&mut self, root: u16, name: &[u8], look: &Look, flags: u32, files: &Files) -> Result<Option<Entry>, Quit> {
        let (o, a) = (self.o, self.a);
        self.whole = true;
        let tree = &mut self.roots[usize::from(root)].tree;
        let (mut mode, mut size) = (look.mode, look.size);
        if o.copy_devices && look.is_device() {
            // It goes as a file with all that is in it. One that has no size, such as a terminal, has nothing.
            let end = open(tree, name, o).and_then(|mut file| io::Seek::seek(&mut file, io::SeekFrom::End(0)));
            (mode, size) = (list::FILE | mode & 0o7777, end.ok().and_then(|end| i64::try_from(end).ok()).unwrap_or(0));
        }
        let mut e = Entry {
            flags,
            name: name.to_vec(),
            size,
            time: look.time,
            nanos: i32::try_from(look.nanos).unwrap_or(0),
            mode,
            atime: if o.atimes > 0 { look.atime } else { 0 },
            uid: look.uid,
            gid: look.gid,
            device: look.device,
            ..Entry::default()
        };
        if o.fake_super {
            crate::fake::read(tree, name, &mut e);
        }
        e.mode = o.chmod.of(e.mode);
        if e.kind() == list::LINK {
            let target = match look.is_link() {
                true => tree.at(name, |entry| entry.read_link(TARGET)),
                false => tree.at(name, |entry| entry.open_read_nofollow()).and_then(|file| {
                    let mut target = Vec::new();
                    file.take(TARGET as u64).read_to_end(&mut target).map(|_| target)
                }),
            };
            match target {
                Ok(target) => {
                    let munged = target.strip_prefix(MUNGED).filter(|_| o.munge_links);
                    e.target = munged.unwrap_or(&target).into();
                }
                Err(error) => {
                    let full = tree.full(name);
                    self.lost("readlink", &full, &error);
                    return Ok(None);
                }
            }
        }
        if let Some(convert) = o.convert {
            let full = || convert::shown(&absolute(&self.roots[usize::from(root)].tree.full(name)), o.server);
            let what = match (convert.out(name), convert.out(&e.target)) {
                (Err(why), _) => Some((format!("filename: {}", convert::shown(name, o.server)), why)),
                (_, Err(why)) if e.kind() == list::LINK && a.protocol >= 30 => Some((format!("symlink data for: \"{}\"", full()), why)),
                _ => None,
            };
            if let Some((what, why)) = what {
                self.failed(IO_ANY);
                self.say.error(format!("[sender] cannot convert {what} ({why})\n").as_bytes());
                return Ok(None);
            }
        }
        if !self.fits(&e) {
            return Ok(None);
        }
        let tree = &mut self.roots[usize::from(root)].tree;
        if o.checksum && e.kind() == list::FILE {
            let sum = open(tree, name, o).and_then(|file| content_sum(a.list_sum, file, e.size.unsigned_abs(), &mut self.bytes));
            self.whole &= sum.is_ok();
            e.sum = sum.unwrap_or_default();
        }
        let named = self.parts && !o.numeric;
        if o.acls && e.kind() != list::LINK || o.xattrs > 0 {
            let (dir, base) = Tree::split(name);
            match tree.held(dir).cloned().and_then(|dir| attrs::reach(&dir, base, || tree.full(name))) {
                Ok(at) => {
                    if o.acls && e.kind() != list::LINK {
                        let other = attrs::through(o, &at, || tree.full(name));
                        self.acls(other.as_ref().unwrap_or(&at), (root, name), named, &mut e);
                    }
                    if o.xattrs > 0 {
                        self.xattrs(&at, (root, name), &mut e);
                    }
                }
                Err(error) => self.half("get_acl: sys_acl_get_file", (root, name), &error),
            }
        }
        if o.owner && !o.numeric {
            let (user, new) = self.users.of(true, e.uid);
            e.user = user.filter(|_| new && named).cloned();
        }
        if o.group && !o.numeric {
            let (group, new) = self.groups.of(false, e.gid);
            e.group = group.filter(|_| new && named).cloned();
        }
        if self.roots[usize::from(root)].rooted {
            e.name.insert(0, b'/');
        }
        if o.hard_links && e.kind() != list::FOLDER && (a.protocol >= 28 || e.kind() == list::FILE) {
            let id = (look.dev, look.inode);
            if a.protocol < 30 {
                let number = (look.dev.cast_signed().wrapping_add(1), look.inode.cast_signed());
                e.link = (a.protocol < 28 || look.links > 1).then_some(number);
            } else if look.links > 1 {
                e.flags |= flag::LINKED;
                match self.links.get(&id) {
                    Some(first) => e.link = Some((0, i64::from(*first))),
                    None => {
                        let index = files.end();
                        self.links.insert(id, index);
                        e.flags |= flag::FIRST_LINK;
                        e.link = Some((0, i64::from(index)));
                    }
                }
            }
        }
        Ok(Some(e))
    }
    /// Something of a file besides its data could not be read.
    fn half(&mut self, what: &str, (root, name): (u16, &[u8]), e: &io::Error) {
        self.whole = false;
        self.failed(IO_ANY);
        self.say.lost("sender", what, Some(&self.roots[usize::from(root)].tree.full(name)), e);
    }
    fn acls(&mut self, at: &attrs::At, whose: (u16, &[u8]), named: bool, e: &mut Entry) {
        let folder = e.is_folder();
        for default in [false, true].into_iter().take(1 + usize::from(folder)) {
            let found = if self.o.fake_super { Ok(crate::fake::acl(at, default)) } else { attrs::acl(at, default) };
            let mut acl = match found {
                Ok(acl) => acl,
                Err(error) => {
                    self.half("get_acl: sys_acl_get_file", whose, &error);
                    continue;
                }
            };
            // The rights of the group are told where the mode does not say the same.
            if !default && acl.group == Some(attrs::bits(e.mode, 3)) && acl != Default::default() {
                acl.group = None;
            }
            for one in acl.named.iter_mut().filter(|_| !self.o.numeric) {
                let names = if one.is_user { &mut self.users } else { &mut self.groups };
                let (name, new) = names.of(one.is_user, one.id);
                one.name = name.filter(|_| new && named).cloned();
            }
            *if default { &mut e.attrs.default } else { &mut e.attrs.access } = Some(Arc::new(acl));
        }
    }
    fn xattrs(&mut self, at: &attrs::At, whose: (u16, &[u8]), e: &mut Entry) {
        let takes = |name: &[u8]| self.o.rules.attribute(Side::Sender, name) != Some(false);
        let found = attrs::xattrs(at, self.o.xattrs > 1, takes).unwrap_or_else(|error| {
            self.half("rsync_xal_get: llistxattr", whose, &error);
            Vec::new()
        });
        let mut all = Vec::new();
        for (name, value) in found {
            let size = value.len();
            if name.len() > LONGEST_XATTR || size > LARGEST_VALUE {
                self.whole = false;
                self.failed(IO_ANY);
                let full = self.roots[usize::from(whose.0)].tree.full(whose.1);
                let text = format!("rsync: [sender] {} has an extended attribute that is too long to be sent\n", Full(&full));
                self.say.error(text.as_bytes());
                continue;
            }
            let value = if size > SHORT_VALUE { short_sum(&value) } else { value };
            all.push(Xattr { name, size, value });
        }
        e.attrs.xattrs = all.into();
    }
    /// Whether the name can be told. One that is too long is left out, which is told here.
    fn fits(&self, e: &Entry) -> bool {
        let name = match self.o.convert {
            None => Cow::Borrowed(&e.name[..]),
            some => Cow::Owned(convert::out(some, e.name.clone())),
        };
        let longest = name.split(|b| *b == b'/').map(<[u8]>::len).max().unwrap_or(0);
        // A slash can come ahead of it.
        if name.len() < list::LONGEST_NAME && longest <= list::LONGEST_PART {
            return true;
        }
        self.failed(IO_ANY);
        self.say.error(format!("rsync: [sender] the name is too long to be sent: \"{}\"\n", Shown(&e.name)).as_bytes());
        false
    }
    fn write(&mut self, e: &Entry, root: u16, files: &mut Files) -> Result<(), Quit> {
        let (a, start) = (self.a, files.start);
        let writer = &mut self.writer;
        match self.o.convert {
            None => self.out.put(|w| writer.write(w, a, start, e)),
            Some(convert) => {
                let mut e = e.clone();
                e.name = convert::out(Some(convert), e.name);
                if a.protocol >= 30 {
                    e.target = convert::out(Some(convert), e.target.to_vec()).into();
                }
                self.out.put(|w| writer.write(w, a, start, &e));
            }
        }
        self.say.count(files.items.len());
        if let (true, Some((_, first))) = (e.flags & (flag::FIRST_LINK | flag::LINKED) == flag::LINKED, e.link) {
            tell!(self.o, self.say, HLINK 1, "[sender] #{} hard-links #{first}", files.end());
        }
        let text = "rsync: a list with more names than can be counted";
        files.add(e).ok_or_else(|| Quit::saying(22, "flist.c(2905)", text))?.root = root;
        Ok(())
    }
    /// Keep what the last file was, if it goes when it has arrived. One that was not read as a whole never goes.
    fn stamp(&self, look: &Look, files: &mut Files) {
        if self.o.remove_source && !look.is_folder() && self.whole {
            files.stamp(*look);
        }
    }

    /// Write the end of FILES, and keep it for the receiver's questions.
    fn end_list(&mut self, mut files: Files) -> Result<(), Quit> {
        let error = self.say.io_error.load(Relaxed);
        self.error = error;
        let a = self.a;
        let told = if a.protocol >= 30 { error.cast_signed() } else { 0 };
        if !self.out.put(|w| Lists::end(w, a, told)) {
            self.out.message(kind::IO_ERROR, &error.to_le_bytes());
        }
        files.sort(a.protocol, self.o.convert.is_some());
        files.tell(self.o, self.say, "sender", |file, _| Shown(&self.roots[usize::from(file.root)].shown).to_string());
        self.last_end = files.end();
        files.ahead = self.count;
        self.count += files.items.len();
        let mut pending: Vec<Pending> = Vec::new();
        let mut numbers = files.numbers(self.folders).into_iter();
        for file in &files.items {
            (self.listed)(file);
            self.size = self.size.saturating_add(if file.is_file() || file.is_link() { file.size.unsigned_abs() } else { 0 });
            if !file.is_folder() {
                continue;
            }
            let number = numbers.next().map_or(0, |(_, number)| number);
            self.folders += 1;
            let top = files.base(file) == b"." && files.dir(file).is_empty();
            if !self.parts || top {
                continue;
            }
            let name = files.name(file);
            // Each folder has a list of its own, even if it stays empty.
            let scope = self.scope(file.root, &name)?;
            match pending.last_mut() {
                Some(last) if file.has(mark::DOUBLE) && last.own.0 == name => {
                    // The same folder can be named twice.
                    if !file.has(mark::EMPTY) && last.from.iter().all(|(root, _)| *root != file.root) {
                        last.from.push((file.root, scope));
                    }
                }
                _ => {
                    let from = if file.has(mark::EMPTY) { Vec::new() } else { vec![(file.root, scope)] };
                    pending.push(Pending { number, own: (name, file.clone()), extra: files.extra(file).cloned(), from });
                }
            }
        }
        pending.reverse();
        self.pending.append(&mut pending);
        self.lists.push_back(files);
        Ok(())
    }
    /// Whether there are lists that were not sent yet.
    pub fn has_more(&self) -> bool {
        !self.pending.is_empty()
    }
    /// The receiver is at list N, and not before it.
    pub fn reached(&mut self, n: usize) {
        self.at = self.lists.get(n).map_or(self.at, |list| self.at.max(list.ahead + list.items.len()));
    }
    /// Send further lists, as long as not too much waits. The receiver ends no list before it knows what comes behind it, so
    /// the next one goes however long this one is, and that there are no more is told at once.
    pub fn more(&mut self) -> Result<(), Quit> {
        self.reached(0);
        while !self.told_all && (self.count - self.at < ENOUGH || self.pending.is_empty()) {
            let Some(next) = self.pending.pop() else {
                self.told_all = true;
                tell!(self.o, self.say, FLIST 3, "[sender] flist_eof=1");
                let sent = &mut self.sent;
                self.out.put(|w| sent.write(w, NO_MORE_LISTS));
                break;
            };
            let sent = &mut self.sent;
            self.out.put(|w| sent.write(w, LIST_OF - number(next.number)));
            let mut files = Files::new(self.last_end + 1, next.number, self.sum_size());
            for it in self.named.remove(&next.own.0).unwrap_or_default() {
                let scope = self.scope(it.root, &it.name)?;
                self.take(it, scope, &mut files)?;
            }
            for (root, scope) in next.from {
                let scope = self.enter(root, &next.own.0, scope)?;
                self.contents(root, &next.own.0, scope, &mut files, false)?;
            }
            (files.own, files.own_extra) = (Some(next.own), next.extra);
            self.end_list(files)?;
        }
        self.out.bulk()
    }
    /// The names of users and groups behind a list of one piece.
    fn tell_ids(&mut self) {
        let (o, a) = (self.o, self.a);
        let error = self.error;
        self.out.put(|w| {
            for (wanted, users, names) in
                [(o.owner || o.acls, true, &self.users), (o.group || o.acls, false, &self.groups)]
            {
                if !wanted || o.numeric {
                    continue;
                }
                let number = |w: &mut Writer, id: u32| {
                    if a.protocol >= 30 { w.varint(id.cast_signed()) } else { w.int(id.cast_signed()) }
                };
                for (id, name) in names.all().filter(|(id, _)| *id != 0) {
                    number(w, id);
                    w.short_string(name);
                }
                number(w, 0);
                if a.has(can::ID0) {
                    w.short_string(&ids::name(users, 0).unwrap_or_default());
                }
            }
            if a.protocol < 30 {
                w.int(error.cast_signed());
            }
        });
    }
    /// Tell of an error that came up since the last list.
    pub fn tell_error(&mut self) {
        let error = self.say.io_error.load(Relaxed);
        if error != self.error && self.a.protocol >= 30 {
            self.error = error;
            self.out.message(kind::IO_ERROR, &error.to_le_bytes());
        }
    }
}
/// The sum that stands for a long value.
pub fn short_sum(value: &[u8]) -> Vec<u8> {
    let mut sum = Running::new(Sum::Md5);
    sum.add(value);
    sum.finish()
}
/// Open a file for its data.
pub fn open(tree: &mut Tree, name: &[u8], o: &Options) -> io::Result<std::fs::File> {
    let through = o.copy_links || o.copy_unsafe;
    let full = if through && (crate::wall::stands() || tree.confined) { Some(tree.full(name)) } else { None };
    let file = match full {
        Some(full) if tree.confined => crate::trust::open(&full, crate::trust::Want::Inner),
        Some(full) => crate::wall::find(&full, true, false)?.entry().open_read_nofollow(),
        None => tree.at(name, |entry| if through { entry.open_read(true, false) } else { entry.open_read_nofollow() }),
    }?;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if o.reads_unseen {
        // Only the owner of a file may ask for that. Its time of access changes when it is read, not before.
        let _ = bu_sys::change_status(std::os::fd::AsFd::as_fd(&file), bu_sys::OpenFlags::NOATIME.cast_signed(), 0);
    }
    Ok(file)
}
