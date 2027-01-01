//! make: brings files up to date by the rules of a makefile.
#![forbid(unsafe_code)]
mod archive;
mod builtin;
mod expand;
mod files;
mod functions;
mod job;
mod options;
mod out;
mod print;
mod reader;
mod search;
mod server;
mod text;
mod tree;
mod update;
mod vars;

use bu_messages::{tr, tr_bytes};
use files::{Added, FileId, Files, Rule, Stamp, State, Status};
use job::Environment;
use options::{Options, Source, Sync, Words};
use out::Out;
use reader::Makefile;
use server::Server;
use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    os::{
        fd::OwnedFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    process::ExitCode,
    rc::Rc,
};
use text::{words, Map, Pattern, Set, Str};
use tree::{path, remove, with_home, Maker, Tree};
use update::Work;
use vars::{Export, Frame, Origin, Own, Var};

/// The version of the original whose makefiles this make reads, as `MAKE_VERSION` has it.
const LEVEL: &str = "4.4.1";
const FEATURES: &str = "target-specific order-only second-expansion else-if shortest-stem undefine oneshell nocomment \
    grouped-target extra-prereqs notintermediate shell-export archives jobserver jobserver-fifo output-sync check-symlink";

/// A line of a makefile. Without a line, it is the file as a whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: Str,
    pub line: u32,
}

/// The end of make with this exit status. What went wrong is told already.
#[derive(Clone, Copy, Debug)]
pub struct Stop(pub i32);
pub type Res<T> = Result<T, Stop>;

pub struct Make {
    /// `make: `, or `make[1]: ` where another make runs this one.
    name: String,
    /// What a message begins with: the name, and how many makes are above.
    prefix: String,
    out: Out,
    options: Options,
    vars: Map<Str, Var>,
    /// Values that go in front of the variables while something is expanded.
    frames: Vec<Frame>,
    /// The variables that are being expanded, by the address of their value, and whether `call`
    /// does it.
    active: Vec<(*const u8, bool)>,
    depth: usize,
    /// The line that is being read or run.
    place: Option<Place>,
    /// Where the variable that is being expanded got its value, if a makefile gave it.
    value_place: Option<Place>,
    /// The environment for programs, as long as no variable changes.
    environment: Option<Rc<Environment>>,
    first_environment: Vec<(Str, Str)>,
    /// Whether the options are being taken, so that a change of `MAKEFLAGS` means nothing.
    starting: bool,
    /// The character that begins the line of a recipe.
    prefix_byte: u8,
    pattern_vars: Vec<(Pattern, Vec<Own>)>,
    tree: Tree,
    directory: Vec<u8>,
    /// The makefiles read so far, as MAKEFILE_LIST has them.
    list: Vec<u8>,
    /// Where it was before `-C`. A new run starts there.
    first_directory: Vec<u8>,
    files: Files,
    names: Map<Str, FileId>,
    rules: Vec<Rule>,
    /// The rules by their first targets.
    rule_places: Map<Str, Vec<usize>>,
    index: search::Index,
    vpaths: Vec<(Str, Pattern, Vec<Str>)>,
    general_path: Vec<Str>,
    kept_path: Vec<Str>,
    makefiles: Vec<Makefile>,
    include_directories: Vec<Str>,
    export_all: bool,
    /// What `export` and `unexport` said of names that had no value then.
    /// Whether a name was not taken in a search for a rule since it only stands somewhere.
    doubted: bool,
    /// The names that no rule makes, as far as the search of now has seen.
    impossible: text::Set<Str>,
    /// What the search of now has found for the names in between.
    known: Map<Str, search::Known>,
    /// The rules that the search of now left out, since it goes through them already.
    avoided: Set<usize>,
    /// The file that the search of now is for.
    sought: Option<files::FileId>,
    /// Whether the rule that is read now is a static pattern rule.
    vague: bool,
    /// How many times the environment of a `$(shell)` is being put together.
    shells: usize,
    second: bool,
    posix: bool,
    one_shell: bool,
    /// The makefiles are read, and recipes run.
    running: bool,
    /// Rules that are read now give no goal.
    no_goal: bool,
    suffixes: Vec<Str>,
    /// Whether `.SUFFIXES` still has the ones that everybody has.
    builtin_suffixes: bool,
    none_intermediate: bool,
    all_secondary: bool,
    /// `.SILENT` for all targets.
    all_silent: bool,
    not_intermediate_patterns: Set<Str>,
    precious_patterns: Set<Str>,
    archive: Option<Str>,
    /// The directory is named without -w, since another make or -C is there.
    directory_by_custom: bool,
    /// Whether the lines with the directory are wanted.
    names_directory: bool,
    /// Whether -j1 was asked for in so many words.
    said_one: bool,
    /// Its own -j wins over the jobserver of the make above.
    forced: bool,
    /// The assignments of the command line, as `MAKEOVERRIDES` has them.
    overrides: Vec<(Str, Vec<u8>)>,
    work: Work,
    restarts: u32,
    /// The run before this one has named the directory.
    named: bool,
    level: u32,
    /// `.NOTPARALLEL` for all targets.
    serial: bool,
    server: Option<Server>,
    input: Option<OwnedFd>,
    empty_input: Option<OwnedFd>,
    input_is_own: bool,
    /// The file that holds the makefile from standard input.
    input_file: Option<Vec<u8>>,
    /// The same from the run before this one, without a name.
    passed_input: Option<File>,
    /// The file for the lock of -O, if this make has made it.
    mutex: Option<Vec<u8>>,
    /// All makefiles are read.
    done_reading: bool,
    /// A signal wants make to end.
    ending: bool,
    delete_on_error: bool,
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    bu_messages::begin(&["make"]);
    let args: Vec<Vec<u8>> = args.map(OsStringExt::into_vec).collect();
    let mut make = Make::new(args.first().map_or(b"make", Vec::as_slice));
    let done = make.run(&args);
    ExitCode::from(u8::try_from(make.end(done)).unwrap_or(2))
}

impl Make {
    fn new(program: &[u8]) -> Self {
        let mut first_environment: Vec<(Str, Str)> =
            std::env::vars_os().map(|(name, value)| (name.as_bytes().into(), value.as_bytes().into())).collect();
        let number = |environment: &[(Str, Str)], name: &[u8]| {
            let value = environment.iter().find(|(other, _)| **other == *name).map(|(_, value)| value.clone());
            value.and_then(|value| std::str::from_utf8(&value).ok()?.parse::<u32>().ok()).unwrap_or(0)
        };
        let level = number(&first_environment, b"MAKELEVEL");
        let restarts = first_environment.iter_mut().find(|(name, _)| **name == *b"MAKE_RESTARTS");
        let named = restarts.is_some_and(|(_, value)| match value.strip_prefix(b"-").map(Str::from) {
            Some(rest) => {
                *value = rest;
                true
            }
            None => false,
        });
        let restarts = number(&first_environment, b"MAKE_RESTARTS");
        let input = first_environment.iter().rposition(|(name, _)| **name == *job::INPUT_FILE.as_bytes());
        let passed_input = input.and_then(|at| out::passed_input(&first_environment[at].1));
        if let (Some(at), true) = (input, passed_input.is_some()) {
            first_environment.remove(at);
        }
        let name = String::from_utf8_lossy(text::split_directory(program).1).into_owned();
        Self {
            prefix: if level > 0 { format!("{name}[{level}]: ") } else { format!("{name}: ") },
            name,
            out: Out::default(),
            options: Options::default(),
            vars: Map::default(),
            frames: Vec::new(),
            active: Vec::new(),
            depth: 0,
            place: None,
            value_place: None,
            environment: None,
            first_environment,
            starting: true,
            prefix_byte: b'\t',
            pattern_vars: Vec::new(),
            tree: Tree::default(),
            directory: std::env::current_dir().map(|name| name.into_os_string().into_vec()).unwrap_or_default(),
            first_directory: Vec::new(),
            list: Vec::new(),
            files: Files::default(),
            names: Map::default(),
            rules: Vec::new(),
            rule_places: Map::default(),
            index: search::Index::default(),
            vpaths: Vec::new(),
            general_path: Vec::new(),
            kept_path: Vec::new(),
            makefiles: Vec::new(),
            include_directories: Vec::new(),
            export_all: false,
            shells: 0,
            doubted: false,
            impossible: Default::default(),
            known: Map::default(),
            avoided: Set::default(),
            sought: None,
            vague: false,
            second: false,
            posix: false,
            one_shell: false,
            running: false,
            no_goal: false,
            suffixes: Vec::new(),
            builtin_suffixes: false,
            none_intermediate: false,
            all_secondary: false,
            all_silent: false,
            not_intermediate_patterns: Set::default(),
            precious_patterns: Set::default(),
            archive: None,
            directory_by_custom: false,
            names_directory: false,
            said_one: false,
            forced: false,
            overrides: Vec::new(),
            work: Work::default(),
            restarts,
            named,
            level,
            serial: false,
            server: None,
            input: None,
            empty_input: None,
            input_is_own: true,
            input_file: None,
            passed_input,
            mutex: None,
            done_reading: false,
            ending: false,
            delete_on_error: false,
        }
    }

    /// Say what is wrong and where, for an error that ends make.
    pub fn fail_bytes(&self, text: Vec<u8>) -> Stop {
        self.say_at(self.value_place.as_ref().or(self.place.as_ref()), &functions::fatal(&text));
        Stop(2)
    }

    pub fn fail(&self, text: &str) -> Stop {
        self.fail_bytes(text.as_bytes().to_vec())
    }

    pub fn say_directory(&self, entering: bool) {
        self.out.write(&self.directory_line(entering));
    }

    /// Whether -q only wants an answer. With -t the files are touched all the same.
    pub fn only_asks(&self) -> bool {
        self.options.question && !self.options.touch
    }

    fn directory_line(&self, entering: bool) -> Vec<u8> {
        let (name, level) = (self.name.as_bytes(), self.level.to_string());
        let mut line = match (entering, self.level) {
            (true, 0) => tr_bytes!("%s: Entering directory '%s'", name, &self.directory),
            (false, 0) => tr_bytes!("%s: Leaving directory '%s'", name, &self.directory),
            (true, _) => tr_bytes!("%s[%u]: Entering directory '%s'", name, level, &self.directory),
            (false, _) => tr_bytes!("%s[%u]: Leaving directory '%s'", name, level, &self.directory),
        };
        line.push(b'\n');
        line
    }

    /// Decide whether to name the directory in front of the first output. The options can still
    /// change until that comes.
    pub fn plan_directory(&mut self) {
        let options = &self.options;
        let custom = !options.directories.is_empty() || self.level > 0;
        self.names_directory = !options.no_print_directory && (options.print_directory || (custom && !options.silent));
        if self.out.entered.get() {
            return;
        }
        if self.named {
            self.out.entered.set(true);
            return;
        }
        // With -O, these lines stand around the output of each recipe.
        let around = matches!(options.sync, Some(Sync::Line | Sync::Target)) && options.jobs.is_some_and(|jobs| jobs != 1);
        let line = (self.names_directory && !around).then(|| self.directory_line(true));
        self.out.first.replace(line);
    }

    fn version_text(&self) -> Vec<u8> {
        format!(
            "make (Wonderland) {}\nIt reads the makefiles of GNU Make {LEVEL}, and is no part of GNU.\n",
            env!("CARGO_PKG_VERSION")
        )
        .into_bytes()
    }

    fn run(&mut self, args: &[Vec<u8>]) -> Res<Status> {
        let mut goals = Words::default();
        // This comes ahead of all else, and does not say how many makes there are above.
        for text in out::choose_directory() {
            self.out.error(&[self.name.as_bytes(), b": ", &text, b"\n"].concat());
        }
        self.read_all_options(args, &mut goals)?;
        if self.options.help {
            self.out.write(bu_messages::help(options::HELP).as_bytes());
            return Ok(Status::Good);
        }
        if self.options.version {
            self.out.write(&self.version_text());
            return Ok(Status::Good);
        }
        let program = args.first().map_or(b"make".to_vec(), Clone::clone);
        let program = if program.contains(&b'/') && !program.starts_with(b"/") { [&self.directory[..], &program].join(&b'/') } else { program };
        self.change_directory()?;
        self.default_variables(&program, &goals)?;
        if self.options.debug.basic {
            self.out.write(&self.version_text());
        }
        self.plan_directory();
        self.starting = false;
        self.read_makefiles()?;
        if !self.options.debug.basic {
            self.out.enter();
        }
        self.after_reading()?;
        if self.options.no_builtin_variables && !self.vars.contains_key(&b"GNUMAKEFLAGS"[..]) {
            self.warn_undefined(b"GNUMAKEFLAGS");
            self.set_default("GNUMAKEFLAGS", b"", false, Origin::Override);
        }
        if self.catch_signals().is_err() {
            return Err(self.fail(&tr!("cannot catch signals")));
        }
        self.running = true;
        if self.restarts == 0 {
            // What -W names is new for the makefiles too, but only once, or this would not end.
            self.mark_ages();
        }
        let wanted = goals.goals.iter().filter_map(|name| self.names.get(text::without_dot(&with_home(name))).copied()).collect::<Vec<_>>();
        if !self.makefiles.is_empty() && self.update_makefiles(&wanted)? {
            return self.begin_again(args);
        }
        // The recipes of the goals do not find it any more.
        if let Some(name) = self.input_file.take() {
            let _ = remove(&name, Maker::Make);
        }
        self.mark_ages();
        let goals = self.goals(&goals.goals)?;
        let status = self.update_goals(&goals)?;
        Ok(status)
    }

    /// Remove the files that this process made for itself.
    fn remove_own(&mut self) {
        for name in self.mutex.take().into_iter().chain(self.input_file.take()) {
            let _ = remove(&name, Maker::Make);
        }
    }

    /// The end of the work: wait for what still runs, clean up, and write the last lines.
    fn end(&mut self, done: Res<Status>) -> i32 {
        (self.place, self.value_place) = (None, None);
        self.frames.clear();
        self.active.clear();
        if done.is_err() && !self.work.jobs.is_empty() {
            self.work.stopping = true;
            self.say_waiting();
            while !self.work.jobs.is_empty() && self.wait_for_job().is_ok() {}
        }
        let mut status = match done {
            Ok(Status::Good) => 0,
            Ok(Status::Question) => 1,
            Ok(Status::Failed) => 2,
            Err(Stop(status)) => status,
        };
        if self.running {
            self.remove_intermediates();
        }
        if self.options.database && !self.vars.is_empty() && status < 128 {
            self.print_database();
        }
        if self.work.skewed && !self.work.stopping {
            self.say(&tr_bytes!("warning:  Clock skew detected.  Your build may be incomplete."));
        }
        if self.out.entered.get() {
            self.say_directory(false);
        }
        self.out.flush();
        self.remove_own();
        self.server = None;
        if let Some(error) = self.out.take_trouble() {
            let _ = error;
            self.say(&tr_bytes!("write error: stdout"));
            status = 1;
        }
        status
    }

    /// The options of the environment, and then those of the command line, which win.
    fn read_all_options(&mut self, args: &[Vec<u8>], goals: &mut Words) -> Res<()> {
        let mut inherited = Words::default();
        for name in [&b"GNUMAKEFLAGS"[..], b"MAKEFLAGS"] {
            let value = self.first_environment.iter().find(|(other, _)| **other == *name).map(|(_, value)| value.clone());
            if let Some(value) = value {
                self.read_options(&options::split_flags(&value), Source::Environment, &mut inherited)?;
            }
        }
        let above = self.options.jobs.take();
        self.read_options(args.get(1..).unwrap_or(&[]), Source::Command, goals)?;
        self.said_one = self.options.jobs == Some(1);
        if self.options.jobs.is_some() {
            self.forced = self.options.jobserver.take().is_some();
        } else if self.options.jobs.is_none() {
            self.options.jobs = above;
        }
        inherited.assignments.append(&mut goals.assignments);
        inherited.goals.append(&mut goals.goals);
        *goals = inherited;
        Ok(())
    }

    fn change_directory(&mut self) -> Res<()> {
        self.first_directory = self.directory.clone();
        for directory in self.options.directories.clone() {
            if directory.is_empty() {
                continue;
            }
            let directory = with_home(&directory);
            if let Err(error) = std::env::set_current_dir(path(&directory)) {
                self.plan_directory();
                let reason = functions::reason_of(&error);
                return Err(self.fail_bytes([&directory[..], b": ", reason.as_bytes()].concat()));
            }
            self.directory = std::env::current_dir().map(|name| name.into_os_string().into_vec()).unwrap_or_default();
        }
        let mut system = true;
        let mut directories: Vec<Vec<u8>> = Vec::new();
        for directory in &self.options.includes {
            if directory == b"-" {
                system = false;
                directories.clear();
            } else {
                directories.push(with_home(directory));
            }
        }
        if system {
            directories.extend([&b"/usr/local/include"[..], b"/usr/include"].map(<[u8]>::to_vec));
        }
        directories.retain(|directory| std::fs::metadata(path(directory)).is_ok_and(|data| data.is_dir()));
        self.include_directories = directories
            .iter()
            .map(|directory| {
                let kept = directory.iter().rposition(|&byte| byte != b'/').map_or(1, |last| last + 1);
                Str::from(&directory[..kept])
            })
            .collect();
        Ok(())
    }

    /// Give the variables that are there before the first makefile their values.
    fn default_variables(&mut self, program: &[u8], words: &Words) -> Res<()> {
        let from = Origin::Environment;
        for (name, value) in self.first_environment.clone() {
            if matches!(&name[..], b"SHELL" | b"MAKELEVEL" | b"MAKE_RESTARTS" | b"MAKEFLAGS" | b"MFLAGS" | b"MAKEOVERRIDES" | b"MAKE_TERMOUT" | b"MAKE_TERMERR") {
                continue;
            }
            let mut var = Var::new(value, true, from);
            var.export = Export::Yes;
            self.vars.insert(name, var);
        }
        if !self.options.no_builtin_variables {
            for (name, value) in builtin::VARIABLES {
                if !self.vars.contains_key(name.as_bytes()) {
                    self.set_default(name, value.as_bytes(), true, Origin::Default);
                }
            }
        }
        for (names, function) in [(b'D', "$(patsubst %/,%,$(dir $"), (b'F', "$(notdir $")] {
            for letter in *b"@%*<^+?" {
                let name = String::from_utf8_lossy(&[letter, names]).into_owned();
                let end = if names == b'D' { "))" } else { ")" };
                let value = format!("{function}{}{end}", char::from(letter));
                self.set_default(&name, value.as_bytes(), true, Origin::Automatic);
            }
        }
        let suffixes = if self.options.no_builtin_rules { "" } else { builtin::SUFFIXES };
        let host = match std::env::consts::OS {
            "linux" if std::env::consts::ARCH == "x86_64" => "x86_64-pc-linux-gnu".to_owned(),
            "linux" => format!("{}-unknown-linux-gnu", std::env::consts::ARCH),
            "macos" => format!("{}-apple-darwin", std::env::consts::ARCH),
            other => format!("{}-unknown-{other}", std::env::consts::ARCH),
        };
        let includes = self.include_directories.join(&b' ');
        for (name, value) in [
            (".SHELLFLAGS", &b"-c"[..]),
            (".FEATURES", FEATURES.as_bytes()),
            (".LOADED", b""),
            (".RECIPEPREFIX", b""),
            (".INCLUDE_DIRS", &includes),
            ("MAKE_VERSION", LEVEL.as_bytes()),
            ("MAKE_HOST", host.as_bytes()),
            ("SHELL", b"/bin/sh"),
            ("SUFFIXES", suffixes.as_bytes()),
        ] {
            self.set_default(name, value, false, Origin::Default);
        }
        if !self.vars.contains_key(&b"MAKEFILES"[..]) {
            self.set_default("MAKEFILES", b"", false, Origin::Default);
        }
        self.set_default("MAKE_COMMAND", program, false, Origin::Default);
        self.set_default("MAKE", b"$(MAKE_COMMAND)", true, Origin::Default);
        self.set_default("CURDIR", &self.directory.clone(), false, Origin::File);
        self.set_default("MAKELEVEL", self.level.to_string().as_bytes(), false, from);
        self.vars.remove(&b"GNUMAKEFLAGS"[..]);
        if self.restarts > 0 {
            self.set_default("MAKE_RESTARTS", self.restarts.to_string().as_bytes(), false, from);
        }
        for (name, number) in [("MAKE_TERMOUT", 1), ("MAKE_TERMERR", 2)] {
            if let Some(terminal) = bu_sys::identity::session::terminal_name(number) {
                let terminal = OsString::from(terminal);
                let terminal = std::path::Path::new("/dev").join(terminal);
                self.set_default(name, terminal.as_os_str().as_bytes(), false, Origin::Default);
            }
        }
        for name in [&b"MAKELEVEL"[..], b"MAKE_TERMOUT", b"MAKE_TERMERR"] {
            if let Some(var) = self.vars.get_mut(name) {
                var.export = Export::Yes;
            }
        }
        if !words.goals.is_empty() {
            self.set_default("MAKECMDGOALS", &words.goals.join(&b' '), false, Origin::Default);
        }
        if !suffixes.is_empty() {
            let deps = self.deps_of(suffixes.as_bytes());
            let file = self.file(b".SUFFIXES");
            self.files[file].items.push(Added::Deps(deps));
            self.builtin_suffixes = true;
        }
        self.take_assignments(&words.assignments)?;
        if !self.options.no_builtin_variables && !self.vars.contains_key(&b"GNUMAKEFLAGS"[..]) {
            self.set_default("GNUMAKEFLAGS", b"", false, Origin::Override);
            if self.first_environment.iter().any(|(name, _)| **name == *b"GNUMAKEFLAGS") {
                self.vars.entry(b"GNUMAKEFLAGS"[..].into()).and_modify(|var| var.export = Export::Yes);
            }
        }
        self.show_makeflags();
        for name in [&b"GNUMAKEFLAGS"[..], b"MAKEFLAGS"] {
            if self.vars.get(name).is_some_and(|var| var.origin == Origin::Command) {
                self.take_flags(name)?;
            }
        }
        Ok(())
    }

    /// The name of the makefile from standard input, which a file holds as long as make runs.
    fn stored_input(&mut self) -> Res<Vec<u8>> {
        if let Some(name) = &self.input_file {
            return Ok(name.clone());
        }
        let mut text = Vec::new();
        let (read, time) = match self.passed_input.take() {
            Some(mut file) => (file.read_to_end(&mut text), file.metadata().and_then(|data| data.modified()).ok()),
            None => (std::io::stdin().lock().read_to_end(&mut text), None),
        };
        match read.and_then(|_| out::input_file(&text, time)) {
            Ok(name) => {
                self.input_file = Some(name.clone());
                Ok(name)
            }
            Err(error) => Err(self.fail(&tr!("cannot keep the makefile from standard input: %s", functions::reason_of(&error)))),
        }
    }

    fn read_makefiles(&mut self) -> Res<()> {
        for text in self.options.evals.clone() {
            self.eval(text)?;
        }
        self.debug(0, 'b', || b"Reading makefiles...".to_vec());
        let more = self.expand_name(b"MAKEFILES")?;
        self.no_goal = true;
        for name in words(&more) {
            self.read_one(&with_home(name), true, false)?;
        }
        self.no_goal = false;
        let given = self.options.makefiles.clone();
        if given.iter().filter(|name| text::without_dot(name) == b"-").count() > 1 {
            return Err(self.fail(&tr!("Makefile from standard input specified twice")));
        }
        for name in &given {
            let name = if text::without_dot(name) == b"-" { self.stored_input()? } else { with_home(name) };
            self.read_one(&name, false, true)?;
        }
        if given.is_empty() {
            let usual = [&b"GNUmakefile"[..], b"makefile", b"Makefile"];
            match usual.into_iter().find(|name| self.tree.exists(name)) {
                Some(name) => self.read_one(name, false, true)?,
                None => {
                    // A rule can make one of them.
                    for name in usual {
                        let file = self.file(name);
                        self.makefiles.push(Makefile { file, optional: true, place: None, trouble: None });
                    }
                }
            }
        }
        Ok(())
    }

    fn read_one(&mut self, name: &[u8], optional: bool, told: bool) -> Res<()> {
        let name = text::without_dot(name);
        self.debug(0, 'v', || [&tr_bytes!("Reading makefile '%s'", name)[..], b"..."].concat());
        let turn = self.makefiles.len();
        let trouble = match self.read_makefile(name) {
            Ok(done) => {
                done?;
                None
            }
            Err(error) => {
                let reason = functions::reason_of(&error);
                if !reader::is_missing(&error) {
                    return Err(self.fail_bytes([name, b": ", reason.as_bytes()].concat()));
                }
                if told {
                    self.say(&[name, b": ", reason.as_bytes()].concat());
                }
                // It is told already.
                Some(String::new())
            }
        };
        let file = self.file(text::without_dot(name));
        if self.input_file.as_deref() == Some(name) {
            // No rule makes it.
            self.stamp(file);
            self.files[file].state = State::Done;
        }
        (self.files[file].flags.mentioned, self.files[file].flags.explicit) = (true, true);
        self.makefiles.insert(turn, Makefile { file, optional, place: None, trouble });
        Ok(())
    }

    /// The names that a special target has as its prerequisites, or nothing if no rule has it.
    fn listed(&self, name: &[u8]) -> Option<Vec<FileId>> {
        let file = &self.files[*self.names.get(name)?];
        if !file.flags.target {
            return None;
        }
        let mut names = Vec::new();
        for item in &file.items {
            if let Added::Deps(deps) = item {
                names.extend(deps.iter().map(|dep| dep.file));
            }
        }
        Some(names)
    }

    /// With everything read: do what the special targets say, and get ready to run recipes.
    fn after_reading(&mut self) -> Res<()> {
        self.place = None;
        self.done_reading = true;
        for file in self.listed(b".PHONY").unwrap_or_default() {
            self.files[file].flags.phony = true;
        }
        for file in self.listed(b".PRECIOUS").unwrap_or_default() {
            self.files[file].flags.precious = true;
            self.precious_patterns.insert(self.files[file].name.clone());
        }
        for file in self.listed(b".LOW_RESOLUTION_TIME").unwrap_or_default() {
            self.files[file].flags.low_resolution = true;
        }
        for file in self.listed(b".INTERMEDIATE").unwrap_or_default() {
            self.files[file].flags.intermediate = true;
        }
        if let Some(files) = self.listed(b".SECONDARY") {
            if files.is_empty() {
                self.files.iter_mut().for_each(|file| file.flags.secondary = true);
                self.all_secondary = true;
            }
            for file in files {
                (self.files[file].flags.secondary, self.files[file].flags.intermediate) = (true, true);
            }
        }
        if let Some(files) = self.listed(b".NOTINTERMEDIATE") {
            self.none_intermediate = files.is_empty();
            for file in files {
                self.files[file].flags.not_intermediate = true;
                self.not_intermediate_patterns.insert(self.files[file].name.clone());
            }
            for other in [".INTERMEDIATE", ".SECONDARY"] {
                let files = self.listed(other.as_bytes());
                if other == ".SECONDARY" && self.none_intermediate && files.as_ref().is_some_and(Vec::is_empty) {
                    return Err(self.fail(&tr!(".NOTINTERMEDIATE and .SECONDARY are mutually exclusive")));
                }
                if let Some(&file) = files.iter().flatten().find(|&&file| self.files[file].flags.not_intermediate) {
                    let text = tr_bytes!("%s cannot be both .NOTINTERMEDIATE and %s", &self.files[file].name[..], other.as_bytes());
                    return Err(self.fail_bytes(text));
                }
            }
        }
        if let Some(files) = self.listed(b".IGNORE") {
            self.options.ignore_errors |= files.is_empty();
            files.iter().for_each(|&file| self.files[file].flags.ignore = true);
        }
        if let Some(files) = self.listed(b".SILENT") {
            self.all_silent = files.is_empty() && !self.options.no_silent;
            files.iter().for_each(|&file| self.files[file].flags.silent = true);
        }
        if let Some(files) = self.listed(b".NOTPARALLEL") {
            self.serial = files.is_empty();
            files.iter().for_each(|&file| self.files[file].flags.not_parallel = true);
        }
        if self.listed(b".EXPORT_ALL_VARIABLES").is_some() {
            self.export_all = true;
            self.environment = None;
        }
        self.delete_on_error = self.listed(b".DELETE_ON_ERROR").is_some();
        if self.options.no_builtin_rules && self.builtin_suffixes {
            let file = self.file(b".SUFFIXES");
            self.files[file].items.remove(0);
            self.builtin_suffixes = false;
        }
        if self.options.no_builtin_variables {
            for (name, _) in builtin::VARIABLES {
                if !self.posix && self.vars.get(name.as_bytes()).is_some_and(|var| var.origin == Origin::Default) {
                    self.vars.remove(name.as_bytes());
                }
            }
        }
        self.finish_rules();
        self.read_general_path()?;
        for name in self.options.old.clone() {
            let file = self.file(text::without_dot(&with_home(&name)));
            (self.files[file].flags.assumed_old, self.files[file].flags.mentioned) = (true, true);
        }
        self.share_jobs()
    }

    /// Join the jobserver of the make above, or make one.
    fn share_jobs(&mut self) -> Res<()> {
        if let (true, Some(jobs)) = (self.forced, self.options.jobs) {
            self.say(&tr_bytes!("warning: -j%d forced in submake: resetting jobserver mode.", jobs.to_string()));
        }
        if let Some(auth) = self.options.jobserver.clone() {
            match Server::join(&auth) {
                Ok(server) => self.server = Some(server),
                Err(why) => {
                    if let Some(why) = why {
                        self.say(why.as_bytes());
                    }
                    self.say(&tr_bytes!("warning: jobserver unavailable: using -j1.  Add '+' to parent make rule."));
                    self.options.jobserver = None;
                    self.options.jobs = Some(1);
                    self.said_one = true;
                }
            }
        } else if let Some(jobs) = self.options.jobs.filter(|&jobs| jobs > 1) {
            let pipe = self.options.jobserver_style.as_deref() == Some(b"pipe");
            match Server::new(jobs as usize - 1, pipe) {
                Ok(server) => {
                    if let Some((path, error)) = &server.refused {
                        let reason = functions::reason_of(error);
                        self.say(&[b"jobserver mkfifo: ", path.as_os_str().as_bytes(), b": ", reason.as_bytes()].concat());
                    }
                    self.options.jobserver = Some(server.auth.clone());
                    self.server = Some(server);
                }
                Err(error) => {
                    let reason = functions::reason_of(&error);
                    return Err(self.fail(&format!("{}: {reason}", tr!("creating jobs pipe"))));
                }
            }
        }
        if self.options.jobs.is_some_and(|jobs| jobs != 1) {
            if let Some(server) = &self.server {
                let server = tr_bytes!("Using jobserver controller %s", &server.auth[..]);
                self.debug(0, 'v', || server);
            }
            self.input = bu_sys::shell::duplicate_number(0).ok();
            self.empty_input = File::open("/dev/null").ok().map(OwnedFd::from);
            if !matches!(self.options.sync, None | Some(Sync::None)) {
                self.find_mutex()?;
            }
        }
        self.show_makeflags();
        Ok(())
    }

    /// Take the file whose lock says which make may write, or make one.
    fn find_mutex(&mut self) -> Res<()> {
        if let Some(given) = self.options.sync_mutex.take() {
            if let Some(name) = given.strip_prefix(b"fnm:") {
                if let Err(error) = File::options().write(true).open(path(name)) {
                    let reason = functions::reason_of(&error);
                    return Err(self.fail_bytes(tr_bytes!("cannot open output sync mutex %s: %s", name, reason.as_bytes())));
                }
                self.options.sync_mutex = Some(given);
                return Ok(());
            }
            self.say(&tr_bytes!("invalid --sync-mutex string '%s'", &given[..]));
        }
        self.mutex = out::new_mutex();
        self.options.sync_mutex = self.mutex.as_ref().map(|name| [b"fnm:", &name[..]].concat());
        Ok(())
    }

    /// Run make again, since a makefile changed.
    fn begin_again(&mut self, args: &[Vec<u8>]) -> Res<Status> {
        self.debug(0, 'b', || [&tr_bytes!("Re-executing[%u]:", (self.restarts + 1).to_string())[..], b" ", &args.join(&b' ')].concat());
        self.remove_intermediates();
        if let Some(mutex) = self.mutex.take() {
            let _ = remove(&mutex, Maker::Make);
        }
        self.run_again(args)?;
        Ok(Status::Failed)
    }

    /// Files that -W names are newer than all others.
    fn mark_ages(&mut self) {
        for name in self.options.new.clone() {
            let file = self.file(text::without_dot(&with_home(&name)));
            self.files[file].stamp = Stamp::New;
            self.files[file].flags.mentioned = true;
            self.files[file].flags.assumed_old = false;
        }
    }

    fn goals(&mut self, given: &[Vec<u8>]) -> Res<Vec<FileId>> {
        let mut goals = Vec::new();
        for name in given {
            goals.push(self.file(text::without_dot(&with_home(name))));
        }
        if given.is_empty() {
            let text = self.expand_name(b".DEFAULT_GOAL")?;
            let mut names = words(&text);
            if let Some(name) = names.next() {
                if names.next().is_some() {
                    return Err(self.fail(&tr!(".DEFAULT_GOAL contains more than one target")));
                }
                goals.push(self.file(text::without_dot(name)));
            } else if self.makefiles.iter().any(|makefile| makefile.trouble.is_none() && !makefile.optional) || !self.options.makefiles.is_empty() {
                return Err(self.fail(&tr!("No targets")));
            } else {
                return Err(self.fail(&tr!("No targets specified and no makefile found")));
            }
        }
        for &goal in &goals {
            (self.files[goal].flags.goal, self.files[goal].flags.mentioned) = (!given.is_empty(), true);
        }
        Ok(goals)
    }
}
