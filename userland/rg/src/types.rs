//! The kinds of files by their names, and which of them the user wants.
use super::options::TypeChange;
use bu_ignore::{
    glob::{Globs, Syntax},
    walk::Wanted,
};
use std::collections::{BTreeMap, BTreeSet};

/// The kinds that are known from the start: a name on each line, and its globs.
const KNOWN: &str = include_str!("types.txt");

pub struct Types {
    known: BTreeMap<String, BTreeSet<String>>,
    /// The kinds that were chosen or left out, in the order of the command line.
    chosen: Vec<(String, bool)>,
}

impl Types {
    pub fn new(changes: &[TypeChange]) -> Result<Self, String> {
        let mut known = BTreeMap::new();
        for line in KNOWN.lines() {
            if let Some((name, globs)) = line.split_once(": ") {
                let globs = globs.split(", ").map(str::to_string).collect();
                known.insert(name.to_string(), globs);
            }
        }
        let mut types = Self {
            known,
            chosen: Vec::new(),
        };
        for change in changes {
            match change {
                TypeChange::Take(name) => types.chosen.push((name.clone(), true)),
                TypeChange::Leave(name) => types.chosen.push((name.clone(), false)),
                TypeChange::Add(text) => types.add(text)?,
                TypeChange::Clear(name) => {
                    types.known.remove(name);
                }
            }
        }
        Ok(types)
    }

    fn add(&mut self, text: &str) -> Result<(), String> {
        let wrong = || "invalid definition (format is type:glob, e.g., html:*.html)".to_string();
        let parts: Vec<&str> = text.split(':').collect();
        let good = |name: &str| {
            !name.is_empty() && name != "all" && name.chars().all(char::is_alphanumeric)
        };
        match parts[..] {
            [name, glob] if good(name) && !glob.is_empty() => {
                let globs = self.known.entry(name.to_string()).or_default();
                globs.insert(glob.to_string());
            }
            [name, "include", others] if good(name) => {
                let mut all = BTreeSet::new();
                for other in others.split(',') {
                    all.extend(self.known.get(other).ok_or_else(wrong)?.iter().cloned());
                }
                self.known.entry(name.to_string()).or_default().extend(all);
            }
            _ => return Err(wrong()),
        }
        Ok(())
    }

    /// The list of all kinds.
    pub fn list(&self) -> String {
        let mut out = String::new();
        for (name, globs) in &self.known {
            let globs: Vec<&str> = globs.iter().map(String::as_str).collect();
            out += &format!("{name}: {}\n", globs.join(", "));
        }
        out
    }

    /// Whether a file with a name is wanted, if that matters.
    pub fn wanted(&self) -> Result<Option<Wanted>, String> {
        if self.chosen.is_empty() {
            return Ok(None);
        }
        let mut globs = Globs::default();
        let mut takes = Vec::new();
        for (name, take) in &self.chosen {
            let kinds: Vec<&BTreeSet<String>> = match self.known.get(name) {
                Some(globs) => vec![globs],
                None if name == "all" => self.known.values().collect(),
                None => return Err(format!("unrecognized file type: {name}")),
            };
            for glob in kinds.into_iter().flatten() {
                let added = globs.add(glob, false, false, Syntax::default());
                added.map_err(|error| format!("error parsing glob '{glob}': {error}"))?;
                takes.push(*take);
            }
        }
        let other = self.chosen.iter().any(|chosen| chosen.1).then_some(false);
        Ok(Some(Box::new(move |name: &[u8]| {
            let last = globs.last(name, 0, false);
            last.map(|last| takes[last as usize]).or(other)
        })))
    }
}
