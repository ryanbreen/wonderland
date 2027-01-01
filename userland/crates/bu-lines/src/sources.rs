//! Where completion looks: the open files that the option complete names, and folders.
use super::{buffers::Other, files::expanded, names, Buffer, Editor};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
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

/// The parts of a value of complete. A comma or a blank ends one, unless a backslash is before
/// it, which stays there.
pub fn parts(value: &[u8]) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut escaped = false;
    for &b in value {
        match all.last_mut() {
            _ if matches!(b, b',' | b' ') && !escaped => all.push(Vec::new()),
            Some(part) => part.push(b),
            None => {}
        }
        escaped = b == b'\\' && !escaped;
    }
    all
}

impl Editor {
    /// The names and texts of the open files that the option complete names, each with the
    /// number of the part that names it. Some of them are in other windows.
    pub fn readers(&self, shown: &[usize]) -> Vec<(usize, Vec<u8>, Reader<'_>)> {
        // The files after this one come first.
        let mut files: Vec<&Other> = self.others.iter().collect();
        files.sort_by_key(|other| (other.number < self.number, other.number));
        let mut found = Vec::new();
        for (at, part) in parts(self.value("complete")).iter().enumerate() {
            let mut kept = Vec::new();
            for other in files {
                let loaded = other.text.as_ref();
                let wanted = match &part[..] {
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
                found.extend(reader.map(|reader| (at, other.name.clone(), reader)));
            }
            files = kept;
        }
        found
    }
    /// The names and texts of the files of dictionary or thesaurus, or of those that a part of
    /// complete names. That can have signs for many.
    pub fn word_files(&self, option: &str, part: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
        let names = match part {
            b"" => crate::recovery::folders(self.value(option)),
            _ => crate::recovery::folders(part),
        };
        let mut found = Vec::new();
        for name in names {
            let wild = !part.is_empty();
            let files = match self.pattern_of(&name) {
                Ok(pattern) if wild => pattern.files(&self.file_rules()),
                _ => vec![expanded(&name)],
            };
            found.extend(files.into_iter().filter_map(|name| {
                let text = stored(&name)?;
                Some((name, text))
            }));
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

/// Whether a character can be in the name of a file in a text: Vim's reference manual,
/// options.txt, isfname.
pub fn in_name(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || b"/.-_+,#$%~=".contains(b) || !b.is_ascii()
}

/// The names in a folder that start with some text, in order. Those of folders end with a
/// slash.
pub(crate) fn names_in(folder: &[u8], start: &[u8], any_case: bool) -> Vec<Vec<u8>> {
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
        if !names::starts(&name, start, any_case) || name[0] == b'.' && start.is_empty() {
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
