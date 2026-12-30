//! rg(1): search a tree of files for patterns, without what its ignore files name.
#![forbid(unsafe_code)]
mod ahead;
mod color;
mod decode;
mod help;
mod matcher;
mod options;
mod output;
mod print;
mod search;
#[cfg(test)]
mod tests;
mod types;

use bu_diag::Diagnostics;
use bu_ignore::{
    rules::{Rules, Which},
    walk::{below, folder_of, Trouble, Walk, Wanted},
};
use matcher::Plan;
use options::{Mode, Options, Order, Special, When};
use output::{Output, Pace, Writer};
use print::{Look, Stats};
use search::Worker;
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Read},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::FileTypeExt,
    },
    path::PathBuf,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::Instant,
};

/// What went wrong, in the words of the system, and its number.
pub(crate) fn reason(error: &io::Error) -> String {
    match error.raw_os_error() {
        _ if error.kind() == io::ErrorKind::UnexpectedEof => "the file ends too early".into(),
        Some(number) => format!("{} (os error {number})", bu_diag::file_error(error)),
        None => error.to_string(),
    }
}

/// With more threads the system spends more time on their files than they save.
const THREADS: usize = 8;

/// What all threads use.
pub(crate) struct Shared<'a> {
    look: Look<'a>,
    plan: &'a Plan,
    /// So many threads search the parts of a large file.
    helpers: usize,
    /// Lines around a match are shown.
    context: bool,
    /// What was searched and found is counted.
    counts: bool,
    /// One file is all there is to search.
    lone: bool,
    /// The files that were named are looked at as a whole.
    mapped: bool,
    multiline: bool,
    pre_globs: Rules,
    /// Only files that these match are for --pre.
    pre_only: bool,
    /// The current folder.
    home: Vec<u8>,
    /// Who reads standard input holds this.
    input: Mutex<()>,
    /// The file that standard output goes to.
    output: Option<(u64, u64)>,
    /// One thread does it all.
    alone: bool,
    /// What stands before a path in a message, when no path was named.
    here: &'static str,
    matched: AtomicBool,
    without: AtomicBool,
    failed: AtomicBool,
    /// Some file was looked into.
    searched: AtomicBool,
}

impl Shared<'_> {
    fn fail(&self, message: &str) {
        self.failed.store(true, Ordering::Relaxed);
        if !self.look.o.no_messages {
            bu_sys::eprintln!("rg: {message}");
        }
    }

    fn trouble(&self, path: &[u8], trouble: Trouble) {
        let path = String::from_utf8_lossy(path);
        match trouble {
            Trouble::Words(words) => {
                if !self.look.o.no_messages && !self.look.o.no_ignore_messages {
                    bu_sys::eprintln!("rg: {words}");
                }
            }
            Trouble::Above(words) => {
                self.failed.store(true, Ordering::Relaxed);
                self.trouble(b"", Trouble::Words(words));
            }
            Trouble::Io(error) | Trouble::Lost(error) => {
                let path = format!("{}{path}", self.here);
                let reason = reason(&error);
                self.fail(&match self.alone {
                    true => format!("{path}: IO error for operation on {path}: {reason}"),
                    false => format!("{path}: {reason}"),
                });
            }
            Trouble::Loop(above) => {
                let above = String::from_utf8_lossy(&above).into_owned();
                let here = self.here;
                let above = if above.is_empty() { ".".into() } else { format!("{here}{above}") };
                self.fail(&format!(
                    "File system loop found: {here}{path} points to an ancestor {above}"
                ));
            }
        }
    }

    /// Whether --pre is for the file at PATH.
    fn prepares(&self, path: &[u8]) -> bool {
        let path = below(path, &self.home);
        let name = path.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
        self.pre_globs.ignores(path, name, false).unwrap_or(!self.pre_only)
    }
}

/// The user's globs, which take files in unless they start with `!`. Those that have no regard
/// to case go last, and count first.
fn globs(o: &Options) -> Result<(Vec<Rules>, bool), String> {
    let mut only = false;
    let mut all = Vec::new();
    for icase in [false, true] {
        let mut rules = Rules::default();
        for (text, _) in o.globs.iter().filter(|glob| glob.1 == icase) {
            only |= add_glob(&mut rules, text, icase || o.glob_icase)?;
        }
        all.push(rules);
    }
    Ok((all, only))
}

/// Add TEXT, and tell whether it takes files in. To the rules it is one that ignores them.
fn add_glob(rules: &mut Rules, text: &str, icase: bool) -> Result<bool, String> {
    let added = rules.add(text, icase);
    let added = added.map_err(|error| format!("error parsing glob '{text}': {error}"))?;
    Ok(added == Some(false))
}

fn utf8(bytes: Vec<u8>, place: &str) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to();
        let mut shown = String::new();
        for unit in bu_bytes::Charset::Utf8.units(error.as_bytes()) {
            match unit {
                bu_bytes::Unit::Scalar(c) => shown.push(c),
                bu_bytes::Unit::Invalid(b) => shown += &format!("\\x{b:02X}"),
            }
        }
        format!(
            "{place}: found invalid UTF-8 in pattern at byte offset {at}: {shown} (disable \
             Unicode mode and use hex escape sequences to match arbitrary bytes in a pattern, \
             e.g., '(?-u)\\xFF')"
        )
    })
}

/// All patterns: those of -e, those in files, or the first word.
fn patterns(o: &Options, words: &mut Vec<OsString>) -> Result<Vec<String>, String> {
    let mut all = Vec::new();
    if o.patterns.is_empty() && o.pattern_files.is_empty() {
        if words.is_empty() {
            return Err("rg requires at least one pattern to execute a search".into());
        }
        let first = words.remove(0).into_vec();
        let first = String::from_utf8(first);
        return Ok(vec![first.map_err(|_| "pattern given is not valid UTF-8")?]);
    }
    for pattern in &o.patterns {
        let text = String::from_utf8(pattern.clone());
        all.push(text.map_err(|_| "pattern given is not valid UTF-8")?);
    }
    for file in &o.pattern_files {
        let shown = file.to_string_lossy();
        let mut text = Vec::new();
        let place = if file == "-" { "<stdin>".into() } else { shown.clone() };
        let read = match file == "-" {
            true => io::stdin().lock().read_to_end(&mut text),
            false => std::fs::File::open(file).and_then(|mut file| file.read_to_end(&mut text)),
        };
        read.map_err(|error| format!("{shown}: {}", reason(&error)))?;
        for (i, line) in text.split_inclusive(|&b| b == b'\n').enumerate() {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            all.push(utf8(line.to_vec(), &format!("{place}:{}", i + 1))?);
        }
    }
    Ok(all)
}

/// The walk that the options ask for.
fn walk(o: &Options, wanted: Option<Wanted>, say: &dyn Fn(String)) -> Result<Walk, String> {
    let (rules, only) = globs(o)?;
    let mut files = Vec::new();
    for file in o.ignore_files.iter().filter(|_| !o.no_files) {
        let shown = file.to_string_lossy();
        match std::fs::read(file) {
            Ok(text) => {
                let (rules, wrong) = Rules::read(&text, false);
                for wrong in wrong {
                    say(format!("{shown}: {wrong}"));
                }
                files.push(rules);
            }
            Err(error) => say(format!("{shown}: {}", reason(&error))),
        }
    }
    Ok(Walk {
        which: Which {
            own: Some(".rgignore").filter(|_| !o.no_dot),
            plain: !o.no_dot,
            git: !o.no_vcs,
            exclude: !o.no_vcs && !o.no_exclude,
            global: !o.no_vcs && !o.no_global,
            parents: !o.no_parent,
            repository: !o.no_require_git,
            icase: o.ignore_icase,
        },
        hidden: o.hidden,
        follow: o.follow,
        dangling: false,
        one_system: o.one_system,
        most: o.depth,
        globs: rules,
        inside: false,
        input: true,
        only,
        files,
        wanted,
        sorted: matches!(o.sort, Some((Order::Path, false))),
    })
}

/// The device and the number of the file that standard output goes to, if it is one.
fn output_file() -> Option<(u64, u64)> {
    use std::os::{fd::AsFd, unix::fs::MetadataExt};
    let file = io::stdout().as_fd().try_clone_to_owned().ok()?;
    let data = std::fs::File::from(file).metadata().ok()?;
    data.is_file().then(|| (data.dev(), data.ino()))
}

/// Whether text for this comes from standard input, when no path is named.
fn has_input() -> bool {
    use std::os::fd::AsFd;
    let Ok(file) = io::stdin().as_fd().try_clone_to_owned() else {
        return false;
    };
    let Ok(data) = std::fs::File::from(file).metadata() else {
        return false;
    };
    let kind = data.file_type();
    kind.is_file() || kind.is_fifo() || kind.is_socket()
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let start = Instant::now();
    let diag = Diagnostics("rg");
    if let Err(error) = bu_sys::ignore_sigpipe() {
        return diag.error(error, 2);
    }
    match run(args.skip(1).collect(), start) {
        Ok(code) => code,
        Err(message) => {
            bu_sys::eprintln!("rg: {message}");
            ExitCode::from(2)
        }
    }
}

/// Write TEXT, and end.
fn tell(text: &str, code: u8) -> ExitCode {
    use std::io::Write;
    match bu_sys::Stdout.write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            Diagnostics("rg").error(error, 2)
        }
        _ => ExitCode::from(code),
    }
}

/// Read the settings file and the command line.
fn read(args: Vec<OsString>, words: &mut Vec<OsString>) -> Result<(Options, Option<Special>), String> {
    let mut o = Options::default();
    let settings = std::env::var_os("RIPGREP_CONFIG_PATH").filter(|path| !path.is_empty());
    let before = args.iter().take_while(|arg| *arg != "--");
    let without = before.into_iter().any(|arg| arg == "--no-config");
    let mut more = Vec::new();
    if let Some(path) = settings.filter(|_| !without) {
        match options::settings(&path) {
            Ok(args) => more = args,
            Err(error) => bu_sys::eprintln!(
                "rg: failed to read the file specified in RIPGREP_CONFIG_PATH: {}: {}",
                path.to_string_lossy(),
                reason(&error)
            ),
        }
    }
    more.extend(args);
    let special = o.read(more, words)?;
    Ok((o, special))
}

fn run(args: Vec<OsString>, start: Instant) -> Result<ExitCode, String> {
    let mut words = Vec::new();
    let (mut o, special) = read(args, &mut words)?;
    match special {
        Some(Special::Help) => return Ok(tell(help::TEXT, 0)),
        Some(Special::Version) => {
            let line = bu_bytes::version_line("rg", env!("CARGO_PKG_VERSION"));
            return Ok(tell(&format!("{line}\n"), 0));
        }
        Some(Special::PerlVersion) => {
            let line = "The patterns of -P are matched by an engine of Wonderland's own.\n";
            return Ok(tell(line, 0));
        }
        None => {}
    }
    let types = types::Types::new(&o.types)?;
    let wanted = types.wanted()?;
    if o.type_list {
        return Ok(tell(&types.list(), 0));
    }
    o.mode = match o.mode {
        Mode::Count if o.only => Mode::CountMatches,
        Mode::CountMatches if o.invert => Mode::Count,
        mode => mode,
    };
    let all = match o.files {
        true => Vec::new(),
        false => patterns(&o, &mut words)?,
    };
    let say = |words: String| {
        if !o.no_messages {
            bu_sys::eprintln!("rg: {words}");
        }
    };
    let walk = walk(&o, wanted, &say)?;
    if !o.files && (all.is_empty() || o.most == Some(0)) {
        // Nothing can match, so that nothing is looked at.
        return Ok(ExitCode::FAILURE);
    }
    let (plan, finder) = Plan::new(&all, &o)?;
    let mut paths: Vec<Vec<u8>> = words.into_iter().map(OsString::into_vec).collect();
    // The text of standard input is searched, but its patterns are not.
    let read_patterns = o.pattern_files.iter().any(|file| file == "-");
    if paths.is_empty() {
        let input = !o.files && !read_patterns && has_input();
        paths.push(if input { b"-".to_vec() } else { Vec::new() });
    }
    let folder = |path: &Vec<u8>| {
        path.is_empty()
            || path != b"-" && std::fs::metadata(OsStr::from_bytes(path)).is_ok_and(|d| d.is_dir())
    };
    let is_file = |path: &Vec<u8>| {
        path != b"-" && std::fs::metadata(OsStr::from_bytes(path)).is_ok_and(|d| d.is_file())
    };
    let any_folder = paths.iter().any(folder);
    let lone = paths.len() == 1 && !any_folder;
    let terminal = io::stdout().is_terminal();
    let color = match o.color {
        When::Never => false,
        When::Always | When::Ansi => true,
        When::Auto => {
            let dumb = std::env::var_os("TERM").is_none_or(|term| term == "dumb");
            terminal && !dumb && std::env::var_os("NO_COLOR").is_none()
        }
    };
    let input_alone = paths.len() == 1 && paths[0] == b"-";
    let colors = AtomicU64::new(0);
    let mut look = Look {
        path: o.names.unwrap_or(o.vimgrep || !lone),
        heading: o.heading.unwrap_or(terminal) && !o.vimgrep,
        numbers: o.numbers.unwrap_or(
            terminal && !input_alone || o.column == Some(true) || o.vimgrep,
        ),
        column: o.column.unwrap_or(o.vimgrep),
        colors: &colors,
        paint: color.then(|| o.colors.paint()),
        replace: o.replace.as_deref().map(print::parts),
        hits: false,
        parts: false,
        made: false,
        joined: false,
        closed: false,
        multiline: plan.multiline,
        end: if o.null_data { 0 } else { b'\n' },
        o: &o,
    };
    let headings = look.heading;
    look.heading &= look.path;
    look.parts = search::uses_parts(&look);
    look.hits = look.parts || search::counts_hits(&o) || plan.multiline;
    let context = o.before > 0 || o.after > 0;
    let most = match o.threads {
        0 => std::thread::available_parallelism().map_or(1, |n| n.get().min(THREADS)),
        n => n,
    };
    let threads = match lone || o.sort.is_some() || !any_folder && paths.len() == 1 {
        true => 1,
        false => most,
    };
    let ending: &[u8] = match o.null_data {
        // Between what two threads have found stands a line of its own.
        _ if threads > 1 => b"\n",
        true => b"\0",
        false if o.crlf => b"\r\n",
        false => b"\n",
    };
    let between: Vec<u8> = match (&o.separator, headings) {
        _ if o.mode != Mode::Standard || o.files => Vec::new(),
        (_, true) => ending.to_vec(),
        (Some(separator), _) if context => [&separator[..], ending].concat(),
        _ => Vec::new(),
    };
    let pace = match threads {
        _ if o.line_buffered || terminal => Pace::Lines,
        1 => Pace::Alone,
        _ => Pace::Shared,
    };
    let mut pre_globs = Rules::default();
    let mut pre_only = false;
    for glob in &o.pre_globs {
        pre_only |= add_glob(&mut pre_globs, glob, false)?;
    }
    let mut home = std::env::current_dir().unwrap_or_default().into_os_string().into_vec();
    if home.last() != Some(&b'/') {
        home.push(b'/');
    }
    let shared = Shared {
        look,
        plan: &plan,
        helpers: most,
        context,
        counts: o.stats || o.mode == Mode::Json,
        lone,
        mapped: paths.len() <= 10 && paths.iter().all(is_file),
        multiline: plan.multiline,
        pre_globs,
        pre_only,
        home,
        input: Mutex::new(()),
        output: output_file(),
        alone: threads == 1,
        here: if paths == [b""] { "./" } else { "" },
        matched: AtomicBool::new(false),
        without: AtomicBool::new(false),
        failed: AtomicBool::new(false),
        searched: AtomicBool::new(false),
    };
    let output = Output::default();
    let worker = |finder| Worker::new(&shared, finder, Writer::new(&output, pace, &between));
    let mut workers = vec![worker(finder)];
    if let Some((order, back)) = o.sort.filter(|sort| *sort != (Order::Path, false)) {
        sorted(&walk, &paths, order, back, &shared, &mut workers[0]);
    } else {
        for _ in 1..threads {
            workers.push(worker(plan.finder()?));
        }
        workers = walk.run(&paths, workers);
    }
    if paths == [b""] && !o.files && !shared.searched.load(Ordering::Relaxed) {
        shared.fail(
            "no file was searched, because the rules and options leave all of them out. A path \
             that is named is always searched",
        );
    }
    let mut stats = Stats::default();
    for worker in &mut workers {
        worker.writer.finish();
        stats.add(&worker.stats);
    }
    stats.printed = stats.printed.saturating_sub(colors.load(Ordering::Relaxed));
    let total = start.elapsed().as_nanos();
    if o.mode == Mode::Json && !o.files {
        workers[0].writer.text.extend_from_slice(stats.json_summary(total).as_bytes());
    } else if o.stats && !o.files {
        if workers.len() > 1 {
            workers[0].writer.begin();
        }
        workers[0].writer.text.extend_from_slice(stats.text(total).as_bytes());
    }
    workers[0].writer.finish();
    drop(workers);
    let mut failed = shared.failed.load(Ordering::Relaxed);
    if let Some(error) = output.error() {
        if error.kind() == io::ErrorKind::BrokenPipe {
            return Ok(ExitCode::SUCCESS);
        }
        bu_sys::eprintln!("rg: {error}");
        failed = true;
    }
    let matched = match o.mode {
        Mode::Without if !o.quiet && !o.files => shared.without.load(Ordering::Relaxed),
        _ => shared.matched.load(Ordering::Relaxed),
    };
    Ok(ExitCode::from(match (matched, failed) {
        (true, true) if o.quiet => 0,
        (_, true) => 2,
        (true, _) => 0,
        _ => 1,
    }))
}

/// A visitor that only collects.
struct Collect<'a, 'b> {
    shared: &'a Shared<'b>,
    order: Order,
    /// The time of each file, in seconds and nanoseconds, its path, and how deep it is.
    all: Vec<(Option<(i64, i64)>, Vec<u8>, usize)>,
}
impl bu_ignore::walk::Visit for Collect<'_, '_> {
    fn found(&mut self, found: &bu_ignore::walk::Found) -> bu_ignore::walk::Next {
        use bu_ignore::walk::Kind;
        if found.kind == Kind::File || found.depth == 0 && found.kind != Kind::Folder {
            let status = || found.entry().status_through().ok();
            let time = match self.order {
                _ if found.is_input() => None,
                Order::Path => None,
                Order::Modified => status().map(|s| (s.st_mtime, s.st_mtime_nsec)),
                Order::Accessed => status().map(|s| (s.st_atime, s.st_atime_nsec)),
                Order::Created => {
                    let data = found.open().and_then(|file| file.metadata());
                    let time = data.and_then(|data| data.created()).ok();
                    let time = time.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
                    time.map(|time| (time.as_secs() as i64, time.subsec_nanos().into()))
                }
            };
            self.all.push((time, found.path.to_vec(), found.depth));
        }
        bu_ignore::walk::Next::Go
    }
    fn trouble(&mut self, path: &[u8], trouble: Trouble) {
        self.shared.trouble(path, trouble);
    }
}

/// Search the files at PATHS in an order that is known only when all were found.
fn sorted(
    walk: &Walk,
    paths: &[Vec<u8>],
    order: Order,
    back: bool,
    shared: &Shared,
    worker: &mut Worker,
) {
    use bu_ignore::walk::{Found, Kind, Next, Visit};
    let collect = Collect {
        shared,
        order,
        all: Vec::new(),
    };
    let mut all: Vec<_> = walk.run(paths, vec![collect]).into_iter().flat_map(|c| c.all).collect();
    let name = |path: &'_ [u8]| match path {
        b"-" => PathBuf::from("<stdin>"),
        _ => PathBuf::from(OsStr::from_bytes(path)),
    };
    all.sort_by(|a, b| {
        let (a, b) = if back { (b, a) } else { (a, b) };
        match order {
            Order::Path => name(&a.1).cmp(&name(&b.1)),
            // Standard input has no time, and comes behind the files.
            _ => (a.0.is_none(), a.0).cmp(&(b.0.is_none(), b.0)),
        }
    });
    // The folder of the last file, which is often that of the next one.
    let mut last = (Vec::new(), None);
    for (_, path, depth) in all {
        let name = path.iter().rposition(|&b| b == b'/').filter(|_| depth > 0).map_or(0, |i| i + 1);
        if depth > 0 && (last.1.is_none() || last.0 != path[..name]) {
            last = match folder_of(&path, depth, walk.follow) {
                Ok(dir) => (path[..name].to_vec(), Some(dir)),
                Err(error) => {
                    shared.trouble(&path, Trouble::Lost(error));
                    continue;
                }
            };
        }
        let next = worker.found(&Found {
            dir: last.1.as_deref().filter(|_| depth > 0),
            path: &path,
            name,
            kind: Kind::File,
            link: false,
            depth,
        });
        if next == Next::Stop {
            break;
        }
    }
}
