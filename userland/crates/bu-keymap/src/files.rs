//! Keymap files: where a name is looked for, and what a compressed file holds.
use bu_sys::console::{self, Access};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufReader, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// The suffixes of compressed files, in the order they are tried.
const COMPRESSED: [&str; 4] = [".gz", ".bz2", ".xz", ".zst"];
/// Where Debian's console-data and console-setup keep their maps.
const KEYMAPS: &str = "/usr/share/keymaps";
const INCLUDES: [&str; 3] = ["include", "i386/include", "mac/include"];
/// The most that a file may expand to. A small one can hold more than there is
/// memory for.
const MOST: usize = 16 << 20;

struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0.len() + data.len() > MOST {
            return Err(io::Error::other("the file holds over 16 MiB"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Everything in a file that the user names, which may be a pipe, expanded if
/// its first bytes say that it is compressed.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    expand(BufReader::new(File::open(path)?))
}

/// The same for a file that a text includes or a search finds. Opening a device
/// can already do something, such as start a watchdog, and a pipe may never
/// end, so it has to be a regular file, before it is opened and after.
pub fn read_found(path: &Path) -> io::Result<Vec<u8>> {
    let regular = |found: std::fs::Metadata| match found.is_file() {
        true => Ok(()),
        false => Err(io::Error::other("not a regular file")),
    };
    regular(std::fs::metadata(path)?)?;
    let file = console::open(path, Access::Read, true)?;
    regular(file.metadata()?)?;
    expand(BufReader::new(file))
}

pub fn expand(mut input: impl io::BufRead) -> io::Result<Vec<u8>> {
    let mut start = Vec::new();
    input.by_ref().take(6).read_to_end(&mut start)?;
    let mut out = Bounded(Vec::new());
    let mut all = BufReader::new(io::Cursor::new(start.clone()).chain(input));
    if start.starts_with(b"\x1f\x8b") {
        bu_flate::decode(
            &mut all,
            &mut out,
            bu_flate::Format::Gzip,
            &mut Default::default(),
        )?;
    } else if start.starts_with(b"BZh") {
        bu_bzip2::decode(all, &mut out, &mut Default::default()).map_err(|e| match e {
            bu_bzip2::DecodeError::Io(e) => e,
            _ => io::Error::new(io::ErrorKind::InvalidData, "corrupt bzip2 data"),
        })?;
    } else if start.starts_with(b"\xfd7zXZ\0") {
        bu_xz::decode(all, &mut out, Default::default(), &mut Default::default())?;
    } else if start.starts_with(b"\x28\xb5\x2f\xfd") {
        bu_zstd::decode(all, &mut out)?;
    } else {
        io::copy(&mut all, &mut out)?;
    }
    Ok(out.0)
}

/// `path`, or the same name with one of `endings` and perhaps a compression
/// suffix, if one of them is a regular file.
pub fn with_suffix(path: &Path, endings: &[&str]) -> Option<PathBuf> {
    endings.iter().find_map(|ending| {
        std::iter::once("").chain(COMPRESSED).find_map(|suffix| {
            let mut name = OsString::from(path);
            name.push(ending);
            name.push(suffix);
            let path = PathBuf::from(name);
            std::fs::metadata(&path)
                .is_ok_and(|m| m.is_file())
                .then_some(path)
        })
    })
}

const MAP: [&str; 3] = ["", ".kmap", ".map"];
const INCLUDE: [&str; 2] = ["", ".inc"];

/// The keymap `name`: a file by that name, or one with a keymap's suffix in
/// the folders of keymaps, which are taken in the order of their names.
pub fn keymap(name: &OsStr) -> Option<PathBuf> {
    let path = Path::new(name);
    if std::fs::metadata(path).is_ok_and(|m| !m.is_dir()) {
        return Some(path.to_owned());
    }
    if path.is_absolute() {
        return with_suffix(path, &MAP);
    }
    installed(path)
}

/// The keymap `name` in the folders of keymaps alone.
pub fn installed(name: &Path) -> Option<PathBuf> {
    search(Path::new(KEYMAPS), name)
}

/// Look in a folder and then in the folders below it.
fn search(folder: &Path, name: &Path) -> Option<PathBuf> {
    if let Some(found) = with_suffix(&folder.join(name), &MAP) {
        return Some(found);
    }
    let mut below: Vec<_> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .collect();
    below.sort();
    below.iter().find_map(|folder| search(folder, name))
}

/// The file that `include "name"` means in the file `from`.
/// LOADKEYS_INCLUDE_PATH, a list between colons, takes the place of the
/// folders of keymaps. The current folder comes last, and not at all for an
/// installed keymap: a file that somebody left there must not become a part of
/// one that root loads.
pub fn include(name: &[u8], from: Option<&Path>) -> Option<PathBuf> {
    let name = Path::new(OsStr::from_bytes(name));
    if name.is_absolute() {
        return with_suffix(name, &INCLUDE);
    }
    include_folders(from)
        .iter()
        .find_map(|folder| with_suffix(&folder.join(name), &INCLUDE))
}

fn include_folders(from: Option<&Path>) -> Vec<PathBuf> {
    let near = |folder: &Path| ["", "../include", "../../include"].map(|f| folder.join(f));
    let mut folders = Vec::new();
    if let Some(folder) = from.and_then(Path::parent) {
        folders.extend(near(folder));
    }
    match std::env::var_os("LOADKEYS_INCLUDE_PATH") {
        Some(list) => folders.extend(std::env::split_paths(&list)),
        None => folders.extend(INCLUDES.map(|f| Path::new(KEYMAPS).join(f))),
    }
    if !from.is_some_and(|file| file.starts_with(KEYMAPS)) {
        folders.extend(near(Path::new("")));
    }
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_folder_is_the_last_to_look_in() {
        let here = Path::new("");
        let mine = include_folders(Some(Path::new("maps/my.map")));
        assert_eq!(mine[0], Path::new("maps"));
        let at = |folder: &Path| mine.iter().position(|f| f == folder);
        let system = Path::new(KEYMAPS).join(INCLUDES[0]);
        assert!(at(&system).unwrap() < at(here).unwrap());
        assert!(include_folders(None).iter().any(|f| f == here));
        let stock = Path::new(KEYMAPS).join("i386/qwertz/de.kmap.gz");
        assert!(include_folders(Some(&stock))
            .iter()
            .all(|f| f.is_absolute()));
    }

    #[test]
    fn a_device_is_not_an_include_file() {
        let null = Path::new("/dev/null");
        assert_eq!(include(b"/dev/null", None), None);
        assert!(read_found(null).is_err());
        assert_eq!(read(null).unwrap(), b"");
    }
}
