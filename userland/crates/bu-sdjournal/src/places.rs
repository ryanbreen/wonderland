//! Where a system keeps its journal: a folder for each machine, below /run until /var is there.
use crate::{id, Id, Journal, Which};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const PLACES: [&str; 2] = ["run/log/journal", "var/log/journal"];

/// The journal of a system's own, or that of a namespace (systemd-journald.service(8)).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Namespace {
    #[default]
    Own,
    One(String),
    /// This one, and the system's own.
    Also(String),
    All,
}
impl Namespace {
    fn takes(&self, name: Option<&str>) -> bool {
        match (self, name) {
            (Self::All, _) | (Self::Own | Self::Also(_), None) => true,
            (Self::One(wanted) | Self::Also(wanted), Some(name)) => wanted == name,
            _ => false,
        }
    }
}

/// Which files to read. There is no default, because a path without a root is one of the folder in
/// which somebody happens to be.
#[derive(Clone, Debug)]
pub struct Places {
    /// The files of this folder, and of the folders of machines in it.
    pub folder: Option<PathBuf>,
    /// The root of the system, when there is no such folder.
    pub root: PathBuf,
    /// Also what came from other systems. Without it, a system's own journal is that of the machine
    /// with the name in its `/etc/machine-id`, and all that is below /run: that is gone with each
    /// start, and a system can have written there before it had its name.
    pub merge: bool,
    pub namespace: Namespace,
    pub which: Which,
}

/// The machine and the namespace of a folder's name.
fn machine(name: &str) -> Option<(Id, Option<&str>)> {
    let (machine, namespace) = match name.split_once('.') {
        Some((machine, namespace)) => (machine, Some(namespace)),
        None => (name, None),
    };
    id(machine).map(|id| (id, namespace))
}

fn below(folder: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.path().is_dir() {
            names.extend(entry.file_name().into_string());
        }
    }
    names.sort();
    Ok(names)
}

impl Places {
    /// The journal of the system below this root.
    pub fn of(root: impl Into<PathBuf>) -> Self {
        Self {
            folder: None,
            root: root.into(),
            merge: false,
            namespace: Namespace::Own,
            which: Which::default(),
        }
    }

    /// The only machine whose folders count, or None if all do: in a folder that somebody names,
    /// and where a system does not say who it is.
    fn own(&self) -> Option<Id> {
        if self.merge || self.folder.is_some() {
            return None;
        }
        let text = fs::read_to_string(self.root.join("etc/machine-id")).ok()?;
        id(text.trim_end())
    }

    /// The folders that can have files, whether they are there or not.
    pub fn folders(&self) -> io::Result<Vec<PathBuf>> {
        self.all(None)
    }

    /// Those whose old files may go. Without `merge`, nothing of another machine goes, not below
    /// /run either: a container can keep its journal there.
    pub fn cleaned(&self) -> io::Result<Vec<PathBuf>> {
        self.all(self.own())
    }

    /// The folders, and below /run only those of one machine if there is one.
    fn all(&self, running: Option<Id>) -> io::Result<Vec<PathBuf>> {
        let own = self.own();
        let given = |folder: &Path, own: Option<Id>| {
            let mut found = vec![folder.to_owned()];
            for name in below(folder)? {
                let takes = machine(&name).map_or(self.merge, |(id, namespace)| {
                    own.is_none_or(|own| own == id) && self.namespace.takes(namespace)
                });
                if takes {
                    found.push(folder.join(name));
                }
            }
            Ok(found)
        };
        if let Some(folder) = &self.folder {
            return given(folder, None);
        }
        let mut all = Vec::new();
        for (place, own) in PLACES.into_iter().zip([running, own]) {
            let place = self.root.join(place);
            // What may not be read is told of when its files are looked for.
            all.extend(given(&place, own).unwrap_or_else(|_: io::Error| vec![place]));
        }
        Ok(all)
    }

    /// Opens every file there is.
    pub fn open(&self) -> io::Result<Journal> {
        let mut journal = Journal::new();
        for folder in self.folders()? {
            match journal.add_folder(&folder, &self.which) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    journal.denied.push(folder)
                }
                Err(e) if self.folder.as_ref() == Some(&folder) => return Err(e),
                _ => {}
            }
        }
        Ok(journal)
    }

    /// The namespaces that have a journal.
    pub fn namespaces(&self) -> Vec<String> {
        let own = self.own();
        let mut found = Vec::new();
        for place in PLACES {
            for name in below(&self.root.join(place)).unwrap_or_default() {
                match machine(&name) {
                    Some((id, Some(namespace))) if own.is_none_or(|own| own == id) => {
                        found.push(namespace.to_owned());
                    }
                    _ => {}
                }
            }
        }
        found.sort();
        found.dedup();
        found
    }
}
