//! The list of a folder, which has the place of its text. What the keys do, and the order,
//! with the folders first, are those of netrw in Vim's documentation, pi_netrw.txt. It is
//! only for a look: nothing here renames or deletes.
use super::{files::Disk, names, Editor, Input, Result};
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
    /// The whole path, as :cd changes what a shorter one means.
    folder: PathBuf,
    names: Vec<Vec<u8>>,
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
        let whole = folder.canonicalize().or_else(|_| std::path::absolute(folder));
        let whole = whole.ok()?;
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
        let folder = whole;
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
            || self.place.is_none()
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

    /// Forget the lists whose text is gone.
    pub(crate) fn drop_listings(&mut self) {
        let (own, others) = (self.number, &self.others);
        let here = |number| others.iter().any(|o| o.number == number && o.text.is_some());
        self.listings
            .retain(|&number, _| number == own || here(number));
    }

    /// The command for Enter in a list, or for going up. The error is what to say of a name
    /// that is no text: a FIFO can let the reader wait, and a device can be without an end.
    pub fn from_folder(&mut self, up: bool) -> Option<std::result::Result<Vec<u8>, String>> {
        let listing = self.listings.get(&self.number)?;
        let row = self.buffer.current().checked_sub(HEAD + 1);
        let name = match up {
            true => &b".."[..],
            false => listing.names.get(row?)?,
        };
        let folder = &listing.folder;
        let target = match name {
            b".." => {
                self.left_folder = folder.file_name().map(|own| own.as_bytes().to_vec());
                folder.parent().unwrap_or(folder).to_path_buf()
            }
            name => folder.join(OsStr::from_bytes(name)),
        };
        if target
            .metadata()
            .is_ok_and(|data| !data.is_file() && !data.is_dir())
        {
            return Some(Err(format!("{} is not a file", Self::quoted(name))));
        }
        let here = std::env::current_dir().unwrap_or_default();
        let target = match target == here {
            true => b".".to_vec(),
            false => {
                let target = target.as_os_str().as_bytes();
                names::under(target, here.as_os_str().as_bytes(), b"")
            }
        };
        Some(Ok([b"edit ", &Self::escaped(&target)[..]].concat()))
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
            (b"", true) => {
                let listing = self.listings.get(&self.number);
                let folder = listing.map(|listing| listing.folder.as_os_str().as_bytes());
                folder.unwrap_or(b".").to_vec()
            }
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
