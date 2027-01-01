//! Runs recipes: their lines one after the other, with a shell where they need one, and several
//! recipes at once if there are free jobs.
use bu_messages::{tr, tr_bytes};
use crate::{
    files::{FileId, Recipe, Stamp, State, Status},
    functions::reason_of,
    options::Sync,
    out::Held,
    text::{is_blank, is_space, words, Str},
    tree::{path, remove, Maker},
    vars::{Export, Frame, Origin, Scope},
    Make, Place, Res, Stop,
};
use bu_sys::{
    handlers::caught,
    shell::{self, Fork},
    signal::{kill, sigaction, Sigaction},
    Signal, SignalSet,
};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{fs::PermissionsExt, process::ExitStatusExt},
    },
    process::ExitStatus,
    rc::Rc,
    time::Duration,
};

/// One line of a recipe, ready to run.
struct Command {
    text: Vec<u8>,
    line: u32,
    silent: bool,
    ignore: bool,
    /// It runs a make, or a `+` says that it always runs.
    recursive: bool,
}

/// The load of the last minute.
#[cfg(not(target_os = "breenix"))]
fn load() -> Option<f64> {
    bu_sys::load_averages().ok().map(|loads| loads[0])
}
#[cfg(target_os = "breenix")]
fn load() -> Option<f64> {
    fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()
}

/// A recipe on its way.
pub struct Job {
    pub file: FileId,
    recipe: Rc<Recipe>,
    commands: Vec<Command>,
    /// The next line. The one before it runs now.
    next: usize,
    pid: i32,
    /// What it took from the jobserver.
    token: Option<u8>,
    environment: Option<Rc<Environment>>,
    held: Option<Rc<Held>>,
    /// Whether something ran, so that the file can have changed.
    ran: bool,
    /// Whether it is the one that reads the standard input of make.
    reads: bool,
    /// Whether -n was given when it began. A makefile that is a goal has it, and others do not.
    shows: bool,
    /// Whether -t leaves out lines of it, and sets the time of the target instead.
    skips: bool,
    /// Whether -n leaves out lines of it, which would have changed the target.
    pretends: bool,
    /// Whether -t could not set the time.
    refused: bool,
}

/// What a program gets as its environment.
pub struct Environment {
    strings: Vec<CString>,
    path: Vec<u8>,
}

/// The first signals that can end make, with what each one does to the jobs.
const ENDINGS: [Signal; 4] = [Signal::HUP, Signal::INT, Signal::QUIT, Signal::TERM];

/// Names that only the shell knows.
const SHELL_WORDS: [&[u8]; 41] = [
    b".", b":", b"alias", b"bg", b"break", b"case", b"cd", b"command", b"continue", b"eval", b"exec", b"exit", b"export", b"fc", b"fg", b"for",
    b"getopts", b"hash", b"if", b"jobs", b"login", b"logout", b"read", b"readonly", b"return", b"set", b"shift", b"test", b"times", b"trap",
    b"type", b"ulimit", b"umask", b"unalias", b"unset", b"wait", b"while", b"{", b"}", b"!", b"[",
];

/// The words of a line that needs no shell: no quoting besides the simplest, and no character
/// that means something to one.
fn plain_words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut list: Vec<Vec<u8>> = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut bytes = line.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b' ' | b'\t' => list.extend(word.take()),
            b'\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match bytes.next()? {
                        b'\'' => break,
                        byte => word.push(byte),
                    }
                }
            }
            b'\\' => match bytes.next()? {
                // The line goes on after its end.
                b'\n' => {}
                byte => word.get_or_insert_default().push(byte),
            },
            b'=' if list.is_empty() => return None,
            b'#' | b';' | b'"' | b'*' | b'?' | b'[' | b']' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'{' | b'}' | b'$' | b'`' | b'^' | b'~'
            | b'!' | b'\n' => return None,
            byte => word.get_or_insert_default().push(byte),
        }
    }
    list.extend(word);
    let first = list.first()?;
    (!first.is_empty() && !SHELL_WORDS.contains(&first.as_slice())).then_some(list)
}

/// The words of `.SHELLFLAGS` without their quoting, or nothing where only a shell can tell them.
fn flag_words(text: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut list: Vec<Vec<u8>> = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut bytes = text.iter().copied();
    while let Some(byte) = bytes.next() {
        match byte {
            byte if is_space(byte) => list.extend(word.take()),
            b'\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match bytes.next()? {
                        b'\'' => break,
                        byte => word.push(byte),
                    }
                }
            }
            b'"' => {
                let word = word.get_or_insert_default();
                loop {
                    match bytes.next()? {
                        b'"' => break,
                        b'$' | b'`' => return None,
                        b'\\' => match bytes.next()? {
                            b'\n' => {}
                            byte @ (b'"' | b'\\' | b'$' | b'`') => word.push(byte),
                            byte => word.extend([b'\\', byte]),
                        },
                        byte => word.push(byte),
                    }
                }
            }
            b'\\' => match bytes.next()? {
                b'\n' => {}
                byte => word.get_or_insert_default().push(byte),
            },
            b'#' | b';' | b'*' | b'?' | b'[' | b']' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'{' | b'}' | b'$' | b'`' | b'^' | b'~' | b'!' => return None,
            byte => word.get_or_insert_default().push(byte),
        }
    }
    list.extend(word);
    Some(list)
}

/// A name for a shell variable, as export without names takes it.
fn is_shell_name(name: &[u8]) -> bool {
    let start = name.first().is_some_and(|&byte| byte.is_ascii_alphabetic() || byte == b'_');
    start && name.iter().all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `FILE:LINE`, or the file alone.
fn place_text(place: &Place) -> Vec<u8> {
    match place.line {
        0 => place.file.to_vec(),
        line => [&place.file[..], format!(":{line}").as_bytes()].concat(),
    }
}

/// Each target has a number of its own, which stands where the original has an address.
fn child_text(file: FileId) -> String {
    format!("0x{file:012x}")
}

/// Whether the shell is one of those whose prefixes in `.ONESHELL` recipes make takes away.
fn is_posix_shell(shell: &[u8]) -> bool {
    let base = crate::text::split_directory(shell).1;
    matches!(base, b"sh" | b"bash" | b"dash" | b"ksh" | b"rksh" | b"zsh" | b"ash" | b"psh")
}

/// Split at the ends of lines that no backslash joins to the next.
fn split_lines(text: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut from = 0;
    for (at, _) in text.iter().enumerate().filter(|(_, &byte)| byte == b'\n') {
        if crate::text::slashes_before(&text[from..at], at - from) % 2 == 0 {
            lines.push(&text[from..at]);
            from = at + 1;
        }
    }
    lines.push(&text[from..]);
    lines
}

/// Whether a line of a recipe names the variable MAKE, as the makefile has it.
fn is_recursive(line: &[u8]) -> bool {
    crate::functions::find(line, b"$(MAKE)").is_some() || crate::functions::find(line, b"${MAKE}").is_some()
}

/// The characters in front of a line: `@`, `-`, and `+`, and how long they are.
fn prefixes(line: &[u8]) -> (bool, bool, bool, usize) {
    let end = line.iter().position(|&byte| !is_blank(byte) && !matches!(byte, b'@' | b'-' | b'+')).unwrap_or(line.len());
    let has = |wanted: u8| line[..end].contains(&wanted);
    (has(b'@'), has(b'-'), has(b'+'), end)
}

impl Make {
    /// Catch the signals that end make, so that it can clean up first, and that tell it of its
    /// jobs.
    pub fn catch_signals(&self) -> io::Result<()> {
        for signal in ENDINGS {
            let mut old = Sigaction::default();
            sigaction(signal.number(), None, Some(&mut old))?;
            // A caller that ignores one, as nohup does, wants the same from make.
            if old.handler != bu_sys::signal::SIG_IGN {
                sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
            }
        }
        sigaction(Signal::CHLD.number(), Some(&Sigaction::counted()), None)
    }

    /// The arguments for a line of a recipe, or of the function `shell`, with the program that
    /// `SHELL` names and the options of `.SHELLFLAGS`. A target can have its own ones.
    fn arguments(&mut self, line: &[u8], ignore: bool) -> Res<Vec<Vec<u8>>> {
        let shell = if self.find(b"SHELL").is_some() { self.expand_name(b"SHELL")? } else { b"/bin/sh".to_vec() };
        let mut flags = self.expand_name(b".SHELLFLAGS")?;
        if shell == b"/bin/sh" && matches!(crate::text::trim(&flags), b"-c" | b"-ec") {
            if let Some(words) = plain_words(line) {
                return Ok(words);
            }
        }
        // POSIX wants a shell that ends at an error, but not where errors do not count.
        if ignore && self.posix && flags == b"-ec" && self.find_var(b".SHELLFLAGS").is_some_and(|var| var.origin == Origin::Default) {
            flags = b"-c".to_vec();
        }
        let Some(mut flags) = flag_words(&flags) else {
            let mut script = [&shell[..], b" ", &flags, b" '"].concat();
            for &byte in line {
                script.extend_from_slice(if byte == b'\'' { b"'\\''" } else { std::slice::from_ref(&byte) });
            }
            script.push(b'\'');
            return Ok(vec![b"/bin/sh".to_vec(), b"-c".to_vec(), script]);
        };
        let mut args: Vec<Vec<u8>> = words(&shell).map(<[u8]>::to_vec).collect();
        args.append(&mut flags);
        args.push(line.to_vec());
        Ok(args)
    }

    /// The arguments and the environment for a line of a recipe, both by the variables of its
    /// target, or nothing for a line that does nothing and needs no program for that.
    fn prepare(&mut self, job: &mut Job, line: &[u8], ignore: bool) -> Res<Option<(Vec<Vec<u8>>, Rc<Environment>)>> {
        if line == b":" && self.find(b"SHELL").is_none_or(|(shell, _)| is_posix_shell(&shell)) {
            return Ok(None);
        }
        let args = self.arguments(line, ignore)?;
        let environment = match &job.environment {
            Some(environment) => environment.clone(),
            None => {
                let scope = self.files[job.file].scope.clone();
                let environment = self.environment(scope.as_deref())?;
                job.environment = Some(environment.clone());
                environment
            }
        };
        Ok(Some((args, environment)))
    }

    /// Expand a recipe, and run what it asks for.
    pub fn launch(&mut self, file: FileId) -> Res<()> {
        let Some(recipe) = self.files[file].recipe.clone() else { return Ok(()) };
        self.files[file].state = State::Running;
        for at in 0..self.files[file].peers.len() {
            // Only what is not there yet can go away again in the end.
            let peer = self.files[file].peers[at];
            if self.files[peer].flags.intermediate {
                self.stamp(peer);
            }
        }
        let automatic = self.automatic_for(file);
        let scope = self.files[file].scope.clone();
        self.frames.push(Frame::Target(Box::new(automatic), scope));
        let started = self.work.started;
        // A target that is only touched needs no expansion, unless one of its lines runs all the same.
        let touches = self.options.touch && !self.files[file].flags.phony;
        let commands = if touches && !recipe.lines.iter().any(|line| is_recursive(&line.text) || prefixes(&line.text).2) {
            Ok(Vec::new())
        } else {
            self.commands(file, &recipe)
        };
        self.frames.pop();
        let commands = commands?;
        if !commands.is_empty() && (!self.options.touch || commands.iter().any(|command| command.recursive)) {
            self.trace(file, &recipe);
        }
        let recipe_skips = recipe.lines.iter().any(|line| !is_recursive(&line.text) && !prefixes(&line.text).2);
        let mut job = Job {
            file,
            recipe,
            commands,
            next: 0,
            pid: 0,
            token: None,
            environment: None,
            held: None,
            ran: false,
            reads: false,
            shows: self.options.just_print,
            skips: touches && recipe_skips,
            pretends: self.options.just_print && recipe_skips,
            refused: false,
        };
        if touches && !job.commands.iter().any(|command| command.recursive) {
            job.commands.clear();
            self.touch(&mut job)?;
        }
        self.work.started = started + usize::from(self.work.started != started);
        self.advance(job)?;
        // Without other jobs, the next target waits for this one.
        if self.most_jobs() == 1 {
            while !self.work.jobs.is_empty() {
                self.wait_for_job()?;
            }
        }
        Ok(())
    }

    /// How many recipes can run at once here, where 0 is no limit.
    fn most_jobs(&self) -> u32 {
        if self.serial {
            return 1;
        }
        self.options.jobs.unwrap_or(1)
    }

    fn trace(&self, id: FileId, recipe: &Recipe) {
        if !self.options.trace && !self.options.debug.why {
            return;
        }
        let file = &self.files[id];
        let mut why = Vec::new();
        if file.flags.phony {
            why.extend_from_slice(tr!("target is .PHONY").as_bytes());
        } else if file.stamp == Stamp::Missing {
            why.extend_from_slice(tr!("target does not exist").as_bytes());
        } else {
            let mut first = true;
            let mut seen = crate::text::Set::default();
            for dep in file.deps.iter().filter(|dep| dep.newer && !dep.order && !dep.hidden && seen.insert(dep.file)) {
                crate::text::push_word(&mut why, &mut first, self.files[dep.file].path());
            }
            if first {
                why.extend_from_slice(tr!("unknown reasons").as_bytes());
            }
        }
        let place = recipe.place(recipe.first_line());
        let mut line = tr_bytes!("%s: update target '%s' due to: %s", place_text(&place), &file.name, &why);
        line.push(b'\n');
        self.out.write(&line);
    }

    /// Expand all lines of a recipe, before any of them runs.
    fn commands(&mut self, id: FileId, recipe: &Recipe) -> Res<Vec<Command>> {
        let mut commands = Vec::with_capacity(recipe.lines.len());
        let flags = self.files[id].flags;
        let silent = flags.silent || self.options.silent || self.all_silent;
        let ignore = flags.ignore || self.options.ignore_errors;
        let kept = self.place.take();
        let mut whole: Option<(Vec<u8>, bool)> = None;
        for line in &recipe.lines {
            self.place = Some(recipe.place(line.number));
            let recursive = is_recursive(&line.text);
            let (at, minus, plus, _) = prefixes(&line.text);
            let expanded = self.expand(&crate::text::collapse_references(&line.text))?;
            let expanded = without_tabs(&expanded, recipe.prefix);
            if self.one_shell {
                match &mut whole {
                    Some((text, any)) => {
                        text.push(b'\n');
                        text.extend_from_slice(&expanded);
                        *any |= recursive;
                    }
                    None => whole = Some((expanded, recursive)),
                }
                continue;
            }
            for text in split_lines(&expanded) {
                let (own_at, own_minus, own_plus, end) = prefixes(text);
                let text = &text[end..];
                if text.iter().all(|&byte| crate::text::is_space(byte)) {
                    continue;
                }
                commands.push(Command {
                    text: text.to_vec(),
                    line: line.number,
                    silent: silent || at || own_at,
                    ignore: ignore || minus || own_minus,
                    recursive: recursive || plus || own_plus,
                });
            }
        }
        if let Some((text, recursive)) = whole {
            let own = self.expand_name(b"SHELL")?;
            let posix = is_posix_shell(crate::text::split_word(&own).0);
            let (at, minus, plus, end) = prefixes(&text);
            let mut script = Vec::with_capacity(text.len());
            let mut goes_on = false;
            for (number, line) in text[end..].split(|&byte| byte == b'\n').enumerate() {
                if number > 0 {
                    script.push(b'\n');
                }
                script.extend_from_slice(if posix && number > 0 && !goes_on { &line[prefixes(line).3..] } else { line });
                goes_on = line.iter().rev().take_while(|&&byte| byte == b'\\').count() % 2 == 1;
            }
            if !script.iter().all(|&byte| crate::text::is_space(byte)) {
                commands.push(Command {
                    text: script,
                    line: recipe.first_line(),
                    silent: silent || at,
                    ignore: ignore || minus,
                    recursive: recursive || plus,
                });
            }
        }
        self.place = kept;
        Ok(commands)
    }

    /// Set the time of a target instead of making it.
    fn touch(&mut self, job: &mut Job) -> Res<()> {
        let name = self.files[job.file].name.clone();
        self.work.started += 1;
        (self.files[job.file].flags.started, self.files[job.file].flags.launched) = (true, true);
        job.ran = true;
        if !self.options.silent {
            self.out.write(&[b"touch ", &name[..], b"\n"].concat());
        }
        if self.options.just_print {
            return Ok(());
        }
        let done = if let Some((library, member)) = crate::archive::parts(&name) {
            crate::archive::touch(library, member)
        } else {
            let about = |error: io::Error| [b"touch: ", &name[..], b": ", reason_of(&error).as_bytes()].concat();
            let unopened = |error: io::Error| [b"touch: ", &tr_bytes!("open: %s: %s", &name, reason_of(&error).as_bytes())[..]].concat();
            let opened = fs::OpenOptions::new().write(true).create(true).truncate(false).open(path(&name));
            opened.map_err(unopened).and_then(|file| {
                let now = std::time::SystemTime::now();
                file.set_times(fs::FileTimes::new().set_accessed(now).set_modified(now)).map_err(about)
            })
        };
        if let Err(text) = done {
            self.say(&text);
            job.refused = true;
        }
        self.tree.forget();
        Ok(())
    }

    /// Go on with a job until one of its lines runs, or until it is done.
    fn advance(&mut self, mut job: Job) -> Res<()> {
        // GNU make says it twice when -t leaves out the last lines behind one that ran.
        let mut late = false;
        while let Some(command) = job.commands.get(job.next) {
            job.next += 1;
            if self.options.question && !command.recursive {
                if job.ran {
                    self.delete_target(job.file);
                }
                self.finish(job, Status::Question);
                return Ok(());
            }
            if self.options.touch && !command.recursive {
                late = job.ran;
                continue;
            }
            late = false;
            self.files[job.file].flags.launched = true;
            let show = !command.silent || job.shows || self.options.trace || self.options.debug.print;
            self.files[job.file].flags.started = true;
            if job.pid == 0 && !job.ran {
                self.work.started += 1;
            }
            let runs = !job.shows || command.recursive;
            if runs && !self.free_job(&mut job)? {
                return Ok(());
            }
            if runs && self.holds() {
                self.hold(&mut job)?;
            }
            // The output of a make below is held only if all of it is.
            let command = &job.commands[job.next - 1];
            let through = command.recursive && self.options.sync != Some(Sync::Recurse);
            if show {
                let line = [&command.text[..], b"\n"].concat();
                self.with_held(&job, |make| make.out.write(&line));
            }
            if !runs {
                continue;
            }
            if through {
                if let Some(held) = &job.held {
                    self.release(held);
                }
            }
            let (text, ignore, recursive) = (command.text.clone(), command.ignore, command.recursive);
            let automatic = self.automatic_for(job.file);
            self.frames.push(Frame::Target(Box::new(automatic), self.files[job.file].scope.clone()));
            let prepared = self.prepare(&mut job, &text, ignore);
            self.frames.pop();
            let (args, environment) = match prepared {
                Ok(Some(prepared)) => prepared,
                Ok(None) => {
                    job.ran = true;
                    continue;
                }
                Err(stop) => {
                    // Its token is for the other makes, also at the end of this one.
                    self.leave(&mut job);
                    return Err(stop);
                }
            };
            job.ran = true;
            let held = job.held.clone().filter(|_| !through);
            let started = loop {
                if let Some(server) = &self.server {
                    server.share(recursive);
                }
                job.reads = self.work.jobs.iter().all(|other| !other.reads);
                self.use_input(job.reads);
                match self.start_with(&args, &environment, held.as_deref()) {
                    // A job that ends makes room.
                    Err(error) if is_full(&error) && !self.work.jobs.is_empty() => {
                        if let Err(stop) = self.wait_for_job() {
                            self.leave(&mut job);
                            return Err(stop);
                        }
                    }
                    started => break started,
                }
            };
            match started {
                Ok(pid) => {
                    let first = job.pid == 0;
                    job.pid = pid;
                    self.say_child(&job, first);
                    self.work.jobs.push(job);
                    return Ok(());
                }
                Err(error) => {
                    let text = [&args[0][..], b": ", reason_of(&error).as_bytes()].concat();
                    self.with_held(&job, |make| make.say(&text));
                    if !self.after_line(&mut job, ExitStatus::from_raw(127 << 8)) {
                        self.finish(job, Status::Failed);
                        return Ok(());
                    }
                }
            }
        }
        if job.skips && !job.commands.is_empty() {
            self.touch(&mut job)?;
            if late {
                self.touch(&mut job)?;
            }
        }
        let status = if job.refused { Status::Failed } else { Status::Good };
        self.finish(job, status);
        Ok(())
    }

    fn say_child(&self, job: &Job, first: bool) {
        if !self.options.debug.jobs {
            return;
        }
        let (child, process) = (child_text(job.file), job.pid.to_string());
        let name = &self.files[job.file].name;
        if first {
            self.debug(0, 'j', || tr_bytes!("Putting child %p (%s) PID %s%s on the chain.", child, name, process, b""));
        }
        self.debug(0, 'j', || tr_bytes!("Live child %p (%s) PID %s %s", child, name, process, b""));
    }

    /// Do something whose messages belong to the output of a job.
    fn with_held(&self, job: &Job, action: impl FnOnce(&Self)) {
        let before = self.out.held.replace(job.held.clone());
        action(self);
        self.out.held.replace(before);
    }

    /// Whether the output of jobs is held until they are done.
    fn holds(&self) -> bool {
        !matches!(self.options.sync, None | Some(Sync::None)) && self.most_jobs() != 1
    }

    fn hold(&mut self, job: &mut Job) -> Res<()> {
        while job.held.is_none() {
            match Held::new() {
                Ok(held) => job.held = Some(Rc::new(held)),
                Err(error) if is_full(&error) && !self.work.jobs.is_empty() => self.wait_for_job()?,
                // Without any room for it, the output comes as it is.
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Write out what a job has held, between the lines that name the directory.
    fn release(&self, held: &Held) {
        if held.is_empty() {
            return;
        }
        let _lock = self.options.sync_mutex.as_ref().and_then(|name| {
            let name = name.strip_prefix(b"fnm:").unwrap_or(name);
            let file = File::options().write(true).open(path(name)).ok()?;
            // 2 is LOCK_EX of flock(2).
            bu_sys::launch::lock_number(file.as_raw_fd(), 2).ok()?;
            Some(file)
        });
        let named = self.names_directory && self.options.sync != Some(Sync::Recurse);
        if named {
            self.say_directory(true);
        }
        self.out.release(held);
        if named {
            self.say_directory(false);
        }
        self.out.flush();
    }

    /// Wait until one more recipe may run. The answer is no if another one has failed meanwhile.
    fn free_job(&mut self, job: &mut Job) -> Res<bool> {
        if job.pid != 0 || job.token.is_some() {
            return Ok(true);
        }
        loop {
            self.reap_finished()?;
            if self.work.stopping {
                return Ok(false);
            }
            if self.work.jobs.is_empty() {
                return Ok(true);
            }
            if self.load_is_high() {
                self.wait_a_while(Some(Duration::from_secs(1)), false)?;
                continue;
            }
            // Each make has one job for which it needs no token.
            if self.server.is_some() && self.work.jobs.iter().all(|job| job.token.is_some()) {
                return Ok(true);
            }
            if let Some(server) = &mut self.server {
                match server.take() {
                    Ok(Some(token)) => {
                        job.token = Some(token);
                        return Ok(true);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let text = format!("{}: {}", tr!("read jobs pipe"), reason_of(&error));
                        return Err(self.fail(&text));
                    }
                }
                self.wait_a_while(None, true)?;
                continue;
            }
            let most = self.most_jobs();
            if most == 0 || self.work.jobs.len() < most as usize {
                return Ok(true);
            }
            self.wait_for_job()?;
        }
    }

    fn load_is_high(&self) -> bool {
        let Some(most) = self.options.load else { return false };
        load().is_some_and(|load| load >= most)
    }

    /// Give the next program the input of make, or none, since only one can read it.
    fn use_input(&mut self, own: bool) {
        if own == self.input_is_own {
            return;
        }
        let (Some(input), Some(empty)) = (&self.input, &self.empty_input) else { return };
        let from = if own { input } else { empty };
        if shell::replace(from.as_raw_fd(), 0).is_ok() {
            self.input_is_own = own;
        }
    }

    /// Start a program whose output goes to these files instead of the ones of make.
    fn start_with(&mut self, args: &[Vec<u8>], environment: &Environment, held: Option<&Held>) -> io::Result<i32> {
        let Some(held) = held else {
            self.out.enter();
            self.out.flush();
            return start(args, environment);
        };
        self.out.flush();
        let own = (shell::duplicate_number(1), shell::duplicate_number(2));
        shell::replace(held.out.as_raw_fd(), 1)?;
        shell::replace(held.err.as_ref().unwrap_or(&held.out).as_raw_fd(), 2)?;
        let started = start(args, environment);
        for (own, number) in [(own.0, 1), (own.1, 2)] {
            match own {
                Ok(own) => shell::replace(own.as_raw_fd(), number)?,
                Err(_) => shell::close(number),
            }
        }
        started
    }

    /// Take the end of a line. The answer is whether the recipe goes on.
    fn after_line(&mut self, job: &mut Job, status: ExitStatus) -> bool {
        self.tree.forget();
        if status.success() {
            return true;
        }
        let command = &job.commands[job.next - 1];
        let (line, ignore) = (command.line, command.ignore);
        let place = job.recipe.place(line);
        let start: &[u8] = if ignore { b"" } else { b"*** " };
        let (at, name) = (place_text(&place), &self.files[job.file].name[..]);
        let ignored = if ignore { tr!(" (ignored)") } else { "".into() };
        let shuffle = self.options.shuffle.map(|shuffle| [b" shuffle=", &crate::options::shuffle_text(shuffle)[..]].concat());
        let shuffle = shuffle.unwrap_or_default();
        let text = match status.signal() {
            Some(signal) => {
                let signal = bu_sys::signal::describe(signal);
                let core = if status.core_dumped() { tr!(" (core dumped)") } else { "".into() };
                let why = [bu_messages::system(&signal).as_bytes(), core.as_bytes(), ignored.as_bytes()].concat();
                [start, b"[", &at, b": ", name, b"] ", &why, &shuffle].concat()
            }
            None => {
                let code = status.code().unwrap_or(1).to_string();
                tr_bytes!("%s[%s: %s] Error %d%s%s", start, at, name, code, ignored.as_bytes(), shuffle)
            }
        };
        if ignore {
            self.tell_trouble();
            if !self.options.silent {
                self.with_held(job, |make| make.say(&text));
            }
            return true;
        }
        self.files[job.file].broken = Some(line);
        if !self.is_optional() {
            self.tell_trouble();
            self.with_held(job, |make| make.say(&text));
        }
        if self.delete_on_error || status.signal().is_some() {
            self.delete_target(job.file);
        }
        false
    }

    /// Remove a target that its recipe left half made, and the others that the recipe makes.
    fn delete_target(&self, id: FileId) {
        let target = self.files[id].kept_name();
        for other in std::iter::once(id).chain(self.files[id].peers.iter().copied()) {
            let file = &self.files[other];
            if file.flags.phony || file.flags.precious || crate::archive::parts(&file.name).is_some() {
                continue;
            }
            let name = file.kept_name();
            let say = || {
                self.say(&match other == id {
                    true => tr_bytes!("*** Deleting file '%s'", name),
                    false => tr_bytes!("*** [%s] Deleting file '%s'", target, name),
                });
            };
            let before = match file.stamp {
                Stamp::At(time) => Some(time),
                _ => None,
            };
            if let Err(error) = remove(name, Maker::Recipe(before, &say)) {
                self.say(&[b"unlink: ", &name[..], b": ", reason_of(&error).as_bytes()].concat());
            }
        }
    }

    /// Write out what a job has held, and give its token back.
    fn leave(&mut self, job: &mut Job) {
        if let Some(held) = job.held.take() {
            self.release(&held);
        }
        if let (Some(token), Some(server)) = (job.token.take(), &mut self.server) {
            server.give(token);
        }
    }

    /// End a job, and with it the update of its target.
    fn finish(&mut self, mut job: Job, status: Status) {
        self.leave(&mut job);
        if job.pid != 0 {
            self.debug(0, 'j', || tr_bytes!("Removing child %p PID %s%s from chain.", child_text(job.file), job.pid.to_string(), b""));
        }
        self.files[job.file].flags.pretended = job.pretends;
        if status == Status::Good {
            self.after_recipe(job.file, !job.pretends);
        }
        self.done(job.file, status);
        if status == Status::Failed && !self.options.keep_going && !self.is_optional() {
            self.say_waiting();
        }
    }

    /// Say that the jobs that still run are not left behind.
    pub fn say_waiting(&mut self) {
        if !self.ending && !self.work.jobs.is_empty() && !std::mem::replace(&mut self.work.said_waiting, true) {
            self.say(&tr_bytes!("*** Waiting for unfinished jobs...."));
        }
    }

    /// Take the end of all programs that have ended by now.
    fn reap_finished(&mut self) -> Res<()> {
        while !self.work.jobs.is_empty() {
            match shell::wait(-1, false, false) {
                Ok(Some((pid, status))) => self.reaped(pid, status)?,
                _ => break,
            }
        }
        self.check_signals()
    }

    fn reaped(&mut self, pid: i32, status: ExitStatus) -> Res<()> {
        let Some(at) = self.work.jobs.iter().position(|job| job.pid == pid) else { return Ok(()) };
        let mut job = self.work.jobs.remove(at);
        self.debug(0, 'j', || {
            let (child, process) = (child_text(job.file), pid.to_string());
            match status.success() {
                true => tr_bytes!("Reaping winning child %p PID %s %s", child, process, b""),
                false => tr_bytes!("Reaping losing child %p PID %s %s", child, process, b""),
            }
        });
        // A make below says with this status that something is to be done.
        if self.only_asks() && status.code() == Some(1) && !job.commands[job.next - 1].ignore {
            self.tree.forget();
            self.finish(job, Status::Question);
            return Ok(());
        }
        if !self.after_line(&mut job, status) {
            self.finish(job, Status::Failed);
            return Ok(());
        }
        if self.options.sync == Some(Sync::Line) {
            if let Some(held) = &job.held {
                self.release(held);
            }
        }
        if self.ending {
            // After a signal, nothing new begins.
            self.finish(job, Status::Failed);
            return Ok(());
        }
        self.advance(job)
    }

    /// Wait until a job has ended, or has gone on to its next line.
    pub fn wait_for_job(&mut self) -> Res<()> {
        self.out.flush();
        self.wait_a_while(None, false)
    }

    /// Wait for the end of a program, for a token if that is wanted, or for a time.
    fn wait_a_while(&mut self, most: Option<Duration>, token: bool) -> Res<()> {
        self.out.flush();
        self.check_signals()?;
        let mut signals = SignalSet::default();
        for signal in ENDINGS.into_iter().chain([Signal::CHLD]) {
            signals.insert(signal);
        }
        let Ok(old) = signals.block() else { return Err(Stop(2)) };
        // What ended before the signals were blocked is here already.
        let mut ended = shell::wait(-1, false, false);
        let waits = matches!(ended, Ok(None)) && !self.is_signaled();
        if waits {
            match (&mut self.server, token || most.is_some()) {
                (Some(server), true) if token => server.wait(signals, most),
                (_, true) => {
                    let mut events = Vec::new();
                    if let Ok(mut poller) = bu_sys::events::Poller::new() {
                        let _ = poller.wait(&mut events, most, signals);
                    }
                }
                _ => {
                    if let Ok(now) = SignalSet::current() {
                        let _ = now.suspend_without(signals);
                    }
                }
            }
            ended = shell::wait(-1, false, false);
        }
        let _ = old.restore();
        if self.is_signaled() {
            return self.end_by_signal(ended.ok().flatten());
        }
        match ended {
            Ok(Some((pid, status))) => self.reaped(pid, status),
            // Somebody else took the end of the last programs. Nothing is left to wait for.
            Err(error) if error.raw_os_error() == Some(10) => {
                for job in std::mem::take(&mut self.work.jobs) {
                    self.finish(job, Status::Failed);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn is_signaled(&self) -> bool {
        !self.ending && ENDINGS.iter().any(|signal| caught(signal.number()) > 0)
    }

    /// If a signal wants make to end: remove what is half made, wait for the jobs, and end by the
    /// same signal.
    fn check_signals(&mut self) -> Res<()> {
        if !self.is_signaled() {
            return Ok(());
        }
        self.end_by_signal(None)
    }

    /// The same, where one program has ended already.
    fn end_by_signal(&mut self, mut ended: Option<(i32, ExitStatus)>) -> Res<()> {
        self.ending = true;
        let signal = ENDINGS.into_iter().find(|signal| caught(signal.number()) > 0).unwrap_or(Signal::TERM);
        for at in 0..self.work.jobs.len() {
            self.delete_target(self.work.jobs[at].file);
        }
        // The keys of a terminal send the others to the jobs too.
        if signal == Signal::TERM {
            for job in &self.work.jobs {
                let _ = kill(job.pid, signal.number());
            }
        }
        while !self.work.jobs.is_empty() {
            let next = ended.take().map_or_else(|| shell::wait(-1, true, false), |ended| Ok(Some(ended)));
            match next {
                Ok(Some((pid, status))) => {
                    let Some(at) = self.work.jobs.iter().position(|job| job.pid == pid) else { continue };
                    let mut job = self.work.jobs.remove(at);
                    self.after_line(&mut job, status);
                    self.finish(job, Status::Failed);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        self.remove_intermediates();
        self.out.flush();
        self.remove_own();
        self.server = None;
        if signal == Signal::QUIT {
            // This one would leave a core file.
            return Err(Stop(1));
        }
        let _ = sigaction(signal.number(), Some(&Sigaction::default_action()), None);
        let _ = kill(i32::try_from(std::process::id()).unwrap_or(0), signal.number());
        Err(Stop(128 + signal.number()))
    }

    /// What a program below gets as its environment, for a target with these variables.
    fn environment(&mut self, scope: Option<&Scope>) -> Res<Rc<Environment>> {
        let mut names: Vec<(Str, crate::vars::Var)> = Vec::new();
        let inside = self.frames.iter().any(|frame| matches!(frame, Frame::Target(..)));
        let mut at = scope;
        while let Some(here) = at {
            for (name, var) in &here.vars {
                let outer = !std::ptr::eq(here, scope.unwrap_or(here));
                if (outer && var.private) || names.iter().any(|(other, _)| other == name) {
                    continue;
                }
                names.push((name.clone(), var.clone()));
            }
            at = here.parent.as_deref();
        }
        names.retain(|(name, var)| self.is_exported(name, var) || self.vars.get(name).is_some_and(|var| self.is_exported(name, var)));
        if names.is_empty() {
            if let Some(known) = &self.environment {
                return Ok(known.clone());
            }
        }
        let globals = self.vars.iter().filter(|(name, var)| self.is_exported(name, var));
        let mut constant = names.is_empty() && !globals.clone().any(|(_, var)| var.private);
        let globals: Vec<Str> = globals.filter(|(_, var)| !(inside && var.private)).map(|(name, _)| name.clone()).collect();
        let mut strings = Vec::with_capacity(globals.len() + names.len());
        let mut search = Vec::new();
        let mut add = |name: &[u8], value: Vec<u8>| {
            if name == b"PATH" {
                search.clone_from(&value);
            }
            // A value with a NUL has no place in an environment.
            strings.extend(CString::new([name, b"=", &value].concat()));
        };
        for (name, var) in &names {
            if self.is_exported(name, var) {
                let value = self.exported_value(name, var, &mut constant)?;
                add(name, value);
            }
        }
        for name in globals.iter().filter(|name| !names.iter().any(|(other, _)| other == *name)) {
            let Some(var) = self.vars.get(name).cloned() else { continue };
            if self.is_active(&var) {
                // Its own value is being worked out by this very program.
                constant = false;
                if let Some((_, value)) = self.first_environment.iter().find(|(other, _)| other == name) {
                    add(name, value.to_vec());
                }
                continue;
            }
            let value = self.exported_value(name, &var, &mut constant)?;
            add(name, value);
        }
        let environment = Rc::new(Environment { strings, path: search });
        if constant {
            self.environment = Some(environment.clone());
        }
        Ok(environment)
    }

    /// Whether the value of a variable is being expanded now.
    fn is_active(&self, var: &crate::vars::Var) -> bool {
        let this = Rc::as_ptr(&var.value).cast::<u8>();
        self.active.iter().any(|&(other, _)| other == this)
    }

    fn exported_value(&mut self, name: &[u8], var: &crate::vars::Var, constant: &mut bool) -> Res<Vec<u8>> {
        match name {
            b"MAKELEVEL" => return Ok((self.level + 1).to_string().into_bytes()),
            b"SHELL" if var.export != Export::Yes => {
                if let Some((_, value)) = self.first_environment.iter().find(|(name, _)| **name == *b"SHELL") {
                    return Ok(value.to_vec());
                }
            }
            _ => {}
        }
        // A value that came with the environment goes on as it is.
        if !var.recursive || (var.origin == Origin::Environment && name != b"MAKEOVERRIDES") || bu_bytes::find_byte(&var.value, b'$').is_none() {
            return Ok(var.value.to_vec());
        }
        if name != b"MAKEFLAGS" && name != b"MAKEOVERRIDES" {
            *constant = false;
        }
        let mut out = Vec::new();
        let kept = self.place.clone();
        if kept.is_none() {
            self.place.clone_from(&var.place);
        }
        self.expand_variable(name, &var.value, false, &mut out)?;
        self.place = kept;
        Ok(out)
    }

    fn is_exported(&self, name: &[u8], var: &crate::vars::Var) -> bool {
        if name == b"SHELL" && self.first_environment.iter().any(|(name, _)| **name == *b"SHELL") {
            return true;
        }
        match var.export {
            Export::Yes => true,
            Export::No => false,
            Export::Unsaid => match var.origin {
                Origin::Command | Origin::EnvironmentOverride => is_shell_name(name),
                Origin::Default | Origin::Automatic => false,
                _ => self.export_all && is_shell_name(name),
            },
        }
    }

    /// Run a command for the function `shell` or for `!=`, and return what it writes.
    pub fn shell_output(&mut self, command: &[u8]) -> Res<Vec<u8>> {
        let text = without_tabs(command, b'\t');
        let text = &text[text.iter().take_while(|&&byte| crate::text::is_space(byte)).count()..];
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let args = self.arguments(text, false)?;
        // It has a target's variables only if a recipe asks for it.
        self.out.enter();
        self.shells += 1;
        let environment = self.environment(None)?;
        self.shells -= 1;
        if let Some(server) = &self.server {
            server.share(false);
        }
        self.use_input(true);
        self.out.flush();
        let mut output = Vec::new();
        let status = match self.run_for_output(&args, &environment, &mut output) {
            Ok(status) => status,
            Err(error) => {
                self.say(&[&args[0][..], b": ", reason_of(&error).as_bytes()].concat());
                ExitStatus::from_raw(127 << 8)
            }
        };
        let number = status.code().or_else(|| status.signal().map(|signal| signal + 128)).unwrap_or(0);
        self.set_default(".SHELLSTATUS", number.to_string().as_bytes(), false, Origin::Override);
        self.tree.forget();
        self.check_signals()?;
        Ok(output)
    }

    fn run_for_output(&mut self, args: &[Vec<u8>], environment: &Environment, output: &mut Vec<u8>) -> io::Result<ExitStatus> {
        let (reader, writer) = io::pipe()?;
        let own = shell::duplicate_number(1);
        shell::replace(writer.as_raw_fd(), 1)?;
        drop(writer);
        let started = start(args, environment);
        match own {
            Ok(own) => shell::replace(own.as_raw_fd(), 1)?,
            Err(_) => shell::close(1),
        }
        let pid = started?;
        let mut reader = File::from(OwnedFd::from(reader));
        reader.read_to_end(output)?;
        loop {
            match shell::wait(pid, true, false) {
                Ok(Some((_, status))) => return Ok(status),
                Ok(None) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Replace this program by a new run of it, which reads the makefiles that were just made.
    pub fn run_again(&mut self, args: &[Vec<u8>]) -> Res<()> {
        self.use_input(true);
        // The new run reads this file for `-`.
        let input = match self.input_file.take().map(|name| crate::out::pass_input(&name)).transpose() {
            Ok(input) => input,
            Err(error) => return Err(self.fail(&tr!("cannot keep the makefile from standard input: %s", reason_of(&error)))),
        };
        // The new run gets the environment that this one had. The makefiles are read once more.
        let mut strings = Vec::with_capacity(self.first_environment.len() + 2);
        for (name, value) in self.first_environment.iter().filter(|(name, _)| !matches!(&name[..], b"MAKELEVEL" | b"MAKE_RESTARTS")) {
            strings.extend(CString::new([&name[..], b"=", &value[..]].concat()));
        }
        // With a sign, the directory is named already.
        let sign = if self.out.entered.get() { "-" } else { "" };
        strings.extend(CString::new(format!("MAKE_RESTARTS={sign}{}", self.restarts + 1)));
        strings.extend(CString::new(format!("MAKELEVEL={}", self.level)));
        if let Some(file) = &input {
            // It comes last, behind one that somebody else has under this name.
            strings.extend(CString::new(format!("{INPUT_FILE}={}:{}", std::process::id(), file.as_raw_fd())));
        }
        let search = self.first_environment.iter().find(|(name, _)| **name == *b"PATH").map(|(_, value)| value.to_vec()).unwrap_or_default();
        let environment = Environment { strings, path: search };
        self.out.flush();
        // The new run joins the jobserver of the make above again, or makes one of its own.
        if let Some(server) = self.server.take() {
            server.pass_on();
        }
        if self.first_directory != self.directory {
            if let Err(error) = std::env::set_current_dir(crate::tree::path(&self.first_directory)) {
                let text = [&self.first_directory[..], b": ", reason_of(&error).as_bytes()].concat();
                return Err(self.fail_bytes(text));
            }
        }
        let error = match find_program(&args[0], &environment.path) {
            Ok(program) => {
                let args: Vec<CString> = args.iter().filter_map(|arg| CString::new(arg.clone()).ok()).collect();
                shell::execute(&program, &args, &environment.strings)
            }
            Err(error) => error,
        };
        let text = [&args[0][..], b": ", reason_of(&error).as_bytes()].concat();
        self.say(&text);
        Err(Stop(2))
    }
}

/// The variable with the open file that holds the makefile from standard input, for the next run
/// of the same process.
pub const INPUT_FILE: &str = "MAKE_INPUT_FILE";

/// Whether the process or the system has no more room for open files.
fn is_full(error: &io::Error) -> bool {
    // ENFILE and EMFILE.
    matches!(error.raw_os_error(), Some(23 | 24))
}

/// Take one tab away behind each line end that a backslash joins to the line before it.
fn without_tabs(text: &[u8], prefix: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied().peekable();
    let mut slashes = 0;
    while let Some(byte) = bytes.next() {
        out.push(byte);
        match byte {
            b'\\' => {
                slashes += 1;
                continue;
            }
            b'\n' if slashes % 2 == 1 => {
                bytes.next_if_eq(&prefix);
            }
            _ => {}
        }
        slashes = 0;
    }
    out
}

/// Find a program in the directories of `PATH`.
fn find_program(name: &[u8], search: &[u8]) -> io::Result<CString> {
    let invalid = |_| io::Error::from(io::ErrorKind::NotFound);
    if name.contains(&b'/') {
        return CString::new(name).map_err(invalid);
    }
    let mut trouble = io::ErrorKind::NotFound;
    for directory in search.split(|&byte| byte == b':') {
        let directory: &[u8] = if directory.is_empty() { b"." } else { directory };
        let file = [directory, name].join(&b'/');
        match fs::metadata(path(&file)) {
            Ok(data) if data.is_file() && data.permissions().mode() & 0o111 != 0 => return CString::new(file).map_err(invalid),
            Ok(data) if data.is_file() => trouble = io::ErrorKind::PermissionDenied,
            _ => {}
        }
    }
    Err(match trouble {
        io::ErrorKind::PermissionDenied => io::Error::from_raw_os_error(13),
        _ => io::Error::from_raw_os_error(2),
    })
}

/// Start a program with the standard descriptors of make as they are now.
fn start(args: &[Vec<u8>], environment: &Environment) -> io::Result<i32> {
    let name = args.first().map_or(&b""[..], Vec::as_slice);
    let program = find_program(name, &environment.path)?;
    let words = |args: &[Vec<u8>]| -> io::Result<Vec<CString>> {
        args.iter().map(|arg| CString::new(arg.as_slice()).map_err(|_| io::ErrorKind::InvalidInput.into())).collect()
    };
    let list = words(args)?;
    match start_program(&program, &list, &environment.strings) {
        // ENOEXEC: a script without a line that names its interpreter is one for the shell.
        Err(error) if error.raw_os_error() == Some(8) => {
            let mut list = vec![CString::from(c"/bin/sh"), program];
            list.extend(words(&args[1..])?);
            start_program(c"/bin/sh", &list, &environment.strings)
        }
        started => started,
    }
}

fn start_program(program: &std::ffi::CStr, args: &[CString], environment: &[CString]) -> io::Result<i32> {
    if shell::STARTS {
        return shell::start(program, args, environment, SignalSet::default(), SignalSet::default());
    }
    // A pipe that closes when the program begins tells why it did not.
    let (mut reader, mut writer) = io::pipe()?;
    match shell::fork()? {
        Fork::Child => {
            drop(reader);
            let error = shell::execute(program, args, environment);
            let number = error.raw_os_error().unwrap_or(2);
            let _ = io::Write::write_all(&mut writer, &number.to_ne_bytes());
            std::process::exit(127);
        }
        Fork::Parent(pid) => {
            drop(writer);
            let mut number = [0; 4];
            if reader.read_exact(&mut number).is_err() {
                return Ok(pid);
            }
            let _ = shell::wait(pid, true, false);
            Err(io::Error::from_raw_os_error(i32::from_ne_bytes(number)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_runs_what_needs_one() {
        let words = |line: &[u8]| plain_words(line).map(|words| words.join(&b'|'));
        assert_eq!(words(b"cc -o 'a b' c\\ d").as_deref(), Some(&b"cc|-o|a b|c d"[..]));
        assert_eq!(words(b"echo ''").as_deref(), Some(&b"echo|"[..]));
        for line in [&b"a; b"[..], b"cd x", b"a=b c", b"echo \"x\"", b"echo 'x", b"echo $x", b"", b"a\\"] {
            assert_eq!(words(line), None, "{}", String::from_utf8_lossy(line));
        }
    }

    #[test]
    fn shell_flags_are_quoted_as_in_a_shell() {
        let words = |text: &[u8]| flag_words(text).map(|words| words.join(&b'|'));
        assert_eq!(words(b"-e  -o pipefail -c").as_deref(), Some(&b"-e|-o|pipefail|-c"[..]));
        assert_eq!(words(b"'A=1 2' \"b \\\" \\c\" d\\ e ''").as_deref(), Some(&b"A=1 2|b \" \\c|d e|"[..]));
        for text in [&b"-c;"[..], b"\"$x\"", b"$x", b"'a", b"`a`"] {
            assert_eq!(words(text), None);
        }
    }

    #[test]
    fn a_recipe_line_can_go_on() {
        assert_eq!(split_lines(b"a \\\nb\nc\\\\\nd"), [&b"a \\\nb"[..], b"c\\\\", b"d"]);
        assert_eq!(without_tabs(b"a \\\n\t\tb\n\tc", b'\t'), b"a \\\n\tb\n\tc");
    }
}
