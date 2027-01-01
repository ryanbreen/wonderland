//! The list of a folder, which has the place of its text. What the keys do, and the order,
//! with the folders first, are those of netrw in Vim's documentation, pi_netrw.txt. It is
//! only for a look: nothing here renames or deletes.
use super::{files::Disk, Editor, Input, Result};
use std::{
    ffi::OsStr,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// The lines above the names.
const HEAD: usize = 2;
const KEYS: &[u8] = b"\" Enter opens a line, - goes up";

/// What a list shows, a name for each line below the head.
#[derive(Default)]
pub(crate) struct Listing {
    folder: PathBuf,
    names: Vec<Vec<u8>>,
}

/// The folder that has this one in it, by its name as far as that says it.
fn above(folder: &Path) -> PathBuf {
    let own = folder.components().next_back();
    match (own, folder.parent()) {
        (Some(std::path::Component::Normal(_)), Some(parent)) => match parent == Path::new("") {
            true => PathBuf::from("."),
            false => parent.to_path_buf(),
        },
        (Some(std::path::Component::RootDir), _) => folder.to_path_buf(),
        (Some(std::path::Component::CurDir), _) => PathBuf::from(".."),
        _ => folder.join(".."),
    }
}

/// What is shown of a name: a line, with a sign for what it is.
fn line(folder: &Path, name: &[u8]) -> Vec<u8> {
    let path = folder.join(OsStr::from_bytes(name));
    // A line has no end inside it.
    let mut text: Vec<u8> = (name.iter())
        .map(|&b| if b == b'\n' { b'?' } else { b })
        .collect();
    let Ok(data) = path.symlink_metadata() else {
        return text;
    };
    let kind = data.file_type();
    if kind.is_dir() {
        text.push(b'/');
    } else if kind.is_symlink() {
        text.push(b'@');
        if let Ok(target) = path.read_link() {
            let target = target.as_os_str().as_bytes().iter();
            text.extend(b"  --> ");
            text.extend(target.map(|&b| if b == b'\n' { b'?' } else { b }));
        }
    } else if kind.is_fifo() {
        text.push(b'|');
    } else if kind.is_socket() {
        text.push(b'=');
    } else if data.mode() & 0o111 != 0 {
        text.push(b'*');
    }
    text
}

impl Editor {
    /// The list of a folder, if the name is that of one that can be read and a screen shows it.
    pub(crate) fn list_folder(&self, name: &[u8]) -> Option<(Listing, Vec<u8>)> {
        let folder = Path::new(OsStr::from_bytes(name));
        if self.asker.is_none() || name.is_empty() || !folder.is_dir() {
            return None;
        }
        let mut names: Vec<(bool, Vec<u8>)> = Vec::new();
        for entry in std::fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            let is_file = !entry.file_type().is_ok_and(|kind| kind.is_dir());
            names.push((is_file, entry.file_name().as_bytes().to_vec()));
        }
        names.sort();
        let mut names: Vec<Vec<u8>> = names.into_iter().map(|(_, name)| name).collect();
        let whole = folder.canonicalize().unwrap_or_else(|_| folder.into());
        if whole != Path::new("/") {
            names.insert(0, b"..".to_vec());
        }
        let mut text = [b"\" ", whole.as_os_str().as_bytes()].concat();
        text.iter_mut()
            .filter(|b| **b == b'\n')
            .for_each(|b| *b = b'?');
        for line in
            std::iter::once(KEYS.to_vec()).chain(names.iter().map(|name| line(folder, name)))
        {
            text.push(b'\n');
            text.extend(line);
        }
        text.push(b'\n');
        let folder = folder.to_path_buf();
        Some((Listing { folder, names }, text))
    }

    /// Make a list of the text that came in, with the cursor on the first name, or on the one
    /// of the folder that was left.
    pub(crate) fn show_folder(&mut self, name: &[u8], listing: Listing) {
        self.set_text_here("buftype", b"nofile".to_vec());
        self.set_flag("modifiable", false);
        self.set_flag("swapfile", false);
        self.unlisted = true;
        self.disk = Disk::Unread;
        let left = self.left_folder.take();
        let at = left.and_then(|left| listing.names.iter().position(|name| *name == left));
        if at.is_some()
            || self.buffer.current() <= HEAD
            || !self.listings.contains_key(&self.number)
        {
            self.arrive_at((HEAD + 1 + at.unwrap_or(0), 0));
        }
        self.listings.insert(self.number, listing);
        self.note = format!("\"{}\" is a directory", String::from_utf8_lossy(name));
    }

    /// Whether the text is the list of a folder.
    pub fn is_folder(&self) -> bool {
        self.value("buftype") == b"nofile" && self.listings.contains_key(&self.number)
    }

    /// The command for Enter in a list, or for going up.
    pub fn from_folder(&mut self, up: bool) -> Option<Vec<u8>> {
        let listing = self.listings.get(&self.number)?;
        let row = self.buffer.current().checked_sub(HEAD + 1);
        let name = match up {
            true => &b".."[..],
            false => listing.names.get(row?)?,
        };
        let target = match (name, &listing.folder) {
            (b"..", folder) => above(folder),
            (name, folder) if folder == Path::new(".") => OsStr::from_bytes(name).into(),
            (name, folder) => folder.join(OsStr::from_bytes(name)),
        };
        if name == b".." {
            let whole = listing.folder.canonicalize().ok();
            let own = whole.as_deref().and_then(Path::file_name);
            self.left_folder = own.map(|own| own.as_bytes().to_vec());
        }
        Some([b"edit ", &Self::escaped(target.as_os_str().as_bytes())[..]].concat())
    }

    /// :Explore and its relatives, which show the folder of the file, or another one.
    pub(crate) fn explore(
        &mut self,
        how: &str,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let folder = match (args, self.is_folder()) {
            (b"", true) => self.name.clone(),
            (b"", false) => {
                let file = Path::new(OsStr::from_bytes(&self.name));
                let own = file
                    .parent()
                    .map_or(&b""[..], |path| path.as_os_str().as_bytes());
                if own.is_empty() {
                    b".".to_vec()
                } else {
                    own.to_vec()
                }
            }
            _ => self.filename(args)?,
        };
        // pi_netrw.txt: the window is split if the text has changes that leaving it would lose.
        let how = match how {
            "edit" if self.buffer.modified() && !self.flag("hidden") => "split",
            how => how,
        };
        let command = [how.as_bytes(), b" ", &Self::escaped(&folder)].concat();
        self.execute(&command, input, out)
    }
}
