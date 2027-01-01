//! What the locale of the environment says of dates and numbers. The values
//! come from the locales that the system has installed: the compiled files in
//! /usr/lib/locale, alone or in the archive of many locales, or the lines of
//! text in /usr/share/locale on macOS and FreeBSD (setlocale(3)).
#![forbid(unsafe_code)]
pub mod archive;
pub mod elements;
pub mod find;
pub mod format;
pub mod letters;
pub mod numbers;
pub mod times;

use bu_locale::places::Places;
use find::Locales;
use format::{Category, File, CATEGORIES};
pub use letters::Letters;
pub use numbers::Numbers;
use std::borrow::Cow;
use std::env;
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
pub use times::{Era, Times};

/// A value of a locale, in its character set.
pub type Text = Cow<'static, [u8]>;

const fn text(s: &'static str) -> Text {
    Cow::Borrowed(s.as_bytes())
}

/// Where a program has its environment. A shell has its own variables.
pub type Variables<'a> = dyn Fn(&str) -> Option<OsString> + 'a;

/// The locale that the variables have for a category, and whether the
/// variable of the category itself names it.
pub fn current_in(get: &Variables, category: &str) -> (OsString, bool) {
    for key in ["LC_ALL", category, "LANG"] {
        if let Some(value) = get(key).filter(|value| !value.is_empty()) {
            return (value, key == category);
        }
    }
    ("POSIX".into(), false)
}

/// The same, with the environment of the process.
pub fn current(category: &str) -> (OsString, bool) {
    current_in(&|key| env::var_os(key), category)
}

/// Whether a locale has the values of C. No file is needed for it.
pub fn is_plain(name: &OsStr) -> bool {
    find::is_builtin(name) || find::normalized(name) == "C.utf8"
}

/// The lines of text of a category take a few thousand bytes.
const MAX_TEXT: u64 = 64 * 1024;

/// A category as the system has it.
enum Values {
    Compiled(File),
    /// Lines of text, as macOS and FreeBSD have them.
    Lines(Vec<u8>),
    /// The system has the locale of this name, but no weights for its order.
    Unordered(OsString),
}

/// How the locale of LC_COLLATE orders text.
pub enum Order {
    /// By the weights in its compiled file.
    Weights(File),
    /// In UTF-8 by the rules of the language in this name, for which the system
    /// itself has no weights that a program can read.
    Language(OsString),
}

/// Whether this system has no compiled weights of its own. Linux has them for
/// each locale that is installed, and the order of any other one is that of C.
const NO_WEIGHTS: bool = !cfg!(target_os = "linux");
/// Whether a locale can lack files here: Breenix takes the classes and the order of
/// characters in each language from its programs.
const NO_FILES: bool = cfg!(target_os = "breenix");

struct System<'a> {
    get: &'a Variables<'a>,
    locales: Locales,
}

/// The directory of the locales in the way of macOS and FreeBSD.
pub fn text_directory(get: &Variables) -> PathBuf {
    match get("PATH_LOCALE").filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => "/usr/share/locale".into(),
    }
}

/// The file of a category there.
fn text_path(get: &Variables, name: &OsStr, category: &str) -> PathBuf {
    let mut path = text_directory(get);
    path.extend([name, OsStr::new(category)]);
    path
}

impl System<'_> {

    fn load(&self, name: &OsStr, category: Category) -> Option<Values> {
        match self.locales.load(name, category) {
            Ok(file) => Some(Values::Compiled(file)),
            Err(find::Missing::Invalid) => None,
            // These two are not lines of text there.
            Err(find::Missing::NotFound) if category.name == "LC_COLLATE" => {
                let is_utf8 = find::codeset_of_name(name)
                    .is_some_and(|codeset| find::normalized_codeset(codeset) == b"utf8");
                let is_there = NO_WEIGHTS && is_utf8 && self.is_there(name, category);
                is_there.then(|| Values::Unordered(name.to_owned()))
            }
            Err(find::Missing::NotFound) if category.name == "LC_CTYPE" => None,
            Err(find::Missing::NotFound) => {
                let data = find::read_all(&text_path(self.get, name, category.name), MAX_TEXT)?;
                Some(Values::Lines(data))
            }
        }
    }

    /// Whether every category names a locale that is there. A program stays in
    /// the C locale if one does not. The locale of `values` has them all.
    fn is_complete(&self, known: &OsStr, values: &Values) -> bool {
        // The others do not exist on the systems that have lines of text.
        let count = match values {
            Values::Compiled(_) => CATEGORIES.len(),
            Values::Lines(_) | Values::Unordered(_) => 6,
        };
        CATEGORIES[..count].iter().all(|&category| {
            let (name, _) = current_in(self.get, category.name);
            name == known || is_plain(&name) || self.is_there(&name, category)
        })
    }

    fn is_there(&self, name: &OsStr, category: Category) -> bool {
        let path = text_path(self.get, name, category.name);
        // macOS has the file LC_MESSAGES in a directory of the same name.
        let nested = path.join(category.name);
        let is_nested = || category.name == "LC_MESSAGES" && nested.is_file();
        self.locales.load(name, category).is_ok()
            || path.is_file()
            || is_nested()
            || NO_FILES && find::is_language(name)
    }
}

/// Whether the system has this category of a locale in the way of macOS and FreeBSD. They have
/// six categories, and the others of a locale count as there with its LC_TIME.
pub fn has_lines(name: &OsStr, category: Category) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || name == ".." {
        return false;
    }
    let is_common = CATEGORIES[..6].contains(&category);
    let path = text_path(
        &|key| env::var_os(key),
        name,
        if is_common { category.name } else { "LC_TIME" },
    );
    path.is_file() || category.name == "LC_MESSAGES" && path.join(category.name).is_file()
}

/// The character set of a locale of macOS or FreeBSD, which is the end of its name. A name without
/// that can be a link, or its LC_CTYPE can be one, so the folder that has the file says it then. A
/// folder that does not say it either is UTF-8.
pub fn codeset_of_lines(name: &OsStr) -> Vec<u8> {
    if let Some(codeset) = find::codeset_of_name(name) {
        return codeset.to_vec();
    }
    let path = text_path(&|key| env::var_os(key), name, "LC_CTYPE");
    let real = path.canonicalize().unwrap_or(path);
    let folder = real.parent().and_then(Path::file_name);
    let codeset = folder.and_then(find::codeset_of_name);
    codeset.unwrap_or(b"UTF-8").to_vec()
}

/// The lines of text that macOS and FreeBSD have for a category, without those of LC_CTYPE and
/// LC_COLLATE, which are not text.
pub fn lines(name: &OsStr, category: Category) -> Option<Vec<Vec<u8>>> {
    let is_text = CATEGORIES[..6].contains(&category)
        && !matches!(category.name, "LC_CTYPE" | "LC_COLLATE");
    if !is_text || !has_lines(name, category) {
        return None;
    }
    let mut path = text_path(&|key| env::var_os(key), name, category.name);
    if path.is_dir() {
        path.push(category.name);
    }
    let data = find::read_all(&path, MAX_TEXT)?;
    Some(data.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect())
}

/// Who asks, which decides what a category that is not installed does.
#[derive(Clone, Copy, PartialEq)]
pub enum Reader {
    /// It leaves a program in the C locale.
    Program,
    /// A shell with the variables that it started with. If LANG names a locale
    /// that is installed, each category counts by itself, and LANG names that
    /// of a missing one. If not, the shell is a program like any other.
    ShellStart,
    /// A shell that set one of the variables. Each category counts by itself.
    Shell,
}

/// The elements of LC_COLLATE that compare bytes, a quarter of all, and the table
/// that has the place of each character.
const WEIGHTS: Range<usize> = 0..6;
const PLACES: Range<usize> = 17..18;

/// The values of a category, or nothing if they are those of the C locale.
fn values(get: &Variables, category: &str, reader: Reader) -> Option<Values> {
    values_of(get, category, reader, WEIGHTS)
}

fn values_of(
    get: &Variables,
    category: &str,
    reader: Reader,
    part: Range<usize>,
) -> Option<Values> {
    let (name, _) = current_in(get, category);
    if is_plain(&name) {
        return None;
    }
    let system = System {
        get,
        locales: Locales::of(get("LOCPATH")).reading(part),
    };
    let category = Category::named(category.as_bytes())?;
    let own = system.load(&name, category);
    let is_complete = |own| reader == Reader::Shell || system.is_complete(&name, own);
    if own.as_ref().is_some_and(is_complete) {
        return own;
    }
    let value = |key| get(key).filter(|value| !value.is_empty());
    if reader == Reader::Program || value("LC_ALL").is_some() {
        return None;
    }
    let lang = value("LANG")?;
    if is_plain(&lang) {
        return own;
    }
    let default = system.load(&lang, category)?;
    Some(own.unwrap_or(default))
}

/// How LC_COLLATE orders text, or nothing where the bytes do, as in C.
pub fn order(get: &Variables, reader: Reader) -> Option<Order> {
    match values(get, "LC_COLLATE", reader)? {
        Values::Compiled(file) => Some(Order::Weights(file)),
        Values::Lines(_) => None,
        Values::Unordered(name) => Some(Order::Language(name)),
    }
}

/// The places of the characters in the order of LC_COLLATE, for ranges in patterns.
/// Only compiled locales have them.
pub fn places(get: &Variables, reader: Reader) -> Option<Arc<Places>> {
    match values_of(get, "LC_COLLATE", reader, PLACES)? {
        Values::Compiled(file) => {
            let places = Places::new(file.words(PLACES.start).collect())?;
            let later = elements::Later::new(get, reader);
            Some(Arc::new(places.with_weights(Box::new(later))))
        }
        _ => None,
    }
}

/// What LC_MESSAGES says a yes is.
pub struct YesExpression {
    /// An extended regular expression, such as `^[+1yY]`.
    pub text: Vec<u8>,
    pub is_utf8: bool,
}

/// The expression for a yes in the locale of the environment, or nothing if it is that of
/// C. Only compiled locales have one here.
pub fn yes_expression() -> Option<YesExpression> {
    let get = |key: &str| env::var_os(key);
    let Values::Compiled(file) = values(&get, "LC_MESSAGES", Reader::Program)? else {
        return None;
    };
    let text = file.string(0).to_vec();
    let is_utf8 = file.string(4) == b"UTF-8";
    (!text.is_empty()).then_some(YesExpression { text, is_utf8 })
}

/// Whether this system has the classes or the order of characters of a locale in its
/// programs, and not in a compiled file of the locale.
pub fn is_built_in(name: &OsStr, category: Category) -> bool {
    NO_FILES && matches!(category.name, "LC_CTYPE" | "LC_COLLATE") && find::is_language(name)
}

/// `places` for the environment of this program, which reads them only once.
pub fn own_places() -> Option<Arc<Places>> {
    static OWN: OnceLock<Option<Arc<Places>>> = OnceLock::new();
    let read = || places(&|key| env::var_os(key), Reader::Program);
    OWN.get_or_init(read).clone()
}

/// Whether every category of the environment names a locale that is there.
pub fn is_installed() -> bool {
    is_installed_in(&|key| env::var_os(key))
}

/// The same for these variables.
pub fn is_installed_in(get: &Variables) -> bool {
    let system = System {
        get,
        locales: Locales::of(get("LOCPATH")).reading(WEIGHTS),
    };
    // Other systems have only these.
    let count = match cfg!(target_os = "linux") {
        true => CATEGORIES.len(),
        false => 6,
    };
    CATEGORIES[..count].iter().all(|&category| {
        let (name, _) = current_in(get, category.name);
        is_plain(&name) || system.is_there(&name, category)
    })
}

#[cfg(test)]
mod tests;
