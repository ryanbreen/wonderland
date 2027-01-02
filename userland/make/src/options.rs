//! The options of the command line and of `MAKEFLAGS`.
use bu_messages::tr;
use crate::text::seen;
use crate::{
    text::{is_space, Str},
    vars::{doubled, parse_plain, Op, Origin},
    Make, Res, Stop,
};

#[derive(Clone, Debug, Default)]
pub struct Debug {
    pub basic: bool,
    pub verbose: bool,
    pub implicit: bool,
    pub jobs: bool,
    pub makefiles: bool,
    pub print: bool,
    pub why: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sync {
    #[default]
    None,
    Line,
    Target,
    Recurse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shuffle {
    Reverse,
    Seed(u32),
}

/// What the command line, the environment, and the makefile ask for.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub always: bool,
    pub all_debug: bool,
    pub environment_wins: bool,
    pub ignore_errors: bool,
    pub keep_going: bool,
    pub stop_first: bool,
    pub links: bool,
    pub just_print: bool,
    pub database: bool,
    pub question: bool,
    pub no_builtin_rules: bool,
    pub no_builtin_variables: bool,
    pub silent: bool,
    pub no_silent: bool,
    pub touch: bool,
    pub print_directory: bool,
    pub no_print_directory: bool,
    pub trace: bool,
    pub warn_undefined: bool,
    pub includes: Vec<Vec<u8>>,
    /// `Some(0)` is no limit.
    pub jobs: Option<u32>,
    pub load: Option<f64>,
    pub sync: Option<Sync>,
    pub shuffle: Option<Shuffle>,
    pub debug_names: Vec<Vec<u8>>,
    pub debug: Debug,
    pub evals: Vec<Vec<u8>>,
    pub jobserver: Option<Vec<u8>>,
    pub jobserver_style: Option<Vec<u8>>,
    pub sync_mutex: Option<Vec<u8>>,
    // These are for this make alone.
    pub directories: Vec<Vec<u8>>,
    pub makefiles: Vec<Vec<u8>>,
    pub old: Vec<Vec<u8>>,
    pub new: Vec<Vec<u8>>,
    pub version: bool,
    pub help: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Takes {
    Nothing,
    Value,
    Perhaps,
}
use Takes::*;

/// Each option by its letter, or by a number where it has none.
const TABLE: [(&str, u8, Takes); 48] = [
    ("always-make", b'B', Nothing),
    ("assume-new", b'W', Value),
    ("assume-old", b'o', Value),
    ("check-symlink-times", b'L', Nothing),
    ("debug", 1, Perhaps),
    ("directory", b'C', Value),
    ("dry-run", b'n', Nothing),
    ("environment-overrides", b'e', Nothing),
    ("eval", b'E', Value),
    ("file", b'f', Value),
    ("help", b'h', Nothing),
    ("ignore-errors", b'i', Nothing),
    ("include-dir", b'I', Value),
    ("jobs", b'j', Perhaps),
    ("jobserver-auth", 2, Value),
    ("jobserver-fds", 3, Value),
    ("jobserver-style", 4, Value),
    ("just-print", b'n', Nothing),
    ("keep-going", b'k', Nothing),
    ("load-average", b'l', Perhaps),
    ("makefile", b'f', Value),
    ("max-load", b'l', Perhaps),
    ("new-file", b'W', Value),
    ("no-builtin-rules", b'r', Nothing),
    ("no-builtin-variables", b'R', Nothing),
    ("no-keep-going", b'S', Nothing),
    ("no-print-directory", 5, Nothing),
    ("no-silent", 6, Nothing),
    ("old-file", b'o', Value),
    ("output-sync", b'O', Perhaps),
    ("print-data-base", b'p', Nothing),
    ("print-directory", b'w', Nothing),
    ("question", b'q', Nothing),
    ("quiet", b's', Nothing),
    ("recon", b'n', Nothing),
    ("shuffle", 7, Perhaps),
    ("silent", b's', Nothing),
    ("stop", b'S', Nothing),
    ("sync-mutex", 8, Value),
    ("touch", b't', Nothing),
    ("trace", 9, Nothing),
    ("version", b'v', Nothing),
    ("warn-undefined-variables", 10, Nothing),
    ("what-if", b'W', Value),
    // Letters without a long name.
    ("", b'b', Nothing),
    ("", b'm', Nothing),
    ("", b'd', Nothing),
    ("", b'?', Nothing),
];

pub const HELP: &str = "\
Usage: make [OPTION]... [TARGET | NAME=VALUE]...
Bring the TARGETs up to date by the rules of a makefile: GNUmakefile, makefile,
or Makefile. Without a TARGET, that is the first one of the makefile.

What to do:
  -B, --always-make            make every target, whether it is old or not
  -n, --just-print, --dry-run, --recon
                               print the recipes, and do not run them
  -q, --question               run nothing: the exit status is 1 if a target is old
  -t, --touch                  set the time of the targets instead of making them
  -k, --keep-going             after an error, go on with what does not need it
  -S, --no-keep-going, --stop  stop at the first error (undoes -k)
  -i, --ignore-errors          pass over every error of a recipe
  -o, --old-file=FILE, --assume-old=FILE
                               take FILE as very old, and do not make it
  -W, --what-if=FILE, --new-file=FILE, --assume-new=FILE
                               take FILE as changed just now
  -L, --check-symlink-times    a symbolic link counts with its own time too

What to read:
  -f, --file=FILE, --makefile=FILE
                               read FILE as the makefile (- is standard input)
  -C, --directory=DIRECTORY    go to DIRECTORY first
  -I, --include-dir=DIRECTORY  look there for included makefiles
  -E, --eval=TEXT              read TEXT as part of the makefile
  -e, --environment-overrides  the environment wins over the makefile
  -r, --no-builtin-rules       do without the built-in rules
  -R, --no-builtin-variables   do without the built-in variables, and rules

Several jobs:
  -j, --jobs[=N]               run N jobs at once, or as many as there are
  -l, --load-average[=N], --max-load[=N]
                               start no further job while the load is N or more
  -O, --output-sync[=TYPE]     keep the output of each job together: TYPE is none,
                               line, target (as without one), or recurse
      --jobserver-style=STYLE  share the jobs through a fifo or a pipe
      --shuffle[=HOW]          go through goals and prerequisites in another order:
                               random, reverse, none, or the number of a random one

What to say:
  -s, --silent, --quiet        do not print the recipes
      --no-silent              print them (undoes -s)
  -w, --print-directory        print the directory at the start and at the end
      --no-print-directory     do not, also where that is the custom
  -p, --print-data-base        print all rules and variables
  -d                           print why each file is made or not: --debug=a
      --debug[=WHAT]           print a part of that: a(ll), b(asic), v(erbose),
                               i(mplicit rules), j(obs), m(akefiles), p(rint),
                               w(hy), or n(one)
      --trace                  print why each recipe runs, and every recipe
      --warn-undefined-variables
                               say when a variable has no value
  -h, --help                   print this help
  -v, --version                print the version

  -b, -m                       these have no effect
";

/// Where options come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Command,
    /// `MAKEFLAGS` of the environment, which can hold all that a command line can.
    Environment,
    /// `MAKEFLAGS` in a makefile, or as a variable of the command line. What this run is about
    /// (directory, makefiles, goals, help, and the ages of files) is settled by then.
    Makefile,
}

/// What stands on a command line besides options.
#[derive(Default)]
pub struct Words {
    pub goals: Vec<Vec<u8>>,
    pub assignments: Vec<Vec<u8>>,
}

impl Make {
    /// Read options. Those of the environment have no program name in front of what is wrong.
    pub fn read_options(&mut self, args: &[Vec<u8>], source: Source, words: &mut Words) -> Res<()> {
        let mut args = args.iter();
        let mut only_words = false;
        let mut bad = false;
        while let Some(arg) = args.next() {
            if only_words || arg.first() != Some(&b'-') || arg.len() == 1 {
                match parse_plain(arg) {
                    _ if arg.is_empty() => {}
                    Some(_) => words.assignments.push(arg.clone()),
                    None if source == Source::Makefile => {}
                    None => words.goals.push(arg.clone()),
                }
                continue;
            }
            if arg == b"--" {
                only_words = true;
                continue;
            }
            if let Some(long) = arg.strip_prefix(b"--") {
                bad |= self.long_option(long, &mut args, source)?;
                continue;
            }
            let mut rest = &arg[1..];
            while let Some((&letter, tail)) = rest.split_first() {
                rest = tail;
                let Some(&(_, _, takes)) = TABLE.iter().find(|row| row.1 == letter && letter > 10) else {
                    self.option_trouble(source, &bu_messages::library("%s: invalid option -- '%c'", &[&seen([letter])]));
                    bad = true;
                    continue;
                };
                let value = match takes {
                    Nothing => None,
                    Value if !rest.is_empty() => Some(std::mem::take(&mut rest).to_vec()),
                    Value => match args.next() {
                        Some(value) => Some(value.clone()),
                        None => {
                            let text = bu_messages::library("%s: option requires an argument -- '%c'", &[&seen([letter])]);
                            self.option_trouble(source, &text);
                            bad = true;
                            break;
                        }
                    },
                    Perhaps if !rest.is_empty() => Some(std::mem::take(&mut rest).to_vec()),
                    Perhaps => number_after(letter, &mut args),
                };
                bad |= self.option(letter, value, source)?;
            }
        }
        if bad && source != Source::Makefile {
            self.out.error(bu_messages::help(HELP).as_bytes());
            return Err(Stop(2));
        }
        Ok(())
    }

    fn option_trouble(&self, source: Source, text: &[u8]) {
        match source {
            Source::Command => self.say(text),
            Source::Environment => self.out.error(&[b": ", text, b"\n"].concat()),
            Source::Makefile => {}
        }
    }

    fn long_option(&mut self, long: &[u8], args: &mut std::slice::Iter<Vec<u8>>, source: Source) -> Res<bool> {
        let equal = bu_bytes::find_byte(long, b'=');
        let name = &long[..equal.unwrap_or(long.len())];
        let value = equal.map(|at| long[at + 1..].to_vec());
        let mut rows = TABLE.iter().filter(|row| !row.0.is_empty() && row.0.as_bytes().starts_with(name));
        let exact = TABLE.iter().find(|row| !row.0.is_empty() && row.0.as_bytes() == name);
        let first = rows.next();
        let row = match (exact, first) {
            (Some(row), _) => row,
            (None, None) => {
                self.option_trouble(source, &bu_messages::library("%s: unrecognized option '%s%s'", &[&"--", &seen(long)]));
                return Ok(true);
            }
            (None, Some(row)) => {
                if rows.clone().any(|other| other.1 != row.1) {
                    let mut text = bu_messages::library("%s: option '%s%s' is ambiguous; possibilities:", &[&"--", &seen(long)]);
                    for row in std::iter::once(row).chain(rows) {
                        text = text + " '--" + row.0 + "'";
                    }
                    self.option_trouble(source, &text);
                    return Ok(true);
                }
                row
            }
        };
        let value = match row.2 {
            Nothing if value.is_some() => {
                self.option_trouble(source, &bu_messages::library("%s: option '%s%s' doesn't allow an argument", &[&"--", &row.0]));
                return Ok(true);
            }
            Value if value.is_none() => match args.next() {
                Some(value) => Some(value.clone()),
                None => {
                    self.option_trouble(source, &bu_messages::library("%s: option '%s%s' requires an argument", &[&"--", &row.0]));
                    return Ok(true);
                }
            },
            Perhaps if value.is_none() => number_after(row.1, args),
            _ => value,
        };
        self.option(row.1, value, source)
    }

    /// Take one option. The answer is whether its value is wrong.
    fn option(&mut self, letter: u8, value: Option<Vec<u8>>, source: Source) -> Res<bool> {
        let options = &mut self.options;
        match letter {
            b'C' | b'f' | b'h' | b'?' | b'o' | b'W' if source == Source::Makefile => {}
            b'v' if source == Source::Makefile => self.out.write(&self.version_text()),
            b'B' => options.always = true,
            b'C' => add_new(&mut options.directories, value),
            b'd' => {
                options.all_debug = true;
                options.debug = Debug::default();
                self.debug_level(b"a")?;
            }
            b'e' => options.environment_wins = true,
            b'E' => add_new(&mut options.evals, value),
            b'f' => options.makefiles.extend(value),
            b'h' | b'?' => options.help = true,
            b'i' => options.ignore_errors = true,
            b'I' => add_new(&mut options.includes, value),
            b'j' => {
                let count = match &value {
                    None => Some(0),
                    Some(value) => std::str::from_utf8(value).ok().and_then(|text| text.parse::<u32>().ok()).filter(|&count| count > 0),
                };
                let Some(count) = count else {
                    self.say(&tr!("the '-%c' option requires a positive integer argument", "j"));
                    return Ok(true);
                };
                options.jobs = Some(count);
            }
            b'k' => (options.keep_going, options.stop_first) = (true, false),
            b'S' => (options.keep_going, options.stop_first) = (false, true),
            b'l' => {
                options.load = value.map(|value| std::str::from_utf8(&value).ok().and_then(|text| text.parse().ok()).unwrap_or(0.0));
            }
            b'L' => options.links = true,
            b'n' => options.just_print = true,
            b'o' => options.old.extend(value),
            b'O' => {
                options.sync = Some(match value.as_deref() {
                    None | Some(b"target") => Sync::Target,
                    Some(b"none") => Sync::None,
                    Some(b"line") => Sync::Line,
                    Some(b"recurse") => Sync::Recurse,
                    Some(other) => return Err(self.fail(tr!("unknown output-sync type '%s'", seen(other)))),
                });
            }
            b'p' => options.database = true,
            b'q' => options.question = true,
            b'r' => options.no_builtin_rules = true,
            b'R' => (options.no_builtin_rules, options.no_builtin_variables) = (true, true),
            b's' => (options.silent, options.no_silent) = (true, false),
            b't' => options.touch = true,
            b'v' => options.version = true,
            b'w' => (options.print_directory, options.no_print_directory) = (true, false),
            b'W' => options.new.extend(value),
            1 => {
                let value = value.unwrap_or_else(|| b"basic".to_vec());
                for name in value.split(|&byte| byte == b',' || is_space(byte)) {
                    self.debug_level(name)?;
                }
                add_new(&mut self.options.debug_names, Some(value));
            }
            2 => options.jobserver = value,
            3 => options.jobserver = Some(b"-2,-2".to_vec()),
            4 => {
                let style = value.unwrap_or_default();
                if style != b"fifo" && style != b"pipe" {
                    return Err(self.fail(tr!("unknown jobserver auth style '%s'", seen(&style))));
                }
                options.jobserver_style = Some(style);
            }
            5 => (options.no_print_directory, options.print_directory) = (true, false),
            6 => (options.no_silent, options.silent) = (true, false),
            7 => {
                options.shuffle = match value.as_deref() {
                    None | Some(b"random") => Some(Shuffle::Seed(crate::tree::now() as u32 % 1_000_000)),
                    Some(b"reverse") => Some(Shuffle::Reverse),
                    Some(b"none") => None,
                    Some(other) => match std::str::from_utf8(other).ok().and_then(|text| text.parse().ok()) {
                        Some(seed) => Some(Shuffle::Seed(seed)),
                        None => return Err(self.fail(tr!("invalid shuffle mode: %s: '%s'", tr!("Invalid value"), seen(other)))),
                    },
                };
            }
            8 => options.sync_mutex = value,
            9 => options.trace = true,
            10 => options.warn_undefined = true,
            _ => {}
        }
        Ok(false)
    }

    fn debug_level(&mut self, name: &[u8]) -> Res<()> {
        let debug = &mut self.options.debug;
        match name.first() {
            Some(b'a') => {
                *debug = Debug { basic: true, verbose: true, implicit: true, jobs: true, makefiles: true, print: true, why: true };
            }
            Some(b'b') => debug.basic = true,
            Some(b'i') => (debug.basic, debug.implicit) = (true, true),
            Some(b'j') => debug.jobs = true,
            Some(b'm') => (debug.basic, debug.makefiles) = (true, true),
            Some(b'n') => *debug = Debug::default(),
            Some(b'p') => debug.print = true,
            Some(b'v') => (debug.basic, debug.verbose) = (true, true),
            Some(b'w') => debug.why = true,
            _ => return Err(self.fail(tr!("unknown debug level specification '%s'", seen(name)))),
        }
        Ok(())
    }

    /// The options as `MAKEFLAGS` has them, for `MFLAGS` without the assignments.
    pub fn flags_text(&self, evals: bool) -> Vec<u8> {
        let options = &self.options;
        let mut out: Vec<u8> = Vec::new();
        for (letter, set) in [
            (b'B', options.always),
            (b'd', options.all_debug),
            (b'e', options.environment_wins),
            (b'i', options.ignore_errors),
            (b'k', options.keep_going),
            (b'L', options.links),
            (b'n', options.just_print),
            (b'p', options.database),
            (b'q', options.question),
            (b'r', options.no_builtin_rules),
            (b'R', options.no_builtin_variables),
            (b's', options.silent),
            (b'S', options.stop_first),
            (b't', options.touch),
            (b'w', options.print_directory && !self.directory_by_custom),
        ] {
            if set {
                out.push(letter);
            }
        }
        let mut long = |name: &str, value: &[u8]| {
            out.push(b' ');
            out.extend_from_slice(name.as_bytes());
            quote(value, &mut out);
        };
        for name in &options.debug_names {
            long("--debug=", name);
        }
        for text in options.evals.iter().filter(|_| evals) {
            long("--eval=", &doubled(text));
        }
        for directory in &options.includes {
            long("-I", directory);
        }
        match options.jobs {
            Some(0) => long("-j", b""),
            Some(count) if count != 1 || self.said_one => long("-j", count.to_string().as_bytes()),
            _ => {}
        }
        if let Some(load) = options.load {
            long("-l", load.to_string().as_bytes());
        }
        if let Some(sync) = options.sync {
            long(
                "-O",
                match sync {
                    Sync::None => b"none",
                    Sync::Line => b"line",
                    Sync::Target => b"target",
                    Sync::Recurse => b"recurse",
                },
            );
        }
        if let Some(server) = &options.jobserver {
            long("--jobserver-auth=", server);
        }
        for (name, set) in [
            ("--trace", options.trace),
            ("--no-print-directory", options.no_print_directory),
            ("--warn-undefined-variables", options.warn_undefined),
        ] {
            if set {
                long(name, b"");
            }
        }
        if let Some(mutex) = &options.sync_mutex {
            long("--sync-mutex=", mutex);
        }
        if options.no_silent {
            long("--no-silent", b"");
        }
        if let Some(shuffle) = options.shuffle {
            long("--shuffle=", &shuffle_text(shuffle));
        }
        out
    }

    /// Give `MAKEFLAGS` and `MFLAGS` the values that the options now have.
    pub fn show_makeflags(&mut self) {
        let flags = self.flags_text(true);
        let mut short = self.flags_text(false);
        match short.first() {
            Some(b' ') => drop(short.remove(0)),
            Some(_) => short.insert(0, b'-'),
            None => {}
        }
        let mut all = doubled(&flags);
        if self.posix && self.done_reading {
            // For POSIX, the variables of the command line go on whatever the makefile says.
            if !self.overrides.is_empty() {
                all.extend_from_slice(b" -- $(-*-command-variables-*-)");
            }
        } else if self.vars.get(&b"MAKEOVERRIDES"[..]).is_some_and(|var| !var.value.is_empty()) {
            all.extend_from_slice(b" -- $(MAKEOVERRIDES)");
        }
        for (name, value, recursive) in [(&b"MAKEFLAGS"[..], all, true), (b"MFLAGS", short, true)] {
            // One that the command line gave as a variable stays as it is.
            if self.vars.get(name).is_some_and(|var| var.origin == Origin::Command) {
                continue;
            }
            let origin = match (self.options.environment_wins, name) {
                (true, _) => Origin::EnvironmentOverride,
                (false, b"MFLAGS") => Origin::Environment,
                _ => Origin::File,
            };
            let mut var = crate::vars::Var::new(value, recursive, origin);
            var.export = crate::vars::Export::Yes;
            self.vars.insert(name.into(), var);
        }
        self.environment = None;
    }

    /// The makefile changed `MAKEFLAGS`: take the options in it.
    pub fn take_makeflags(&mut self) -> Res<()> {
        self.take_flags(b"MAKEFLAGS")
    }

    /// Take the options and the assignments that a variable holds.
    pub fn take_flags(&mut self, name: &[u8]) -> Res<()> {
        let text = self.expand_name(name)?;
        let mut words = Words::default();
        let starting = std::mem::replace(&mut self.starting, true);
        let done = self.read_options(&split_flags(&text), Source::Makefile, &mut words);
        self.starting = starting;
        done?;
        for assignment in &words.assignments {
            let known = self.overrides.iter().any(|(name, _)| assignment.starts_with(name));
            if let (false, Some((name, op, value))) = (known, parse_plain(assignment)) {
                self.assign(name, op, value, Origin::File)?;
            }
        }
        self.plan_directory();
        self.show_makeflags();
        Ok(())
    }

    /// Take the assignments of the command line, and list them for the makes below.
    pub fn take_assignments(&mut self, assignments: &[Vec<u8>]) -> Res<()> {
        for assignment in assignments {
            let Some((name, op, value)) = parse_plain(assignment) else { continue };
            let name = self.expand(name)?;
            let name: Str = crate::text::trim(&name).into();
            if name.is_empty() {
                return Err(self.fail(tr!("empty variable name")));
            }
            self.assign(&name, op, value, Origin::Command)?;
            let Some(var) = self.vars.get(&name) else { continue };
            let sign: &[u8] = if var.recursive || op == Op::Append { b"=" } else { b":=" };
            let mut text = [&name[..], sign].concat();
            quote(&doubled(&var.value), &mut text);
            match self.overrides.iter_mut().find(|(other, _)| *other == name) {
                Some(old) => old.1 = text,
                None => self.overrides.push((name, text)),
            }
        }
        let list: Vec<&[u8]> = self.overrides.iter().rev().map(|(_, text)| &text[..]).collect();
        let list = list.join(&b' ');
        if !list.is_empty() {
            self.set_default("-*-command-variables-*-", &list, false, Origin::Automatic);
            self.set_default("MAKEOVERRIDES", b"${-*-command-variables-*-}", true, Origin::Default);
        }
        Ok(())
    }
}

/// The way of `--shuffle` for a message.
pub fn shuffle_text(shuffle: Shuffle) -> Vec<u8> {
    match shuffle {
        Shuffle::Reverse => b"reverse".to_vec(),
        Shuffle::Seed(seed) => seed.to_string().into_bytes(),
    }
}

/// Quote what would end a word of `MAKEFLAGS`.
/// The word after -j or -l, which counts for the option only if it is a number.
fn number_after(letter: u8, args: &mut std::slice::Iter<Vec<u8>>) -> Option<Vec<u8>> {
    let number = |word: &&Vec<u8>| word.first().is_some_and(|&byte| byte.is_ascii_digit() || (letter == b'l' && byte == b'.'));
    if matches!(letter, b'j' | b'l') && args.clone().next().filter(number).is_some() { args.next().cloned() } else { None }
}

fn quote(text: &[u8], out: &mut Vec<u8>) {
    for &byte in text {
        if is_space(byte) || byte == b'\\' {
            out.push(b'\\');
        }
        out.push(byte);
    }
}

/// Some options count once for each value.
fn add_new(list: &mut Vec<Vec<u8>>, value: Option<Vec<u8>>) {
    if let Some(value) = value.filter(|value| !list.contains(value)) {
        list.push(value);
    }
}

/// The words of `MAKEFLAGS`: the first one is a group of letters, with or without its hyphen.
pub fn split_flags(text: &[u8]) -> Vec<Vec<u8>> {
    let mut words: Vec<Vec<u8>> = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => word.get_or_insert_default().push(bytes.next().unwrap_or(byte)),
            b'$' => {
                bytes.next_if_eq(&b'$');
                word.get_or_insert_default().push(b'$');
            }
            byte if is_space(byte) => words.extend(word.take()),
            byte => word.get_or_insert_default().push(byte),
        }
    }
    words.extend(word);
    if let Some(first) = words.first_mut() {
        if first.first() != Some(&b'-') && !first.contains(&b'=') {
            first.insert(0, b'-');
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makeflags_begin_with_letters() {
        let read = |text: &[u8]| split_flags(text).iter().map(|word| String::from_utf8_lossy(word).into_owned()).collect::<Vec<_>>();
        assert_eq!(read(b"ks --trace"), ["-ks", "--trace"]);
        assert_eq!(read(b" -j4 -- x=a\\ b$$c"), ["-j4", "--", "x=a b$c"]);
        assert_eq!(read(b"x=1"), ["x=1"]);
    }
}
