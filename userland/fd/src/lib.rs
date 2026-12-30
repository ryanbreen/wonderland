//! fd(1): find the files of a tree by their names, without what its ignore files name.
#![forbid(unsafe_code)]
mod command;
mod filter;
mod help;
mod moment;
mod options;
mod show;

use bu_diag::Diagnostics;
use bu_ignore::{
    glob::{self, Glob},
    rules::{Rules, Which},
    walk::{Found, Kind, Next, Trouble, Visit, Walk},
};
use bu_pattern::{Around, Assert, Flags, Matcher, Parsed, Parts};
use command::Template;
use filter::Filter;
use options::{Options, Special, Syntax, When};
use show::Palette;
use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc::{channel, Sender},
        Mutex,
    },
    time::{Duration, Instant},
};

fn reason(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(number) => format!("{} (os error {number})", bu_diag::file_error(error)),
        None => error.to_string(),
    }
}

/// The order of two paths, by the names that they are made of.
pub(crate) fn order(a: &[u8], b: &[u8]) -> Ordering {
    let differ = a.iter().zip(b).find(|(a, b)| a != b);
    // A slash ends a name, and so goes before all that can be in one.
    let rank = |b: u8| if b == b'/' { 0 } else { u16::from(b) + 1 };
    differ.map_or_else(|| a.len().cmp(&b.len()), |(&a, &b)| rank(a).cmp(&rank(b)))
}

/// One of the patterns that all have to match.
enum Pattern {
    Any,
    Globs(Vec<Glob>),
    Search(Box<Matcher>),
}

impl Pattern {
    fn matches(&self, text: &[u8]) -> bool {
        match self {
            Self::Any => true,
            Self::Globs(globs) => globs.iter().any(|glob| glob.matches(text)),
            Self::Search(matcher) => matcher.union().is_match_bytes(text).unwrap_or(false),
        }
    }
}

/// Whether a capital letter is in a pattern, or at the end of a range of one.
fn has_capital(parts: &Parts) -> bool {
    match parts {
        Parts::Char(c) => c.is_uppercase(),
        Parts::Set(runs) => runs.iter().any(|run| run.0.is_uppercase() || run.1.is_uppercase()),
        Parts::Group(_, parts) | Parts::Repeat { tree: parts, .. } => has_capital(parts),
        Parts::Concat(all) | Parts::Alternate(all) => all.iter().any(has_capital),
        Parts::Empty | Parts::Assert(_) => false,
    }
}

/// The parts of TREE that stand one behind the other.
fn row<'a>(tree: &'a Parts, all: &mut Vec<&'a Parts>) {
    match tree {
        Parts::Empty => {}
        Parts::Concat(parts) => parts.iter().for_each(|part| row(part, all)),
        Parts::Repeat { tree, min: 1, max: Some(1), .. } => row(tree, all),
        _ => all.push(tree),
    }
}

/// Whether a pattern begins at the start of a name, and with a dot.
fn wants_hidden(parts: &Parts) -> bool {
    let mut all = Vec::new();
    row(parts, &mut all);
    let is_dot = |part: &Parts| match part {
        Parts::Char(c) => *c == '.',
        Parts::Set(runs) => runs[..] == [('.', '.')],
        _ => false,
    };
    matches!(all[..], [Parts::Assert(Assert::TextStart), dot, ..] if is_dot(dot))
}

/// How the patterns are to be read.
struct Plan<'a> {
    texts: Vec<&'a str>,
    syntax: Syntax,
    icase: bool,
}

impl<'a> Plan<'a> {
    fn new(texts: Vec<&'a str>, o: &Options) -> Self {
        let syntax = o.syntax();
        let capital = |text: &&str| match syntax {
            Syntax::Regex => {
                Parsed::new(text, Flags::default()).is_ok_and(|parsed| has_capital(&parsed.tree))
            }
            _ => text.contains(char::is_uppercase),
        };
        let icase = o.icase.unwrap_or_else(|| !texts.iter().any(capital));
        Self { texts, syntax, icase }
    }

    /// The patterns, for one thread.
    fn patterns(&self) -> Result<Vec<Pattern>, String> {
        self.texts.iter().map(|text| self.pattern(text)).collect()
    }

    /// Whether one of them matches only names that start with a dot.
    fn wants_hidden(&self) -> bool {
        self.texts.iter().any(|text| match self.syntax {
            Syntax::Fixed => false,
            Syntax::Glob => [".", "\\.", "[.]"].iter().any(|dot| text.starts_with(dot)),
            Syntax::Regex => {
                Parsed::new(text, Flags::default()).is_ok_and(|parsed| wants_hidden(&parsed.tree))
            }
        })
    }

    fn pattern(&self, text: &str) -> Result<Pattern, String> {
        if text.is_empty() && self.syntax != Syntax::Glob || text == "." && self.syntax == Syntax::Regex {
            return Ok(Pattern::Any);
        }
        if self.syntax == Syntax::Glob {
            let syntax = glob::Syntax {
                icase: self.icase,
                separate: true,
            };
            let globs = Glob::read(text, syntax);
            let globs = globs.map_err(|error| format!("error parsing glob '{text}': {error}"))?;
            return Ok(Pattern::Globs(globs));
        }
        let escaped;
        let text = match self.syntax {
            Syntax::Fixed => {
                escaped = bu_pattern::escape(text);
                &escaped
            }
            _ => text,
        };
        let flags = Flags {
            icase: self.icase,
            ..Flags::default()
        };
        let parsed = Parsed::new(text, flags).map_err(|error| {
            format!(
                "{}\n\nWith --fixed-strings a pattern is plain text, and with --glob it is a glob.",
                error.explain(text)
            )
        })?;
        let matcher = parsed.compile(Around::Nothing, false);
        let matcher = matcher.map_err(|error| format!("{text}: {error}"))?;
        Ok(Pattern::Search(Box::new(matcher)))
    }
}

/// What becomes of what is found.
enum Goal {
    Print,
    /// The words of --format.
    Format(Template),
    /// Only whether there is something.
    Ask,
    /// The path goes to those who run commands.
    Send,
}

/// What all threads use.
struct Shared<'a> {
    o: &'a Options,
    filter: Filter<'a>,
    goal: Goal,
    palette: Option<Palette>,
    /// The current folder, with a slash at its end.
    here: Vec<u8>,
    start: Instant,
    wait: Duration,
    terminal: bool,
    /// The first results are kept for a moment and are sorted. After that they go out as they
    /// come.
    streams: AtomicBool,
    count: AtomicUsize,
    /// Some folder could not be opened again, so that something may be missing.
    lost: AtomicBool,
    output: Mutex<Option<io::Error>>,
}

/// So many results of one thread are kept.
const KEPT: usize = 1000;
const LARGE: usize = 1 << 15;

struct Finder<'a> {
    shared: &'a Shared<'a>,
    patterns: Vec<Pattern>,
    send: Option<Sender<Vec<u8>>>,
    /// Lines to write.
    text: Vec<u8>,
    /// Paths, by which the lines are sorted.
    keys: Vec<u8>,
    /// Where each path and each line ends.
    kept: Vec<(usize, usize)>,
    last: Instant,
    scratch: Vec<u8>,
}

impl<'a> Finder<'a> {
    fn new(shared: &'a Shared, patterns: Vec<Pattern>, send: Option<Sender<Vec<u8>>>) -> Self {
        Self {
            shared,
            patterns,
            send,
            text: Vec::new(),
            keys: Vec::new(),
            kept: Vec::new(),
            last: shared.start,
            scratch: Vec::new(),
        }
    }

    /// Whether the text that FOUND is known by has all the patterns in it.
    fn matches(&mut self, found: &Found) -> bool {
        let text = if self.shared.o.full {
            self.scratch.clear();
            if !found.path.starts_with(b"/") {
                self.scratch.extend_from_slice(&self.shared.here);
            }
            self.scratch.extend_from_slice(found.path.strip_prefix(b"./").unwrap_or(found.path));
            &self.scratch
        } else {
            &found.path[found.name..]
        };
        self.patterns.iter().all(|pattern| pattern.matches(text))
    }

    fn has_extension(&self, found: &Found) -> bool {
        let all = &self.shared.o.extensions;
        let name = &found.path[found.name..];
        let has = |extension: &Vec<u8>| {
            let Some(dot) = name.len().checked_sub(extension.len() + 1).filter(|&dot| dot > 0) else {
                return false;
            };
            name[dot] == b'.' && name[dot + 1..].eq_ignore_ascii_case(extension)
        };
        all.is_empty() || all.iter().any(has)
    }

    /// Write what there is.
    fn flush(&mut self) -> Next {
        self.last = Instant::now();
        if self.text.is_empty() {
            return Next::Go;
        }
        let Ok(mut state) = self.shared.output.lock() else {
            return Next::Stop;
        };
        if state.is_none() {
            *state = bu_sys::Stdout.write_all(&self.text).err();
        }
        self.text.clear();
        match *state {
            Some(_) => Next::Stop,
            None => Next::Go,
        }
    }

    fn print(&mut self, found: &Found, facts: Option<filter::Facts>) -> Next {
        let shared = self.shared;
        let separator = shared.o.separator.as_deref();
        match &shared.goal {
            Goal::Format(template) => template.fill(found.path, separator, &mut self.text),
            _ => show::show(&mut self.text, found, facts, shared.palette.as_ref(), separator),
        }
        self.text.push(if shared.o.null { 0 } else { b'\n' });
        if !shared.streams.load(Relaxed) {
            self.keys.extend_from_slice(found.path);
            self.kept.push((self.keys.len(), self.text.len()));
            if self.kept.len() < KEPT && shared.start.elapsed() < shared.wait {
                return Next::Go;
            }
            shared.streams.store(true, Relaxed);
        }
        let soon = Duration::from_millis(if shared.terminal { 0 } else { 5 });
        match self.text.len() > LARGE || self.last.elapsed() > soon {
            true => self.flush(),
            false => Next::Go,
        }
    }
}

impl Visit for Finder<'_> {
    fn found(&mut self, found: &Found) -> Next {
        let shared = self.shared;
        let o = shared.o;
        // Of a link that leads nowhere it is not known how far down it leads.
        let astray = o.follow && found.kind == Kind::Link;
        if found.depth == 0 || o.min_depth.is_some_and(|least| astray || found.depth < least) {
            return Next::Go;
        }
        let mut facts = None;
        if !self.matches(found)
            || !self.has_extension(found)
            || !shared.filter.kind(found, &mut facts)
            || !shared.filter.rest(found, &mut facts)
        {
            return Next::Go;
        }
        let mut last = false;
        if let Some(most) = o.most {
            let count = shared.count.fetch_add(1, Relaxed) + 1;
            if count > most {
                return Next::Stop;
            }
            last = count == most;
        }
        let next = match &shared.goal {
            Goal::Ask => {
                shared.count.store(1, Relaxed);
                Next::Stop
            }
            Goal::Send => match self.send.as_ref().map(|send| send.send(found.path.to_vec())) {
                Some(Ok(())) => Next::Go,
                _ => Next::Stop,
            },
            _ => self.print(found, facts),
        };
        match next {
            Next::Go if last => Next::Stop,
            Next::Go if o.prune && found.kind == Kind::Folder => Next::Pass,
            next => next,
        }
    }

    fn trouble(&mut self, path: &[u8], trouble: Trouble) {
        let path = if path.is_empty() { b"." } else { path };
        let shown = String::from_utf8_lossy(path);
        match trouble {
            Trouble::Lost(error) => {
                self.shared.lost.store(true, Relaxed);
                bu_sys::eprintln!("fd: {shown}: {}", reason(&error));
            }
            _ if !self.shared.o.errors => {}
            Trouble::Words(words) | Trouble::Above(words) => bu_sys::eprintln!("fd: {words}"),
            Trouble::Io(error) => bu_sys::eprintln!("fd: {shown}: {}", reason(&error)),
            Trouble::Loop(above) => {
                let above = String::from_utf8_lossy(&above);
                bu_sys::eprintln!("fd: {shown} is a link to {above}, which it is in");
            }
        }
    }

    fn idle(&mut self) {
        if self.shared.streams.load(Relaxed) {
            self.flush();
        }
    }
}

/// Write what the threads kept, in order if nothing went out before.
fn finish(shared: &Shared, finders: &mut [Finder]) {
    if !shared.streams.load(Relaxed) {
        let mut all: Vec<(&[u8], &[u8])> = Vec::new();
        for finder in finders.iter() {
            let (mut key, mut line) = (0, 0);
            for &(key_end, end) in &finder.kept {
                all.push((&finder.keys[key..key_end], &finder.text[line..end]));
                (key, line) = (key_end, end);
            }
        }
        all.sort_by(|a, b| order(a.0, b.0));
        let text: Vec<u8> = all.into_iter().flat_map(|(_, line)| line).copied().collect();
        for finder in finders.iter_mut() {
            finder.text.clear();
        }
        if let Some(first) = finders.first_mut() {
            first.text = text;
        }
    }
    for finder in finders {
        finder.flush();
    }
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let start = Instant::now();
    if let Err(error) = bu_sys::ignore_sigpipe() {
        return Diagnostics("fd").error(error, 1);
    }
    let (message, code) = match Options::read(args.skip(1).collect()) {
        Ok((_, Some(Special::Help))) => return Diagnostics("fd").help(help::TEXT, 0),
        Ok((_, Some(Special::Version))) => {
            return Diagnostics("fd").version(env!("CARGO_PKG_VERSION"), 0)
        }
        Ok((o, None)) => match run(o, start) {
            Ok(good) => return ExitCode::from(u8::from(!good)),
            Err(trouble) => trouble,
        }
        Err(trouble) => trouble,
    }
    .into();
    bu_sys::eprintln!("fd: {message}");
    if code == 2 {
        bu_sys::eprintln!("Try 'fd --help' for more information.");
    }
    ExitCode::from(code)
}

impl From<options::Trouble> for (String, u8) {
    fn from(trouble: options::Trouble) -> Self {
        match trouble {
            options::Trouble::Usage(text) => (text, 2),
            options::Trouble::Other(text) => (text, 1),
        }
    }
}

fn is_folder(path: &OsStr) -> bool {
    std::fs::metadata(path).is_ok_and(|data| data.is_dir())
}

/// The trees to look in. Without any it is the current folder, whose name shows only where a
/// path without it could be taken for an option.
fn roots(o: &Options) -> Result<Vec<Vec<u8>>, String> {
    let named: Vec<&OsString> = match o.roots.is_empty() {
        true => o.words.iter().skip(1).collect(),
        false => o.roots.iter().chain(o.words.iter().skip(1)).collect(),
    };
    let mut roots = Vec::new();
    if named.is_empty() {
        let kept = o.null || o.list || !o.each.is_empty() || !o.batch.is_empty();
        let bare = match o.strip.unwrap_or(When::Auto) {
            When::Always => true,
            When::Never => false,
            When::Auto => !kept,
        };
        roots.push(if bare { Vec::new() } else { b".".to_vec() });
    }
    for path in named {
        if is_folder(path) {
            // The current folder has one name, however it is spelled.
            let here = Path::new(path).components().eq([Component::CurDir]);
            roots.push(if here && path != "./" { b".".to_vec() } else { path.as_bytes().to_vec() });
        } else {
            bu_sys::eprintln!("fd: {}: no such folder", path.to_string_lossy());
        }
    }
    if roots.is_empty() {
        return Err("there is no folder to look in".into());
    }
    if o.absolute {
        for root in &mut roots {
            let path = if root.is_empty() { Path::new(".") } else { Path::new(OsStr::from_bytes(root)) };
            let full = path.canonicalize().map_err(|error| reason(&error))?;
            *root = full.into_os_string().into_vec();
        }
    }
    Ok(roots)
}

/// The user's own file for all trees.
fn global() -> Option<std::path::PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let settings = var("XDG_CONFIG_HOME").map(std::path::PathBuf::from);
    let settings = settings.or_else(|| Some(Path::new(&var("HOME")?).join(".config")))?;
    Some(settings.join("fd/ignore"))
}

fn walk(o: &Options) -> Result<Walk, String> {
    let mut excludes = Rules::default();
    for glob in &o.excludes {
        let added = excludes.add(&format!("!{glob}"), false);
        added.map_err(|error| format!("--exclude: error parsing glob '{glob}': {error}"))?;
    }
    let mut files = Vec::new();
    let mut read = |path: &Path, must: bool| {
        let shown = path.display();
        match std::fs::read(path) {
            Ok(text) => {
                let (rules, wrong) = Rules::read(&text, false);
                for wrong in wrong {
                    bu_sys::eprintln!("fd: {shown}: {wrong}");
                }
                files.push(rules);
            }
            Err(error) if must => bu_sys::eprintln!("fd: {shown}: {}", reason(&error)),
            Err(_) => {}
        }
    };
    if !o.no_ignore && !o.no_global {
        if let Some(path) = global() {
            read(&path, false);
        }
    }
    for path in &o.ignore_files {
        read(Path::new(path), true);
    }
    let git = !o.no_ignore && !o.no_vcs;
    Ok(Walk {
        which: Which {
            own: Some(".fdignore").filter(|_| !o.no_ignore),
            plain: !o.no_ignore,
            git,
            exclude: git,
            global: git,
            parents: !o.no_ignore && !o.no_parent,
            repository: !o.no_require_git,
            icase: false,
        },
        hidden: o.hidden,
        follow: o.follow,
        dangling: true,
        one_system: o.one_system,
        most: o.depth,
        globs: vec![excludes],
        inside: true,
        input: false,
        only: false,
        files,
        wanted: None,
        sorted: false,
    })
}

/// Whether paths are shown in colors.
fn colors(o: &Options, terminal: bool) -> bool {
    match o.color.unwrap_or(When::Auto) {
        When::Always => true,
        When::Never => false,
        When::Auto => {
            terminal && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        }
    }
}

/// Find, and tell whether all went well.
fn run(o: Options, start: Instant) -> Result<bool, options::Trouble> {
    let other = options::Trouble::Other;
    if let Some(base) = &o.base {
        if !is_folder(base) {
            let base = base.to_string_lossy();
            return Err(other(format!("--base-directory: {base}: no such folder")));
        }
        std::env::set_current_dir(base).map_err(|error| other(reason(&error)))?;
    }
    let mut texts = Vec::new();
    for word in o.words.first().into_iter().chain(&o.and) {
        let text = word.to_str();
        texts.push(text.ok_or_else(|| other("a pattern is not UTF-8".into()))?);
    }
    if let Some(text) = texts.first().filter(|text| !o.full && text.contains('/')) {
        if is_folder(OsStr::new(text)) {
            return Err(other(format!(
                "the pattern '{text}' has a slash, which no name has. To see all that is in \
                 this folder, use:\n\n  fd . '{text}'\n\nTo look for the pattern in whole \
                 paths, use:\n\n  fd --full-path '{text}'"
            )));
        }
    }
    let plan = Plan::new(texts, &o);
    let first = plan.patterns().map_err(other)?;
    let walk = walk(&o).map_err(other)?;
    let roots = roots(&o).map_err(other)?;
    if !o.hidden && plan.wants_hidden() {
        return Err(other(
            "the pattern matches only names that start with a dot, and those are left out without \
             --hidden"
                .into(),
        ));
    }
    let terminal = io::stdout().is_terminal();
    let color = colors(&o, terminal);
    let mut batch: Vec<Vec<Template>> = o.batch.iter().map(|words| command::templates(words)).collect();
    if o.list {
        let color = if color { "--color=always" } else { "--color=never" };
        let words = ["ls", "-l", "-h", "-d", color].map(OsString::from);
        batch.push(command::templates(&words));
    }
    for words in &batch {
        command::check_batch(words)?;
    }
    let each: Vec<Vec<Template>> = o.each.iter().map(|words| command::templates(words)).collect();
    let commands = !each.is_empty() || !batch.is_empty();
    let goal = match &o.format {
        _ if o.quiet => Goal::Ask,
        _ if commands => Goal::Send,
        Some(format) => Goal::Format(Template::read(format)),
        None => Goal::Print,
    };
    let here = std::env::current_dir().map(|path| path.into_os_string().into_vec());
    let mut here = here.unwrap_or_default();
    if !here.ends_with(b"/") {
        here.push(b'/');
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = o.threads.unwrap_or(cores.min(8));
    let shared = Shared {
        filter: Filter {
            kinds: o.kinds,
            sizes: &o.sizes,
            after: o.after,
            before: o.before,
            owner: o.owner,
        },
        goal,
        palette: if color { Palette::new() } else { None },
        here,
        start,
        wait: o.wait.unwrap_or(Duration::from_millis(100)),
        terminal,
        streams: AtomicBool::new(false),
        count: AtomicUsize::new(0),
        lost: AtomicBool::new(false),
        output: Mutex::new(None),
        o: &o,
    };
    let (send, receive) = channel();
    let mut finders = vec![Finder::new(&shared, first, commands.then(|| send.clone()))];
    for _ in 1..threads {
        let patterns = plan.patterns().map_err(other)?;
        finders.push(Finder::new(&shared, patterns, commands.then(|| send.clone())));
    }
    drop(send);
    let separator = o.separator.as_deref();
    let whole = || !shared.lost.load(Relaxed);
    if !each.is_empty() {
        let receive = Mutex::new(receive);
        let runners = o.threads.unwrap_or(cores);
        let finders = Mutex::new(Some(finders));
        let search = || {
            if let Some(finders) = finders.lock().ok().and_then(|mut finders| finders.take()) {
                walk.run(&roots, finders);
            }
        };
        let good = std::thread::scope(|scope| {
            // Without a thread of its own the search comes first.
            if std::thread::Builder::new().spawn_scoped(scope, search).is_err() {
                search();
            }
            command::each(&each, &receive, separator, runners)
        });
        return Ok(good && whole());
    }
    finders = walk.run(&roots, finders);
    if commands {
        drop(finders);
        let paths: Vec<Vec<u8>> = receive.into_iter().collect();
        return Ok(command::batch(&batch, paths, separator, o.batch_size) && whole());
    }
    finish(&shared, &mut finders);
    drop(finders);
    if let Some(error) = shared.output.lock().ok().and_then(|mut state| state.take()) {
        if error.kind() != io::ErrorKind::BrokenPipe {
            return Err(other(format!("cannot write: {}", reason(&error))));
        }
        return Ok(false);
    }
    Ok(match o.quiet {
        true => shared.count.load(Relaxed) > 0,
        false => whole(),
    })
}
