//! A folder and what is below it, reached step by step from the top, so that nobody who can change the tree
//! can lead a step out of it with a symbolic link.
use crate::trust::{self, Want};
use bu_rsync::list::{KIND, LINK};
use bu_sys::Entry;
use std::{fs::File, io, path::Path};

/// So many folders stay open on the way to the one that is used.
const KEPT: usize = 32;

/// Which symbolic links to folders are followed.
#[derive(Clone, Copy, PartialEq)]
enum Follow {
    None,
    /// Those that lead to a folder of the same tree.
    Within,
    All,
}
pub struct Tree {
    /// The path of the top, for messages.
    pub path: Vec<u8>,
    top: File,
    follow: Follow,
    /// Those of this user and of root are.
    own_links: bool,
    /// There is no folder yet, and this run only says what it would do.
    pub empty: bool,
    steps: Vec<(Vec<u8>, Option<File>)>,
    /// Folders that the user named for this run, such as that of --backup-dir. They can be anywhere, and what
    /// is below them is reached step by step too, once they are there.
    others: Vec<(Vec<u8>, Option<Box<Tree>>)>,
    /// The folder outside of all these that was opened last.
    away: Option<(Vec<u8>, File)>,
}
/// NAME below the folder TOP.
fn below<'a>(name: &'a [u8], top: &[u8]) -> Option<&'a [u8]> {
    let rest = name.strip_prefix(top)?;
    if rest.is_empty() || top.ends_with(b"/") { Some(rest) } else { rest.strip_prefix(b"/") }
}
/// An absolute path without `.` and `..`, by its words alone.
fn plain(name: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in name.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    [b"/", &parts.join(&b'/')[..]].concat()
}
pub fn path(name: &[u8]) -> &Path {
    Path::new(bu_sys::os_str(name))
}
impl Tree {
    /// The user gave this path for something to be written to, or to be compared with.
    pub fn trusted(name: Vec<u8>, follow: bool) -> io::Result<Self> {
        let top = trust::open(&name, Want::Folder)?;
        Ok(Self::at_top(name, top, if follow { Follow::Within } else { Follow::None }))
    }
    fn at_top(name: Vec<u8>, top: File, follow: Follow) -> Self {
        let (steps, others) = (Vec::new(), Vec::new());
        Self { path: name, top, follow, own_links: false, empty: false, steps, others, away: None }
    }
    /// The PATH of a source is followed as it is.
    pub fn new(name: Vec<u8>, follow: bool) -> io::Result<Self> {
        let top = Entry { parent: None, name: path(&name) }.open_read(true, true).or_else(|e| {
            // One that cannot be read can still lead further.
            if e.kind() == io::ErrorKind::PermissionDenied {
                return Entry { parent: None, name: path(&name) }.pin_directory();
            }
            Err(e)
        })?;
        Ok(Self::at_top(name, top, if follow { Follow::All } else { Follow::None }))
    }
    /// Whether this user may go to it at all.
    pub fn enter(&self) -> io::Result<()> {
        Entry { parent: Some(&self.top), name: path(b".") }.status().map(drop)
    }
    /// The user named this folder too.
    pub fn also(&mut self, name: &[u8]) {
        self.others.push((name.to_vec(), None));
    }
    pub fn is_named(&self, name: &[u8]) -> bool {
        self.others.iter().any(|(top, _)| top == name)
    }
    pub fn again(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            top: self.top.try_clone()?,
            follow: self.follow,
            own_links: self.own_links,
            empty: self.empty,
            steps: Vec::new(),
            others: self.others.iter().map(|(name, _)| (name.clone(), None)).collect(),
            away: None,
        })
    }
    pub fn top(&self) -> &File {
        &self.top
    }
    /// The path of NAME for a message.
    pub fn full(&self, name: &[u8]) -> Vec<u8> {
        if name.starts_with(b"/") {
            return name.to_vec();
        }
        let mut full = self.path.clone();
        if name != b"." && !name.is_empty() {
            if !full.ends_with(b"/") {
                full.push(b'/');
            }
            full.extend_from_slice(name);
        }
        full
    }
    /// Forget the folders that are open at and below NAME, because it changes.
    pub fn forget(&mut self, name: &[u8]) {
        self.away = None;
        for (top, tree) in &mut self.others {
            match (below(name, top), &mut *tree) {
                (Some(b""), _) => *tree = None,
                (Some(rest), Some(tree)) => tree.forget(rest),
                _ => {}
            }
        }
        let mut parts = name.split(|b| *b == b'/');
        let same = self.steps.iter().take_while(|(step, _)| parts.next() == Some(step)).count();
        if parts.next().is_none() {
            self.steps.truncate(same.saturating_sub(1));
        }
    }
    /// Open the folder NAME below the top. It stays open for the next one.
    pub fn folder(&mut self, name: &[u8]) -> io::Result<&File> {
        let other = self.others.iter().position(|(top, _)| below(name, top).is_some());
        if self.empty && other.is_none() {
            return Err(io::ErrorKind::NotFound.into());
        }
        if name.is_empty() || name == b"." {
            return Ok(&self.top);
        }
        if let Some(at) = other {
            if self.others[at].1.is_none() {
                let full = self.full(&self.others[at].0);
                // No `..` leads out of a folder that is not there.
                let full = if self.empty { plain(&full) } else { full };
                let mut tree = Self::trusted(full, self.follow != Follow::None)?;
                tree.own_links = true;
                self.others[at].1 = Some(Box::new(tree));
            }
            let (top, tree) = &mut self.others[at];
            let tree = tree.as_mut().ok_or(io::ErrorKind::NotFound)?;
            return tree.folder(below(name, top).unwrap_or(b""));
        }
        // The way to such a folder is the user's too.
        if name.starts_with(b"/") || self.others.iter().any(|(top, _)| below(top, name).is_some()) {
            if self.away.as_ref().is_none_or(|(away, _)| away != name) {
                self.away = Some((name.to_vec(), trust::open(&self.full(name), Want::Folder)?));
            }
            return self.away.as_ref().map(|(_, file)| file).ok_or_else(|| io::ErrorKind::NotFound.into());
        }
        let mut same = 0;
        for part in name.split(|b| *b == b'/') {
            match self.steps.get(same) {
                Some((step, _)) if step == part => same += 1,
                _ => break,
            }
        }
        self.steps.truncate(same);
        while self.steps.last().is_some_and(|(_, file)| file.is_none()) {
            self.steps.pop();
        }
        let through = self.follow == Follow::All;
        for (at, part) in name.split(|b| *b == b'/').enumerate().skip(self.steps.len()) {
            if part.is_empty() || part == b"." || part == b".." && !through {
                self.steps.clear();
                return Err(io::Error::from_raw_os_error(22));
            }
            let parent = self.steps.last().and_then(|(_, file)| file.as_ref()).unwrap_or(&self.top);
            let entry = Entry { parent: Some(parent), name: path(part) };
            let file = entry.open_read(through, true).or_else(|e| match e.kind() {
                io::ErrorKind::PermissionDenied if through => entry.pin_directory(),
                io::ErrorKind::PermissionDenied => entry.pin_directory_nofollow(),
                _ if self.own_links && entry.status()?.st_mode as u32 & KIND == LINK => {
                    trust::walk(Some(parent), part, Want::Folder)
                }
                _ if self.follow == Follow::Within && entry.status()?.st_mode as u32 & KIND == LINK => {
                    self.within(&name.split(|b| *b == b'/').take(at + 1).collect::<Vec<_>>())
                }
                _ => Err(e),
            })?;
            self.steps.push((part.to_vec(), Some(file)));
            if let Some(old) = self.steps.len().checked_sub(KEPT + 1) {
                self.steps[old].1 = None;
            }
        }
        Ok(self.steps.last().and_then(|(_, file)| file.as_ref()).unwrap_or(&self.top))
    }
    /// Open the folder at the end of WAY through links that do not leave this tree.
    fn within(&self, way: &[&[u8]]) -> io::Result<File> {
        let away = || io::Error::from_raw_os_error(bu_sys::errno::ELOOP);
        let mut links = 0;
        let mut held: Vec<File> = Vec::new();
        let mut ahead: Vec<Vec<u8>> = way.iter().rev().map(|part| part.to_vec()).collect();
        while let Some(part) = ahead.pop() {
            match &part[..] {
                b"" | b"." => continue,
                b".." => {
                    held.pop().ok_or_else(away)?;
                    continue;
                }
                _ => {}
            }
            let entry = Entry { parent: Some(held.last().unwrap_or(&self.top)), name: path(&part) };
            let next = entry.open_read(false, true).or_else(|e| match e.kind() {
                io::ErrorKind::PermissionDenied => entry.pin_directory_nofollow(),
                _ => Err(e),
            });
            match next {
                Ok(next) => held.push(next),
                Err(e) if entry.status()?.st_mode as u32 & KIND != LINK => return Err(e),
                Err(_) => {
                    let target = entry.read_link(crate::source::TARGET)?;
                    links += 1;
                    if target.starts_with(b"/") || links > 40 {
                        return Err(away());
                    }
                    ahead.extend(target.split(|b| *b == b'/').rev().map(<[u8]>::to_vec));
                }
            }
        }
        held.pop().map_or_else(|| self.top.try_clone(), Ok)
    }
    /// The folder of NAME, and its last part.
    pub fn split(name: &[u8]) -> (&[u8], &[u8]) {
        match name.iter().rposition(|b| *b == b'/') {
            Some(0) => (b"/", &name[1..]),
            Some(at) => (&name[..at], &name[at + 1..]),
            None => (b"", name),
        }
    }
    /// NAME in the folder DIR.
    pub fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
        if dir.is_empty() || dir == b"." { name.to_vec() } else { [dir, b"/", name].concat() }
    }
    /// NAME in the folder where OTHER is.
    pub fn beside(other: &[u8], name: &[u8]) -> Vec<u8> {
        Self::join(Self::split(other).0, name)
    }
    /// Do something with NAME in its folder.
    pub fn at<T>(&mut self, name: &[u8], act: impl FnOnce(Entry<'_>) -> io::Result<T>) -> io::Result<T> {
        let (dir, base) = Self::split(name);
        act(Entry { parent: Some(self.folder(dir)?), name: path(base) })
    }
    pub fn status(&mut self, name: &[u8]) -> io::Result<bu_sys::Status> {
        self.at(name, |entry| entry.status())
    }
}
