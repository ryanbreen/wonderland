//! The links that enable, disable, mask, and link units, by systemctl(1).
use crate::{
    clean, preset::Presets, specifiers, state::hooks, At, Entry, Found, Mode, Name, Place, Problem,
    Rule, Units, NULL,
};
use std::{
    collections::{HashSet, VecDeque},
    ffi::OsString,
    fs, io,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

/// The longest path that a link holds.
const LINK: usize = 4096;

/// One thing that was done, or that was not.
#[derive(Debug)]
pub enum Change {
    /// A link, and what it leads to.
    Made(PathBuf, PathBuf),
    Removed(PathBuf),
    /// A masked unit was left as it is.
    Ignored(PathBuf),
    /// A unit that `Also=` names cannot be enabled.
    Auxiliary(String),
    /// The unit of the file hangs on one that does not exist.
    Absent(PathBuf, String),
    Failed(Problem),
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub changes: Vec<Change>,
    /// One of the units can be enabled.
    pub installable: bool,
}

impl Outcome {
    pub fn failed(&self) -> bool {
        let failed = |change: &Change| match change {
            Change::Failed(problem) => !matches!(problem, Problem::Missing(_)),
            _ => false,
        };
        self.changes.iter().any(failed)
    }
    /// Whether a unit was missing, too.
    pub fn failed_or_missing(&self) -> bool {
        let failed = |change: &Change| matches!(change, Change::Failed(_));
        self.changes.iter().any(failed)
    }
    /// Whether a link could not be made or removed, whatever units may be wrong.
    pub fn unwritten(&self) -> bool {
        let failed = |change: &Change| {
            matches!(
                change,
                Change::Failed(Problem::Io(..) | Problem::Exists(..))
            )
        };
        self.changes.iter().any(failed)
    }
    pub fn removed(&self) -> bool {
        let removed = |change: &Change| matches!(change, Change::Removed(_));
        self.changes.iter().any(removed)
    }
    fn fail(problem: Problem) -> Self {
        Self {
            changes: vec![Change::Failed(problem)],
            installable: false,
        }
    }
    fn wrong(&mut self, problem: Problem) {
        self.changes.push(Change::Failed(problem));
    }
}

/// How links are made and where.
#[derive(Clone, Copy, Debug, Default)]
pub struct How {
    /// Until the next start.
    pub runtime: bool,
    /// Links that stand in the way go.
    pub force: bool,
}

/// What became of a link.
enum Put {
    /// With `true`, in the place of another one.
    Made(bool),
    /// It was there already.
    There,
    /// Something else stands there, and where it leads if it is a link.
    Taken(Option<PathBuf>),
}

/// The kinds of folders with links, and the lists that fill them.
pub(crate) type Hook = (&'static str, fn(&crate::Install) -> &Vec<String>);
pub(crate) const HOOKS: [Hook; 3] = [
    ("wants", |i| &i.wanted_by),
    ("requires", |i| &i.required_by),
    ("upholds", |i| &i.upheld_by),
];

/// Gets a link, and whether it leads in a circle. Says whether it was new, or that it stays.
type Each<'a> = &'a mut dyn FnMut(PathBuf, bool) -> Result<bool, ()>;

impl Units {
    pub(crate) fn expand(&self, text: &str, name: &Name) -> Result<String, Problem> {
        let uid = bu_sys::user_ids().1;
        let user = bu_sys::accounts::Table::Users.name_of(uid);
        let user = user.map_or(uid.to_string(), |name| {
            String::from_utf8_lossy(&name).into_owned()
        });
        specifiers::expand(text, name, &self.root, (uid, &user))
            .map_err(|bad| Problem::Specifier(bad, text.into()))
    }

    /// The folder in which links are made.
    pub fn at(&self, how: How) -> &Path {
        let wanted = if how.runtime {
            Place::Runtime
        } else {
            Place::Config
        };
        let found = self.linked.iter().find(|(_, place)| *place == wanted);
        found.map_or(Path::new("/"), |(path, _)| path)
    }

    /// Makes one link. What stands there already may be the same one.
    fn link(&self, out: &mut Outcome, path: &Path, to: &Path, force: bool) {
        let shown = self.shown(path);
        match self.put(path, to, force) {
            Ok(Put::There) => {}
            Ok(Put::Taken(old)) => out.wrong(Problem::Exists(shown, old)),
            Ok(Put::Made(instead)) => {
                if instead {
                    out.changes.push(Change::Removed(shown.clone()));
                }
                out.changes.push(Change::Made(shown, to.into()));
            }
            Err(e) => out.wrong(Problem::Io(Some(shown), e)),
        }
    }

    fn put(&self, path: &Path, to: &Path, force: bool) -> io::Result<Put> {
        self.around.take();
        let (folder, name) = self.spot(path, true)?;
        let at = |name| At {
            parent: Some(&folder),
            name,
        };
        let own = at(Path::new(&name));
        match own.symlink(to.as_os_str()) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|()| Put::Made(false)),
        }
        let old = match own.read_link(LINK) {
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Ok(Put::Taken(None)),
            old => PathBuf::from(OsString::from_vec(old?)),
        };
        let dir = path.parent().unwrap_or(Path::new("/"));
        if old == to || self.same(&clean(dir, &old), to) {
            return Ok(Put::There);
        }
        if !force {
            return Ok(Put::Taken(Some(old)));
        }
        let beside = Path::new(&name).with_extension(format!("{}~", std::process::id()));
        let beside = at(&beside);
        beside.symlink(to.as_os_str())?;
        if let Err(e) = beside.rename(&own) {
            let _ = beside.remove(false);
            return Err(e);
        }
        Ok(Put::Made(true))
    }

    /// Whether two paths are of one unit: both lead to one file, or both are in the folders under
    /// one name.
    fn same(&self, a: &Path, b: &Path) -> bool {
        let inside = |path: &Path| path.parent().is_some_and(|dir| self.is_folder(dir));
        let real = |path: &Path| self.real(path, true).ok();
        a == b
            || (a.file_name() == b.file_name() && inside(a) && inside(b))
            || real(a).is_some_and(|a| real(b) == Some(a))
    }

    /// The unit that a word of the command line names. A path may lead to a file elsewhere.
    fn wanted(&self, word: &str) -> Result<Found, Problem> {
        if !word.contains('/') {
            let name = Name::new(word).ok_or_else(|| Problem::Name(word.into()))?;
            let found = self.find(&name, true);
            let found = match found {
                Err(Problem::Loop) => Err(Problem::Linked(word.into())),
                found => found,
            }?;
            if matches!(found.place, Place::Transient | Place::Generated) {
                return Err(Problem::Generated(self.shown(&found.path)));
            }
            return Ok(found);
        }
        let path = PathBuf::from(word);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(Name::new);
        let name = name.ok_or_else(|| Problem::Name(word.into()))?;
        let missing = || Problem::Missing(word.into());
        let data = self.real(&path, true).and_then(fs::metadata);
        let data = data.map_err(|_| missing())?;
        if path.parent().is_some_and(|dir| self.is_folder(dir)) {
            return self.wanted(name.as_str());
        }
        if data.is_dir() {
            return Err(Problem::Io(
                Some(self.shown(&path)),
                io::ErrorKind::IsADirectory.into(),
            ));
        }
        Ok(Found {
            name,
            path,
            place: Place::Config,
            linked: true,
        })
    }

    pub fn enable(&self, words: &[&str], how: How) -> Outcome {
        let mut units = VecDeque::new();
        for word in words {
            match self.wanted(word) {
                Ok(unit) => units.push_back(unit),
                Err(problem) => return Outcome::fail(problem),
            }
        }
        let mut out = Outcome::default();
        self.enable_all(&mut out, units, how);
        out
    }

    fn enable_all(&self, out: &mut Outcome, mut units: VecDeque<Found>, how: How) {
        let mut done = HashSet::new();
        while let Some(unit) = units.pop_front() {
            if !done.insert(unit.name.clone()) {
                continue;
            }
            let install = match self.install(&unit) {
                Ok(install) => install,
                // Without it nothing says what comes after it.
                Err(problem) => return out.wrong(problem),
            };
            if unit.linked {
                let path = self.at(how).join(unit.name.as_str());
                self.link(out, &path, &unit.path, how.force);
            }
            out.installable |= install.links() || !install.also.is_empty();
            self.enable_one(out, &unit, &install, how);
            for also in &install.also {
                let name = self.expand(also, &unit.name);
                let name = name.unwrap_or_else(|_| also.clone());
                match self.wanted(&name) {
                    Ok(unit) => units.push_back(unit),
                    Err(_) => out.changes.push(Change::Auxiliary(name)),
                }
            }
        }
    }

    /// The names of the units on which a list hangs a unit.
    fn targets(&self, list: &[String], unit: &Name) -> Vec<Result<Name, Problem>> {
        let named = |text: &String| {
            let text = self.expand(text, unit)?;
            Name::new(&text).ok_or(Problem::Name(text))
        };
        list.iter().map(named).collect()
    }

    fn enable_one(&self, out: &mut Outcome, unit: &Found, install: &crate::Install, how: How) {
        let dir = self.at(how);
        let default = install.instance.as_deref();
        let default = default.filter(|_| unit.name.is_template());
        let hung = default
            .and_then(|instance| unit.name.with(instance))
            .unwrap_or_else(|| unit.name.clone());
        let lists = HOOKS.map(|(kind, list)| (kind, self.targets(list(install), &hung)));
        if hung.is_template() {
            let plain = |target: &&Name| !target.is_template() && target.instance().is_none();
            let all = lists.iter().flat_map(|(_, list)| list.iter().flatten());
            if let Some(target) = all.into_iter().find(plain) {
                return out.wrong(Problem::Template(hung, target.to_string()));
            }
        }
        for alias in &install.alias {
            match self.alias(alias, &unit.name) {
                Ok(None) => {}
                Ok(Some(alias)) => {
                    self.link(out, &dir.join(alias.as_str()), &unit.path, how.force);
                }
                Err(problem) => out.wrong(problem),
            }
        }
        for (kind, list) in lists {
            for target in list {
                match target {
                    Ok(target) => self.hang(out, unit, &hung, kind, &target, how),
                    Err(problem) => out.wrong(problem),
                }
            }
        }
    }

    fn alias(&self, text: &str, name: &Name) -> Result<Option<Name>, Problem> {
        let text = self.expand(text, name)?;
        if text.contains('/') {
            return Err(Problem::Reference(text));
        }
        let wrong = || Problem::Alias(name.clone(), text.clone());
        let mut alias = Name::new(&text).ok_or_else(wrong)?;
        if let (true, Some(own)) = (alias.is_template(), name.instance()) {
            alias = alias.with(own).ok_or_else(wrong)?;
        }
        let fits = alias.kind() == name.kind()
            && alias.is_template() == name.is_template()
            && alias.instance() == name.instance();
        if !fits {
            return Err(wrong());
        }
        Ok(Some(alias).filter(|alias| alias != name))
    }

    /// Makes `unit` one that `target` wants.
    fn hang(
        &self,
        out: &mut Outcome,
        unit: &Found,
        name: &Name,
        kind: &str,
        target: &Name,
        how: How,
    ) {
        let dir = self.at(how).join(format!("{target}.{kind}"));
        self.link(out, &dir.join(name.as_str()), &unit.path, how.force);
        let stands = |name: &Name| {
            self.also.contains(name.as_str()) || self.entry(name).is_ok_and(|found| found.is_some())
        };
        if !stands(target) && !target.template().is_some_and(|t| stands(&t)) {
            let source = self.shown(&unit.path);
            out.changes.push(Change::Absent(source, target.to_string()));
        }
    }

    pub fn disable(&self, words: &[&str], how: How) -> Outcome {
        let mut out = Outcome::default();
        let mut names = Vec::new();
        for word in words {
            match Name::new(word) {
                Some(name) => names.push(name),
                None => return Outcome::fail(Problem::Name((*word).into())),
            }
        }
        let missing: Vec<_> = names
            .iter()
            .filter(|name| matches!(self.find(name, false), Err(Problem::Missing(_))))
            .collect();
        if self.disable_all(&mut out, &names, how, true) {
            // Once from the search for links, and once from the one for what the files say.
            for name in missing {
                out.wrong(Problem::Missing(name.to_string()));
            }
        }
        out
    }

    /// Removes the links of the units, and with `also` of those that their files name. False if one
    /// of them could not be looked at.
    fn disable_all(&self, out: &mut Outcome, names: &[Name], how: How, also: bool) -> bool {
        let mut queue: VecDeque<_> = names.iter().map(|name| (name.clone(), true)).collect();
        let mut gone = HashSet::new();
        while let Some((name, asked)) = queue.pop_front() {
            let unit = match self.find(&name, false) {
                Ok(unit) => unit,
                Err(_) if !asked => continue,
                Err(Problem::Masked(path)) => {
                    out.changes.push(Change::Ignored(path));
                    continue;
                }
                Err(Problem::Loop) => {
                    out.wrong(Problem::Linked(name.to_string()));
                    return false;
                }
                Err(problem) => {
                    out.wrong(problem);
                    continue;
                }
            };
            if !gone.insert(unit.name.to_string()) {
                continue;
            }
            if !also {
                continue;
            }
            let install = match self.install(&unit) {
                Ok(install) => install,
                Err(problem) => {
                    out.wrong(problem);
                    return false;
                }
            };
            out.installable |= install.links() || !install.also.is_empty();
            for also in &install.also {
                let name = self.expand(also, &unit.name).ok();
                queue.extend(name.and_then(|n| Name::new(&n)).map(|name| (name, false)));
            }
        }
        if !gone.is_empty() {
            self.sweep(&mut gone, how, false, &mut |path, looped| {
                let shown = self.shown(&path);
                if looped {
                    out.wrong(Problem::Linked(shown.display().to_string()));
                    return Err(());
                }
                match self.erase(&path, false) {
                    Ok(()) => {
                        out.changes.push(Change::Removed(shown));
                        Ok(true)
                    }
                    Err(e) => {
                        out.wrong(Problem::Io(Some(shown), e));
                        Err(())
                    }
                }
            });
        }
        true
    }

    /// Gives `each` the links with the names, and those that lead to them, until it says of none
    /// that it was new. It also gets those that lead in a circle. Folders that are empty then go,
    /// if this is not `dry`.
    pub(crate) fn sweep(&self, gone: &mut HashSet<String>, how: How, dry: bool, each: Each) {
        let dir = self.at(how).to_owned();
        loop {
            let mut again = false;
            for name in self.names(&dir) {
                let path = dir.join(&name);
                if hooks(&name) {
                    let mut any = false;
                    for name in self.names(&path) {
                        any |= self.drop(&path, &name, gone, each);
                    }
                    if any && !dry {
                        // It stays as long as something else is in it.
                        let _ = self.erase(&path, true);
                    }
                    again |= any;
                } else {
                    again |= self.drop(&dir, &name, gone, each);
                }
            }
            if !again {
                break;
            }
        }
    }

    /// Whether one link is one of those that go, and was new.
    fn drop(&self, dir: &Path, name: &str, gone: &mut HashSet<String>, each: Each) -> bool {
        let path = dir.join(name);
        let Some(name) = Name::new(name) else {
            return false;
        };
        let Ok(to) = self.target(dir, &path) else {
            return false;
        };
        let looped = self.real(&path, true).err();
        if looped.is_some_and(|e| e.raw_os_error() == Some(bu_sys::errno::ELOOP)) {
            let _ = each(path, true);
            return false;
        }
        let leads = to.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let template = name.template();
        let goes = gone.contains(name.as_str())
            || template.is_some_and(|t| gone.contains(t.as_str()))
            || gone.contains(leads);
        if !goes {
            return false;
        }
        let new = each(path, false);
        if new.is_ok() {
            gone.insert(name.to_string());
        }
        new == Ok(true)
    }

    pub fn reenable(&self, words: &[&str], how: How) -> Outcome {
        let names: Vec<_> = words.iter().map(|word| base(word)).collect();
        let mut out = self.disable(&names, how);
        if out.failed() {
            return out;
        }
        let on = self.enable(words, how);
        out.installable = on.installable;
        out.changes.extend(on.changes);
        out
    }

    pub fn mask(&self, words: &[&str], how: How) -> Outcome {
        let mut out = Outcome::default();
        for word in words {
            if Name::new(word).is_none() {
                return Outcome::fail(Problem::Argument);
            }
            let path = self.at(how).join(word);
            self.link(&mut out, &path, Path::new(NULL), false);
        }
        out
    }

    pub fn unmask(&self, words: &[&str], how: How) -> Outcome {
        let mut out = Outcome::default();
        for word in words {
            let Some(name) = Name::new(word) else {
                return Outcome::fail(Problem::Argument);
            };
            let path = self.at(how).join(name.as_str());
            let Ok(data) = self.metadata(&path) else {
                continue;
            };
            let null = if data.is_symlink() {
                let to = self.target(self.at(how), &path);
                to.is_ok_and(|to| to == Path::new(NULL))
            } else {
                data.is_file() && data.len() == 0
            };
            if null {
                self.remove(&mut out, &path);
            }
        }
        out
    }

    fn remove(&self, out: &mut Outcome, path: &Path) {
        let shown = self.shown(path);
        let removed = self
            .metadata(path)
            .and_then(|data| self.erase(path, data.is_dir()));
        match removed {
            Ok(()) => out.changes.push(Change::Removed(shown)),
            Err(e) => out.wrong(Problem::Io(Some(shown), e)),
        }
    }

    /// Links files from elsewhere into the folders, without enabling them.
    pub fn link_files(&self, words: &[&str], how: How) -> Outcome {
        let mut out = Outcome::default();
        for word in words {
            let path = Path::new(word);
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(Name::new);
            let problem = match name {
                _ if !path.is_absolute() => Problem::Relative((*word).into()),
                None => Problem::Name((*word).into()),
                Some(name) => {
                    let data = self.real(path, true).and_then(fs::metadata);
                    if data.is_ok_and(|data| data.is_file()) {
                        let at = self.at(how).join(name.as_str());
                        self.link(&mut out, &at, path, how.force);
                        continue;
                    }
                    Problem::Missing((*word).into())
                }
            };
            return Outcome::fail(problem);
        }
        out
    }

    /// Goes back to the files of the packages: overriding files, masks, and drop-ins go.
    pub fn revert(&self, words: &[&str]) -> Outcome {
        let mut out = Outcome::default();
        for word in words {
            let Some(name) = Name::new(word) else {
                return Outcome::fail(Problem::Argument);
            };
            let ours = |place| matches!(place, Place::Config | Place::Runtime | Place::Transient);
            let own = self.folders.iter().filter(|f| ours(f.place));
            let vendor = self.folders.iter().filter(|f| f.place == Place::Vendor);
            let vendor = vendor
                .map(|f| self.metadata(&f.path.join(name.as_str())))
                .any(|data| data.is_ok_and(|data| data.is_file()));
            for folder in own {
                let dir = folder.path.join(format!("{name}.d"));
                if self.metadata(&dir).is_ok_and(|data| data.is_dir()) {
                    for file in self.added(&dir) {
                        let path = dir.join(file);
                        if self.metadata(&path).is_ok_and(|data| !data.is_dir()) {
                            self.remove(&mut out, &path);
                        }
                    }
                    // What is not read is somebody's own, and stays with its folder.
                    match self.erase(&dir, true) {
                        Ok(()) => out.changes.push(Change::Removed(self.shown(&dir))),
                        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                        Err(e) => out.wrong(Problem::Io(Some(self.shown(&dir)), e)),
                    }
                }
                let file = folder.path.join(name.as_str());
                if vendor && self.metadata(&file).is_ok_and(|data| !data.is_dir()) {
                    self.remove(&mut out, &file);
                }
            }
        }
        out
    }

    pub fn preset(&self, words: &[&str], mode: Mode, how: How) -> Outcome {
        let presets = self.presets();
        let mut names = Vec::new();
        let mut out = Outcome::default();
        for word in words {
            let Some(name) = Name::new(word) else {
                return Outcome::fail(Problem::Name((*word).into()));
            };
            match self.looked(&name) {
                Ok(true) => names.push(name),
                Ok(false) => {}
                Err(problem) => return Outcome::fail(problem),
            }
        }
        self.preset_names(&mut out, &presets, &names, mode, how, false);
        out
    }

    /// Whether a preset can say something of a unit. It says nothing of aliases. The file itself is
    /// read only if the preset enables the unit.
    fn looked(&self, name: &Name) -> Result<bool, Problem> {
        let alias = matches!(self.entry(name)?, Some((Entry::Inside(_), ..)));
        let alias = alias && name.instance().is_none();
        match self.find(name, false) {
            Err(Problem::Masked(_)) => Ok(!alias),
            Err(Problem::Loop) => Err(Problem::Linked(name.to_string())),
            Err(problem) => Err(problem),
            Ok(unit) => Ok(!alias && !matches!(unit.place, Place::Transient | Place::Generated)),
        }
    }

    fn preset_names(
        &self,
        out: &mut Outcome,
        presets: &Presets,
        names: &[Name],
        mode: Mode,
        how: How,
        all: bool,
    ) {
        let mut on = VecDeque::new();
        let mut off = Vec::new();
        let mut masked = Vec::new();
        for name in names {
            let instances = match presets.rule(name) {
                Rule::Disable if mode != Mode::EnableOnly => {
                    off.push(name.clone());
                    continue;
                }
                Rule::Enable(instances) if mode != Mode::DisableOnly => instances,
                _ => continue,
            };
            let units = if name.is_template() && !instances.is_empty() {
                let each = instances.iter().filter_map(|own| name.with(own));
                each.collect()
            } else {
                vec![name.clone()]
            };
            for unit in units {
                let unit = self.wanted(unit.as_str());
                match unit.and_then(|unit| Ok((self.install(&unit)?, unit))) {
                    Ok((_, unit)) => on.push_back(unit),
                    // With a list of names, one that is wrong stops everything.
                    Err(problem) if !all => return out.wrong(problem),
                    Err(problem) => {
                        if let Problem::Masked(path) = &problem {
                            masked.push(Change::Ignored(path.clone()));
                        }
                        out.wrong(problem);
                    }
                }
            }
        }
        self.disable_all(out, &off, how, false);
        out.changes.extend(masked);
        self.enable_all(out, on, how);
        // A template that has no instance to enable is no mistake here.
        let template = |change: &Change| matches!(change, Change::Failed(Problem::Template(..)));
        out.changes.retain(|change| !template(change));
    }

    pub fn preset_all(&self, mode: Mode, how: How) -> Outcome {
        let presets = self.presets();
        let mut out = Outcome::default();
        let mut names = Vec::new();
        for folder in &self.folders {
            if matches!(folder.place, Place::Transient | Place::Generated) {
                continue;
            }
            // By name, so that every file system gives the same answer.
            let mut there = self.names(&folder.path);
            there.sort_unstable();
            for name in there {
                let Some(name) = Name::new(&name) else {
                    continue;
                };
                let data = self.metadata(&folder.path.join(name.as_str()));
                if data.is_ok_and(|data| data.is_dir()) {
                    continue;
                }
                match self.looked(&name) {
                    Ok(true) if !names.contains(&name) => names.push(name),
                    Ok(_) => {}
                    Err(problem) => out.wrong(problem),
                }
            }
        }
        self.preset_names(&mut out, &presets, &names, mode, how, true);
        out
    }

    pub fn set_default(&self, word: &str) -> Outcome {
        let name = Name::new(word).filter(|name| {
            name.kind() == "target" && name.as_str() != DEFAULT && name.instance().is_none()
        });
        let Some(name) = name else {
            return Outcome::fail(Problem::Argument);
        };
        let mut out = Outcome::default();
        match self.find(&name, false) {
            Ok(found) => {
                let path = self.at(How::default()).join(DEFAULT);
                self.link(&mut out, &path, &found.path, true);
            }
            // Where a file of it would be.
            Err(Problem::Missing(name)) if self.also.contains(&name) => {
                let vendor = self.folders.iter().rfind(|f| f.place == Place::Vendor);
                let to = vendor.map_or(Path::new("/"), |f| &f.path).join(name);
                let path = self.at(How::default()).join(DEFAULT);
                self.link(&mut out, &path, &to, true);
            }
            Err(problem) => out.wrong(problem),
        }
        out
    }

    pub fn default(&self) -> Result<Name, Problem> {
        let name = Name::new(DEFAULT).ok_or(Problem::Argument)?;
        match self.find(&name, false) {
            Err(Problem::Missing(name)) if self.also.contains(&name) => {
                Name::new(&name).ok_or(Problem::Argument)
            }
            found => found.map(|found| found.name),
        }
    }

    /// Hangs units on a target, by `kind`, which is `wants` or `requires`.
    pub fn depend(&self, target: &str, words: &[&str], kind: &str, how: How) -> Outcome {
        let Some(target) = Name::new(target) else {
            return Outcome::fail(Problem::Name(target.into()));
        };
        let target = match self.find(&target, false) {
            Ok(_) => target,
            Err(Problem::Missing(name)) if self.also.contains(&name) => target,
            Err(problem) => return Outcome::fail(problem),
        };
        let mut units = Vec::new();
        for word in words {
            match self.wanted(word) {
                Ok(unit) => units.push(unit),
                Err(problem) => return Outcome::fail(problem),
            }
        }
        let mut out = Outcome::default();
        for unit in units {
            let plain = !target.is_template() && target.instance().is_none();
            if unit.name.is_template() && plain {
                out.wrong(Problem::Template(unit.name, target.to_string()));
                break;
            }
            self.hang(&mut out, &unit, &unit.name, kind, &target, how);
        }
        out
    }

    /// Whether a unit has a file or a link of its own.
    pub fn has(&self, name: &Name) -> Result<bool, Problem> {
        let template = |name: &Name| match name.template() {
            Some(name) => self.entry(&name),
            None => Ok(None),
        };
        let own: Option<(Entry, _, _)> = self.entry(name)?;
        Ok(own.is_some() || template(name)?.is_some())
    }

    /// Where the file of a unit is, as this process sees it, and those of its drop-ins.
    pub fn files(&self, name: &Name) -> Result<Vec<PathBuf>, Problem> {
        let found = self.find(name, false)?;
        let mut all = vec![self.shown(&found.path)];
        all.extend(self.dropins(&found.name).iter().map(|p| self.shown(p)));
        Ok(all)
    }
}

const DEFAULT: &str = "default.target";

/// The name in a path.
fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}
