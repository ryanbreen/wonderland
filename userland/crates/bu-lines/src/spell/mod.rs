//! Spelling: Vim's reference manual, spell.txt. The words come from the lists that the user has:
//! those below spell/ in the folders of runtimepath, and dictionaries of the system, as
//! hunspell(5) describes them. A file that `:mkspell` makes here holds the lists that it was
//! given, and one that another program made is left alone.
mod check;
mod commands;
mod compound;
mod list;
mod sound;
mod suggest;
#[cfg(test)]
mod tests;
mod word;

use crate::{
    files::expanded,
    pattern::{Context, Outer, Pattern, Place},
    picks::Picking,
    settings::items,
    value::Value,
    Buffer, Editor, Input, Result, WRITE,
};
use bu_bytes::{ByteSlice, Unit};
use check::{Before, Checker};
pub use check::{Kind, Mistake};
pub(crate) use commands::Spell;
use list::{decoded, with_capital, List};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs,
    io::{Seek, SeekFrom, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};
pub use suggest::Hint;
use suggest::{Method, Wanted};
use word::Word;

pub(crate) const OFF: &str = "E756: Spell checking is not possible";
const NOT_SET: &str = "E764: Option 'spellfile' is not set";
const TOO_FEW: &str = "E765: 'spellfile' does not have %s entries";
const FOREIGN: &str = "E757: This does not look like a list of words that vi made: %s";
const EXISTS: &str = "E13: File exists (add ! to override)";
const NO_OPEN: &str = "E484: Can't open file %s";
const BAD_REGION: &str = "E755: Invalid region in %s";
const TOO_MANY: &str = "E754: Only up to 8 regions supported";
const NAMED_REGION: &str = "E751: Output file name must not have region name";
const NOTHING_BEFORE: &str = "E752: No previous spell replacement";
const NOT_FOUND: &str = "E753: Not found: %s";
const NO_WORD: &str = "E349: No identifier under cursor";
const NEEDS: &str = "E471: Argument required: %s";

/// How a file starts that `:mkspell` made here.
const HEAD: &[u8] = b"Wonderland word lists 1\n";
/// How Vim's own files start.
const LARGEST: u64 = 256 << 20;
/// The folders where systems keep dictionaries, and names of plain lists for English.
const SYSTEM: &[&str] = &[
    "~/.local/share/hunspell",
    "/usr/local/share/hunspell",
    "/usr/share/hunspell",
    "/usr/share/myspell/dicts",
    "/usr/share/myspell",
    "/opt/homebrew/share/hunspell",
    "~/Library/Spelling",
    "/Library/Spelling",
];
const ENGLISH: &[([u8; 2], &str)] = &[
    (*b"us", "/usr/share/dict/american-english"),
    (*b"gb", "/usr/share/dict/british-english"),
    (*b"ca", "/usr/share/dict/canadian-english"),
];

/// What `:spellgood` and the others say of a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    Good,
    Wrong,
    Rare,
    Nothing,
}

type Stamp = (Option<SystemTime>, u64);
type Loaded = Option<Rc<List>>;

#[derive(Default)]
pub(crate) struct Spelling {
    /// The lists that were read, by their files, with the times of these.
    files: RefCell<BTreeMap<PathBuf, (Vec<Stamp>, Loaded)>>,
    /// The words of the session.
    own: Vec<u8>,
    own_list: Loaded,
    /// What is used for some values of the options.
    checkers: RefCell<Vec<(Vec<Vec<u8>>, Option<Rc<Checker>>)>>,
    /// What went wrong when lists were looked for: warnings, and names without a list.
    warnings: RefCell<Vec<String>>,
    missing: RefCell<Vec<String>>,
    unread: RefCell<Vec<String>>,
    told: Vec<Vec<u8>>,
    /// The last word that a suggestion took the place of.
    pub replaced: Option<(Vec<u8>, Vec<u8>)>,
    put: Option<Vec<u8>>,
}

fn stamp(path: &Path) -> Stamp {
    match fs::metadata(path) {
        Ok(data) => (data.modified().ok(), data.len()),
        Err(_) => (None, 0),
    }
}
fn read(path: &Path) -> Option<Vec<u8>> {
    let data = fs::metadata(path).ok()?;
    if !data.is_file() || data.len() > LARGEST {
        return None;
    }
    fs::read(path).ok()
}
fn is_foreign(data: &[u8]) -> bool {
    !data.starts_with(HEAD)
}
fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A list from the file that `:mkspell` made here.
fn unpacked(name: &[u8], data: &[u8]) -> Option<List> {
    let mut list = List {
        name: name.to_vec(),
        ..List::default()
    };
    let mut rest = data.strip_prefix(HEAD)?;
    let line = |rest: &mut &[u8]| -> Option<String> {
        let end = rest.iter().position(|b| *b == b'\n')?;
        let line = String::from_utf8_lossy(&rest[..end]).into_owned();
        *rest = &rest[end + 1..];
        Some(line)
    };
    let regions = line(&mut rest)?;
    let names = regions.strip_prefix("regions")?.trim().as_bytes();
    let regions: Vec<[u8; 2]> = names
        .chunks_exact(2)
        .map(|name| [name[0], name[1]])
        .collect();
    while !rest.is_empty() {
        let head = line(&mut rest)?;
        let mut words = head.split(' ');
        let kind = words.next()?;
        let mut number = || words.next()?.parse::<usize>().ok();
        let (region, ascii, first, second) = (number()?, number()? > 0, number()?, number()?);
        let (one, more) = rest.split_at_checked(first)?;
        let (two, more) = more.split_at_checked(second)?;
        rest = more;
        let bits = u8::try_from(region).ok()?;
        let mut hushed = |_: String| {};
        let read = match kind {
            "words" => list.read_words("", one, ascii, &mut hushed),
            "affixes" => list.read_affixes(("", one), ("", two), bits, ascii, &mut hushed),
            _ => return None,
        };
        read.ok()?;
    }
    if !regions.is_empty() {
        list.regions = regions.into_iter().take(8).collect();
    }
    Some(list)
}

/// The lists of a file and of what lies beside it.
struct Found {
    path: PathBuf,
    /// Each a pair for a region, or a plain list.
    pairs: Vec<(Option<[u8; 2]>, PathBuf)>,
}

/// The dictionaries for a language in a folder: LL.dic, or LL_XX.dic for each region.
fn dictionaries(folder: &Path, language: &str) -> Option<Found> {
    let entries = fs::read_dir(folder).ok()?;
    let mut pairs = Vec::new();
    for entry in entries.flatten().take(5000) {
        let name = entry.file_name();
        let Some(base) = name.to_str().and_then(|name| name.strip_suffix(".dic")) else {
            continue;
        };
        if !folder.join(format!("{base}.aff")).is_file() {
            continue;
        }
        let base = base.replace('-', "_");
        let Some(rest) = base.strip_prefix(&language.replace('-', "_")) else {
            continue;
        };
        let region = match rest.as_bytes() {
            [] => None,
            [b'_', a, b] if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
                Some([a.to_ascii_lowercase(), b.to_ascii_lowercase()])
            }
            _ => continue,
        };
        pairs.push((region, entry.path()));
    }
    pairs.sort();
    // One for the language as a whole is enough, and eight regions are the most.
    if let Some(at) = pairs.iter().position(|(region, _)| region.is_none()) {
        pairs = vec![pairs.remove(at)];
    }
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs.truncate(8);
    let path = pairs.first()?.1.clone();
    Some(Found { path, pairs })
}

impl Spelling {
    /// A list from the files at a place, which is read again if one of them changed.
    fn load(&self, path: &Path, from: &[PathBuf], make: impl FnOnce() -> Option<List>) -> Loaded {
        let stamps: Vec<Stamp> = from.iter().map(|path| stamp(path)).collect();
        if let Some((known, list)) = self.files.borrow().get(path) {
            if *known == stamps {
                return list.clone();
            }
        }
        let list = make().map(Rc::new);
        let mut files = self.files.borrow_mut();
        files.insert(path.to_owned(), (stamps, list.clone()));
        list
    }
    fn plain(&self, path: &Path) -> Loaded {
        let own = path.to_owned();
        self.load(path, std::slice::from_ref(&own), || {
            let data = read(path)?;
            let name = path.as_os_str().as_bytes();
            if !is_foreign(&data) {
                return unpacked(name, &data);
            }
            let mut list = List {
                name: name.to_vec(),
                ..List::default()
            };
            list.read_words(&shown(path), &data, false, &mut |_| {})
                .ok()?;
            Some(list)
        })
    }
    /// A list that `:mkspell` made here.
    fn packed(&self, path: &Path) -> Loaded {
        let own = path.to_owned();
        self.load(path, std::slice::from_ref(&own), || {
            unpacked(path.as_os_str().as_bytes(), &read(path)?)
        })
    }
    fn pairs(&self, found: &Found) -> Loaded {
        let mut from = Vec::new();
        for (_, dic) in &found.pairs {
            from.extend([dic.clone(), dic.with_extension("aff")]);
        }
        self.load(&found.path, &from, || {
            let mut list = List {
                name: found.path.as_os_str().as_bytes().to_vec(),
                ..List::default()
            };
            let mut warnings = Vec::new();
            for (at, (region, dic)) in found.pairs.iter().enumerate() {
                let (Some(words), Some(aff)) = (read(dic), read(&dic.with_extension("aff"))) else {
                    continue;
                };
                let bits = region.map_or(0, |_| 1 << at);
                let names = (shown(&dic.with_extension("aff")), shown(dic));
                let done = list.read_affixes(
                    (&names.0, &aff),
                    (&names.1, &words),
                    bits,
                    false,
                    &mut |_| {},
                );
                if let Err(error) = done {
                    warnings.push(format!("{error}: {}", names.1));
                }
                list.regions.extend(*region);
            }
            self.warnings.borrow_mut().extend(warnings);
            (!list.parts.is_empty()).then_some(list)
        })
    }
    /// The plain lists that systems have for English.
    fn english(&self) -> Loaded {
        let there: Vec<_> = ENGLISH
            .iter()
            .filter(|(_, path)| Path::new(path).is_file())
            .collect();
        let first = Path::new(there.first()?.1);
        let from: Vec<PathBuf> = there.iter().map(|(_, path)| PathBuf::from(path)).collect();
        self.load(first, &from, || {
            let mut list = List {
                name: first.as_os_str().as_bytes().to_vec(),
                ..List::default()
            };
            for (at, (region, path)) in there.iter().enumerate() {
                let words = read(Path::new(path))?;
                let head = format!("{}\n", words.split(|b| *b == b'\n').count());
                let pair = [head.as_bytes(), &words].concat();
                let bits = 1 << at;
                let none = ("", &b"SET UTF-8\n"[..]);
                list.read_affixes(none, ("", &pair), bits, false, &mut |_| {})
                    .ok()?;
                list.regions.push(*region);
            }
            Some(list)
        })
    }
    fn forget(&self) {
        self.checkers.borrow_mut().clear();
    }
}

/// The name of a language without its region.
fn without_region(name: &str) -> (&str, Option<[u8; 2]>) {
    if let Some((base, region)) = name.split_at_checked(name.len().saturating_sub(3)) {
        if let [b'_', a, b] = region.as_bytes() {
            if !base.is_empty() && a.is_ascii_alphabetic() && b.is_ascii_alphabetic() {
                return (base, Some([*a, *b]));
            }
        }
    }
    (name, None)
}
/// The region in the name of a file for `:mkspell`, as in en_US.
fn region_of(name: &str) -> Option<[u8; 2]> {
    let last = name.rsplit('/').next().unwrap_or(name);
    let at = last.rfind('_')?;
    let rest = last[at + 1..].as_bytes();
    match rest {
        [a, b] | [a, b, b'.', ..] if a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric() => {
            Some([a.to_ascii_lowercase(), b.to_ascii_lowercase()])
        }
        _ => None,
    }
}
fn path_of(name: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(name.to_vec()))
}

/// Whether the kinds of words that a language without rules of the user's own has are looked at.
fn is_prose(language: &str) -> bool {
    let prose = [
        "asciidoc",
        "changelog",
        "context",
        "debchangelog",
        "gitcommit",
        "help",
        "hgcommit",
        "html",
        "htmldjango",
        "mail",
        "markdown",
        "nroff",
        "org",
        "plaintex",
        "rst",
        "svn",
        "tex",
        "text",
        "textile",
        "wiki",
        "xhtml",
    ];
    language.split('.').any(|part| prose.contains(&part))
}

impl Editor {
    /// What checks the text of this window now, or None without the option or without lists.
    fn checker(&self) -> Option<Rc<Checker>> {
        self.flag("spell").then(|| self.any_checker()).flatten()
    }
    /// The same for a function, which needs no option.
    fn any_checker(&self) -> Option<Rc<Checker>> {
        let options = [
            "spelllang",
            "spellfile",
            "spelloptions",
            "spellcapcheck",
            "runtimepath",
        ];
        let key = options.map(|name| self.value(name).to_vec()).to_vec();
        let known = self.spelling.checkers.borrow();
        if let Some((_, checker)) = known.iter().find(|(own, _)| *own == key) {
            return checker.clone();
        }
        drop(known);
        let checker = self.make_checker().map(Rc::new);
        let mut known = self.spelling.checkers.borrow_mut();
        if known.len() > 16 {
            known.clear();
        }
        known.push((key, checker.clone()));
        checker
    }
    fn make_checker(&self) -> Option<Checker> {
        let own = &self.spelling;
        let folders = self.runtime_folders();
        let mut lists: Vec<(Rc<List>, Option<[u8; 2]>)> = Vec::new();
        let mut add = |list: Loaded, region: Option<[u8; 2]>| -> bool {
            let Some(list) = list else { return false };
            lists.push((list, region));
            true
        };
        let mut cjk = false;
        let mut regions = Vec::new();
        for item in items(self.value("spelllang")) {
            let Ok(item) = String::from_utf8(item) else {
                continue;
            };
            if item.is_empty() {
                continue;
            }
            if item == "cjk" {
                cjk = true;
                continue;
            }
            if item.ends_with(".spl") {
                let path = path_of(&expanded(item.as_bytes()));
                if !path.is_file() {
                    own.unread.borrow_mut().push(item);
                } else if !add(own.packed(&path), None) {
                    let base = path.with_extension("");
                    let plain = base.is_file() && add(own.plain(&base), None);
                    if !plain {
                        let warning =
                            format!("Warning: vi did not make this list of words: {item}");
                        own.warnings.borrow_mut().push(warning);
                    }
                }
                continue;
            }
            let (language, region) = without_region(&item);
            regions.push(region);
            let mut found = false;
            for ending in ["utf-8", "ascii"] {
                for folder in &folders {
                    let path = folder.join(format!("spell/{language}.{ending}.spl"));
                    if !found && path.is_file() {
                        found = add(own.packed(&path), region);
                    }
                }
            }
            let system = SYSTEM
                .iter()
                .map(|folder| path_of(&expanded(folder.as_bytes())));
            let places = folders
                .iter()
                .map(|folder| folder.join("spell"))
                .chain(system);
            for place in places {
                if !found {
                    let pairs = dictionaries(&place, language);
                    found = pairs.is_some_and(|pairs| add(own.pairs(&pairs), region));
                }
            }
            if !found && language == "en" {
                found = add(own.english(), region);
            }
            for folder in &folders {
                let plain = folder.join(format!("spell/{language}.utf-8.add"));
                let packed = folder.join(format!("spell/{language}.utf-8.add.spl"));
                let more = plain.is_file() && add(own.plain(&plain), region)
                    || packed.is_file() && add(own.packed(&packed), region);
                found |= more;
            }
            if !found {
                let text = format!(
                    "Warning: Cannot find word list \"{language}.utf-8.spl\" or \"{language}.ascii.spl\""
                );
                own.warnings.borrow_mut().push(text);
                own.missing.borrow_mut().push(language.to_owned());
            }
        }
        // The regions of these count only if all languages have the same one.
        let same = regions.first().copied().flatten();
        let same = same.filter(|_| regions.iter().all(|region| *region == same));
        for name in items(self.value("spellfile")) {
            let path = path_of(&expanded(&name));
            let name = path.as_os_str().as_bytes().to_vec();
            if !name.is_empty() && !lists.iter().any(|(list, _)| list.name == name) {
                if let Some(list) = own.plain(&path) {
                    lists.push((list, same));
                }
            }
        }
        if let Some(list) = &own.own_list {
            lists.push((list.clone(), None));
        }
        if lists.is_empty() {
            return None;
        }
        let mut all: Vec<(Rc<List>, u8)> = Vec::new();
        for (list, region) in lists {
            let bits = match region {
                None => 0xff,
                Some(_) if list.regions.is_empty() => 0xff,
                Some(region) => match list.regions.iter().position(|own| *own == region) {
                    Some(at) => 1 << at,
                    None => {
                        let region = String::from_utf8_lossy(&region).into_owned();
                        let text = format!("Warning: region {region} not supported");
                        own.warnings.borrow_mut().push(text);
                        0xff
                    }
                },
            };
            // Two regions of one language are both good.
            match all.iter_mut().find(|(known, _)| Rc::ptr_eq(known, &list)) {
                Some((_, known)) => *known |= bits,
                None => all.push((list, bits)),
            }
        }
        let camel = self.value("spelloptions") == b"camel";
        let capital = self.value("spellcapcheck");
        let capital = match capital.is_empty() {
            true => None,
            false => self.compile_with(capital, None, true).ok(),
        };
        Some(Checker::new(all, camel, cjk, capital))
    }
    /// An option of spelling has another value: look for the lists now, and say what is missing.
    pub(crate) fn spelling_changed(&mut self, key: &str, out: &mut dyn Write) -> Result<()> {
        self.spelling.forget();
        if matches!(key, "spelloptions" | "spellcapcheck") {
            return Ok(());
        }
        self.spelling.warnings.borrow_mut().clear();
        self.spelling.missing.borrow_mut().clear();
        self.spelling.unread.borrow_mut().clear();
        let checks = self.checker().is_some();
        let warnings = std::mem::take(&mut *self.spelling.warnings.borrow_mut());
        let missing = std::mem::take(&mut *self.spelling.missing.borrow_mut());
        for language in missing {
            let known = self.spelling.told.contains(&language.clone().into_bytes());
            if !known && self.awaits("SpellFileMissing") {
                self.spelling.told.push(language.clone().into_bytes());
                self.ask_for("SpellFileMissing", language.as_bytes(), out)?;
                self.spelling.forget();
            }
        }
        for warning in warnings {
            self.messages.push(warning.clone().into_bytes());
            writeln!(out, "{warning}").map_err(|_| WRITE)?;
        }
        if key == "spelllang" {
            let value = self.value("spelllang").to_vec();
            let part = |b: &u8| b.is_ascii_alphanumeric() || *b == b'-';
            let end = value.iter().position(|b| !part(b)).unwrap_or(value.len());
            let name = String::from_utf8_lossy(&value[..end]).into_owned();
            if !name.is_empty() {
                let (mut nobody, name) = (std::io::empty(), format!("spell/{name}.vim"));
                self.runtime(name.as_bytes(), true, &mut Input::typed(&mut nobody), out)?;
            }
        }
        let unread = self.spelling.unread.borrow_mut().pop();
        match unread {
            Some(name) if !checks => Err(self.blame(name.as_bytes(), NO_OPEN)),
            _ => Ok(()),
        }
    }

    /// The parts of a row, from 1, that are spelled wrong.
    pub fn mistakes(&self, row: usize) -> Vec<Mistake> {
        self.checker()
            .map_or_else(Vec::new, |checker| self.mistakes_by(&checker, row))
    }
    /// The same for a function, which needs no option.
    pub(crate) fn mistakes_told(&self, row: usize) -> Vec<Mistake> {
        self.any_checker()
            .map_or_else(Vec::new, |checker| self.mistakes_by(&checker, row))
    }
    fn line_before(&self, row: usize) -> Before<'_> {
        match row > 1 {
            false => Before::Start,
            true => self.buffer.line(row - 1).map_or(Before::Start, |line| {
                match line.iter().all(|b| matches!(b, b' ' | b'\t')) {
                    true => Before::Start,
                    false => Before::Line(line),
                }
            }),
        }
    }
    fn mistakes_by(&self, checker: &Checker, row: usize) -> Vec<Mistake> {
        let Some(line) = self.buffer.line(row) else {
            return Vec::new();
        };
        let before = self.line_before(row);
        let found = checker.line(line, self.buffer.line(row + 1), before);
        self.looked_at(row, &found)
    }
    /// Those of the mistakes in a row that are in text to look at.
    fn looked_at(&self, row: usize, found: &[Mistake]) -> Vec<Mistake> {
        if found.is_empty() {
            return Vec::new();
        }
        let looks = self.looks_at(&self.buffer, row);
        found
            .iter()
            .filter(|found| looks(found.from))
            .copied()
            .collect()
    }
    /// Which bytes of a row are text to look at, and not code.
    fn looks_at(&self, buffer: &Buffer, row: usize) -> Box<dyn Fn(usize) -> bool> {
        let rules = buffer
            .rules
            .as_ref()
            .filter(|rules| !rules.is_empty() && self.colors.on);
        let language = self.language().unwrap_or("").to_owned();
        let known = crate::syntax::is_language(&language);
        if rules.is_none() && !known {
            return Box::new(|_| true);
        }
        let spans = buffer.kinds(&language, row, usize::MAX);
        let outside = rules.is_none_or(|rules| rules.spells_outside());
        let prose = !known || is_prose(&language);
        Box::new(move |at| {
            let here = |span: &&crate::Span| (span.from as usize..span.to as usize).contains(&at);
            match spans.iter().rfind(here) {
                Some(span) if span.group > 0 => span.spells,
                Some(span) => match prose {
                    true => matches!(span.kind, b'C' | b'S' | b'W' | b'!' | b'm' | 140..=146),
                    false => matches!(span.kind, b'C' | b'S' | b'!' | b'm'),
                },
                None => outside && prose,
            }
        })
    }

    /// The mistake at a place or the next one that counts, forward or back. Returns its row, from
    /// 1, and whether the search went over the end of the text.
    pub fn next_mistake(
        &self,
        (row, col): (usize, usize),
        forward: bool,
        counts: fn(Kind) -> bool,
    ) -> Result<Option<(usize, Mistake, bool)>> {
        let checker = self.checker().ok_or(OFF)?;
        let rows = self.buffer.rows();
        let wraps = self.flag("wrapscan");
        let mut at = row;
        for turn in 0..=rows {
            // Each row once, so nothing of it is kept.
            let line = self.buffer.line(at).unwrap_or(b"");
            let found = checker.read(line, self.buffer.line(at + 1), self.line_before(at));
            let mut found = self
                .looked_at(at, &found)
                .into_iter()
                .filter(|found| counts(found.kind));
            let wrapped = turn > 0 && (forward == (at <= row));
            // In the row of the cursor, at first what comes after it, and at last the rest.
            let near = |found: &Mistake| match (turn, forward) {
                (0, true) => found.from > col,
                (0, false) => found.from < col,
                _ => true,
            };
            let next = match forward {
                true => found.find(near),
                false => found.filter(near).last(),
            };
            if let Some(next) = next {
                return Ok(Some((at, next, wrapped)));
            }
            crate::interrupt::interrupted()
                .then_some(())
                .map_or(Ok(()), |()| Err("Interrupted"))?;
            at = match forward {
                true if at >= rows && wraps => 1,
                true if at >= rows => break,
                true => at + 1,
                false if at <= 1 && wraps => rows,
                false if at <= 1 => break,
                false => at - 1,
            };
        }
        Ok(None)
    }
    /// The word that zg and z= are for: the mistake at a place, or the word there.
    pub fn word_to_spell(&self, (row, col): (usize, usize)) -> Result<(usize, usize)> {
        let checker = self.any_checker();
        let found = checker.map_or_else(Vec::new, |checker| self.mistakes_by(&checker, row));
        let mut here = found
            .iter()
            .filter(|found| (found.from..found.to).contains(&col));
        if let Some(found) = here.next() {
            return Ok((found.from, found.to));
        }
        let line = self.buffer.line(row).ok_or(NO_WORD)?;
        let letters = |c: char| list::is_letter(c) || c == '_' || c == '\'';
        let mut from = None;
        for (at, c) in check::chars(line).into_iter().chain([(line.len(), ' ')]) {
            match (letters(c), from) {
                (true, None) => from = Some(at),
                (false, Some(start)) if at > col => {
                    // What is around a word is not a part of it.
                    let word = &line[start..at];
                    let quote = |b: &&u8| **b == b'\'';
                    let lead = word.iter().take_while(quote).count();
                    let after = word.iter().rev().take_while(quote).count();
                    return Ok((start + lead, (at - after).max(start + lead)));
                }
                (false, _) => from = None,
                _ => {}
            }
        }
        Err(NO_WORD)
    }

    /// `:spellgood` and the others.
    pub fn say_of_word(&mut self, word: &[u8], say: Say, entry: Option<usize>) -> Result<()> {
        let word = String::from_utf8_lossy(word).trim().to_owned();
        if word.is_empty() {
            return Err(self.blame(b"", NEEDS));
        }
        if word.contains(['\n', '\0']) {
            return Err("E474: Invalid argument");
        }
        let flags = match say {
            Say::Wrong => "/!",
            Say::Rare => "/?",
            Say::Good | Say::Nothing => "",
        };
        // Lines that say something else of the word become comments: their first letters.
        let ends = |data: &[u8]| -> Vec<usize> {
            let mut at = 0;
            let mut found = Vec::new();
            for line in data.split(|b| *b == b'\n') {
                let text = line.strip_suffix(b"\r").unwrap_or(line);
                let rest = text.strip_prefix(word.as_bytes());
                let own = rest.is_some_and(|rest| match say {
                    Say::Good => false,
                    Say::Nothing => rest.is_empty() || rest.starts_with(b"/"),
                    Say::Rare => false,
                    Say::Wrong => rest.is_empty(),
                });
                if own {
                    found.push(at);
                }
                at += line.len() + 1;
            }
            found
        };
        let line = format!("{word}{flags}\n");
        let Some(entry) = entry else {
            let own = &mut self.spelling.own;
            for at in ends(own) {
                own[at] = b'#';
            }
            if say != Say::Nothing {
                own.extend_from_slice(line.as_bytes());
            }
            let mut list = List::default();
            let own = std::mem::take(&mut self.spelling.own);
            list.read_words("", &own, false, &mut |_| {})?;
            self.spelling.own = own;
            self.spelling.own_list = Some(Rc::new(list));
            self.spelling.forget();
            return Ok(());
        };
        if self.value("spellfile").is_empty() {
            self.choose_spellfile()?;
        }
        let names = items(self.value("spellfile"));
        let Some(name) = names.get(entry.max(1) - 1) else {
            return Err(self.blame(entry.to_string().as_bytes(), TOO_FEW));
        };
        let path = path_of(&expanded(name));
        let blame = |editor: &mut Self| editor.blame(name, NO_OPEN);
        let old = match fs::metadata(&path) {
            Ok(data) if data.len() > LARGEST => return Err(blame(self)),
            Ok(_) => fs::read(&path).map_err(|_| blame(self))?,
            Err(_) => Vec::new(),
        };
        let gone = ends(&old);
        if say != Say::Nothing || !gone.is_empty() {
            let mut options = fs::OpenOptions::new();
            let file = options
                .write(true)
                .create(say != Say::Nothing)
                .truncate(false);
            let mut file = file.open(&path).map_err(|_| blame(self))?;
            let mut write = || -> std::io::Result<()> {
                for at in &gone {
                    file.seek(SeekFrom::Start(*at as u64))?;
                    file.write_all(b"#")?;
                }
                if say != Say::Nothing {
                    file.seek(SeekFrom::End(0))?;
                    let start = if old.is_empty() || old.ends_with(b"\n") {
                        ""
                    } else {
                        "\n"
                    };
                    file.write_all(format!("{start}{line}").as_bytes())?;
                }
                Ok(())
            };
            write().map_err(|_| blame(self))?;
        }
        self.spelling.files.borrow_mut().remove(&path);
        self.spelling.forget();
        Ok(())
    }
    /// The first folder of runtimepath that can be written to gets the list of the user.
    fn choose_spellfile(&mut self) -> Result<()> {
        let mut languages = items(self.value("spelllang")).into_iter();
        let language = languages.find(|name| !name.is_empty() && name != b"cjk");
        let language = String::from_utf8(language.ok_or(NOT_SET)?).map_err(|_| NOT_SET)?;
        let last = language.rsplit('/').next().unwrap_or(&language);
        let base = last.split('.').next().unwrap_or(last);
        let (base, _) = without_region(base);
        for folder in self.runtime_folders() {
            if !folder.is_dir() {
                continue;
            }
            let spell = folder.join("spell");
            if !spell.is_dir() && fs::create_dir(&spell).is_err() {
                continue;
            }
            let name = spell.join(format!("{base}.utf-8.add"));
            let opens = fs::OpenOptions::new().append(true).open(&name).is_ok();
            if opens || !name.exists() && can_write(&spell) {
                self.set_text("spellfile", name.into_os_string().into_vec());
                self.spelling.forget();
                return Ok(());
            }
        }
        Err(NOT_SET)
    }

    /// Whether a word at a place starts a sentence.
    pub fn wants_capital(&self, row: usize, col: usize) -> bool {
        let Some(checker) = self.checker() else {
            return false;
        };
        let line = self.buffer.line(row).unwrap_or_default();
        checker.starts_at(line, col, self.line_before(row))
    }
    /// Show what can take the place of a word, and ask for one of these.
    pub fn ask_for_word(
        &mut self,
        place: (usize, usize),
        hints: Vec<Hint>,
        table: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        out.write_all(table).map_err(|_| WRITE)?;
        let mut nobody = std::io::empty();
        self.ask_to_pick(
            Picking::Word { place, hints },
            &mut Input::typed(&mut nobody),
            out,
        )
    }
    /// Put one of them there.
    pub fn put_hint(&mut self, (row, from): (usize, usize), hint: &Hint) -> Result<()> {
        self.modifiable()?;
        let line = self.buffer.line(row).unwrap_or_default();
        let (Some(before), Some(old)) = (line.get(..from), line.get(from..from + hint.len)) else {
            return Ok(());
        };
        let new = hint.text.as_bytes();
        let made = [before, new, &line[from + hint.len..]].concat();
        let old = old.to_vec();
        self.buffer.edit(row - 1, 1, vec![made.into()])?;
        self.spelling.replaced = Some((old, new.to_vec()));
        self.spelling.put = Some(new.to_vec());
        self.stand_at(row, from);
        Ok(())
    }
    /// What put_hint() has put into the text since this was asked.
    pub fn hint_put(&mut self) -> Option<Vec<u8>> {
        self.spelling.put.take()
    }
    /// Where the word is that a completion is for: the last mistake before a column, or the last
    /// word there.
    pub fn word_before(&self, (row, col): (usize, usize)) -> Option<(usize, usize)> {
        let checker = self.any_checker()?;
        let found = self.mistakes_by(&checker, row);
        if let Some(found) = found.iter().rfind(|found| found.from < col) {
            return Some((found.from, found.to));
        }
        let line = self.buffer.line(row)?;
        let text = check::chars(line.get(..col)?);
        let last = text.iter().rposition(|(_, c)| list::is_letter(*c))?;
        let other = |c: char| !list::is_letter(c) && c != '\'';
        let before = text[..last].iter().rposition(|(_, c)| other(*c));
        let from = before.map_or(0, |before| text[before + 1].0);
        Some((from, text.get(last + 1).map_or(col, |(at, _)| *at)))
    }
    /// Where the first word of a text ends: the mistake there, or the word.
    pub(crate) fn end_of_word(&self, text: &[u8]) -> usize {
        let checker = self.any_checker();
        let found = checker.map(|checker| checker.line(text, None, Before::Nothing));
        match found.as_deref().and_then(|found| found.first()) {
            Some(first) if first.from == 0 => first.to,
            _ => {
                let chars = check::chars(text);
                let letters = chars.iter().take_while(|(_, c)| list::is_letter(*c));
                let end = chars.get(letters.count().max(1));
                end.map_or(text.len(), |(at, _)| *at)
            }
        }
    }
    /// The words that can take the place of a wrong one at the start of a text, which ends there.
    pub fn spell_hints(
        &mut self,
        text: &[u8],
        end: usize,
        capital: bool,
        most: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<Vec<Hint>> {
        let checker = self.any_checker().ok_or(OFF)?;
        // As much as a word can have, and what it can go on with.
        let text = Word::read(text, 4 * list::LONGEST);
        let len = text.chars_to(end);
        if text.text_end(len) < end {
            return Ok(Vec::new());
        }
        let (word, end) = (text.typed(0..len).to_owned(), text.text_end(len));
        let (mut method, mut limit, mut own) = (Method::Best, 5000, None);
        let mut hints: Vec<Hint> = Vec::new();
        let parts = items(self.value("spellsuggest"));
        let mut inner = false;
        for part in &parts {
            if let Some(count) = std::str::from_utf8(part)
                .ok()
                .and_then(|part| part.parse::<usize>().ok())
            {
                own = Some(count);
            } else if let Some(time) = part.strip_prefix(b"timeout:") {
                let time = std::str::from_utf8(time)
                    .ok()
                    .and_then(|time| time.parse::<i64>().ok());
                limit = time.unwrap_or(5000);
            } else if part == b"fast" {
                (method, inner) = (Method::Fast, true);
            } else if part == b"best" || part == b"double" {
                inner = true;
            }
        }
        let limit = u64::try_from(limit).ok().map(Duration::from_millis);
        let most = most.or(own).unwrap_or(usize::MAX).min(1000);
        if inner
            || parts
                .iter()
                .all(|part| part.first().is_none_or(u8::is_ascii_digit))
        {
            hints = checker.hints(&Wanted {
                text: &text,
                end: len,
                capital,
                most,
                method,
                limit,
            });
        }
        for part in &parts {
            if let Some(name) = part.strip_prefix(b"file:") {
                let Some(data) = read(&path_of(&expanded(name))) else {
                    return Err(self.blame(name, NO_OPEN));
                };
                for line in decoded(&data, "").lines() {
                    let pair = line.split_once('/');
                    let good = pair.filter(|(bad, _)| list::folded(bad) == list::folded(&word));
                    let Some((_, good)) = good else { continue };
                    let known = good
                        .split(' ')
                        .all(|part| checker.verdict_of(part) == Some(check::Verdict::Good));
                    if known {
                        let first = list::case_of(&word) == list::Case::First;
                        let good = match capital || first {
                            true => with_capital(good),
                            false => good.to_owned(),
                        };
                        hints.push(Hint {
                            text: good,
                            len: end,
                            score: 30,
                            sound: None,
                        });
                    }
                }
            }
            if let Some(expression) = part.strip_prefix(b"expr:") {
                let own = Value::Text(word.clone().into_bytes());
                let before = self.own_variables.insert(b"val".to_vec(), own);
                let found = self.whole_value(expression, out);
                match before {
                    Some(before) => self.own_variables.insert(b"val".to_vec(), before),
                    None => self.own_variables.remove(&b"val"[..]),
                };
                let Ok(Value::List(list)) = found else {
                    continue;
                };
                for one in list.items.borrow().iter() {
                    let Value::List(pair) = one else { continue };
                    let pair = pair.items.borrow();
                    let (Some(text), Some(score)) = (pair.first(), pair.get(1)) else {
                        continue;
                    };
                    if let (Ok(text), Ok(score)) = (text.text(), score.number()) {
                        let text = String::from_utf8_lossy(&text).into_owned();
                        hints.push(Hint {
                            text,
                            len: end,
                            score,
                            sound: None,
                        });
                    }
                }
            }
        }
        hints.sort_by(|a, b| a.score.cmp(&b.score));
        let mut seen = HashMap::new();
        hints.retain(|hint| seen.insert((hint.text.clone(), hint.len), ()).is_none());
        hints.truncate(most);
        Ok(hints)
    }
    /// The first word of a sentence that has mistakes, and of what kind the first one is.
    pub(crate) fn first_mistake(&self, text: &[u8]) -> Option<(Vec<u8>, Kind)> {
        let checker = self.any_checker()?;
        let found = checker.line(text, None, Before::Nothing);
        let first = found.first()?;
        Some((text[first.from..first.to].to_vec(), first.kind))
    }
    pub(crate) fn sound_of(&self, word: &[u8]) -> Vec<u8> {
        let text = String::from_utf8_lossy(word);
        let checker = self.any_checker();
        let lists = checker.iter().flat_map(|checker| checker.lists.iter());
        let mut sounds = lists.map(|(list, _)| &list.traits.sounds);
        match sounds.find(|sounds| !sounds.is_empty()) {
            Some(sounds) => sounds.of(&text).into_bytes(),
            None => word.to_vec(),
        }
    }
    pub(crate) fn checks_spelling(&self) -> bool {
        self.any_checker().is_some()
    }

    /// `:mkspell`.
    pub(crate) fn make_words(
        &mut self,
        args: &[u8],
        bang: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut names: Vec<String> = Vec::new();
        for word in args
            .split(|b| matches!(b, b' ' | b'\t'))
            .filter(|word| !word.is_empty())
        {
            names.push(String::from_utf8_lossy(&self.filename(word)?).into_owned());
        }
        let ascii = names.first().is_some_and(|name| name == "-ascii");
        if ascii {
            names.remove(0);
        }
        let Some(first) = names.first().cloned() else {
            return Err(self.blame(b"mkspell", NEEDS));
        };
        let coding = if ascii { "ascii" } else { "utf-8" };
        let from = if names.len() > 1 {
            names.split_off(1)
        } else {
            names
        };
        let last = first.rsplit('/').next().unwrap_or(&first);
        let to = match () {
            () if from == [first.as_str()] && last.ends_with(".add") => format!("{first}.spl"),
            () if last.ends_with(".spl") => first.clone(),
            () => format!("{first}.{coding}.spl"),
        };
        if from.len() > 8 {
            return Err(TOO_MANY);
        }
        let last = to.rsplit('/').next().unwrap_or(&to);
        let base = last.split('.').next().unwrap_or(last);
        if from != [first.as_str()] && region_of(base).is_some() {
            return Err(NAMED_REGION);
        }
        let path = path_of(&expanded(to.as_bytes()));
        let there = path.exists();
        if there && !bang {
            return Err(EXISTS);
        }
        let foreign = there && read(&path).is_none_or(|data| !data.is_empty() && is_foreign(&data));
        let is_addition = to.ends_with(".add.spl");
        if foreign && !is_addition {
            return Err(self.blame(to.as_bytes(), FOREIGN));
        }
        let mut told: Vec<String> = Vec::new();
        let mut tell = |line: String| told.push(line);
        let mut made = HEAD.to_vec();
        let mut regions = Vec::new();
        for name in from.iter().filter(|_| from.len() > 1) {
            let Some(region) = region_of(name) else {
                return Err(self.blame(name.as_bytes(), BAD_REGION));
            };
            regions.push(region);
        }
        made.extend([b"regions ", &regions.concat()[..], b"\n"].concat());
        let mut list = List::default();
        for (at, name) in from.iter().enumerate() {
            let place = |ending: &str| path_of(&expanded(format!("{name}{ending}").as_bytes()));
            let bits: u8 = if from.len() > 1 { 1 << at } else { 0 };
            let ascii_bit = u8::from(ascii);
            if place(".aff").is_file() {
                let (aff, dic) = (format!("{name}.aff"), format!("{name}.dic"));
                let Some(one) = read(&place(".aff")) else {
                    return Err(self.blame(aff.as_bytes(), NO_OPEN));
                };
                let Some(two) = read(&place(".dic")) else {
                    return Err(self.blame(dic.as_bytes(), NO_OPEN));
                };
                tell(format!("Reading affix file {aff}..."));
                tell(format!("Reading dictionary file {dic}..."));
                let result = list.read_affixes((&aff, &one), (&dic, &two), bits, ascii, &mut tell);
                if let Err(error) = result {
                    return Err(self.blame(dic.as_bytes(), error));
                }
                made.extend(
                    format!("affixes {bits} {ascii_bit} {} {}\n", one.len(), two.len()).bytes(),
                );
                made.extend(one);
                made.extend(two);
                continue;
            }
            let Some(words) = read(&place("")) else {
                return Err(self.blame(name.as_bytes(), NO_OPEN));
            };
            tell(format!("Reading word file {name}..."));
            let start = list.parts.len();
            list.read_words(name, &words, ascii, &mut tell)?;
            // A plain list for a region has a number at each word.
            let words = match bits {
                0 => words,
                _ => with_region(&list, start, at),
            };
            made.extend(format!("words 0 {ascii_bit} {} 0\n", words.len()).bytes());
            made.extend(words);
        }
        if foreign {
            tell(format!(
                "{to} is a file of another program, and stays. vi reads {first} itself."
            ));
        } else {
            tell(format!("Writing spell file {to}..."));
            write_beside(&path, &made)
                .map_err(|_| self.blame(to.as_bytes(), "E514: Write error: %s"))?;
            tell("Done!".into());
        }
        self.spelling.files.borrow_mut().clear();
        self.spelling.forget();
        for line in told {
            writeln!(out, "{line}").map_err(|_| WRITE)?;
        }
        Ok(())
    }
    /// `:spellinfo`.
    pub(crate) fn tell_words(&mut self, out: &mut dyn Write) -> Result<()> {
        let checker = self.checker().ok_or(OFF)?;
        for (list, _) in &checker.lists {
            if list.name.is_empty() {
                continue;
            }
            writeln!(out, "file: {}", short(&list.name)).map_err(|_| WRITE)?;
            for line in &list.traits.info {
                writeln!(out, "{line}").map_err(|_| WRITE)?;
            }
        }
        Ok(())
    }
    /// The lines of `:spelldump`.
    pub(crate) fn all_words(&self, counts: bool) -> Result<Vec<Vec<u8>>> {
        let checker = self.checker().ok_or(OFF)?;
        let _ = counts;
        let mut lines = Vec::new();
        let with_regions = checker
            .lists
            .iter()
            .find(|(list, _)| !list.regions.is_empty());
        if let Some((list, 0xff)) = with_regions {
            lines.push([b"/regions=", &list.regions.concat()[..]].concat());
        }
        for (list, regions) in &checker.lists {
            if list.name.is_empty() {
                continue;
            }
            lines.push(format!("# file: {}", short(&list.name)).into_bytes());
            let mut words: Vec<(String, String)> = Vec::new();
            for part in &list.parts {
                for at in 0..part.len() {
                    if words.len() > 5_000_000 || crate::interrupt::interrupted() {
                        break;
                    }
                    part.forms(at, &mut |found| {
                        if found.regions != 0 && found.regions & regions == 0
                            || found.marks & list::ONLY_IN_COMPOUND != 0
                        {
                            return;
                        }
                        let mut flags = String::new();
                        let marks = [(list::KEEP, '='), (list::BANNED, '!'), (list::RARE, '?')];
                        flags.extend(
                            marks
                                .iter()
                                .filter(|(mark, _)| found.marks & mark != 0)
                                .map(|own| own.1),
                        );
                        if *regions == 0xff {
                            let bits = (0..8).filter(|bit| found.regions >> bit & 1 == 1);
                            flags.extend(bits.map(|bit| char::from(b'1' + bit)));
                        }
                        words.push((found.text.to_owned(), flags));
                    });
                }
            }
            words.sort_by_cached_key(|(text, flags)| {
                (
                    flags.contains('='),
                    list::folded(text),
                    text.clone(),
                    flags.clone(),
                )
            });
            words.dedup();
            lines.extend(words.into_iter().map(|(text, flags)| {
                let slash = if flags.is_empty() { "" } else { "/" };
                format!("{text}{slash}{flags}").into_bytes()
            }));
        }
        Ok(lines)
    }
    /// The right words that start with some text, for completion: Vim's reference manual,
    /// complete. `any` is set if they count although nothing checks the text.
    pub fn right_words(&self, start: &[u8], any: bool) -> Vec<Vec<u8>> {
        let checker = if any {
            self.any_checker()
        } else {
            self.checker()
        };
        let (Some(checker), Ok(start)) = (checker, std::str::from_utf8(start)) else {
            return Vec::new();
        };
        let mut letters = start.chars();
        let first = letters.next().is_some_and(char::is_uppercase);
        let all = first && start.chars().count() > 1 && !letters.any(char::is_lowercase);
        let small = list::folded(start);
        let mut words = Vec::new();
        for (list, regions) in &checker.lists {
            for part in &list.parts {
                for at in 0..part.len() {
                    if words.len() > 100_000 || crate::interrupt::interrupted() {
                        break;
                    }
                    part.forms(at, &mut |found| {
                        let away = found.regions != 0 && found.regions & regions == 0;
                        let wrong = list::ONLY_IN_COMPOUND | list::BANNED;
                        if away || found.marks & wrong != 0 {
                            return;
                        }
                        let text = &found.text;
                        if !list::folded(text).starts_with(&small) {
                            return;
                        }
                        let word = match found.marks & list::KEEP != 0 {
                            true => text.to_string(),
                            _ if all => text.to_uppercase(),
                            _ if first => {
                                let mut letters = text.chars();
                                let first = letters.next().map(char::to_uppercase);
                                first.into_iter().flatten().chain(letters).collect()
                            }
                            _ => text.to_string(),
                        };
                        if word.starts_with(start) {
                            words.push(word);
                        }
                    });
                }
            }
        }
        words.sort_by_cached_key(|word| (list::folded(word), word.clone()));
        words.dedup();
        words.into_iter().map(String::into_bytes).collect()
    }
    /// `:spellrepall`: what the last suggestion took the place of goes everywhere. Returns how
    /// often it was there.
    pub fn replace_everywhere(&mut self) -> Result<usize> {
        let last = self.spelling.replaced.clone();
        let Some((old, new)) = last.filter(|(old, _)| !old.is_empty()) else {
            return Err(NOTHING_BEFORE);
        };
        self.modifiable()?;
        // Characters, not bytes: a dash or a quotation mark is none of a word.
        let is_word = |unit: Option<Unit>| {
            unit.is_some_and(|unit| crate::classes::class(unit.scalar().unwrap_or('\u{1}')) == 2)
        };
        let mut count = 0;
        let mut lines = 0;
        for row in 1..=self.buffer.rows() {
            let Some(line) = self.buffer.line(row) else {
                continue;
            };
            let mut made = Vec::new();
            let mut at = 0;
            let mut here = 0;
            let mut before = None;
            while let Some(unit) = line[at..].units().next() {
                let after = line[at..].strip_prefix(&old[..]);
                let ends = after.is_some_and(|after| !is_word(after.units().next()));
                let found = ends && !is_word(before);
                let width = if found { old.len() } else { unit.width() };
                let own = &line[at..at + width];
                made.extend_from_slice(if found { &new } else { own });
                before = own.units().next_back();
                here += usize::from(found);
                at += width;
            }
            if here > 0 {
                self.buffer.edit(row - 1, 1, vec![made.into()])?;
                (count, lines) = (count + here, lines + 1);
            }
        }
        if count == 0 {
            return Err(self.blame(&old, NOT_FOUND));
        }
        let s = |n: usize| if n == 1 { "" } else { "s" };
        self.note = format!(
            "{count} substitution{} on {lines} line{}",
            s(count),
            s(lines)
        );
        Ok(count)
    }
    /// `:spellgood` and the others, as commands.
    pub(crate) fn spell_command(
        &mut self,
        args: &[u8],
        say: Say,
        bang: bool,
        count: Option<usize>,
    ) -> Result<()> {
        if args.is_empty() {
            let name = match say {
                Say::Good => "spellgood",
                Say::Wrong => "spellwrong",
                Say::Rare => "spellrare",
                Say::Nothing => "spellundo",
            };
            return Err(self.blame(name.as_bytes(), NEEDS));
        }
        self.say_of_word(args, say, (!bang).then_some(count.unwrap_or(1)))
    }
}

/// The name of a file, with ~ for the home folder.
fn short(name: &[u8]) -> String {
    String::from_utf8_lossy(&crate::names::from_home(name.to_vec())).into_owned()
}
fn can_write(folder: &Path) -> bool {
    let own = folder.join(format!(".vi-{}", std::process::id()));
    let made = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&own);
    made.is_ok_and(|_| fs::remove_file(&own).is_ok())
}
/// Writes a file under another name first, so that nobody sees a part of it.
fn write_beside(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}", std::process::id()));
    let beside = PathBuf::from(beside);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&beside)?;
    let done = file
        .write_all(data)
        .and_then(|()| fs::rename(&beside, path));
    if done.is_err() {
        let _ = fs::remove_file(&beside);
    }
    done
}
/// A plain list with the number of a region at each word.
fn with_region(list: &List, from: usize, region: usize) -> Vec<u8> {
    let mut text = Vec::new();
    for part in &list.parts[from..] {
        for at in 0..part.len() {
            part.forms(at, &mut |found| {
                text.extend(found.text.bytes());
                text.push(b'/');
                let marks = [(list::KEEP, b'='), (list::BANNED, b'!'), (list::RARE, b'?')];
                text.extend(
                    marks
                        .iter()
                        .filter(|(mark, _)| found.marks & mark != 0)
                        .map(|own| own.1),
                );
                text.extend(format!("{}\n", region + 1).bytes());
            });
        }
    }
    text
}
/// Whether a value of spellsuggest names what is here.
pub(crate) fn is_method(value: &[u8]) -> bool {
    items(value).iter().all(|part| {
        let count = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
        let named = |name: &[u8]| part.strip_prefix(name);
        matches!(&part[..], b"best" | b"double" | b"fast")
            || count(part)
            || named(b"file:").is_some()
            || named(b"expr:").is_some()
            || named(b"timeout:").is_some_and(|time| count(time.strip_prefix(b"-").unwrap_or(time)))
    })
}
/// Whether a value of spellcapcheck is a pattern.
pub(crate) fn is_end(value: &[u8]) -> bool {
    end_of(value).is_some()
}
fn end_of(value: &[u8]) -> Option<Pattern> {
    let context = Context {
        magic: true,
        icase: false,
        smartcase: false,
        replacement: None,
        cursor: Place { row: 1, col: 0 },
        mark: &|_| None,
        area: None,
        tabstop: crate::Stops::EIGHT,
        outer: Outer::No,
    };
    Pattern::new(value, None, &context).ok()
}
