//! Finding page files: man(1)'s sections, extensions, and search order.
use bu_man::{
    command,
    config::Config,
    index::{Entry, Kind},
    name, page,
    search::{glob, load},
};
use bu_regex::Regex;
use bu_roff::Named;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
};

/// man(1), "DEFAULTS": the sections in the order they are searched.
const SECTIONS: &[&str] = &[
    "1", "n", "l", "8", "3", "0", "2", "3type", "3posix", "3pm", "3perl", "3am", "5", "4", "9",
    "6", "7",
];

/// How an operand names pages.
pub enum Wanted<'a> {
    Name(&'a OsStr),
    Regex(Regex),
    Wildcard(String),
}

/// A page that was found.
#[derive(Clone, Debug)]
pub struct Page {
    /// The hierarchy, against which `.so` names are resolved.
    pub root: PathBuf,
    pub file: PathBuf,
    pub name: OsString,
    /// Empty for a file that was given itself.
    pub extension: OsString,
}

impl Page {
    /// How prompts name it: `NAME(SECTION)`, or the name of a file.
    pub fn title(&self) -> OsString {
        if self.extension.is_empty() {
            return self.name.clone();
        }
        let parts = [self.name.as_bytes(), b"(", self.extension.as_bytes(), b")"];
        OsString::from_vec(parts.concat())
    }

    /// Its name without the section, which the name of a file can end in.
    pub fn base(&self) -> &OsStr {
        match self.extension.is_empty() {
            true => Path::new(&self.name).file_stem().unwrap_or(&self.name),
            false => &self.name,
        }
    }

    fn at(root: &Path, file: PathBuf) -> Option<Self> {
        let base = file.file_name()?.as_bytes();
        let (name, extension) = page::split_name(page::uncompressed(base).0)?;
        Some(Self {
            root: root.to_owned(),
            name: OsStr::from_bytes(name).to_owned(),
            extension: OsStr::from_bytes(extension).to_owned(),
            file,
        })
    }
}

type Listing = Rc<Vec<OsString>>;

pub struct Finder<'a> {
    pub config: &'a Config,
    pub roots: &'a [PathBuf],
    pub sections: Vec<String>,
    /// `-e`: an extension, with or without its section.
    pub extension: Option<String>,
    pub ignore_case: bool,
    /// Do not match descriptions with --regex and --wildcard.
    pub names_only: bool,
    listings: RefCell<HashMap<PathBuf, Listing>>,
}

fn is_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// The names in a directory, in order.
fn list(directory: &Path) -> Vec<OsString> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .collect();
    names.sort();
    names
}

impl<'a> Finder<'a> {
    pub fn new(config: &'a Config, roots: &'a [PathBuf], sections: Vec<String>) -> Self {
        let sections = if !sections.is_empty() {
            sections
        } else if !config.sections.is_empty() {
            config.sections.clone()
        } else {
            SECTIONS.iter().map(|&s| s.to_owned()).collect()
        };
        Self {
            config,
            roots,
            sections,
            extension: None,
            ignore_case: true,
            names_only: false,
            listings: RefCell::default(),
        }
    }

    fn listing(&self, directory: &Path) -> Listing {
        self.listings
            .borrow_mut()
            .entry(directory.to_owned())
            .or_insert_with(|| Rc::new(list(directory)))
            .clone()
    }

    /// Whether an operand can name a section for the operands after it: one of
    /// the list, or one such as `3ssl` that extends one.
    pub fn is_section(&self, word: &OsStr) -> bool {
        let Some(word) = word.to_str() else {
            return false;
        };
        let extends = |section: &String| {
            section.len() == 1
                && is_digit(section)
                && word.starts_with(section.as_str())
                && word.chars().nth(1).is_some_and(char::is_alphabetic)
                && word.chars().all(char::is_alphanumeric)
        };
        self.sections.iter().any(|s| s == word || extends(s))
    }

    /// Where an extension comes in the search order. One that is not listed
    /// stands with the section it extends.
    fn rank(&self, extension: &OsStr) -> usize {
        let extension = extension.as_bytes();
        let place = |matches: &dyn Fn(&String) -> bool| self.sections.iter().position(matches);
        place(&|s| s.as_bytes() == extension)
            .or_else(|| place(&|s| extension.starts_with(s.as_bytes())))
            .unwrap_or(self.sections.len())
    }

    fn same(&self, a: &[u8], b: &[u8]) -> bool {
        a == b
            || self.ignore_case && name::decode(a).to_lowercase() == name::decode(b).to_lowercase()
    }

    fn matches(&self, wanted: &Wanted<'_>, name: &[u8]) -> bool {
        match wanted {
            Wanted::Name(text) => self.same(text.as_bytes(), name),
            Wanted::Regex(regex) => regex.is_match_bytes(name).unwrap_or(false),
            Wanted::Wildcard(pattern) => {
                let name = name::decode(name);
                if self.ignore_case {
                    glob(&pattern.to_lowercase(), &name.to_lowercase())
                } else {
                    glob(pattern, &name)
                }
            }
        }
    }

    fn wants_extension(&self, extension: &OsStr, section: &str) -> bool {
        let Some(extension) = extension.as_bytes().strip_prefix(section.as_bytes()) else {
            return false;
        };
        self.extension.as_ref().is_none_or(|wanted| {
            let wanted = wanted.as_bytes();
            extension == wanted || wanted.strip_prefix(section.as_bytes()) == Some(extension)
        })
    }

    /// The page files of one section in one hierarchy: `manS*/*.S*`. The pages
    /// of one such as 3pm may be in the directory of the section it extends.
    fn files(&self, root: &Path, section: &str) -> Vec<Page> {
        let mut out = Vec::new();
        let prefix = format!("man{section}");
        let whole: String = "man".chars().chain(section.chars().take(1)).collect();
        for directory in self.listing(root).iter() {
            if !directory.as_bytes().starts_with(prefix.as_bytes()) && *directory != *whole {
                continue;
            }
            let directory = root.join(directory);
            for file in self.listing(&directory).iter() {
                out.extend(
                    Page::at(root, directory.join(file))
                        .filter(|p| self.wants_extension(&p.extension, section)),
                );
            }
        }
        out
    }

    /// The pages an operand names, best first: a name in its own case, then
    /// the order of the sections. With `section`, only that one is searched.
    pub fn find(&self, wanted: &Wanted<'_>, section: Option<&str>) -> Vec<Page> {
        let only = section.map(str::to_owned);
        let sections = only.as_slice();
        let sections = if sections.is_empty() {
            &self.sections
        } else {
            sections
        };
        let mut found: Vec<Page> = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |found: &mut Vec<Page>, page: Page| {
            // A page and its compressed copy are one page.
            let file = page.file.as_os_str().as_bytes();
            if seen.insert(page::uncompressed(file).0.to_vec()) {
                found.push(page);
            }
        };
        for section in sections {
            for root in self.roots {
                for page in self.files(root, section) {
                    if self.matches(wanted, page.name.as_bytes()) {
                        add(&mut found, page);
                    }
                }
            }
        }
        // The index knows the other names that a page gives itself, and what
        // pages say they are for. A pattern matches in all of them.
        let patterns = !matches!(wanted, Wanted::Name(_));
        if found.is_empty() || patterns {
            for root in self.roots {
                let Ok(index) = load(self.config, root) else {
                    continue;
                };
                for section in sections {
                    for entry in &index.entries {
                        let hit = self.matches(wanted, &name::encode(&entry.name))
                            || patterns
                                && !self.names_only
                                && self.describes(wanted, &entry.summary);
                        if hit && self.wants_extension(OsStr::new(&entry.extension), section) {
                            if let Some(page) = from_index(root, entry) {
                                add(&mut found, page);
                            }
                        }
                    }
                }
            }
        }
        let exact = |page: &Page| match wanted {
            Wanted::Name(name) => page.name != *name,
            _ => false,
        };
        found.sort_by_key(|page| (exact(page), self.rank(&page.extension)));
        found
    }

    /// Whether a description matches: a wildcard is held against each word.
    fn describes(&self, wanted: &Wanted<'_>, summary: &str) -> bool {
        match wanted {
            Wanted::Wildcard(_) => summary
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| !word.is_empty() && self.matches(wanted, &name::encode(word))),
            _ => self.matches(wanted, &name::encode(summary)),
        }
    }

    /// `NAME.SECTION` or `NAME(SECTION)` as the two parts.
    pub fn split<'b>(&self, word: &'b OsStr) -> Option<(&'b OsStr, String)> {
        let text = word.as_bytes();
        let (name, section) = match text.strip_suffix(b")") {
            Some(rest) => {
                let open = rest.iter().rposition(|&b| b == b'(')?;
                (&rest[..open], &rest[open + 1..])
            }
            None => page::split_name(text)?,
        };
        let section = std::str::from_utf8(section).ok()?;
        let listed = self.sections.iter().any(|s| s == section) || is_digit(section);
        (listed && !name.is_empty()).then(|| (OsStr::from_bytes(name), section.to_owned()))
    }

    /// Every page of the sections, for -K, in the order of the sections.
    pub fn every(&self, section: Option<&str>) -> Vec<Page> {
        self.find(&Wanted::Wildcard("*".into()), section)
    }
}

fn from_index(root: &Path, entry: &Entry) -> Option<Page> {
    let own = match entry.kind {
        Kind::Page | Kind::Alias => &entry.name,
        Kind::Name => &entry.pointer,
        // There is no source to format.
        Kind::Cat | Kind::CatName => return None,
    };
    let file = [&*name::encode(own), b".", &*name::encode(&entry.extension)].concat();
    let directory = root.join(format!("man{}", entry.section));
    let file = page::find(&directory.join(OsStr::from_bytes(&file))).ok()?;
    Page::at(root, file)
}

/// A page's file and contents after the links and the first requests of `.so`
/// that lead to another, or `None` after saying why it leads nowhere: the reference
/// passes over such a page as if it were missing. Nothing reads the file again,
/// since it may be a pipe.
pub fn resolve(
    command: &str,
    found: &Page,
    named: &Named,
) -> Option<(PathBuf, io::Result<Vec<u8>>)> {
    let mut file = found.file.clone();
    let mut text = match page::read(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        // Displaying it reports the problem.
        Err(e) => return Some((file, Err(e))),
    };
    if page::alias(&text).is_some() {
        match page::follow(&found.file, text.clone(), &found.root, named) {
            Ok(Ok(target)) => (file, text) = target,
            Ok(Err(name)) => {
                let name = name.as_bytes();
                let message = if name == found.file.as_os_str().as_bytes() {
                    [name, b" is self referencing"].concat()
                } else {
                    [b"can't resolve ", name].concat()
                };
                command::report(command, &message);
                return None;
            }
            Err(_) => return Some((file, Ok(text))),
        }
    }
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_symlink()) {
        file = fs::canonicalize(&file).unwrap_or(file);
    }
    Some((file, Ok(text)))
}
