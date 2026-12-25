//! Where completion looks: the open files that the option complete names, and folders.
use super::{buffers::Other, files::expanded, Buffer, Editor};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
};

/// The text of an open file.
pub enum Reader<'a> {
    Loaded(&'a Buffer),
    /// What is on the disk.
    Stored(Vec<u8>),
}

impl Reader<'_> {
    /// Look at each line.
    pub fn each(&self, look: &mut dyn FnMut(&[u8])) {
        match self {
            Self::Loaded(buffer) => {
                (1..=buffer.len()).for_each(|row| look(buffer.line(row).unwrap_or_default()));
            }
            Self::Stored(text) => text.split(|&b| b == b'\n').for_each(look),
        }
    }
}

impl Editor {
    /// The names and texts of the other files that the option complete names, in that order.
    /// Some of them are in other windows. The last part says whether a text belongs with the
    /// one before it. Files that the text includes count if wanted.
    pub fn readers(&self, shown: &[usize], included: bool) -> Vec<(Vec<u8>, Reader<'_>, bool)> {
        // The files after this one come first.
        let mut files: Vec<&Other> = self.others.iter().collect();
        files.sort_by_key(|other| (other.number < self.number, other.number));
        let mut found = Vec::new();
        for part in self.value("complete").split(|&b| b == b',') {
            if part == b"i" && included {
                let mut files = Included::default();
                let lines = (1..=self.buffer.len()).filter_map(|row| self.buffer.line(row));
                lines.for_each(|line| files.follow(&self.name, line));
                let texts = files.texts.into_iter().enumerate();
                found.extend(texts.map(|(at, (name, text))| (name, Reader::Stored(text), at > 0)));
                continue;
            }
            let mut kept = Vec::new();
            for other in files {
                let loaded = other.text.as_ref();
                let wanted = match part {
                    b"w" => shown.contains(&other.number),
                    b"b" => other.listed && loaded.is_some(),
                    b"u" => other.listed && loaded.is_none(),
                    b"U" => !other.listed && loaded.is_none(),
                    _ => false,
                };
                if !wanted {
                    kept.push(other);
                    continue;
                }
                let reader = match loaded {
                    Some(text) => Some(Reader::Loaded(text)),
                    None => stored(&other.name).map(Reader::Stored),
                };
                found.extend(reader.map(|reader| (other.name.clone(), reader, false)));
            }
            files = kept;
        }
        found
    }
}

/// What a regular file has in it.
fn stored(name: &[u8]) -> Option<Vec<u8>> {
    let path = OsStr::from_bytes(name);
    fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    fs::read(path).ok()
}

/// The files that lines such as #include "stdio.h" name, and those that they include. Each
/// is read once, and where it includes another, the text of that comes in the line's place.
#[derive(Default)]
struct Included {
    seen: HashSet<(u64, u64)>,
    texts: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Included {
    /// Read the file that a line of a file includes, if it does.
    fn follow(&mut self, file: &[u8], line: &[u8]) {
        let Some(name) = included(line) else {
            return;
        };
        let own = file.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
        // Vim's reference manual, options.txt: path is ".,/usr/include,,".
        for folder in [&file[..own], b"/usr/include/", b""] {
            let path = match name[0] {
                b'/' => name.to_vec(),
                _ => [folder, name].concat(),
            };
            let Ok(about) = fs::metadata(OsStr::from_bytes(&path)) else {
                continue;
            };
            if about.is_file() {
                if self.seen.insert((about.dev(), about.ino())) {
                    self.read(&path);
                }
                return;
            }
        }
    }

    fn read(&mut self, path: &[u8]) {
        let Some(text) = stored(path) else {
            return;
        };
        let (mut start, mut at) = (0, 0);
        for line in text.split_inclusive(|&b| b == b'\n') {
            if included(line).is_some() {
                self.texts.push((path.to_vec(), text[start..at].to_vec()));
                self.follow(path, line);
                start = at + line.len();
            }
            at += line.len();
        }
        self.texts.push((path.to_vec(), text[start..].to_vec()));
    }
}

/// The name in a line that includes a file.
fn included(line: &[u8]) -> Option<&[u8]> {
    let rest = line.trim_ascii_start().strip_prefix(b"#")?;
    let rest = rest.trim_ascii_start().strip_prefix(b"include")?;
    let start = rest.iter().position(in_name)?;
    let rest = &rest[start..];
    Some(&rest[..rest.iter().take_while(|b| in_name(b)).count()])
}

/// Whether a character can be in the name of a file in a text: Vim's reference manual,
/// options.txt, isfname.
pub fn in_name(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || b"/.-_+,#$%~=".contains(b) || !b.is_ascii()
}

/// The names in a folder that start with some text, in order. Those of folders end with a
/// slash.
pub fn names_in(folder: &[u8], start: &[u8]) -> Vec<Vec<u8>> {
    let folder = match folder {
        b"" => b".".to_vec(),
        _ => expanded(folder),
    };
    let Ok(entries) = fs::read_dir(OsStr::from_bytes(&folder)) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let mut name = entry.file_name().into_vec();
        // A name that starts with a dot has to be asked for.
        if !name.starts_with(start) || name[0] == b'.' && start.is_empty() {
            continue;
        }
        // A link to nothing is not a file.
        if let Ok(about) = fs::metadata(entry.path()) {
            if about.is_dir() {
                name.push(b'/');
            }
            names.push(name);
        }
    }
    // A folder comes before the names that go on with another character.
    names.sort_by_cached_key(|name| -> Vec<u8> {
        name.iter()
            .map(|&b| if b == b'/' { 0 } else { b })
            .collect()
    });
    names
}
