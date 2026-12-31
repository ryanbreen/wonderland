//! What stands around the file of a unit: its other names, the drop-ins that change it, and the links
//! in folders as `NAME.wants` that hang other units on it. By systemd.unit(5), and where that is
//! silent, by what Debian's manager answered for the same folders.
use crate::{change::HOOKS, specifiers, Found, How, Name, Place, Problem, Scope, Units, NULL};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

/// One look at what the folders have beside files.
#[derive(Debug, Default)]
pub(crate) struct Around {
    /// The links, by the name that they lead to.
    aliases: HashMap<String, Vec<Name>>,
    /// The folders that are there, as `cron.service.d`.
    dirs: HashSet<String>,
}

/// The names below which a unit finds drop-ins and links, the first being the strongest: its own,
/// its template, and each beginning that ends with a dash.
fn below(name: &Name) -> Vec<String> {
    let mut all = vec![name.to_string()];
    all.extend(name.template().map(|template| template.to_string()));
    let mut prefix = name.prefix();
    if !name.is_template() && name.instance().is_none() {
        // The dash at the end of a name is one of such a beginning already.
        prefix = prefix.strip_suffix('-').unwrap_or(prefix);
    }
    while let Some((start, _)) = prefix.rsplit_once('-') {
        if start.is_empty() {
            break;
        }
        all.push(format!("{start}-.{}", name.kind()));
        prefix = start;
    }
    all
}

impl Units {
    /// The unit behind a name, with the real name of an alias.
    pub fn unit(&self, name: &Name) -> Result<Found, Problem> {
        self.find(name, false)
    }

    /// Says that units are there although no file is, as the targets that an init has itself.
    /// Other units can be hung on them.
    pub fn also<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.also.extend(names.into_iter().map(Into::into));
        self
    }

    fn look(&self) -> Around {
        let mut around = Around::default();
        for folder in &self.folders {
            for text in self.names(&folder.path) {
                let Some(name) = Name::new(&text) else {
                    around.dirs.insert(text);
                    continue;
                };
                let path = folder.path.join(&text);
                let Ok(to) = self.target(&folder.path, &path) else {
                    continue;
                };
                let inside = to.parent().is_some_and(|dir| self.is_folder(dir));
                let to = to.file_name().and_then(|to| to.to_str()).filter(|_| inside);
                if let Some(to) = to.filter(|to| *to != text) {
                    around.aliases.entry(to.into()).or_default().push(name);
                }
            }
        }
        around
    }

    /// All names of a unit: the real one, and those of the links that lead to it.
    pub fn names_of(&self, name: &Name) -> Vec<Name> {
        let real = self
            .find(name, false)
            .map_or(name.clone(), |unit| unit.name);
        let mut all = vec![real.clone()];
        let mut around = self.around.borrow_mut();
        let around = around.get_or_insert_with(|| self.look());
        let mut at = 0;
        while let Some(name) = all.get(at).cloned() {
            at += 1;
            let mut found = Vec::new();
            found.extend(
                around
                    .aliases
                    .get(name.as_str())
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
            if let (Some(template), Some(own)) = (name.template(), name.instance()) {
                let links = around.aliases.get(template.as_str()).into_iter().flatten();
                found.extend(links.filter_map(|link| link.with(own)));
            }
            found.sort_unstable();
            for name in found {
                // A link that another folder hides is none.
                let same = |unit: Found| unit.name == real;
                if !all.contains(&name) && self.find(&name, false).is_ok_and(same) {
                    all.push(name);
                }
            }
        }
        all
    }

    /// The folders with an ending that count for a unit, the strongest first: those of its real
    /// name, then those of each other name, and at last those of its type.
    fn folders_of(&self, names: &[Name], end: &str) -> Vec<PathBuf> {
        let mut around = self.around.borrow_mut();
        let around = around.get_or_insert_with(|| self.look());
        let mut all: Vec<PathBuf> = Vec::new();
        let mut add = |names: &[String]| {
            let names = names.iter().map(|name| format!("{name}.{end}"));
            let names: Vec<_> = names.filter(|dir| around.dirs.contains(dir)).collect();
            for folder in &self.folders {
                for name in &names {
                    let path = folder.path.join(name);
                    if !all.contains(&path) {
                        all.push(path);
                    }
                }
            }
        };
        for name in names {
            add(&below(name));
        }
        if let Some(name) = names.first() {
            add(&[name.kind().into()]);
        }
        all
    }

    /// The files that add to a unit, in the order in which they are read: by their names. Of those
    /// with one name, only the strongest is read.
    pub fn dropins(&self, name: &Name) -> Vec<PathBuf> {
        let mut found: HashMap<String, PathBuf> = HashMap::new();
        for dir in self.folders_of(&self.names_of(name), "d") {
            for file in self.names(&dir) {
                if file.ends_with(".conf") && !file.starts_with('.') {
                    let path = dir.join(&file);
                    found.entry(file).or_insert(path);
                }
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort();
        found.into_iter().map(|(_, path)| path).collect()
    }

    /// The units that links in folders as `NAME.wants` hang on a unit, each with the kind of the
    /// folder: `wants`, `requires`, or `upholds`. The name of the link says which unit it is. A
    /// link to /dev/null takes away one of a weaker folder.
    pub fn hung(&self, name: &Name) -> Vec<(&'static str, Name)> {
        let names = self.names_of(name);
        let mut all = Vec::new();
        for (kind, _) in HOOKS {
            let mut seen = HashSet::new();
            for dir in self.folders_of(&names, kind) {
                let mut links = self.names(&dir);
                links.sort_unstable();
                for link in links {
                    let Ok(to) = self.target(&dir, &dir.join(&link)) else {
                        continue;
                    };
                    let Some(unit) = Name::new(&link).filter(|_| seen.insert(link)) else {
                        continue;
                    };
                    if to == Path::new(NULL) {
                        continue;
                    }
                    // A template gets the instance of the unit that has it in its folder.
                    let unit = if unit.is_template() {
                        unit.with(name.instance().unwrap_or_else(|| name.prefix()))
                    } else {
                        Some(unit)
                    };
                    all.extend(unit.map(|unit| (kind, unit)));
                }
            }
        }
        all
    }

    /// The links that `disable` would remove, for `is-enabled --full`.
    pub fn links_to(&self, name: &Name, how: How) -> Vec<PathBuf> {
        let Ok(unit) = self.find(name, false) else {
            return Vec::new();
        };
        let mut gone = HashSet::from([unit.name.to_string()]);
        let mut found = Vec::new();
        self.sweep(&mut gone, how, true, &mut |path, _| {
            let new = !found.contains(&path);
            if new {
                found.push(path);
            }
            Ok(new)
        });
        found.iter().map(|path| self.shown(path)).collect()
    }

    /// `text` with its specifiers replaced, as in every section but `[Install]`, which knows only
    /// some. `file` is the unit's own file, not the drop-in that has the text.
    pub fn resolve(&self, text: &str, name: &Name, file: Option<&Path>) -> Result<String, Problem> {
        let place = specifiers::Place {
            root: &self.root,
            user: self.scope != Scope::System,
            file,
        };
        specifiers::resolve(text, name, &place).map_err(|bad| Problem::Specifier(bad, text.into()))
    }
}

impl Found {
    /// The file was made by a tool while the system runs, and nothing on the disk enables it.
    pub fn is_generated(&self) -> bool {
        matches!(self.place, Place::Transient | Place::Generated)
    }
    /// The file is outside of the folders of units.
    pub fn is_linked(&self) -> bool {
        self.linked
    }
}
