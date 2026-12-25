//! Where the compiled files of a locale are, by its name.
use crate::archive;
use crate::format::{Category, File, CATEGORIES};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::ops::Range;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::{env, fs};

pub const SYSTEM: &str = "/usr/lib/locale";
const ALIASES: &str = "/usr/share/locale/locale.alias";
/// No compiled category is near this size.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The parts of `language_TERRITORY.codeset@modifier`, each with its mark.
struct Parts<'a> {
    language: &'a [u8],
    territory: &'a [u8],
    codeset: &'a [u8],
    modifier: &'a [u8],
}

impl<'a> Parts<'a> {
    fn new(name: &'a [u8]) -> Self {
        let cut = |s: &'a [u8], mark: u8| {
            let at = s.iter().position(|&b| b == mark).unwrap_or(s.len());
            s.split_at(at)
        };
        let (rest, modifier) = cut(name, b'@');
        let (rest, codeset) = cut(rest, b'.');
        let (language, territory) = cut(rest, b'_');
        Self {
            language,
            territory,
            codeset,
            modifier,
        }
    }
}

/// The name of a character set without its punctuation, in small letters,
/// and after `iso` when it is a number.
pub fn normalized_codeset(codeset: &[u8]) -> Vec<u8> {
    let name: Vec<u8> = codeset
        .iter()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(u8::to_ascii_lowercase)
        .collect();
    if !name.is_empty() && name.iter().all(u8::is_ascii_digit) {
        return [b"iso", &name[..]].concat();
    }
    name
}

/// The name of a locale as it is installed: `xx_YY.UTF-8` as `xx_YY.utf8`.
pub fn normalized(name: &OsStr) -> OsString {
    let parts = Parts::new(name.as_bytes());
    let Some(codeset) = parts.codeset.strip_prefix(b".") else {
        return name.to_owned();
    };
    OsString::from_vec(
        [
            parts.language,
            parts.territory,
            b".",
            &normalized_codeset(codeset),
            parts.modifier,
        ]
        .concat(),
    )
}

/// The names that a system without files for its locales takes: a language, and
/// maybe a territory, with UTF-8.
pub(crate) fn is_language(name: &OsStr) -> bool {
    let parts = Parts::new(name.as_bytes());
    let is_letters =
        |s: &[u8], is_letter: fn(&u8) -> bool| matches!(s.len(), 2 | 3) && s.iter().all(is_letter);
    let territory = parts.territory.strip_prefix(b"_");
    is_letters(parts.language, u8::is_ascii_lowercase)
        && territory.is_none_or(|s| is_letters(s, u8::is_ascii_uppercase))
        && normalized_codeset(parts.codeset) == b"utf8"
}

/// The names to look for in a list of languages, the most special first.
pub fn languages(name: &OsStr) -> [Vec<u8>; 4] {
    let parts = Parts::new(name.as_bytes());
    [
        [parts.language, parts.territory, parts.modifier].concat(),
        [parts.language, parts.modifier].concat(),
        [parts.language, parts.territory].concat(),
        parts.language.to_vec(),
    ]
}

/// The character set in the name of a locale.
pub fn codeset_of_name(name: &OsStr) -> Option<&[u8]> {
    let codeset = Parts::new(name.as_bytes()).codeset;
    codeset.get(1..).filter(|codeset| !codeset.is_empty())
}

/// The locale that an alias file has for a name.
fn alias(name: &[u8]) -> Option<Vec<u8>> {
    aliases(&fs::read(ALIASES).ok()?)
        .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.to_vec())
}

/// The names and their values in an alias file, locale.alias(5).
pub fn aliases(text: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    text.split(|&b| b == b'\n').filter_map(|line| {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty());
        let name = words.next().filter(|name| !name.starts_with(b"#"))?;
        Some((name, words.next()?))
    })
}

/// The locales of the system, and those of LOCPATH.
pub struct Locales {
    archive: Option<fs::File>,
    path: Option<Vec<PathBuf>>,
    /// The elements that are read of LC_COLLATE, or else all of it.
    part: Option<Range<usize>>,
}

/// Why a locale cannot be used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Missing {
    NotFound,
    /// The name cannot be that of a locale.
    Invalid,
}

pub fn is_builtin(name: &OsStr) -> bool {
    name == "C" || name == "POSIX"
}

impl Default for Locales {
    fn default() -> Self {
        Self::new()
    }
}

impl Locales {
    pub fn new() -> Self {
        Self::of(env::var_os("LOCPATH"))
    }

    /// The locales when LOCPATH has this value.
    pub fn of(path: Option<OsString>) -> Self {
        // LOCPATH takes the place of the archive.
        let path: Option<Vec<PathBuf>> = path
            .filter(|p| !p.is_empty())
            .map(|p| env::split_paths(&p).collect());
        let archive = match path {
            Some(_) => None,
            None => fs::File::open(Path::new(SYSTEM).join(archive::NAME)).ok(),
        };
        Self {
            archive,
            path,
            part: None,
        }
    }

    /// The same, which read only these elements of LC_COLLATE.
    pub(crate) fn reading(self, part: Range<usize>) -> Self {
        Self {
            part: Some(part),
            ..self
        }
    }

    /// A compiled category of a locale other than C and POSIX.
    pub fn load(&self, name: &OsStr, category: Category) -> Result<File, Missing> {
        let bytes = name.as_bytes();
        if bytes.starts_with(b"/") && !bytes.windows(3).any(|w| w == b"/..") {
            return Err(Missing::NotFound);
        }
        if bytes.is_empty() || bytes.contains(&b'/') || name == ".." || bytes.len() > 255 {
            return Err(Missing::Invalid);
        }
        self.named(bytes, category)
            .or_else(|| self.named(&alias(bytes)?, category))
            .ok_or(Missing::NotFound)
    }

    fn named(&self, name: &[u8], category: Category) -> Option<File> {
        let file = self
            .archived(name, category)
            .or_else(|| self.in_directory(name, category))?;
        let wanted = Parts::new(name).codeset;
        let is_right = wanted.len() < 2
            || normalized_codeset(&wanted[1..]) == normalized_codeset(codeset(&file, category));
        is_right.then_some(file)
    }

    fn archived(&self, name: &[u8], category: Category) -> Option<File> {
        let archive = self.archive.as_ref()?;
        let name = normalized(OsStr::from_bytes(name));
        let entry = archive::lookup(archive, name.as_bytes()).ok()??;
        let place = entry.place(CATEGORIES.iter().position(|&c| c == category)?);
        self.parse(archive, place, category)
    }

    fn in_directory(&self, name: &[u8], category: Category) -> Option<File> {
        let parts = Parts::new(name);
        let plain = parts.codeset.get(1..).map(|codeset| {
            let codeset = normalized_codeset(codeset);
            [b".", &codeset[..]].concat()
        });
        let mut codesets = vec![parts.codeset];
        if let Some(plain) = &plain {
            codesets.extend([&plain[..], b""]);
        }
        let mut names: Vec<Vec<u8>> = Vec::new();
        for modifier in [parts.modifier, b""] {
            for territory in [parts.territory, b""] {
                for codeset in &codesets {
                    let name = [parts.language, territory, codeset, modifier].concat();
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        // Only LOCPATH counts when it is set.
        let system = [PathBuf::from(SYSTEM)];
        for dir in self.path.as_deref().unwrap_or(&system) {
            for name in &names {
                let path = dir.join(OsStr::from_bytes(name)).join(category.file());
                let file = open(&path, MAX_BYTES);
                let file =
                    file.and_then(|(file, size)| self.parse(&file, (0, size as u32), category));
                if file.is_some() {
                    return file;
                }
            }
        }
        None
    }

    /// Read a compiled category that is a part of a file.
    fn parse(&self, file: &fs::File, place: archive::Place, category: Category) -> Option<File> {
        if let Some(part) = self.part.clone().filter(|_| category.name == "LC_COLLATE") {
            return File::part(category, place.1, part, |at, size| {
                archive::part(file, (place.0.checked_add(at)?, size)).ok()
            });
        }
        File::parse(category, archive::part(file, place).ok()?).ok()
    }
}

/// Read a file, unless it is longer than any that belongs here. What is no
/// file can have no end, or keep whoever opens it waiting.
pub(crate) fn read_all(path: &Path, most: u64) -> Option<Vec<u8>> {
    let (file, size) = open(path, most)?;
    let mut data = Vec::new();
    file.take(size).read_to_end(&mut data).ok()?;
    Some(data)
}

fn open(path: &Path, most: u64) -> Option<(fs::File, u64)> {
    let is_file = |meta: &fs::Metadata| meta.is_file() && meta.len() <= most;
    fs::metadata(path).ok().filter(is_file)?;
    let file = fs::File::open(path).ok()?;
    let size = file.metadata().ok().filter(is_file)?.len();
    Some((file, size))
}

/// Read a compiled category.
pub fn read(path: &Path, category: Category) -> Option<File> {
    File::parse(category, read_all(path, MAX_BYTES)?).ok()
}

/// The character set of a compiled category.
pub fn codeset(file: &File, category: Category) -> &[u8] {
    file.string(match category.name {
        "LC_CTYPE" => 14,
        "LC_NUMERIC" => 5,
        "LC_TIME" => 110,
        "LC_COLLATE" => 18,
        "LC_MONETARY" => 45,
        "LC_MESSAGES" => 4,
        "LC_PAPER" => 2,
        "LC_NAME" => 6,
        "LC_ADDRESS" => 12,
        "LC_TELEPHONE" => 4,
        "LC_MEASUREMENT" => 1,
        _ => 15,
    })
}
