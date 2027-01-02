//! The files that the makefile names, and the rules for them.
use crate::{
    text::{push_word, Pattern, Str},
    tree::Time,
    vars::{Automatic, Own, Scope},
    Make, Place,
};
use std::{ops, rc::Rc};

pub type FileId = usize;

/// One line of a recipe, as it stands in the makefile without its first tab, and its number.
#[derive(Debug, Clone)]
pub struct Line {
    pub text: Str,
    pub number: u32,
}

#[derive(Debug)]
pub struct Recipe {
    /// Where its rule is, or nothing for one that is built in.
    pub file: Option<Str>,
    pub lines: Vec<Line>,
    /// The character that began its lines.
    pub prefix: u8,
}
impl Recipe {
    pub fn place(&self, line: u32) -> Place {
        match &self.file {
            Some(file) => Place { file: file.clone(), line },
            None => Place { file: Str::from(&b"<builtin>"[..]), line: 0 },
        }
    }
    pub fn first_line(&self) -> u32 {
        self.lines.first().map_or(0, |line| line.number)
    }
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|line| crate::functions::is_blank_line(&line.text))
    }
}

/// A prerequisite.
#[derive(Clone, Copy, Debug)]
pub struct Dep {
    pub file: FileId,
    /// It only has to be there first (`|`).
    pub order: bool,
    /// The ones before it have to be done first (`.WAIT`).
    pub wait: bool,
    /// Whether it makes its target old. The update finds that out.
    pub newer: bool,
    /// It comes from `.EXTRA_PREREQS`, and no automatic variable shows it.
    pub hidden: bool,
    /// It is one of another target of the same recipe. If it is in between and not there, only
    /// its own prerequisites count, and it is not made for this one.
    pub joined: bool,
}

/// What a rule adds to a target.
#[derive(Clone, Debug)]
pub enum Added {
    Deps(Vec<Dep>),
    /// Prerequisites that are expanded again when the target is considered.
    Later { text: Str, stem: Option<Str>, place: Option<Place> },
}

/// When a file changed last, as far as its targets care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stamp {
    /// Nobody looked yet.
    Unknown,
    Missing,
    At(Time),
    /// Newer than anything.
    New,
    /// Older than anything.
    Old,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Fresh,
    /// On the way through its prerequisites.
    Open,
    /// Some of them are not done, and it goes on after them.
    Waiting,
    /// A file in between that is not there: its prerequisites are done, and nobody needed it yet.
    Checked,
    Running,
    Done,
}

/// How an update ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    #[default]
    Good,
    /// -q found something to do.
    Question,
    Failed,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    /// A rule has it as its target.
    pub target: bool,
    /// An implicit rule was found for it on the way to another file, so later ones can count on it.
    pub chained: bool,
    /// The makefile names it, so it cannot be an intermediate file by itself.
    pub mentioned: bool,
    /// It does so in more than a static pattern rule.
    pub explicit: bool,
    /// It did so when it was read, and not only in a second expansion.
    pub read: bool,
    pub phony: bool,
    pub precious: bool,
    pub intermediate: bool,
    pub secondary: bool,
    pub not_intermediate: bool,
    pub silent: bool,
    pub ignore: bool,
    pub not_parallel: bool,
    /// An implicit rule was looked for.
    pub searched: bool,
    pub grouped: bool,
    /// A pattern rule made it with other targets.
    pub peered: bool,
    /// Its file was made during this run, so it can be removed in the end.
    pub made: bool,
    /// This run took it to be out of date.
    pub remade: bool,
    /// It is not there, even after it was made.
    pub absent: bool,
    /// -o names it.
    pub assumed_old: bool,
    pub low_resolution: bool,
    /// The command line names it.
    pub goal: bool,
    /// Its target only wants to know what is newer than itself.
    pub check: bool,
    /// It had to wait since it last looked at its prerequisites.
    pub waited: bool,
    /// A prerequisite failed.
    pub given_up: bool,
    /// Whether it failed as a makefile that may be missing.
    pub tried: bool,
    /// Its recipe failed for such a makefile, or it has no rule. It is not tried again.
    pub refused: bool,
    /// It is a makefile, which is read again after it was made.
    pub makefile: bool,
    /// -n only showed what would make it.
    pub pretended: bool,
    /// It stays where a search path found it, since `GPATH` has that directory.
    pub kept: bool,
    /// It has the recipe of `.DEFAULT`.
    pub by_default: bool,
    /// The prerequisites of the other targets of its recipe are among its own.
    pub joined: bool,
    /// Its variables are known.
    pub scoped: bool,
    /// Its list of prerequisites is complete.
    pub settled: bool,
    /// Its recipe ran, or was shown.
    pub started: bool,
    /// The same, and not only that of another target for both.
    pub launched: bool,
    /// Its recipe changed it.
    pub changed: bool,
    /// It is made here, wherever a search path had found it.
    pub local: bool,
    /// Its time is in the future, and that was told.
    pub ahead: bool,
}

#[derive(Debug)]
pub struct File {
    pub name: Str,
    /// Where a search path found it.
    pub found: Option<Str>,
    pub items: Vec<Added>,
    pub deps: Vec<Dep>,
    /// The prerequisites as the makefile has them, while --shuffle goes through them.
    pub shown: Option<Vec<Dep>>,
    pub recipe: Option<Rc<Recipe>>,
    /// The rules of a target with `::`. Each is a file of its own with the same name.
    pub double: Vec<FileId>,
    pub is_double: bool,
    /// The others that the same recipe makes.
    pub peers: Vec<FileId>,
    /// The one of them that has the recipe run, while this one waits for that.
    pub behind: Option<FileId>,
    pub stem: Option<Str>,
    /// The target of the pattern rule that it has.
    pub pattern: Option<Str>,
    pub own: Vec<Own>,
    pub scope: Option<Rc<Scope>>,
    pub flags: Flags,
    pub state: State,
    pub status: Status,
    pub stamp: Stamp,
    /// The newest of its prerequisites, for a file in between that is not there.
    pub through: Option<Stamp>,
    /// What waits for it, and how many it waits for itself.
    pub waiters: Vec<FileId>,
    pub pending: usize,
    pub next: usize,
    pub depth: u32,
    pub visit: usize,
    pub phase: u8,
    pub parent: Option<FileId>,
    /// The line at which its recipe failed.
    pub broken: Option<u32>,
}
impl File {
    /// Whether the makefile names the other one as a prerequisite of this one.
    pub fn names(&self, other: FileId) -> bool {
        let is = |dep: &Dep| dep.file == other;
        self.deps.iter().any(is) || self.items.iter().any(|item| matches!(item, Added::Deps(deps) if deps.iter().any(is)))
    }

    fn new(name: Str) -> Self {
        Self {
            name,
            found: None,
            items: Vec::new(),
            deps: Vec::new(),
            shown: None,
            recipe: None,
            double: Vec::new(),
            is_double: false,
            peers: Vec::new(),
            behind: None,
            stem: None,
            pattern: None,
            own: Vec::new(),
            scope: None,
            flags: Flags::default(),
            state: State::Fresh,
            status: Status::Good,
            stamp: Stamp::Unknown,
            through: None,
            waiters: Vec::new(),
            pending: 0,
            next: 0,
            depth: 0,
            visit: 0,
            phase: 0,
            parent: None,
            broken: None,
        }
    }
    /// The name for messages: that of the search path only if the file stays there.
    pub fn kept_name(&self) -> &Str {
        if self.flags.kept { self.path() } else { &self.name }
    }
    /// The name under which it is in the file system.
    pub fn path(&self) -> &Str {
        self.found.as_ref().unwrap_or(&self.name)
    }
}

/// All files by their number.
#[derive(Default)]
pub struct Files(Vec<File>);
impl ops::Index<FileId> for Files {
    type Output = File;
    fn index(&self, id: FileId) -> &File {
        &self.0[id]
    }
}
impl ops::IndexMut<FileId> for Files {
    fn index_mut(&mut self, id: FileId) -> &mut File {
        &mut self.0[id]
    }
}
impl Files {
    pub fn iter(&self) -> std::slice::Iter<'_, File> {
        self.0.iter()
    }
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, File> {
        self.0.iter_mut()
    }
}

/// What a pattern rule needs, where `%` stands for the stem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleDep {
    pub text: Str,
    /// It has no `%`, so the makefile mentions this very file.
    pub plain: bool,
    pub order: bool,
    pub wait: bool,
}

#[derive(Debug)]
pub struct Rule {
    pub targets: Vec<(Str, Pattern)>,
    pub deps: Vec<RuleDep>,
    /// The prerequisites as one text, if they are expanded once more.
    pub later: Option<Str>,
    pub recipe: Option<Rc<Recipe>>,
    /// `::`: it only matches where its prerequisites are really there.
    pub terminal: bool,
    /// A search goes through it at the moment.
    pub busy: bool,
}

impl Make {
    /// The file of this name, new if need be.
    pub fn file(&mut self, name: &[u8]) -> FileId {
        if let Some(&id) = self.names.get(name) {
            return id;
        }
        let name: Str = name.into();
        let id = self.files.0.len();
        self.files.0.push(File::new(name.clone()));
        self.names.insert(name, id);
        id
    }

    /// One more file of the same name, for a rule with `::`.
    pub fn file_of_double(&mut self, id: FileId) -> FileId {
        let name = self.files[id].name.clone();
        let new = self.files.0.len();
        self.files.0.push(File::new(name));
        self.files[new].is_double = true;
        self.files[new].flags.target = true;
        self.files[id].double.push(new);
        new
    }

    /// The name of a file in an automatic variable: for a member of an archive only the member.
    fn shown(&self, id: FileId) -> &[u8] {
        let path = self.files[id].path();
        match crate::archive::parts(path) {
            Some((_, member)) => member,
            None => path,
        }
    }

    /// The value of an automatic variable, if the letter names one.
    pub fn automatic(&self, automatic: &Automatic, letter: u8) -> Option<Str> {
        let list = |wanted: &dyn Fn(&Dep) -> bool, repeats: bool| -> Str {
            let Some(file) = automatic.file else { return Str::from(&b""[..]) };
            let deps = &self.files[file].deps;
            // What stands on both sides of a `|` is a normal prerequisite, in its first place.
            let mixed = !repeats && deps.iter().any(|dep| dep.order);
            let these = |dep: &&Dep| !dep.hidden && if letter == b'|' { !dep.order } else { wanted(dep) };
            let normal: crate::text::Set<FileId> = if mixed { deps.iter().filter(these).map(|dep| dep.file).collect() } else { Default::default() };
            let mut seen = crate::text::Set::default();
            let (mut out, mut first) = (Vec::new(), true);
            let takes = |dep: &&Dep| match (mixed, letter) {
                (true, b'|') => dep.order && !normal.contains(&dep.file),
                (true, _) => normal.contains(&dep.file),
                (false, _) => wanted(dep),
            };
            for dep in deps.iter().filter(|dep| !dep.hidden && takes(dep)) {
                let shown = self.shown(dep.file);
                // Two archives can have members of one name.
                let name = &self.files[dep.file].name;
                let whole = if name.ends_with(b")") { &name[..] } else { shown };
                if repeats || seen.insert(whole) {
                    push_word(&mut out, &mut first, shown);
                }
            }
            out.into()
        };
        Some(match letter {
            b'@' => automatic.at.clone(),
            b'%' => automatic.percent.clone(),
            b'*' => automatic.star.clone(),
            b'<' => automatic.less.clone(),
            b'^' => automatic.all.get_or_init(|| list(&|dep| !dep.order, false)).clone(),
            b'+' => automatic.repeated.get_or_init(|| list(&|dep| !dep.order, true)).clone(),
            b'?' => automatic.newer.get_or_init(|| list(&|dep| !dep.order && dep.newer, false)).clone(),
            b'|' => automatic.order.get_or_init(|| list(&|dep| dep.order, false)).clone(),
            _ => return None,
        })
    }
}
