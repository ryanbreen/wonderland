//! Whether a name leads to what the command itself has made in a folder. A disk can take `Case`
//! and `case`, or the two ways to write an accent, for one name, and only the disk knows which.
//!
//! Names with different keys are never one entry, and that costs no call. Two spellings with one
//! key are two entries if the folder lists both, and one if it has one name with that key. Where
//! the list cannot tell, or there is none, the file behind each name does. What fails then is an
//! error, and never an answer.
use super::*;
use std::sync::OnceLock;

pub type Entry = (Id, OsString);

/// The folder of a path and the name in it, as the path has it.
pub fn entry(path: &Path) -> io::Result<Entry> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((id(&fs::metadata(tree::parent(path))?), name.to_owned()))
}

/// What all spellings have in common that some disk takes for one name: letters without case,
/// each character in its parts, and no characters that do not show. Accents and other letters
/// are sorted behind those of ASCII, so that the order of two accents does not count. FAT drops
/// dots and spaces at the end, and they go last here, because what does not show can be among them.
/// Names that no disk takes for one can share a key too.
pub(crate) fn key(name: &OsStr) -> Vec<u8> {
    let name = name.as_bytes();
    if name.is_ascii() {
        return bare(name).to_ascii_lowercase();
    }
    let (mut key, mut others) = (String::new(), Vec::new());
    for part in String::from_utf8_lossy(name).chars().filter(|c| shows(*c)) {
        parts(part, &mut |part| {
            // Each way counts: a disk can go by the capitals, and no single step joins ß and ẞ.
            let small = part.to_lowercase().flat_map(char::to_uppercase);
            for c in small.flat_map(char::to_lowercase) {
                match c {
                    // That of \u{130}, whose small letter is i, with the dot or without.
                    '\u{307}' => {}
                    c if c.is_ascii() => key.push(c),
                    c => others.push(c),
                }
            }
        })
    }
    key.truncate(bare(key.as_bytes()).len());
    others.sort_unstable();
    key.extend(others);
    key.into_bytes()
}
/// A name without dots and spaces at its end.
fn bare(name: &[u8]) -> &[u8] {
    let end = name.iter().rposition(|b| !b". ".contains(b));
    &name[..end.map_or(0, |end| end + 1)]
}
/// Whether two names have one key.
pub(crate) fn alike(a: &OsStr, b: &OsStr) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    match x.is_ascii() && y.is_ascii() {
        true => bare(x).eq_ignore_ascii_case(bare(y)),
        false => x == y || key(a) == key(b),
    }
}
/// Give `each` the characters that one stands for (UAX 15).
fn parts(char: char, each: &mut impl FnMut(char)) {
    static FORMS: OnceLock<HashMap<char, &str>> = OnceLock::new();
    // Section 3.12 of the Unicode Standard has a formula for Hangul.
    const SYLLABLES: u32 = 0xac00;
    let place = u32::from(char).wrapping_sub(SYLLABLES);
    if place < 19 * 21 * 28 {
        let letters = [0x1100 + place / 588, 0x1161 + place % 588 / 28, 0x11a7 + place % 28];
        let count = if place % 28 == 0 { 2 } else { 3 };
        return letters[..count].iter().filter_map(|c| char::from_u32(*c)).for_each(each);
    }
    let forms = FORMS.get_or_init(|| {
        let rows = forms::FORMS.split(' ').filter_map(|row| {
            let mut row = row.chars();
            Some((row.next()?, row.as_str()))
        });
        rows.collect()
    });
    match forms.get(&char) {
        Some(parts) => parts.chars().for_each(each),
        None => each(char),
    }
}
/// The property Default_Ignorable_Code_Point of DerivedCoreProperties.txt.
fn shows(char: char) -> bool {
    !matches!(char,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fff8}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}
/// Whether FAT can have made the name for a long one, such as LONGNA~1.TXT.
fn is_short(name: &OsStr) -> bool {
    let name = String::from_utf8_lossy(bare(name.as_bytes()));
    let (base, end) = name.split_at(name.find('.').unwrap_or(name.len()));
    let mark = base.trim_end_matches(|c: char| c.is_ascii_digit());
    let fits = base.chars().count() <= 8 && end.chars().count() <= 4;
    fits && mark.len() < base.len() && mark.ends_with('~')
}

/// Whether two paths are one entry of a folder, in any spelling.
pub fn same_entry(a: &Path, b: &Path) -> io::Result<bool> {
    let (Some(x), Some(y)) = (a.file_name(), b.file_name()) else {
        return Ok(false);
    };
    if x != y && key(x) != key(y) {
        return Ok(false);
    }
    is_entry(b, &match entry(a) {
        Err(e) if missing(&e) => return Ok(false),
        entry => entry?,
    })
}
/// The same for a path and an entry.
pub(crate) fn is_entry(path: &Path, other: &Entry) -> io::Result<bool> {
    let Some(name) = path.file_name() else {
        return Ok(false);
    };
    if name != other.1 && key(name) != key(&other.1) {
        return Ok(false);
    }
    let at = match entry(path) {
        Err(e) if missing(&e) => return Ok(false),
        entry => entry?,
    };
    if at.0 != other.0 || name == other.1 {
        return Ok(at.0 == other.0);
    }
    let folder = Folder::of(path);
    if folder.status(name)?.is_none() || folder.status(&other.1)?.is_none() {
        return Ok(false);
    }
    let mut names = Names::default();
    names.made(&other.1, Kind::Operand, true);
    Ok(names.find(folder, name)?.is_some())
}
fn missing(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// Whether `to` is the entry `from`, and only written in another way than the folder has it.
pub fn respelled(from: &Path, to: &Path) -> bool {
    let Some(name) = to.file_name().filter(|name| from.file_name() != Some(name)) else {
        return false;
    };
    let unlisted = |listed: Listed| !has(listed.get(&key(name)), name);
    same_entry(from, to).unwrap_or(false) && Folder::of(to).listed().is_ok_and(unlisted)
}

/// The open folder, or else that of a path.
#[derive(Clone, Copy)]
pub(crate) struct Folder<'a> {
    pub open: Option<&'a File>,
    /// A path in it.
    pub path: &'a Path,
}
/// The names in a folder, by their keys.
type Listed = HashMap<Vec<u8>, Vec<OsString>>;
fn has(listed: Option<&Vec<OsString>>, name: &OsStr) -> bool {
    listed.is_some_and(|names| names.iter().any(|other| other == name))
}
impl<'a> Folder<'a> {
    pub fn of(path: &'a Path) -> Self {
        Self { open: None, path }
    }
    fn status(&self, name: &OsStr) -> io::Result<Option<Status>> {
        backup::status(&backup::place(self.open, &self.path.with_file_name(name)))
    }
    fn listed(&self) -> io::Result<Listed> {
        let dir = match self.open {
            // It may be a handle that cannot be read.
            Some(_) => Place {
                parent: self.open,
                name: Path::new("."),
            },
            None => whole(tree::parent(self.path)),
        };
        let mut names = Listed::new();
        for name in bu_sys::directory_names(&dir.open_component(true)?)? {
            names.entry(key(&name)).or_default().push(name);
        }
        Ok(names)
    }
    /// Whether two names with something behind them are one entry, by the files that they have.
    fn is_one(&self, a: &OsStr, b: &OsStr) -> io::Result<bool> {
        let (Some(x), Some(y)) = (self.status(a)?, self.status(b)?) else {
            return Ok(false);
        };
        if id_of(&x) != id_of(&y) {
            return Ok(false);
        }
        // Each of several links has its own name, and the kernel knows it.
        Ok(x.is_dir() || x.st_nlink == 1 || self.stored(a, b)?)
    }
    /// While both are open, the name of an entry does not change with the way that leads to it.
    #[cfg(target_os = "linux")]
    fn stored(&self, a: &OsStr, b: &OsStr) -> io::Result<bool> {
        use std::os::fd::AsRawFd;
        let hold = |name: &OsStr| {
            let path = self.path.with_file_name(name);
            backup::place(self.open, &path).pin(false, false)
        };
        let (a, b) = (hold(a)?, hold(b)?);
        let name = |file: &File| fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()));
        Ok(name(&a)? == name(&b)?)
    }
    #[cfg(target_os = "macos")]
    fn stored(&self, a: &OsStr, b: &OsStr) -> io::Result<bool> {
        let name =
            |name| backup::place(self.open, &self.path.with_file_name(name)).stored_name();
        Ok(name(a)? == name(b)?)
    }
    /// Nothing else tells, so they count as one, and the file stays.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn stored(&self, _: &OsStr, _: &OsStr) -> io::Result<bool> {
        Ok(true)
    }
}

/// How a name came to be.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A part of a tree.
    Copy,
    Operand,
    Backup,
}
/// What the command has made or keeps in one folder.
#[derive(Default)]
pub(crate) struct Names {
    ours: HashMap<Vec<u8>, Vec<(OsString, Kind)>>,
    /// What else is there, once that is asked. It changes with what the command does.
    listed: Option<io::Result<Listed>>,
}
impl Names {
    /// `name` is there now. `before` is whether it led to something already.
    pub fn made(&mut self, name: &OsStr, kind: Kind, before: bool) {
        let key = key(name);
        if !before {
            self.list(&key, name);
        }
        let ours = self.ours.entry(key).or_default();
        match ours.iter_mut().find(|(own, _)| own == name) {
            Some((_, old)) if *old == Kind::Copy || kind == Kind::Backup => *old = kind,
            Some(_) => {}
            None => ours.push((name.to_owned(), kind)),
        }
    }
    fn list(&mut self, key: &[u8], name: &OsStr) {
        if let Some(Ok(listed)) = &mut self.listed {
            if !has(listed.get(key), name) {
                listed.entry(key.to_owned()).or_default().push(name.to_owned());
            }
        }
    }
    /// What `from` led to has the name `to`, which is new unless it led to something `before`.
    pub fn moved(&mut self, from: &OsStr, to: &OsStr, before: bool) {
        if let Some(Ok(listed)) = &mut self.listed {
            let names = listed.entry(key(from)).or_default();
            match names.iter().position(|name| name == from) {
                Some(at) => _ = names.remove(at),
                None if names.len() < 2 => names.clear(),
                // One of these has gone.
                None => self.listed = None,
            }
        }
        if !before {
            self.list(&key(to), to);
        }
    }
    /// What the command has put where `name` leads, and whether it wrote the name so. There is
    /// something at `name`.
    pub fn find(&mut self, folder: Folder, name: &OsStr) -> io::Result<Option<(Kind, bool)>> {
        let key = key(name);
        let ours = self.ours.get(&key);
        let exact = ours.and_then(|ours| ours.iter().find(|(own, _)| own == name));
        if let Some((_, kind)) = exact {
            return Ok(Some((*kind, true)));
        }
        let short = is_short(name);
        if self.ours.is_empty() || ours.is_none() && !short {
            return Ok(None);
        }
        let listed = self.listed.get_or_insert_with(|| folder.listed());
        if let Ok(listed) = listed {
            let names = listed.get(&key);
            let all = |ours: &Vec<(OsString, Kind)>| ours.iter().all(|(own, _)| has(names, own));
            if has(names, name) && ours.is_none_or(all) {
                return Ok(None);
            }
            if let (Some([(_, kind), ..]), Some([_])) = (ours.map(|v| &v[..]), names.map(|v| &v[..])) {
                return Ok(Some((*kind, false)));
            }
        }
        // FAT finds a long name by its short one too, which it does not list.
        let others = self.ours.values().filter(|_| short);
        for (own, kind) in ours.into_iter().chain(others).flatten() {
            if folder.is_one(own, name)? {
                return Ok(Some((*kind, false)));
            }
        }
        Ok(None)
    }
}

/// What a command has made or keeps, in any folder.
#[derive(Default)]
pub struct Entries(HashMap<Id, Names>);
impl Entries {
    pub(crate) fn folder(&mut self, id: Id) -> &mut Names {
        self.0.entry(id).or_default()
    }
    /// Nothing else comes to the copy of a directory, whose names take memory.
    pub(crate) fn leave(&mut self, id: Id) {
        if let Some(names) = self.0.get_mut(&id) {
            names.listed = None;
            names.ours.retain(|_, ours| {
                ours.retain(|(_, kind)| *kind != Kind::Copy);
                !ours.is_empty()
            });
            if names.ours.is_empty() {
                self.0.remove(&id);
            }
        }
    }
    /// The command has made this. `before` is whether the name led to something already.
    pub fn add(&mut self, (dir, name): &Entry, before: bool) {
        self.folder(*dir).made(name, Kind::Operand, before)
    }
    /// Whether `path`, which leads to something, is one of them, and if so, whether the command
    /// wrote the name so.
    pub fn holds(&mut self, path: &Path) -> io::Result<Option<bool>> {
        Ok(self.find(path)?.map(|(_, exact)| exact))
    }
    /// The command has moved a file that was there to this name.
    pub fn save(&mut self, (dir, name): &Entry) {
        self.folder(*dir).made(name, Kind::Backup, true)
    }
    /// Whether `path`, which leads to something, is such a file, or what the command has made
    /// under another spelling.
    pub fn saves(&mut self, path: &Path) -> io::Result<bool> {
        Ok(matches!(self.find(path)?, Some((Kind::Backup, _) | (_, false))))
    }
    fn find(&mut self, path: &Path) -> io::Result<Option<(Kind, bool)>> {
        let (dir, name) = entry(path)?;
        self.folder(dir).find(Folder::of(path), &name)
    }
}

/// Whether two of the names can be one, or one of them stands for a folder itself. Their trees can
/// then meet in one folder.
pub fn can_meet(names: &[&OsStr]) -> bool {
    let mut keys = HashSet::new();
    names.iter().any(|name| {
        let last = trimmed(Path::new(name)).as_os_str().as_bytes();
        let last = last.rsplit(|b| *b == b'/').next().unwrap_or(last);
        matches!(last, b"." | b"..") || !keys.insert(key(OsStr::from_bytes(last)))
    })
}

#[cfg(test)]
mod tests;
