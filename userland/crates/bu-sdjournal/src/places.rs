//! Where a system keeps its journal: a folder for each machine, below /run until /var is there.
use crate::{id, Journal, Which};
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

/// Which files to read.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// The files of this folder, and of the folders of machines in it.
    pub folder: Option<PathBuf>,
    /// The root of the system, when there is no such folder.
    pub root: PathBuf,
    /// Also what came from other systems.
    pub merge: bool,
    pub namespace: Namespace,
    pub which: Which,
}

/// The machine and the namespace of a folder's name.
fn machine(name: &str) -> Option<Option<&str>> {
    let (machine, namespace) = match name.split_once('.') {
        Some((machine, namespace)) => (machine, Some(namespace)),
        None => (name, None),
    };
    id(machine).map(|_| namespace)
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
    /// The folders that can have files, whether they are there or not.
    pub fn folders(&self) -> io::Result<Vec<PathBuf>> {
        let given = |folder: &Path| {
            let mut found = vec![folder.to_owned()];
            for name in below(folder)? {
                let namespace = machine(&name);
                if namespace.map_or(self.merge, |name| self.namespace.takes(name)) {
                    found.push(folder.join(name));
                }
            }
            Ok(found)
        };
        if let Some(folder) = &self.folder {
            return given(folder);
        }
        let mut all = Vec::new();
        for place in PLACES {
            let place = self.root.join(place);
            // What may not be read is told of when its files are looked for.
            all.extend(given(&place).unwrap_or_else(|_: io::Error| vec![place]));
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
        let mut found = Vec::new();
        for place in PLACES {
            for name in below(&self.root.join(place)).unwrap_or_default() {
                if let Some(Some(namespace)) = machine(&name) {
                    found.push(namespace.to_owned());
                }
            }
        }
        found.sort();
        found.dedup();
        found
    }
}
