//! Aliases. A definition can stand behind its use, and in another file, so
//! the members come in once every file is read.
use super::{
    defaults::Scope,
    parse::Draft,
    rules::{Alias, Host, Item, Runas, What, Who},
    Error,
};
use std::{collections::BTreeMap, path::PathBuf, rc::Rc};

/// How deep aliases may nest.
const DEPTH: usize = 256;

/// The four name spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User,
    Runas,
    Host,
    Command,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::User => "User_Alias",
            Self::Runas => "Runas_Alias",
            Self::Host => "Host_Alias",
            Self::Command => "Cmnd_Alias",
        }
    }
}

/// Where a name stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub file: PathBuf,
    pub at: (usize, usize),
}

impl Place {
    pub(crate) fn error(&self, why: String) -> Error {
        Error {
            kind: super::Kind::Stop,
            file: self.file.clone(),
            at: Some(self.at),
            why,
        }
    }
}

/// A list member that can be an alias.
pub trait Member: Sized {
    fn alias(&mut self) -> Option<&mut Alias<Self>>;
}
impl Member for Who {
    fn alias(&mut self) -> Option<&mut Alias<Self>> {
        match self {
            Self::Alias(alias) => Some(alias),
            _ => None,
        }
    }
}
impl Member for Host {
    fn alias(&mut self) -> Option<&mut Alias<Self>> {
        match self {
            Self::Alias(alias) => Some(alias),
            _ => None,
        }
    }
}
impl Member for What {
    fn alias(&mut self) -> Option<&mut Alias<Self>> {
        match self {
            Self::Alias(alias) => Some(alias),
            _ => None,
        }
    }
}

struct Definition<T> {
    members: Vec<Item<T>>,
    place: Place,
    /// The members with their own aliases filled in, once a rule needs them.
    done: Option<Rc<Vec<Item<T>>>>,
}

/// The aliases of one kind.
pub struct Table<T> {
    kind: Kind,
    defined: BTreeMap<String, Definition<T>>,
}

impl<T: Member> Table<T> {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            defined: BTreeMap::new(),
        }
    }

    pub fn define(
        &mut self,
        name: String,
        members: Vec<Item<T>>,
        place: Place,
    ) -> Result<(), String> {
        if let Some(old) = self.defined.get(&name) {
            let (line, column) = old.place.at;
            return Err(format!(
                "duplicate {} \"{name}\", previously defined at {}:{line}:{column}",
                self.kind.word(),
                old.place.file.display()
            ));
        }
        let done = None;
        self.defined.insert(
            name,
            Definition {
                members,
                place,
                done,
            },
        );
        Ok(())
    }

    /// Give each alias of a list its members. `path` has the aliases on the
    /// way here, which a member must not name again.
    fn fill(&mut self, items: &mut [Item<T>], path: &mut Vec<String>, report: &mut Report) {
        for alias in items.iter_mut().filter_map(|item| item.value.alias()) {
            self.fill_one(alias, path, report);
        }
    }
    fn fill_one(&mut self, alias: &mut Alias<T>, path: &mut Vec<String>, report: &mut Report) {
        let (kind, name) = (self.kind.word(), &alias.name);
        let Some(found) = self.defined.get_mut(name) else {
            return report.undefined(self.kind, name);
        };
        if let Some(done) = &found.done {
            alias.members = done.clone();
            return;
        }
        if path.contains(name) || path.len() == DEPTH {
            let place = path.last().and_then(|last| self.defined.get(last));
            let place = place.map_or_else(|| self.defined[name].place.clone(), |d| d.place.clone());
            report
                .errors
                .push(place.error(format!("cycle in {kind} \"{name}\"")));
            return;
        }
        let mut members = std::mem::take(&mut found.members);
        path.push(name.clone());
        self.fill(&mut members, path, report);
        path.pop();
        alias.members = Rc::new(members);
        if let Some(found) = self.defined.get_mut(name) {
            found.done = Some(alias.members.clone());
        }
    }

    fn unused(&self, found: &mut Vec<Error>) {
        for (name, definition) in &self.defined {
            if definition.done.is_none() {
                let why = format!("unused {} \"{name}\"", self.kind.word());
                found.push(definition.place.error(why));
            }
        }
    }
}

pub struct Aliases {
    pub users: Table<Who>,
    pub runas: Table<Who>,
    pub hosts: Table<Host>,
    pub commands: Table<What>,
    /// Each use of a name.
    pub uses: Vec<(Kind, String, Place)>,
}

impl Default for Aliases {
    fn default() -> Self {
        Self {
            users: Table::new(Kind::User),
            runas: Table::new(Kind::Runas),
            hosts: Table::new(Kind::Host),
            commands: Table::new(Kind::Command),
            uses: Vec::new(),
        }
    }
}

impl Aliases {
    /// Take back a definition whose line turned out to be wrong.
    pub fn forget(&mut self, kind: Kind, name: &str) {
        match kind {
            Kind::User => drop(self.users.defined.remove(name)),
            Kind::Runas => drop(self.runas.defined.remove(name)),
            Kind::Host => drop(self.hosts.defined.remove(name)),
            Kind::Command => drop(self.commands.defined.remove(name)),
        }
    }
}

struct Report {
    uses: Vec<(Kind, String, Place)>,
    errors: Vec<Error>,
}

impl Report {
    /// Name each place that uses a name nobody defines, once.
    fn undefined(&mut self, kind: Kind, name: &str) {
        let errors = &mut self.errors;
        self.uses.retain(|(used, word, place)| {
            let hit = *used == kind && word == name;
            if hit {
                let why = format!("{} \"{name}\" referenced but not defined", kind.word());
                errors.push(place.error(why));
            }
            !hit
        });
    }
}

/// Fill in the aliases of the rules and the settings. The result has the
/// definitions that nothing uses.
///
/// The original goes on when a name is not defined, or is defined by itself,
/// and that member then matches nothing. In `ALL, !NAME` it would allow what
/// the author means to exclude, so here it is an error.
pub fn link(draft: &mut Draft) -> Result<Vec<Error>, Vec<Error>> {
    let mut aliases = std::mem::take(&mut draft.aliases);
    let mut report = Report {
        uses: std::mem::take(&mut aliases.uses),
        errors: Vec::new(),
    };
    let (report_, path) = (&mut report, &mut Vec::new());
    for spec in &mut draft.specs {
        aliases.users.fill(&mut spec.users, path, report_);
        aliases.hosts.fill(&mut spec.hosts, path, report_);
        for command in &mut spec.commands {
            if let Some(runas) = &mut command.runas {
                let Runas { users, groups } = Rc::make_mut(runas);
                aliases.runas.fill(users, path, report_);
                aliases.runas.fill(groups, path, report_);
            }
            if let Some(alias) = command.what.alias() {
                aliases.commands.fill_one(alias, path, report_);
            }
        }
    }
    for entry in &mut draft.settings {
        match &mut entry.scope {
            Scope::All => {}
            Scope::Host(hosts) => aliases.hosts.fill(hosts, path, report_),
            Scope::User(users) => aliases.users.fill(users, path, report_),
            Scope::Runas(users) => aliases.runas.fill(users, path, report_),
            Scope::Command(commands) => aliases.commands.fill(commands, path, report_),
        }
    }
    if !report.errors.is_empty() {
        return Err(report.errors);
    }
    let mut unused = Vec::new();
    aliases.users.unused(&mut unused);
    aliases.runas.unused(&mut unused);
    aliases.hosts.unused(&mut unused);
    aliases.commands.unused(&mut unused);
    Ok(unused)
}
