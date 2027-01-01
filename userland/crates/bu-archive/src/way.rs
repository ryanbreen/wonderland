//! The way from an operand of tar down to a file below it. Each folder is opened by its name in
//! the one above, so a path can have any length, and with `--remove-files` no folder on the way
//! can make room for a link to one outside. Only the few deepest folders are open.
use super::*;
use bu_sys::Status;
use bu_walk::verify_directory;
use std::{fs::File, path::PathBuf};

/// How many folders are open at once, if the process may have so many files open. Another one is
/// opened again when its turn comes.
const OPEN: usize = 16;

/// Where a file is.
pub(super) enum Spot {
    /// An operand, whose path is followed as the user wrote it.
    Whole(PathBuf),
    /// A name in the last folder of the way.
    Below(Vec<u8>),
}

pub(super) struct Level {
    /// The name in the folder above. The operand itself has none here.
    pub leaf: Vec<u8>,
    pub id: Identity,
    /// This is none if there are too many below, and for the last one if it is not there any more.
    file: Option<File>,
    /// What `remove` calls the folder.
    pub node: Option<usize>,
}

pub(super) struct Way {
    /// The path of the operand, and its name as it was given.
    pub top: PathBuf,
    pub name: Vec<u8>,
    /// Whether links below the operand are followed.
    pub follow: bool,
    most: usize,
    pub levels: Vec<Level>,
}

impl Options {
    /// The status of what is archived for a name.
    pub(super) fn look(&self, at: bu_sys::Entry) -> Result<Status> {
        if !self.dereference {
            return at.status();
        }
        let status = at.status_through()?;
        // Do not schedule removals below a link to another directory.
        if self.metadata.remove && status.is_dir() && at.status()?.is_symlink() {
            return Err(bad("cannot remove files through a directory symlink"));
        }
        Ok(status)
    }
    pub(super) fn source_metadata(&self, p: &Path) -> Result<Status> {
        far::at(p, |at| self.look(at))
    }
    pub(super) fn way(&self) -> Way {
        // `look` has refused the links to folders if something is removed.
        Way::new(self.dereference && !self.metadata.remove)
    }
}

/// The ID of an open file.
pub(super) fn id_of(file: &File) -> Result<Identity> {
    let status = Status::from(&file.metadata()?);
    Ok((status.st_dev, status.st_ino))
}

impl Way {
    pub fn new(follow: bool) -> Self {
        let most = bu_sys::shell::most_open().min(OPEN);
        Self { top: PathBuf::new(), name: Vec::new(), follow, most, levels: Vec::new() }
    }
    /// Go to an operand.
    pub fn start(&mut self, top: PathBuf, name: &[u8]) {
        self.levels.clear();
        (self.top, self.name) = (top, name.into());
    }

    /// Make a call for a file.
    pub fn at<T>(&self, spot: &Spot, call: impl Fn(bu_sys::Entry) -> Result<T>) -> Result<T> {
        match spot {
            Spot::Whole(p) => far::at(p, call),
            Spot::Below(leaf) => {
                let parent = Some(self.folder().ok_or_else(changed)?);
                call(bu_sys::Entry { parent, name: path(leaf) })
            }
        }
    }
    /// The last folder.
    pub fn folder(&self) -> Option<&File> {
        self.levels.last()?.file.as_ref()
    }

    /// Hold the folder at a spot, which has to be the one with the ID, if there is one. What was
    /// looked at by its name gives no ID: an automount point is another folder once it is open.
    pub fn pin(&self, spot: &Spot, id: Option<Identity>) -> Result<File> {
        let file = self.at(spot, |at| if self.follow { at.pin_directory() } else { at.pin_directory_nofollow() })?;
        id.map_or(Ok(()), |id| verify_directory(&file, id))?;
        Ok(file)
    }
    /// Go on to a folder that is open.
    pub fn push(&mut self, spot: Spot, id: Identity, file: File, node: Option<usize>) {
        let leaf = match spot {
            Spot::Whole(_) => Vec::new(),
            Spot::Below(leaf) => leaf,
        };
        self.levels.push(Level { leaf, id, file: Some(file), node });
        if let Some(level) = self.levels.len().checked_sub(self.most + 1).and_then(|i| self.levels.get_mut(i)) {
            level.file = None;
        }
    }

    /// Go back up to the first N folders.
    pub fn up_to(&mut self, n: usize) {
        if n >= self.levels.len() {
            return;
        }
        while self.levels.len() > n {
            let below = self.levels.pop().and_then(|level| level.file);
            if let Some(level) = self.levels.last_mut().filter(|level| level.file.is_none()) {
                let up = below.and_then(|dir| bu_sys::Entry { parent: Some(&dir), name: path(b"..") }.pin_directory().ok());
                level.file = up.filter(|up| verify_directory(up, level.id).is_ok());
            }
        }
        if self.folder().is_none() {
            // Dot-dot leads elsewhere below a link, and where a folder has moved.
            let again = self.again();
            if let (Some(level), Ok(file)) = (self.levels.last_mut(), again) {
                level.file = Some(file);
            }
        }
    }
    /// Open the last folder from the operand on.
    fn again(&self) -> Result<File> {
        let mut way = Self::new(self.follow);
        way.most = 1;
        let mut spot = Spot::Whole(self.top.clone());
        for (i, level) in self.levels.iter().enumerate() {
            let file = way.pin(&spot, Some(level.id))?;
            way.push(spot, level.id, file, None);
            spot = Spot::Below(self.levels.get(i + 1).map_or_else(Vec::new, |next| next.leaf.clone()));
        }
        way.levels.pop().and_then(|level| level.file).ok_or_else(changed)
    }

    /// Go to the folder that has a name of an operand or below it, and find the spot of its last part.
    pub fn reach(&mut self, root: &selection::Operand, name: &[u8]) -> Result<Spot> {
        let operand = selection::trim_dir(root.name());
        let top = root.base.join(path(operand));
        if top != self.top || self.name != operand {
            self.start(top, operand);
        }
        let below = name.get(operand.len()..).unwrap_or_default();
        let mut parts = below.split(|&b| b == b'/').filter(|part| !part.is_empty()).peekable();
        let Some(mut part) = parts.next() else {
            self.up_to(0);
            return Ok(Spot::Whole(self.top.clone()));
        };
        let mut known = 1;
        while parts.peek().is_some() && self.levels.get(known).is_some_and(|level| level.leaf == part) {
            known += 1;
            part = parts.next().unwrap_or_default();
        }
        self.up_to(known);
        if self.levels.is_empty() {
            self.down(Spot::Whole(self.top.clone()))?;
        }
        for next in parts {
            self.down(Spot::Below(part.to_vec()))?;
            part = next;
        }
        Ok(Spot::Below(part.to_vec()))
    }
    fn down(&mut self, spot: Spot) -> Result<()> {
        let file = self.pin(&spot, None)?;
        self.push(spot, id_of(&file)?, file, None);
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// The name of a folder in the archive, and what a test does between the look at it and its
    /// opening.
    static LOOKED: std::cell::RefCell<Option<(Vec<u8>, Box<dyn FnOnce()>)>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
pub(super) fn when_looked_at(name: &[u8], act: impl FnOnce() + 'static) {
    LOOKED.set(Some((name.into(), Box::new(act))));
}
#[cfg(test)]
pub(super) fn looked(name: &[u8]) {
    if let Some((_, act)) = LOOKED.with_borrow_mut(|act| act.take_if(|(at, _)| at == name)) {
        act();
    }
}

fn changed() -> io::Error {
    io::Error::other("directory changed during traversal")
}
