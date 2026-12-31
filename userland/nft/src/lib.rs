//! Set, show, and change the rules of the firewall.
#![forbid(unsafe_code)]
mod ast;
mod change;
#[cfg(test)]
mod damage;
mod debug;
mod describe;
mod elems;
mod event;
mod import;
mod join;
mod json;
mod kernel;
mod kx;
mod layers;
mod lex;
#[doc(hidden)]
pub mod link;
mod list;
mod make;
mod names;
mod parse;
mod print;
mod proof;
mod proto;
mod raise;
mod report;
mod stmt;
#[cfg(test)]
mod trips;
mod types;
mod typing;
mod wire;

use ast::*;
use bu_diag::file_error;
use bu_opt::{Arg, Spec};
use change::Changer;
use event::Teller;
use kernel::{State, Want};
use parse::{Parser, Source};
use bu_sys::netcfg::{Listener, Netlink};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;
use types::Shown;

const HELP: &str = "Usage: nft [OPTION]... COMMAND
       nft [OPTION]... -f FILE
       nft [OPTION]... -i
Set, show, and change the rules of the firewall.

What to do:
  -f, --file FILE          do the commands in FILE, or in standard input for -
  -D, --define NAME=VALUE  give a variable a value, with -f
  -i, --interactive        read commands from the terminal
  -I, --includepath DIR    look for included files in DIR too
  -c, --check              check the commands, and change nothing
  -o, --optimize           join rules that ask for the same things

What to print:
  -a, --handle             the handle of each thing
  -s, --stateless          no counts and nothing else that changes by itself
  -t, --terse              no elements of sets
  -S, --service            the names of services
  -N, --reversedns         the names of hosts
  -u, --guid               the names of users and groups
  -n, --numeric            numbers in place of every name
  -y, --numeric-priority   the priorities of chains as numbers
  -p, --numeric-protocol   protocols as numbers
  -T, --numeric-time       times as numbers
  -j, --json               read and print JSON
  -e, --echo               print what was added
  -d, --debug LEVEL        print what goes to the kernel, for the level netlink

  -h, --help               print this help
  -v, --version            print the version
  -V                       print the version, and what this program can do

Commands begin with add, create, insert, replace, delete, destroy, list, flush,
reset, rename, get, describe, or monitor. See nft(8).
";

const OPTIONS: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
    Spec::short_only("V", 'V'),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("define", Some('D'), Arg::Required),
    Spec::new("interactive", Some('i'), Arg::Flag),
    Spec::new("includepath", Some('I'), Arg::Required),
    Spec::new("check", Some('c'), Arg::Flag),
    Spec::new("optimize", Some('o'), Arg::Flag),
    Spec::new("handle", Some('a'), Arg::Flag),
    Spec::new("stateless", Some('s'), Arg::Flag),
    Spec::new("terse", Some('t'), Arg::Flag),
    Spec::new("service", Some('S'), Arg::Flag),
    Spec::new("reversedns", Some('N'), Arg::Flag),
    Spec::new("guid", Some('u'), Arg::Flag),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("numeric-priority", Some('y'), Arg::Flag),
    Spec::new("numeric-protocol", Some('p'), Arg::Flag),
    Spec::new("numeric-time", Some('T'), Arg::Flag),
    Spec::new("json", Some('j'), Arg::Flag),
    Spec::new("echo", Some('e'), Arg::Flag),
    Spec::new("debug", Some('d'), Arg::Required),
];

const ENOENT: i32 = 2;
/// Where `include` looks for a file without a folder.
const FOLDER: &str = "/etc";
/// How many mistakes are told before the rest is left unread.
const MOST: usize = 10;

#[derive(Default)]
struct Run {
    how: Shown,
    is_check: bool,
    echo: bool,
    json: bool,
    /// Rules that ask the same become one.
    joins: bool,
    shows_steps: bool,
    folders: Vec<String>,
    defines: Vec<String>,
}

fn say(text: &str) {
    let _ = bu_sys::messages().write_all(text.as_bytes());
}
fn out(text: &str) -> std::io::Result<()> {
    bu_diag::stdout(|o| o.write_all(text.as_bytes()))
}

pub fn main(args: std::env::ArgsOs) -> ExitCode {
    let args: Vec<OsString> = args.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_leading(OPTIONS, &args);
    let diag = bu_diag::Diagnostics("nft");
    if let Err(what) = result {
        say(&format!("nft: {}\n", what.to_string_lossy()));
        return ExitCode::FAILURE;
    }
    let mut run = Run::default();
    let mut file = None;
    let mut is_interactive = false;
    for option in &parsed.options {
        let value = option.value.map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
        let how = &mut run.how;
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "V" => {
                let line = bu_diag::version_line("nft", env!("CARGO_PKG_VERSION"));
                let more = "  cli:\t\tbu-lines\n  json:\t\tyes\n  minigmp:\tno\n  libxtables:\tno\n";
                return diag.finish(out(&format!("{line}\n{more}")), 0);
            }
            "file" => file = Some(value),
            "define" => {
                if !value.contains('=') {
                    say(&format!("Error: Failed to define variable '{value}'\n"));
                    return ExitCode::FAILURE;
                }
                run.defines.push(value);
            }
            "interactive" => is_interactive = true,
            "includepath" => run.folders.push(value),
            "check" => run.is_check = true,
            "optimize" => run.joins = true,
            "handle" => how.handles = true,
            "stateless" => how.stateless = true,
            "terse" => how.terse = true,
            "service" => how.services = true,
            "reversedns" => how.reverse = true,
            "guid" => how.users = true,
            "numeric" => {
                how.numeric = true;
                how.numeric_priority = true;
                how.numeric_protocol = true;
                how.numeric_time = true;
            }
            "numeric-priority" => how.numeric_priority = true,
            "numeric-protocol" => how.numeric_protocol = true,
            "numeric-time" => how.numeric_time = true,
            "json" => run.json = true,
            "echo" => run.echo = true,
            _ => {
                for level in value.split(',') {
                    match level {
                        "netlink" => run.shows_steps = true,
                        "scanner" | "parser" | "eval" | "mnl" | "proto-ctx" | "segtree" | "all" => {
                            say(&format!("Error: debug parameter `{level}' is not supported, only `netlink' is\n"));
                            return ExitCode::FAILURE;
                        }
                        _ => {
                            say(&format!("Error: invalid debug parameter `{level}'\n"));
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
        }
    }
    run.folders.push(FOLDER.into());
    if !run.defines.is_empty() && file.is_none() {
        say("Error: -D/--define can only be used with -f/--filename\n");
        return ExitCode::FAILURE;
    }
    let source = if !parsed.operands.is_empty() {
        let words: Vec<_> = parsed.operands.iter().map(|w| w.to_string_lossy()).collect();
        if let Some(trouble) = late_option(&words) {
            say(&trouble);
            return ExitCode::FAILURE;
        }
        let mut text = parsed.operands.iter().map(|w| w.as_bytes()).collect::<Vec<_>>().join(&b' ');
        text.push(b'\n');
        Source { name: "<cmdline>".into(), text, from: None, is_command: true }
    } else if let Some(name) = file {
        match read(&name) {
            Ok(source) => source,
            Err(what) => {
                say(&format!("internal:0:0-0: Error: {what}\n\n\n"));
                return ExitCode::FAILURE;
            }
        }
    } else if is_interactive {
        let done = typing::run(|text| {
            // A mistake is told, and the next command is read.
            run.commands(Source { name: "<cli>".into(), text, from: None, is_command: true });
        });
        return diag.finish(done, 0);
    } else {
        say("nft: no command specified\n");
        return ExitCode::FAILURE;
    };
    run.commands(source)
}

/// An option after the command has no effect, so it is a mistake.
fn late_option(words: &[std::borrow::Cow<'_, str>]) -> Option<String> {
    // Within braces a number may be less than zero.
    let at = words.iter().take_while(|w| !w.starts_with('{')).position(|w| w.starts_with('-'))?;
    let line = format!("nft {} ", words.join(" "));
    let before = 4 + words[..at].iter().map(|w| w.chars().count() + 1).sum::<usize>();
    let marks = format!("   ^{}~~", " ".repeat(before - 4));
    Some(format!("Error: syntax error, options must be specified before commands\n{line}\n{marks}\n"))
}

fn read(name: &str) -> std::result::Result<Source, String> {
    let shown = if name == "-" { "/dev/stdin" } else { name };
    let fail = |e: std::io::Error| format!("Could not open file \"{shown}\": {}", file_error(&e));
    let mut text = Vec::new();
    if name == "-" {
        std::io::stdin().read_to_end(&mut text).map_err(fail)?;
    } else {
        let mut file = std::fs::File::open(name).map_err(fail)?;
        if file.metadata().is_ok_and(|m| m.is_dir()) {
            return Err(format!("Not a regular file: \"{shown}\""));
        }
        file.read_to_end(&mut text).map_err(fail)?;
    }
    Ok(Source { name: shown.into(), text, from: None, is_command: false })
}

/// Say that the rules could not be read.
fn no_rules(e: &std::io::Error) {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        say("Operation not permitted (you must be root)\n");
    }
    say(&format!("netlink: Error: cache initialization failed: {}\n", file_error(e)));
}
/// What a run has to know of the ruleset before its commands can be worked out.
fn wanted(commands: &[Command]) -> Option<Want> {
    let mut want = Want::default();
    let mut needs = false;
    let mut only: Option<u8> = None;
    for command in commands {
        let family = match &command.task {
            Task::Describe(_) | Task::DescribeType(_) => continue,
            Task::All(Verb::Flush, What::Ruleset, _) => continue,
            Task::Table(Verb::Add | Verb::Create, _, t)
                if t.chains.is_empty() && t.sets.is_empty() && t.objects.is_empty() && t.flowtables.is_empty() =>
            {
                continue;
            }
            Task::All(Verb::List | Verb::Reset, _, path) => path.family.unwrap_or(0),
            Task::One(Verb::List | Verb::Reset, _, path) => path.family(),
            _ => 0,
        };
        needs = true;
        only = Some(if only.is_none_or(|o| o == family) { family } else { 0 });
        match &command.task {
            Task::All(Verb::List | Verb::Reset, what, _) | Task::One(Verb::List | Verb::Reset, what, _) => {
                want.rules |= matches!(what, What::Ruleset | What::Table | What::Chain | What::Rule);
                want.elements |= !matches!(what, What::Object(_) | What::Flowtable | What::Hooks);
            }
            Task::Elements(Verb::Get | Verb::Reset, ..) => want.elements = true,
            Task::Rule(_, path, _) => want.rules |= path.index.is_some(),
            Task::Monitor { .. } => (want.rules, want.elements) = (true, true),
            _ => {}
        }
    }
    want.family = only.unwrap_or(0);
    needs.then_some(want)
}

/// Whether a command sets counters back.
fn is_reset(task: &Task) -> bool {
    matches!(task, Task::All(Verb::Reset, ..) | Task::One(Verb::Reset, ..) | Task::Elements(Verb::Reset, ..))
}
/// The first command that may not stand beside a reset. What was counted is gone once it was set
/// back, so everything that can go wrong must be known before, and only a listing changes nothing.
fn beside_reset(commands: &[Command]) -> Option<Trouble> {
    let is_list = |task: &Task| matches!(task, Task::All(Verb::List, ..) | Task::One(Verb::List, ..));
    let other = commands.iter().find(|c| !is_reset(&c.task) && !is_list(&c.task))?;
    let has_reset = commands.iter().any(|c| is_reset(&c.task));
    has_reset.then(|| Trouble::new(other.at, "Beside a reset only other resets and lists are possible: nothing was reset"))
}

impl Run {
    fn commands(&self, source: Source) -> ExitCode {
        let mut parser = Parser::new(self.folders.clone());
        for define in &self.defines {
            if let Err(what) = parser.define(define) {
                say(&format!("Error: {what}\n"));
                return ExitCode::FAILURE;
            }
        }
        let mut state = State::new();
        // With -j a text that is no JSON is read as rules, as it is without.
        match if self.json { import::commands(&source.text) } else { None } {
            Some(Ok(commands)) => return self.go(&mut state, &[], &commands, 0),
            Some(Err(troubles)) => {
                self.fail(&[], &troubles);
                return ExitCode::FAILURE;
            }
            None => {}
        }
        parser.add(source);
        parser.run();
        // What could be read is checked too, so that all mistakes are told at once.
        parser.troubles.truncate(MOST);
        // What is missing is told after what could not be read.
        let late = std::mem::take(&mut parser.late);
        parser.troubles.extend(late.into_iter().take(MOST - parser.troubles.len()));
        self.fail(&parser.sources, &parser.troubles);
        if parser.troubles.len() == MOST {
            return ExitCode::FAILURE;
        }
        if self.joins && parser.troubles.is_empty() {
            // The rules go to the output, and what they were made of is told beside it.
            for joined in join::join(&state, &parser.sources, &mut parser.commands) {
                say(&format!("Merging:\n{}into:\n\t", joined.from));
                if let Err(e) = out(&joined.rule) {
                    return bu_diag::Diagnostics("nft").finish(Err(e), 1);
                }
                say("\n");
            }
        }
        self.go(&mut state, &parser.sources, &parser.commands, parser.troubles.len())
    }
    fn fail(&self, sources: &[Source], troubles: &[Trouble]) -> bool {
        for trouble in troubles {
            // What came as JSON has no lines to show.
            say(&match sources {
                [] => format!("internal:0:0-0: Error: {}\n\n", trouble.what),
                _ => report::trouble(sources, trouble),
            });
        }
        !troubles.is_empty()
    }

    fn go(&self, state: &mut State, sources: &[Source], commands: &[Command], told: usize) -> ExitCode {
        if let Some(trouble) = beside_reset(commands) {
            self.fail(sources, &[trouble]);
            return ExitCode::FAILURE;
        }
        let want = wanted(commands);
        if let Some(want) = &want {
            // Another system has no rules, so a file is only read there.
            let is_elsewhere = self.is_check && !kernel::HAS_RULES && !link::is_replay();
            if let Err(e) = if is_elsewhere { Ok(()) } else { state.read(want) } {
                no_rules(&e);
                return ExitCode::FAILURE;
            }
        }
        if self.shows_steps && want.as_ref().is_some_and(|w| w.elements || w.rules) {
            let _ = out(&debug::held(&state.tables));
        }
        let is_alone = commands.len() == 1;
        let mut changer = Changer::new(state, self.echo, want.is_some_and(|w| w.elements));
        changer.look(commands);
        for command in commands {
            changer.command(command);
            if let Err(trouble) = list::check(changer.state, &command.task, command.at, is_alone) {
                changer.troubles.push(trouble);
            }
        }
        changer.settle_all();
        let mut troubles = Vec::new();
        if changer.troubles.is_empty() && told == 0 {
            changer.troubles = std::mem::take(&mut changer.late);
        }
        for mut trouble in std::mem::take(&mut changer.troubles) {
            let then = trouble.then.take();
            troubles.push(trouble);
            troubles.extend(then.map(|t| *t));
        }
        troubles.truncate(MOST - told);
        let batch = changer.batch;
        if self.fail(sources, &troubles) || told != 0 {
            return ExitCode::FAILURE;
        }
        // Everything is looked at first with nothing changed. A reset follows only where all of it
        // could be shown.
        state.only_look(true);
        let (mut text, mut troubles) = self.show_all(state, commands);
        state.only_look(self.is_check);
        let resets = troubles.is_empty() && !self.is_check && commands.iter().any(|c| is_reset(&c.task));
        if resets {
            state.lost.set(0);
            (text, troubles) = self.show_all(state, commands);
        }
        // What was reset before a trouble is told, because nothing else has it any more.
        if troubles.is_empty() || resets {
            if let Err(e) = out(&text) {
                return bu_diag::Diagnostics("nft").finish(Err(e), 1);
            }
        }
        if self.fail(sources, &troubles) {
            return ExitCode::FAILURE;
        }
        let mut status = self.lost(state);
        for command in commands.iter().filter(|c| matches!(c.task, Task::Monitor { .. })) {
            if let Err(trouble) = self.show(state, command) {
                self.fail(sources, &[trouble]);
                return ExitCode::FAILURE;
            }
        }
        if batch.is_empty() {
            return status;
        }
        if self.shows_steps {
            let _ = out(&debug::text(batch.bytes()));
        }
        // Without a kernel that has rules, a file is only read.
        if self.is_check && !kernel::HAS_RULES && !link::is_replay() {
            return status;
        }
        let mut told = Vec::new();
        match batch.send(state, &mut |m| told.push((m.kind, m.flags, m.body.to_vec()))) {
            Ok(troubles) => {
                let mut teller = Teller::new(state, self.how, true, self.json);
                for (kind, flags, body) in &told {
                    teller.take(&wire::Message { kind: *kind, flags: *flags, sequence: 0, body });
                }
                teller.flush();
                let text = teller.echoed();
                if let Err(e) = out(&text) {
                    return bu_diag::Diagnostics("nft").finish(Err(e), 1);
                }
                if self.fail(sources, &troubles) || self.lost(teller.state) == ExitCode::FAILURE {
                    status = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                say(&format!("netlink: Error: Could not process rule: {}\n", file_error(&e)));
                status = ExitCode::FAILURE;
            }
        }
        status
    }

    /// Say how many rules of the listing no text can say again.
    fn lost(&self, state: &State) -> ExitCode {
        match state.lost.take() {
            0 => return ExitCode::SUCCESS,
            1 => say("nft: 1 rule cannot be written back, and is marked in the listing\n"),
            n => say(&format!("nft: {n} rules cannot be written back, and are marked in the listing\n")),
        }
        ExitCode::FAILURE
    }

    /// The text of all commands, and what went wrong with them.
    fn show_all(&self, state: &mut State, commands: &[Command]) -> (String, Vec<Trouble>) {
        let mut text = String::new();
        let mut troubles = Vec::new();
        for command in commands.iter().filter(|c| !matches!(c.task, Task::Monitor { .. })) {
            match self.show(state, command) {
                Ok(more) => text += &more,
                Err(trouble) => troubles.push(trouble),
            }
        }
        (text, troubles)
    }

    fn listing(&self, state: &State, verb: Verb, what: What, path: &Path) -> String {
        let shape = if self.json { list::json } else { list::show };
        shape(state, self.how, verb, what, path)
    }

    /// Print what the kernel tells, until something ends the program.
    fn watch(&self, state: &mut State, event: Option<String>, what: Option<String>, json: bool) -> std::io::Result<()> {
        // What changes is always followed, because a packet is told with the rule that it met.
        let groups: &[u32] = if matches!(what.as_deref(), None | Some("trace")) && event.is_none() {
            &[event::PACKETS, event::CHANGES]
        } else {
            &[event::CHANGES]
        };
        let mut kernel = Listener::join(Netlink::Netfilter, groups)?;
        kernel.reserve(1 << 24);
        let want = Want { family: 0, rules: true, elements: true };
        state.read(&want)?;
        let mut teller = Teller::new(state, self.how, false, json);
        teller.event = event;
        teller.what = what;
        loop {
            match kernel.next() {
                Ok(datagram) => wire::Messages(&datagram).for_each(|m| teller.take(&m)),
                Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory => {
                    say("nft: some events came too fast, and are lost\n");
                    teller.state.read(&want)?;
                }
                Err(e) => return Err(e),
            }
            out(&teller.take_text())?;
        }
    }

    /// The text that a command prints.
    fn show(&self, state: &mut State, command: &Command) -> ast::Result<String> {
        if !is_reset(&command.task) {
            return self.shown(state, command);
        }
        // The other commands show what was there when the run began.
        let before = state.tables.clone();
        let text = self.shown(state, command);
        state.tables = before;
        text
    }
    fn shown(&self, state: &mut State, command: &Command) -> ast::Result<String> {
        let io = |e: std::io::Error| Trouble::new(command.at, format!("Could not process rule: {}", file_error(&e)));
        match &command.task {
            Task::All(Verb::List, What::Hooks, path) => list::hooks(state, path).map_err(io),
            Task::All(Verb::Reset, What::Rule, path) => {
                state.reset_rules(path.family.unwrap_or(0), &path.table.text, &path.name.text, None).map_err(io)?;
                Ok(self.listing(state, Verb::Reset, What::Rule, path))
            }
            Task::One(Verb::Reset, What::Rule, path) => {
                let handle = path.handle.map(|h| h.0);
                match state.reset_rules(path.family(), &path.table.text, &path.name.text, handle) {
                    // A rule that is not there has nothing to reset.
                    Err(e) if e.raw_os_error() == Some(ENOENT) => state.clear_rules(),
                    done => done.map_err(io)?,
                }
                Ok(self.listing(state, Verb::Reset, What::Rule, path))
            }
            Task::All(Verb::Reset, what, path) | Task::One(Verb::Reset, what, path) => {
                let family = path.family.unwrap_or(if path.table.text.is_empty() { 0 } else { 2 });
                match what {
                    What::Object(kind) => {
                        match state.reset_objects(family, &path.table.text, &path.name.text, *kind) {
                            Err(e) if e.raw_os_error() == Some(ENOENT) => {}
                            done => done.map_err(io)?,
                        }
                    }
                    _ => {
                        let at = state.tables.iter().position(|t| t.family == path.family() && t.name == path.table.text);
                        let n = at.and_then(|at| state.tables[at].sets.iter().position(|s| s.name == path.name.text));
                        if let (Some(at), Some(n)) = (at, n) {
                            state.read_elements(at, n, kernel::RESET_ELEMENTS).map_err(io)?;
                        }
                    }
                }
                Ok(self.listing(state, Verb::Reset, *what, path))
            }
            Task::All(Verb::List, what, path) | Task::One(Verb::List, what, path) => {
                Ok(self.listing(state, Verb::List, *what, path))
            }
            Task::Elements(verb @ (Verb::Get | Verb::Reset), path, elems) => {
                list::elements(state, self.how, *verb, path, elems, command.at)
            }
            Task::Monitor { event, what, json } => {
                self.watch(state, event.clone(), what.clone(), self.json || *json).map_err(io)?;
                Ok(String::new())
            }
            Task::Describe(e) => Ok(describe::of_expression(e, &state.names)),
            Task::DescribeType(word) => Ok(describe::of_type(word, &state.names)),
            _ => Ok(String::new()),
        }
    }
}
