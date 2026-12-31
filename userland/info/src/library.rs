//! Finding manuals: INFOPATH, the names a manual's file can have, the "dir"
//! menus, and the way from a menu entry or a reference to a node.
use crate::manual::{is_menu, names_utf8, parts, Manual, Node, Page, Reference, Shape};
use crate::pages::PAGES;
use bu_bytes::Charset;
use bu_sys::Entry;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

const DEFAULT: [&str; 3] = ["/usr/local/share/info", "/usr/share/info", "."];
const SUFFIXES: [&str; 4] = ["", ".info", "-info", ".inf"];
const COMPRESSED: [&str; 6] = ["", ".gz", ".xz", ".bz2", ".zst", ".lzma"];

pub struct Library {
    path: Vec<PathBuf>,
    open: RefCell<HashMap<PathBuf, Rc<Manual>>>,
    /// How nodes show.
    pub shape: Rc<Cell<Shape>>,
    /// Whether a manual is looked for only on the path, and not beside the one that names it.
    pub by_path: Cell<bool>,
}

/// A node on view, and the byte of its page to go to.
#[derive(Clone)]
pub struct Place {
    pub source: Source,
    pub point: usize,
}

#[derive(Clone)]
pub enum Source {
    /// The menu of every manual.
    Directory,
    Node(Rc<Manual>, usize),
}

impl Place {
    pub fn node(manual: &Rc<Manual>, node: usize) -> Self {
        Self {
            source: Source::Node(manual.clone(), node),
            point: 0,
        }
    }

    pub fn page(&self, library: &Library) -> Page {
        match &self.source {
            Source::Directory => library.directory(),
            Source::Node(manual, node) => manual.page(*node),
        }
    }

    /// The node in the form of the reference's messages.
    pub fn name(&self) -> String {
        match &self.source {
            Source::Directory => "(dir)Top".into(),
            Source::Node(manual, node) => {
                format!("({}){}", manual.file, manual.nodes[*node].name)
            }
        }
    }

    pub fn same_node(&self, other: &Self) -> bool {
        match (&self.source, &other.source) {
            (Source::Directory, Source::Directory) => true,
            (Source::Node(a, i), Source::Node(b, j)) => {
                // Manual pages all have the same path.
                i == j && a.path == b.path && a.nodes[*i].name == b.nodes[*j].name
            }
            _ => false,
        }
    }

    pub fn manual(&self) -> Option<&Rc<Manual>> {
        match &self.source {
            Source::Directory => None,
            Source::Node(manual, _) => Some(manual),
        }
    }
}

/// The most that all files of a manual can have, many times what the largest ones do. A menu
/// can name any file, and a small one can unpack to a very large one.
const MOST: usize = 64 << 20;

/// Text that has a limit.
struct Text {
    bytes: Vec<u8>,
    room: usize,
}

impl Write for Text {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.room - self.bytes.len() {
            let message = format!("Larger than {} MiB", MOST >> 20);
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, message));
        }
        self.bytes.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The text of a manual's file, whatever compressed it.
fn read(path: &Path, room: usize) -> io::Result<Vec<u8>> {
    let entry = Entry {
        parent: None,
        name: path,
    };
    let empty = || Text {
        bytes: Vec::new(),
        room,
    };
    let mut data = empty();
    // Without a wait for what a file of the system may have later.
    io::copy(&mut entry.open_read(true, false)?, &mut data)?;
    let data = data.bytes;
    let mut text = empty();
    match data.as_slice() {
        [0x1f, 0x8b, ..] => {
            let mut work = bu_flate::Work::default();
            bu_flate::decode(&mut &data[..], &mut text, bu_flate::Format::Gzip, &mut work)?;
        }
        [b'B', b'Z', b'h', ..] => {
            bu_bzip2::decode(&data[..], &mut text, &mut bu_bzip2::Meter::default()).map_err(
                |e| match e {
                    bu_bzip2::DecodeError::Io(e) => e,
                    _ => io::Error::new(io::ErrorKind::InvalidData, "Damaged bzip2 data"),
                },
            )?;
        }
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] | [0x5d, 0, 0, ..] => {
            let options = bu_xz::Options {
                memory: 4 * MOST,
                ..bu_xz::Options::default()
            };
            bu_xz::decode(&data[..], &mut text, options, &mut bu_xz::Meter::default())?;
        }
        [0x28, 0xb5, 0x2f, 0xfd, ..] => bu_zstd::cat(&data[..], &mut text)?,
        _ => return Ok(data),
    }
    Ok(text.bytes)
}

/// "(file)node" in its two parts. Without a file, all of it is the node.
pub fn split(target: &str) -> (Option<&str>, &str) {
    target
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .map_or((None, target), |(file, node)| (Some(file), node.trim()))
}

/// Find a menu entry by its label, or by the start of one, in any case.
pub fn entry<'a>(
    entries: impl Iterator<Item = &'a Reference> + Clone,
    word: &str,
) -> Option<&'a Reference> {
    let word = word.to_lowercase();
    let mut labels = entries.clone();
    labels.find(|r| r.label.to_lowercase() == word).or_else(|| {
        entries
            .clone()
            .find(|r| r.label.to_lowercase().starts_with(&word))
    })
}

impl Library {
    /// `first` comes before INFOPATH. An empty name in INFOPATH stands for the
    /// default directories, and so does an INFOPATH that is unset.
    pub fn new(first: &[&OsStr], variable: Option<&OsStr>) -> Self {
        Self::with(first, variable, &DEFAULT)
    }

    /// The same with other default directories, or none.
    pub fn with(first: &[&OsStr], variable: Option<&OsStr>, usual: &[&str]) -> Self {
        let mut path: Vec<PathBuf> = first.iter().map(PathBuf::from).collect();
        let list = variable.map_or(&b""[..], OsStr::as_bytes);
        for name in list.split(|&b| b == b':') {
            if name.is_empty() {
                path.extend(usual.iter().map(PathBuf::from));
            } else {
                path.push(OsStr::from_bytes(name).into());
            }
        }
        let mut seen = Vec::new();
        path.retain(|p| {
            !seen.contains(p) && {
                seen.push(p.clone());
                true
            }
        });
        Self {
            path,
            open: RefCell::default(),
            shape: Rc::default(),
            by_path: Cell::default(),
        }
    }

    /// The file for a name in a directory.
    fn file(directory: &Path, name: &str) -> Option<PathBuf> {
        let names = SUFFIXES.iter().flat_map(|suffix| {
            COMPRESSED
                .iter()
                .map(move |compressed| format!("{name}{suffix}{compressed}"))
        });
        names.map(|name| directory.join(name)).find(|p| p.is_file())
    }

    /// The files for a manual's name along the path, one for each directory. A
    /// name with a slash is a path itself.
    pub fn find(&self, name: &str) -> Vec<PathBuf> {
        if name.is_empty() {
            return Vec::new();
        }
        if name.contains('/') {
            return Self::file(Path::new(""), name).into_iter().collect();
        }
        self.path
            .iter()
            .filter_map(|directory| Self::file(directory, name))
            .map(|path| match path.as_os_str().as_bytes()[0] {
                b'/' | b'.' => path,
                _ => Path::new(".").join(path),
            })
            .collect()
    }

    pub fn load(&self, path: &Path) -> io::Result<Rc<Manual>> {
        if let Some(manual) = self.open.borrow().get(path) {
            return Ok(manual.clone());
        }
        let text = read(path, MOST)?;
        let mut room = MOST - text.len();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = COMPRESSED[1..]
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix))
            .unwrap_or(&name)
            .to_string();
        let split = parts(&text);
        let plain = Charset::of_locale() == Charset::Bytes && names_utf8(&text);
        let mut manual = Manual::new(path.to_path_buf(), name, text);
        manual.plain = plain;
        manual.shape = self.shape.clone();
        for part in split {
            // The parts are beside the first file, compressed as it is.
            let directory = path.parent().unwrap_or(Path::new(""));
            let part = COMPRESSED
                .iter()
                .map(|suffix| directory.join(format!("{part}{suffix}")))
                .find(|path| path.is_file());
            if let Some(part) = part {
                let text = read(&part, room)?;
                room -= text.len();
                manual.append(&text);
            }
        }
        if manual.nodes.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Not an Info file",
            ));
        }
        let manual = Rc::new(manual);
        let mut open = self.open.borrow_mut();
        open.insert(path.to_path_buf(), manual.clone());
        Ok(manual)
    }

    /// The manual with a name. One beside `near`, which refers to it, is first.
    pub fn manual(&self, name: &str, near: Option<&Manual>) -> Option<Rc<Manual>> {
        if let Some(near) = near.filter(|near| near.file != PAGES) {
            if name == near.file || name == near.short_name() {
                return self.load(&near.path).ok();
            }
            let folder = near.path.parent().filter(|_| !self.by_path.get());
            let beside = folder.and_then(|d| Self::file(d, name));
            if let Some(manual) = beside.and_then(|path| self.reach(&path)) {
                return Some(manual);
            }
        }
        let mut found = self.find(name).into_iter();
        found.find_map(|path| self.reach(&path)).or_else(|| {
            // One that --file named can be in no directory of the path.
            let open = self.open.borrow();
            let named = |m: &&Rc<Manual>| m.file == name || m.short_name() == name;
            open.values().filter(named).min_by_key(|m| &m.path).cloned()
        })
    }

    /// The manual that a name leads to. A file that is open under another path is that
    /// manual, or one that names itself by longer and longer paths would have no end.
    fn reach(&self, path: &Path) -> Option<Rc<Manual>> {
        let id = |path: &Path| fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        let same =
            |other: &&PathBuf| other.file_name() == path.file_name() && id(other) == id(path);
        let open = self.open.borrow().keys().filter(same).min().cloned();
        self.load(open.as_deref().unwrap_or(path)).ok()
    }

    /// The files that have the menu of manuals.
    fn directories(&self) -> impl Iterator<Item = Rc<Manual>> + '_ {
        self.path
            .iter()
            .filter_map(|p| Self::file(p, "dir"))
            .filter_map(|path| self.load(&path).ok())
    }

    /// The first of them as it is, which is what the reference prints.
    pub fn first_directory(&self) -> Option<Vec<u8>> {
        let manual = self.directories().next()?;
        Some(manual.printed(manual.top()))
    }

    /// One menu from all of them.
    pub fn directory(&self) -> Page {
        let mut text = b"File: dir,  Node: Top\n\n\
            The manuals on this system. Move to one with TAB, and press RET to read it.\n\
            Type q to quit, H for a list of keys, and mNAME RET to read the manual NAME.\n\n\
            * Menu:\n"
            .to_vec();
        let mut seen = std::collections::HashSet::new();
        for manual in self.directories() {
            let node = manual.printed(manual.top());
            let mut lines = node.split_inclusive(|&b| b == b'\n');
            lines.find(|line| is_menu(line));
            // An entry that another file has is left out, with its text.
            let mut kept = true;
            for line in lines {
                if !line.starts_with(b" ") {
                    kept = !line.starts_with(b"* ") || seen.insert(line.to_vec());
                }
                if kept {
                    text.extend_from_slice(line);
                }
            }
            if !text.ends_with(b"\n") {
                text.push(b'\n');
            }
        }
        Page::shaped(&text, false, self.shape.get())
    }

    pub fn has_directory(&self) -> bool {
        self.directories().next().is_some()
    }

    /// The place that a target means, in the manual that has it.
    pub fn go(&self, target: &str, from: Option<&Rc<Manual>>) -> Option<Place> {
        let (file, node) = split(target);
        let manual = match file {
            Some("dir") => {
                return Some(Place {
                    source: Source::Directory,
                    point: 0,
                })
            }
            Some(PAGES) => return self.pages(node),
            Some(file) => self.manual(file, from.map(Rc::as_ref))?,
            None => from?.clone(),
        };
        if node.is_empty() {
            return Some(Place::node(&manual, manual.top()));
        }
        let (node, point) = manual.locate(node)?;
        Some(Place {
            source: Source::Node(manual, node),
            point,
        })
    }

    /// The manual pages of a name.
    pub fn pages(&self, name: &str) -> Option<Place> {
        let key = Path::new(PAGES).join(name);
        let known = self.open.borrow().get(&key).cloned();
        let manual = match known {
            Some(manual) => manual,
            None => {
                let manual = Rc::new(crate::pages::read(name)?);
                self.open.borrow_mut().insert(key, manual.clone());
                manual
            }
        };
        Some(Place::node(&manual, 0))
    }

    /// Follow a menu entry or a cross reference.
    pub fn follow(&self, reference: &Reference, from: Option<&Rc<Manual>>) -> Option<Place> {
        let mut place = self.go(&reference.target, from)?;
        if let (Some(line), Source::Node(manual, node)) = (reference.line, &place.source) {
            place.point = manual.line(*node, line);
        }
        Some(place)
    }

    /// Follow menu entries by name. An error has the last place reached, and
    /// the word that is not there. A word alone can also name an index entry.
    pub fn walk(&self, start: Place, words: &[String]) -> Result<Place, (Place, String)> {
        let mut place = start;
        for word in words {
            let page = place.page(self);
            let manual = place.manual();
            // A word alone can be an index entry too. One in the same letters
            // counts before the start of a menu entry, and the start of one after.
            let indexed: Vec<_> = match manual {
                Some(manual) if words.len() == 1 => {
                    index(manual).into_iter().map(|(r, _)| r).collect()
                }
                _ => Vec::new(),
            };
            let menu: Vec<_> = page.menu().collect();
            let whole = |r: &&Reference| r.label.to_lowercase() == word.to_lowercase();
            let next = menu
                .iter()
                .copied()
                .find(whole)
                .or_else(|| indexed.iter().find(|r| r.label == *word))
                .or_else(|| entry(menu.iter().copied(), word))
                .and_then(|r| self.follow(r, manual))
                .or_else(|| entry(indexed.iter(), word).and_then(|r| self.follow(r, manual)));
            match next {
                Some(next) => place = next,
                None => return Err((place, word.clone())),
            }
        }
        Ok(place)
    }

    /// The place of the first index entry for a text.
    pub fn look_up(&self, manual: &Rc<Manual>, text: &str) -> Option<Place> {
        let entries = matching(manual, text);
        let mut places = entries.iter().map(|(r, _)| self.follow(r, Some(manual)));
        places.next()?
    }

    /// The node on the options of a program. From the top of its manual, or from another
    /// node, it is as far as entries of menus that speak of them lead.
    pub fn usage(&self, first: &Place, program: &str) -> Option<Place> {
        let manual = first.manual()?;
        let at = |node| Place::node(manual, node);
        let is_top = first.same_node(&at(manual.top()));
        let named = is_top.then(|| invocation(manual, program)).flatten();
        let mut places = vec![named.map_or_else(|| first.clone(), at)];
        while let Some(place) = places.last() {
            let page = place.page(self);
            let next = on_options(&page.menu().collect::<Vec<_>>(), program);
            let next = next.and_then(|r| self.follow(r, place.manual()));
            match next.filter(|next| !places.iter().any(|p| p.same_node(next))) {
                Some(next) => places.push(next),
                None => break,
            }
        }
        places.pop().filter(|place| !place.same_node(first))
    }

    /// The index entries of all manuals that have a text: the node of each, and its label.
    pub fn apropos(&self, text: &str) -> Vec<(String, String)> {
        let wanted = text.to_lowercase();
        let mut found = Vec::new();
        for manual in self.manuals() {
            for (entry, _) in index(&manual) {
                if entry.label.to_lowercase().contains(&wanted) {
                    let target = match split(&entry.target) {
                        (Some(_), _) => entry.target,
                        (None, node) => format!("({}){node}", manual.short_name()),
                    };
                    found.push((target, entry.label));
                }
            }
        }
        found
    }

    /// The manuals that the menus name.
    pub fn manuals(&self) -> Vec<Rc<Manual>> {
        let mut found: Vec<Rc<Manual>> = Vec::new();
        for entry in self.directory().menu() {
            if let Some(manual) = split(&entry.target)
                .0
                .and_then(|file| self.manual(file, None))
            {
                if !found.iter().any(|m| m.path == manual.path) {
                    found.push(manual);
                }
            }
        }
        found
    }
}

/// Manuals from before the mark for an index have only the name.
fn is_index(node: &Node, page: &Page) -> bool {
    page.index || node.name.to_lowercase().ends_with("index")
}

/// The first index of a manual.
pub fn first_index(manual: &Rc<Manual>) -> Option<Place> {
    let mut nodes = manual.nodes.iter().enumerate();
    let (node, _) = nodes.find(|(i, node)| is_index(node, &manual.page(*i)))?;
    Some(Place::node(manual, node))
}

/// The entries of a manual's indices, each with its index's name.
pub fn index(manual: &Manual) -> Vec<(Reference, String)> {
    let mut entries = Vec::new();
    for (i, node) in manual.nodes.iter().enumerate() {
        let page = manual.page(i);
        if is_index(node, &page) {
            entries.extend(page.menu().map(|r| (r.clone(), node.name.clone())));
        }
    }
    entries
}

/// Whether an entry is the text. " <2>" after it only tells it from another.
pub fn is_text(label: &str, text: &str) -> bool {
    label.strip_prefix(text).is_some_and(|after| {
        let number = after.strip_prefix(" <").and_then(|n| n.strip_suffix('>'));
        after.is_empty() || number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The index entries that have a text: first those that are the text, then
/// those that start with it, both in the same letters, and then the others that
/// have it in any.
pub fn matching(manual: &Manual, text: &str) -> Vec<(Reference, String)> {
    let wanted = text.to_lowercase();
    let rank = |label: &str| match () {
        () if is_text(label, text) => 0,
        () if label.starts_with(text) => 1,
        () => 2,
    };
    let mut found = index(manual);
    found.retain(|(r, _)| r.label.to_lowercase().contains(&wanted));
    if !text.is_empty() {
        found.sort_by_key(|(r, _)| rank(&r.label));
    }
    found
}

/// The node that has the name of one on how to run a program.
fn invocation(manual: &Manual, program: &str) -> Option<usize> {
    let program = program.to_lowercase();
    let names = [
        format!("invoking {program}"),
        format!("{program} invocation"),
    ];
    let mut nodes = manual.nodes.iter();
    nodes.position(|node| names.contains(&node.name.to_lowercase()))
}

/// The entry of a menu that speaks most of a program's options.
fn on_options<'a>(menu: &[&'a Reference], program: &str) -> Option<&'a Reference> {
    let menu = menu.iter().copied();
    let starts = [
        &format!("{program} invocation"),
        &format!("invoking {program}"),
        "invocation",
        &format!("{program} options"),
        "options",
        "option summary",
        "invoking",
    ];
    let program = program.to_lowercase();
    let mut starts = starts.iter();
    let found = starts.find_map(|start| entry(menu.clone(), start));
    found.or_else(|| menu.clone().find(|r| r.label.to_lowercase() == program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_have_a_file_and_a_node() {
        assert_eq!(split("(a)b c"), (Some("a"), "b c"));
        assert_eq!(split("(a)"), (Some("a"), ""));
        assert_eq!(split("(a) b"), (Some("a"), "b"));
        assert_eq!(split("b (c)"), (None, "b (c)"));
    }

    #[test]
    fn an_entry_that_is_the_text_comes_first() {
        let labels = [
            "--tea",
            "black Tea",
            "tea pot",
            "TEA",
            "tea",
            "tea <1>",
            "teapot",
            "tea <2>",
            "tea <x>",
        ];
        let menu: String = labels.map(|label| format!("* {label}: Top.\n")).concat();
        let text = format!("\x1f\nNode: Top\n\0\x08[index\0\x08]\n* Menu:\n{menu}");
        let manual = Manual::new("a".into(), "a".into(), text.into());
        let found = |text: &str| {
            let found = matching(&manual, text).into_iter();
            found.map(|(r, _)| r.label).collect::<Vec<_>>()
        };
        let order = [
            "tea",
            "tea <1>",
            "tea <2>",
            "tea pot",
            "teapot",
            "tea <x>",
            "--tea",
            "black Tea",
            "TEA",
        ];
        assert_eq!(found("tea"), order);
        assert_eq!(found("TEA P"), ["tea pot"]);
        assert_eq!(found(""), labels);
    }

    #[test]
    fn a_manual_that_names_itself_by_another_path_is_one_manual() {
        let folder = std::env::temp_dir().join(format!("info-itself-{}", std::process::id()));
        fs::create_dir_all(folder.join("x")).unwrap();
        let node = |name: &str, next: &str| {
            format!("\x1f\nNode: {name}\n\n* Menu:\n\n* Options: (../x/a.info){next}.\n")
        };
        let path = folder.join("x/a.info");
        fs::write(
            &path,
            node("Top", "One") + &node("One", "Two") + &node("Two", "One"),
        )
        .unwrap();
        let library = Library::new(&[], Some("/nonexistent".as_ref()));
        let manual = library.load(&path).unwrap();
        let place = library.usage(&Place::node(&manual, 0), "a").unwrap();
        assert_eq!(place.name(), "(a.info)Two");
        assert_eq!(library.open.borrow().len(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_is_read_as_far_as_there_is_room() {
        let path = std::env::temp_dir().join(format!("info-room-{}", std::process::id()));
        fs::write(&path, "12345").unwrap();
        assert_eq!(read(&path, 5).unwrap(), b"12345");
        let error = read(&path, 4).unwrap_err();
        assert_eq!(error.to_string(), "Larger than 64 MiB");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn an_empty_name_in_the_path_is_the_default() {
        let path = |first: &[&OsStr], variable: Option<&str>| {
            let path = Library::new(first, variable.map(OsStr::new)).path;
            path.iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(path(&[], None), DEFAULT);
        assert_eq!(path(&["x".as_ref()], Some("a:b:a")), ["x", "a", "b"]);
        let all = ["a", DEFAULT[0], DEFAULT[1], DEFAULT[2]];
        assert_eq!(path(&[], Some("a:")), all);
    }
}
