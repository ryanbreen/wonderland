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

use files::{Added, FileId, Files, Rule, Stamp, Status};
use job::Environment;
use options::{Options, Sync, Words};
use out::Out;
use reader::Makefile;
use server::Server;
use std::{
    ffi::OsString,
    fs::File,
    os::{
        fd::OwnedFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    process::ExitCode,
    rc::Rc,
};
use text::{words, Map, Pattern, Set, Str};
use tree::{path, with_home, Tree};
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
    level: u32,
    /// `.NOTPARALLEL` for all targets.
    serial: bool,
    server: Option<Server>,
    input: Option<OwnedFd>,
    empty_input: Option<OwnedFd>,
    input_is_own: bool,
    /// The makefile that came from standard input.
    read_input: Option<Vec<u8>>,
    /// A signal wants make to end.
    ending: bool,
    delete_on_error: bool,
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<Vec<u8>> = args.map(OsStringExt::into_vec).collect();
    let mut make = Make::new(args.first().map_or(b"make", Vec::as_slice));
    let done = make.run(&args);
    ExitCode::from(u8::try_from(make.end(done)).unwrap_or(2))
}

impl Make {
    fn new(program: &[u8]) -> Self {
        let first_environment: Vec<(Str, Str)> =
            std::env::vars_os().map(|(name, value)| (name.as_bytes().into(), value.as_bytes().into())).collect();
        let number = |name: &[u8]| {
            let value = first_environment.iter().find(|(other, _)| **other == *name).map(|(_, value)| value.clone());
            value.and_then(|value| std::str::from_utf8(&value).ok()?.parse::<u32>().ok()).unwrap_or(0)
        };
        let level = number(b"MAKELEVEL");
        let restarts = number(b"MAKE_RESTARTS");
        let name = String::from_utf8_lossy(text::split_directory(program).1).into_owned();
        Self {
            prefix: if level > 0 { format!("{name}[{level}]: ") } else { format!("{name}: ") },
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
            level,
            serial: false,
            server: None,
            input: None,
            empty_input: None,
            input_is_own: true,
            read_input: None,
            ending: false,
            delete_on_error: false,
        }
    }

    /// Say what is wrong and where, for an error that ends make.
    pub fn fail_bytes(&self, text: Vec<u8>) -> Stop {
        self.say_at(self.value_place.as_ref().or(self.place.as_ref()), &[b"*** ", &text[..], b".  Stop."].concat());
        Stop(2)
    }

    pub fn fail(&self, text: &str) -> Stop {
        self.fail_bytes(text.as_bytes().to_vec())
    }

    pub fn say_directory(&self, entering: bool) {
        self.out.write(&self.directory_line(entering));
    }

    fn directory_line(&self, entering: bool) -> Vec<u8> {
        let word: &[u8] = if entering { b"Entering" } else { b"Leaving" };
        [self.prefix.as_bytes(), word, b" directory '", &self.directory, b"'\n"].concat()
    }

    /// Decide whether to name the directory in front of the first output. The options can still
    /// change until that comes.
    /// Whether -q only wants an answer. With -t the files are touched all the same.
    pub fn only_asks(&self) -> bool {
        self.options.question && !self.options.touch
    }

    pub fn plan_directory(&mut self) {
        let options = &self.options;
        let custom = !options.directories.is_empty() || self.level > 0;
        self.names_directory = !options.no_print_directory && (options.print_directory || (custom && !options.silent));
        if self.out.entered.get() {
            return;
        }
        if self.restarts > 0 {
            // The run before this one has done it.
            self.out.entered.set(self.names_directory);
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
        let name = self.prefix.split(['[', ':']).next().unwrap_or_default().to_owned();
        for text in out::choose_directory() {
            self.out.error(&[name.as_bytes(), b": ", &text, b"\n"].concat());
        }
        self.read_all_options(args, &mut goals)?;
        if self.options.help {
            self.out.write(options::HELP.as_bytes());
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
            return Err(self.fail("cannot catch signals"));
        }
        self.running = true;
        if !self.makefiles.is_empty() && self.update_makefiles()? {
            return self.begin_again(args);
        }
        self.mark_ages();
        let goals = self.goals(&goals.goals)?;
        let status = self.update_goals(&goals)?;
        Ok(status)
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
            self.say(b"warning:  Clock skew detected.  Your build may be incomplete.");
        }
        if self.out.entered.get() {
            self.say_directory(false);
        }
        self.out.flush();
        if let Some(mutex) = self.options.sync_mutex.take().filter(|_| self.level == 0) {
            let _ = std::fs::remove_file(path(mutex.strip_prefix(b"fnm:").unwrap_or(&mutex)));
        }
        self.server = None;
        if let Some(error) = self.out.take_trouble() {
            let _ = error;
            self.say(b"write error: stdout");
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
                self.read_options(&options::split_flags(&value), true, &mut inherited)?;
            }
        }
        // The help of the environment is for another run.
        (self.options.help, self.options.version) = (false, false);
        let above = self.options.jobs.take();
        self.read_options(args.get(1..).unwrap_or(&[]), false, goals)?;
        self.said_one = self.options.jobs == Some(1);
        if self.options.jobs.is_some() {
            self.forced = self.options.jobserver.take().is_some();
        } else if self.options.jobs.is_none() {
            self.options.jobs = above;
        }
        inherited.assignments.append(&mut goals.assignments);
        goals.assignments = inherited.assignments;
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
                let reason = functions::bu_diag_reason(&error);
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
        if !self.options.no_builtin_variables {
            self.set_default("GNUMAKEFLAGS", b"", false, Origin::Override);
        }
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
        let flags: &[u8] = if self.first_environment.iter().any(|(name, _)| **name == *b"GNUMAKEFLAGS") { b"GNUMAKEFLAGS" } else { b"MAKELEVEL" };
        for name in [&b"MAKELEVEL"[..], flags, b"MAKE_TERMOUT", b"MAKE_TERMERR"] {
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
        self.show_makeflags();
        Ok(())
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
        if given.iter().filter(|name| *name == b"-").count() > 1 {
            return Err(self.fail("Makefile from standard input specified twice"));
        }
        for name in &given {
            self.read_one(&with_home(name), false, true)?;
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
        self.debug(0, 'v', || [b"Reading makefile '", name, b"'...".as_slice()].concat());
        let turn = self.makefiles.len();
        let trouble = match self.read_makefile(name) {
            Ok(done) => {
                done?;
                None
            }
            Err(error) => {
                let reason = functions::bu_diag_reason(&error);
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
        if name == b"-" {
            return Ok(());
        }
        let file = self.file(text::without_dot(name));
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
            self.files[file].flags.assumed_old = true;
        }
        self.share_jobs()
    }

    /// Join the jobserver of the make above, or make one.
    fn share_jobs(&mut self) -> Res<()> {
        if let (true, Some(jobs)) = (self.forced, self.options.jobs) {
            self.say(format!("warning: -j{jobs} forced in submake: resetting jobserver mode.").as_bytes());
        }
        if let Some(auth) = self.options.jobserver.clone() {
            match Server::join(&auth) {
                Ok(server) => self.server = Some(server),
                Err(why) => {
                    if let Some(why) = why {
                        self.say(why.as_bytes());
                    }
                    self.say(b"warning: jobserver unavailable: using -j1.  Add '+' to parent make rule.");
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
                        let reason = functions::bu_diag_reason(error);
                        self.say(&[b"jobserver mkfifo: ", path.as_os_str().as_bytes(), b": ", reason.as_bytes()].concat());
                    }
                    self.options.jobserver = Some(server.auth.clone());
                    self.server = Some(server);
                }
                Err(error) => {
                    let reason = functions::bu_diag_reason(&error);
                    return Err(self.fail(&format!("creating jobs pipe: {reason}")));
                }
            }
        }
        if self.options.jobs.is_some_and(|jobs| jobs != 1) {
            if let Some(server) = &self.server {
                let server = [b"Using jobserver controller ", &server.auth[..]].concat();
                self.debug(0, 'v', || server);
            }
            self.input = bu_sys::shell::duplicate_number(0).ok();
            self.empty_input = File::open("/dev/null").ok().map(OwnedFd::from);
            let syncs = !matches!(self.options.sync, None | Some(Sync::None));
            if syncs && self.options.sync_mutex.is_none() {
                self.options.sync_mutex = out::new_mutex();
            }
        }
        self.show_makeflags();
        Ok(())
    }

    /// Run make again, since a makefile changed.
    fn begin_again(&mut self, args: &[Vec<u8>]) -> Res<Status> {
        self.debug(0, 'b', || [format!("Re-executing[{}]: ", self.restarts + 1).as_bytes(), &args.join(&b' ')].concat());
        self.remove_intermediates();
        if let Some(mutex) = self.options.sync_mutex.take().filter(|_| self.level == 0) {
            let _ = std::fs::remove_file(path(mutex.strip_prefix(b"fnm:").unwrap_or(&mutex)));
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
                    return Err(self.fail(".DEFAULT_GOAL contains more than one target"));
                }
                goals.push(self.file(text::without_dot(name)));
            } else if self.makefiles.iter().any(|makefile| makefile.trouble.is_none() && !makefile.optional) || !self.options.makefiles.is_empty() {
                return Err(self.fail("No targets"));
            } else {
                return Err(self.fail("No targets specified and no makefile found"));
            }
        }
        for &goal in &goals {
            self.files[goal].flags.goal = !given.is_empty();
        }
        Ok(goals)
    }
}
