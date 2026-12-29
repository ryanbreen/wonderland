//! A folder and what is below it, reached step by step from the top, so that nobody who can change the tree
//! can lead a step out of it with a symbolic link.
use crate::{
    attrs::Look,
    trust::{self, Want},
};
use bu_sys::Entry;
use std::{fs::File, io, path::Path, sync::Arc};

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
    top: Arc<File>,
    follow: Follow,
    /// There is no folder yet, and this run only says what it would do.
    pub empty: bool,
    steps: Vec<(Vec<u8>, Option<Arc<File>>)>,
    others: Vec<Named>,
}
/// A folder that the user named for this run, such as that of --backup-dir. It can be anywhere, and need not be
/// there yet. The way to it was followed once, and what is below it is reached step by step too.
struct Named {
    /// As the user wrote it.
    name: Vec<u8>,
    /// The folder that is there, and the way from there on. Or what is wrong with it.
    from: Result<Box<Tree>, i32>,
    way: Vec<u8>,
    /// It is in this tree.
    inside: bool,
}
/// NAME below the folder TOP.
pub fn below<'a>(name: &'a [u8], top: &[u8]) -> Option<&'a [u8]> {
    let rest = name.strip_prefix(top)?;
    if rest.is_empty() || top.ends_with(b"/") { Some(rest) } else { rest.strip_prefix(b"/") }
}
fn is_link(entry: &Entry<'_>) -> io::Result<bool> {
    entry.status().map(|status| Look::from(status).is_link())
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
        Self { path: name, top: Arc::new(top), follow, empty: false, steps, others }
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
    /// The folder NAME of this tree as one of its own. Its PATH is for messages.
    pub fn below(&mut self, name: &[u8], path: Vec<u8>, follow: bool) -> io::Result<Self> {
        let top = self.folder(name)?.try_clone()?;
        Ok(Self::at_top(path, top, if follow { Follow::All } else { Follow::None }))
    }
    /// Whether this user may go to it at all.
    pub fn enter(&self) -> io::Result<()> {
        Entry { parent: Some(&self.top), name: path(b".") }.status().map(drop)
    }
    /// The user named this folder too. Links below it are followed if they are in this tree and FOLLOW says so.
    pub fn also(&mut self, name: &[u8], follow: bool) {
        // If there is no folder yet, the way begins at the root. No `..` leads out of what is not there.
        let full = if self.empty { crate::source::absolute(&self.full(name)) } else { name.to_vec() };
        let named = trust::far(&self.top, &full).map(|way| {
            let tree = Self::at_top(self.full(name), way.from, if follow { self.follow } else { Follow::None });
            (Box::new(tree), way.parts.join(&b'/'), way.inside && !self.empty)
        });
        let (from, way, inside) = match named {
            Ok((tree, way, inside)) => (Ok(tree), way, inside),
            Err(e) => (Err(e.raw_os_error().unwrap_or(bu_sys::errno::ELOOP)), Vec::new(), false),
        };
        self.others.push(Named { name: name.to_vec(), from, way, inside });
    }
    pub fn is_named(&self, name: &[u8]) -> bool {
        self.others.iter().any(|other| other.name == name)
    }
    /// The way in this tree to the folder NAME that the user named, if it is in it.
    pub fn way_to(&self, name: &[u8]) -> Option<&[u8]> {
        self.others.iter().find(|other| other.name == name && other.inside).map(|other| &other.way[..])
    }
    /// Whether NAME is a folder that the user named, or on the way to one.
    pub fn leads_to_named(&self, name: &[u8]) -> bool {
        self.others.iter().any(|other| other.inside && below(&other.way, name).is_some())
    }
    /// The number of the folder that the user named and that has NAME in it, and the way from the one that is there.
    fn other(&self, name: &[u8]) -> Option<(usize, Vec<u8>)> {
        let all = self.others.iter().enumerate().filter_map(|(n, other)| Some((n, below(name, &other.name)?, other)));
        let (n, rest, other) = all.max_by_key(|(_, _, other)| other.name.len())?;
        Some((n, Self::join(&other.way, rest)))
    }
    fn named(&mut self, n: usize) -> io::Result<&mut Self> {
        self.others[n].from.as_deref_mut().map_err(|e| io::Error::from_raw_os_error(*e))
    }
    /// What the folder NAME is that the user named. A name of the tree itself would say what the link there is.
    pub fn look_named(&mut self, name: &[u8]) -> io::Result<Look> {
        match self.other(name) {
            Some((n, way)) => {
                let tree = self.named(n)?;
                if way.is_empty() { tree.top.metadata().map(Look::from) } else { tree.status(&way).map(Look::from) }
            }
            None => self.status(name).map(Look::from),
        }
    }
    /// Have the folder NAME that the user named, with all on the way to it.
    pub fn make_named(&mut self, name: &[u8], mode: u32) -> io::Result<()> {
        let Some((n, way)) = self.other(name) else { return Ok(()) };
        let tree = self.named(n)?;
        let ends = way.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).chain([way.len()]);
        for end in ends.filter(|end| *end > 0) {
            match tree.at(&way[..end], |entry| entry.create_directory(mode)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
    pub fn again(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            top: self.top.clone(),
            follow: self.follow,
            empty: self.empty,
            steps: Vec::new(),
            others: self
                .others
                .iter()
                .map(|other| {
                    let from = match &other.from {
                        Ok(tree) => Ok(Box::new(tree.again()?)),
                        Err(e) => Err(*e),
                    };
                    Ok(Named { name: other.name.clone(), from, way: other.way.clone(), inside: other.inside })
                })
                .collect::<io::Result<_>>()?,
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
        for other in &mut self.others {
            let Ok(tree) = &mut other.from else { continue };
            if other.inside {
                tree.forget(name);
            }
            if let Some(rest) = below(name, &other.name) {
                tree.forget(&Self::join(&other.way, rest));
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
        self.held(name).map(|folder| &**folder)
    }
    /// The same for who needs it to stay open when the next one is asked for.
    pub fn held(&mut self, name: &[u8]) -> io::Result<&Arc<File>> {
        if !self.others.is_empty() {
            if let Some((n, way)) = self.other(name) {
                return self.named(n)?.held(&way);
            }
        }
        if self.empty {
            return Err(io::ErrorKind::NotFound.into());
        }
        if name.is_empty() || name == b"." {
            return Ok(&self.top);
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
            let parent = self.steps.last().and_then(|(_, file)| file.as_deref()).unwrap_or(&self.top);
            let entry = Entry { parent: Some(parent), name: path(part) };
            let file = entry.open_read(through, true).or_else(|e| match e.kind() {
                io::ErrorKind::PermissionDenied if through => entry.pin_directory(),
                io::ErrorKind::PermissionDenied => entry.pin_directory_nofollow(),
                _ if self.follow == Follow::Within && is_link(&entry)? => {
                    self.within(&name.split(|b| *b == b'/').take(at + 1).collect::<Vec<_>>())
                }
                _ => Err(e),
            })?;
            self.steps.push((part.to_vec(), Some(Arc::new(file))));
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
                Err(e) if !is_link(&entry)? => return Err(e),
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
        match (dir, name) {
            (b"" | b".", name) => name.to_vec(),
            (dir, b"") => dir.to_vec(),
            (dir, name) => [dir, b"/", name].concat(),
        }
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
