//! journalctl over the files of systemd's journal: those of the running system, of a folder, of
//! another system's root, or named one by one.
use crate::{is_boot, safe, Lines, Wrong, FACILITIES, FOREIGN, NAME, OPTIONS};
use bu_opt::Spec;
use bu_pcre::Regex;
use bu_sdjournal::{Form, Journal, Namespace, Places, Which};
use std::{
    ffi::OsString,
    fs, io,
    os::fd::{AsFd, AsRawFd},
    path::{Path, PathBuf},
};

mod catalog;
mod daemon;
mod filter;
pub mod help;
mod keep;
mod lists;
mod show;

type Did<T> = Result<T, Wrong>;
fn fail<T>(text: impl Into<String>) -> Did<T> {
    Err(Wrong::Says(text.into()))
}
pub use keep::{vacuum, Limits};

fn failed<T>(what: &str, e: &io::Error) -> Did<T> {
    fail(format!("{what}: {}", bu_sys::errno::reason(e)))
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Do {
    #[default]
    Show,
    Boots,
    Runs,
    Fields,
    Values,
    Usage,
    Header,
    Verify,
    Namespaces,
    ListCatalog,
    DumpCatalog,
    UpdateCatalog,
    Keys,
    /// What the daemon is to do, and which old files go.
    Keep,
}

#[derive(Default)]
struct Options {
    what: Do,
    field: String,
    // Where the messages are.
    system: bool,
    user: bool,
    merge: bool,
    folder: Option<PathBuf>,
    files: Vec<String>,
    root: Option<PathBuf>,
    /// The root of a container, which `root` names by its descriptor.
    container: Option<fs::File>,
    namespace: Namespace,
    // Which ones.
    since: Option<u64>,
    until: Option<u64>,
    cursor: Option<String>,
    after: Option<String>,
    cursor_file: Option<PathBuf>,
    boot: Option<String>,
    units: Vec<String>,
    user_units: Vec<String>,
    run: Option<String>,
    tags: Vec<String>,
    not: Vec<String>,
    levels: Option<(u8, u8)>,
    facilities: Vec<u32>,
    kernel: bool,
    pattern: Option<Regex>,
    lines: Option<Lines>,
    words: Vec<String>,
    // How to show them.
    form: Form,
    fields: Vec<String>,
    first_line: bool,
    reverse: bool,
    follow: bool,
    show_cursor: bool,
    utc: bool,
    explain: bool,
    no_host: bool,
    cut: bool,
    all: bool,
    quiet: bool,
    no_pager: bool,
    end: bool,
    // What the daemon does.
    requests: Vec<daemon::Request>,
    limits: keep::Limits,
}

pub fn table() -> Vec<Spec> {
    let foreign = FOREIGN.iter().map(|(spec, _)| *spec);
    OPTIONS.iter().copied().chain(foreign).collect()
}

/// Whether a folder has files of systemd's journal, itself or for a machine.
fn has_files(folder: &Path) -> bool {
    let journal = |folder: &bu_sys::below::Folder| {
        let names = folder.names(&folder.path).unwrap_or_default();
        names.iter().any(|name| {
            let name = name.to_string_lossy();
            name.ends_with(".journal") || name.ends_with(".journal~")
        })
    };
    let places = Places {
        folder: Some(folder.to_owned()),
        namespace: Namespace::All,
        ..Places::of("/")
    };
    let folders = places.folders().unwrap_or_default();
    folders.iter().any(journal)
}

/// Whether these arguments are about the journal of systemd, and not about the logs of Breenix.
pub fn speaks(args: &[OsString]) -> bool {
    let table = table();
    let linux = cfg!(target_os = "linux") && !bu_service::here();
    let Ok(parsed) = bu_opt::getopt_native(&table, args) else {
        return linux;
    };
    let last = |name: &str| {
        let mut found = parsed.options.iter().rev().filter(|o| o.name == name);
        found.next().and_then(|o| o.value).map(PathBuf::from)
    };
    if last("file").is_some() {
        return true;
    }
    if let Some(folder) = last("directory") {
        // Logs of Breenix come first where a folder has both.
        let ours = bu_journal::Journal::open(&folder).is_ok_and(|journal| !journal.is_empty());
        return !ours && (linux || has_files(&folder));
    }
    if let Some(root) = last("root") {
        let ours = root
            .join(bu_service::TABLE.trim_start_matches('/'))
            .exists();
        let places = ["run/log/journal", "var/log/journal"];
        return !ours && (linux || places.iter().any(|place| has_files(&root.join(place))));
    }
    linux
}

/// A path for people: one in a container is told as it is there.
fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    let inside = text.strip_prefix("/proc/self/fd/").and_then(|rest| {
        let (_, path) = rest.split_at(rest.find('/')?);
        let journal = ["/run/log/journal", "/var/log/journal"];
        journal
            .iter()
            .any(|folder| path.starts_with(folder))
            .then_some(path)
    });
    safe(inside.unwrap_or(&text))
}

/// The root of a container that runs here, and its name for this process.
fn container(name: &str) -> Did<(Option<PathBuf>, Option<fs::File>)> {
    let shown = safe(name);
    if !bu_dbus::place::valid(name) {
        return fail(format!("Bad --machine= argument \"{shown}\"."));
    }
    if bu_sys::user_ids().1 != 0 {
        return fail("Using the --machine= switch requires root privileges.");
    }
    let root = match bu_dbus::place::root(name) {
        Ok(root) => root,
        Err(e) => {
            return fail(format!(
                "Failed to open the root of machine '{shown}': {}",
                safe(&e.to_string())
            ))
        }
    };
    let path = PathBuf::from(format!("/proc/self/fd/{}", root.as_raw_fd()));
    for part in [
        "run",
        "run/log",
        "run/log/journal",
        "var",
        "var/log",
        "var/log/journal",
    ] {
        // The container could send root to any folder of this system.
        if fs::symlink_metadata(path.join(part)).is_ok_and(|meta| meta.is_symlink()) {
            return fail(format!(
                "/{part} of machine '{shown}' is a link, which is not followed"
            ));
        }
    }
    Ok((Some(path), Some(root)))
}

fn truth(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "yes" | "y" | "true" | "t" | "on" => Some(true),
        "0" | "no" | "n" | "false" | "f" | "off" => Some(false),
        _ => None,
    }
}

fn options(args: &[OsString]) -> Did<Options> {
    let table = table();
    let parsed = bu_opt::getopt_native(&table, args)
        .map_err(|e| Wrong::Says(format!("{NAME}: {}", safe(&e.to_string_lossy()))))?;
    let mut o = Options::default();
    let (mut pattern, mut sensitive, mut no_tail) = (None, None, false);
    let mut vacuum = false;
    let mut boots = false;
    let now = bu_service::now() as i64 * 1000;
    let zone = crate::zone(false);
    let mut sources = Vec::new();
    let mut machine = None;
    for option in &parsed.options {
        let raw = option.value.unwrap_or_default();
        let value = raw.to_string_lossy();
        let text = || value.clone().into_owned();
        let time = || {
            let at = bu_service::when::parse(&value, &zone, now);
            at.and_then(|at| u64::try_from(at).ok())
                .ok_or_else(|| Wrong::Says(format!("Failed to parse timestamp: {}", safe(&value))))
        };
        match option.name {
            "help" => {
                let help = bu_diag::Diagnostics(NAME).help(help::HELP.trim_end(), 0);
                return Err(Wrong::Said(crate::told(help)));
            }
            "version" => {
                let version = bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
                return Err(Wrong::Said(crate::told(version)));
            }
            "system" => o.system = true,
            "user" => o.user = true,
            "merge" => o.merge = true,
            "directory" => {
                sources.push(option.name);
                o.folder = Some(raw.into());
            }
            "root" => {
                sources.push(option.name);
                o.root = Some(raw.into());
            }
            "file" => {
                sources.push(option.name);
                o.files.push(text());
            }
            "machine" => {
                sources.push(option.name);
                machine = Some(text());
            }
            "image-policy" => {
                return fail(format!(
                    "{NAME}: no --image-policy: nothing here checks how an image is protected"
                ))
            }
            "namespace" => {
                o.namespace = match &*value {
                    "" => Namespace::Own,
                    "*" => Namespace::All,
                    one => match one.strip_prefix('+') {
                        Some(one) => Namespace::Also(one.into()),
                        None => Namespace::One(one.into()),
                    },
                }
            }
            "since" => o.since = Some(time()?),
            "until" => o.until = Some(time()?),
            "cursor" => o.cursor = Some(text()),
            "after-cursor" => o.after = Some(text()),
            "cursor-file" => o.cursor_file = Some(raw.into()),
            "boot" if value == "all" => (boots, o.boot) = (true, None),
            "boot" => {
                boots = true;
                if !value.is_empty() && !is_boot(&value) {
                    let value = safe(&value);
                    return fail(format!("Failed to parse boot descriptor '{value}'"));
                }
                o.boot = Some(text());
            }
            "unit" => o.units.push(text()),
            "user-unit" => o.user_units.push(text()),
            "invocation" if value == "all" => o.run = None,
            "invocation" => {
                if !value.is_empty() && !is_boot(&value) {
                    let value = safe(&value);
                    return fail(format!("Failed to parse invocation descriptor: {value}"));
                }
                o.run = Some(text());
            }
            "I" => o.run = Some("0".into()),
            "identifier" => o.tags.push(text()),
            "exclude-identifier" => o.not.push(text()),
            "priority" => {
                o.levels = Some(match value.split_once("..") {
                    Some((from, to)) => {
                        let range = crate::level(from).ok().zip(crate::level(to).ok());
                        let Some((a, b)) = range else {
                            let value = safe(&value);
                            return fail(format!("Failed to parse log level range {value}"));
                        };
                        (a.min(b), a.max(b))
                    }
                    None => (0, crate::level(&value)?),
                });
            }
            "facility" if value == "help" => {
                bu_sys::println!("Available facilities:\n{}", FACILITIES.join("\n"));
                return Err(Wrong::Said(0));
            }
            "facility" => {
                for word in value.split(',').filter(|word| !word.is_empty()) {
                    let known = FACILITIES.iter().position(|name| *name == word);
                    let known = known.map(|at| at as u32);
                    let number = || word.parse().ok().filter(|&number| number < 128);
                    let Some(known) = known.or_else(number) else {
                        let word = safe(word);
                        return fail(format!("Bad --facility= argument \"{word}\"."));
                    };
                    o.facilities.push(known);
                }
            }
            "grep" => pattern = Some(text()),
            "case-sensitive" => {
                sensitive = Some(if value.is_empty() {
                    true
                } else {
                    truth(&value).ok_or_else(|| {
                        let value = safe(&value);
                        Wrong::Says(format!(
                            "Bad --case-sensitive= argument \"{value}\": Invalid argument"
                        ))
                    })?
                })
            }
            "dmesg" => o.kernel = true,
            "output" if value == "help" => {
                let names = bu_sdjournal::FORMS.iter();
                names.for_each(|(name, _)| bu_sys::println!("{name}"));
                return Err(Wrong::Said(0));
            }
            "output" => {
                let mut forms = bu_sdjournal::FORMS.iter();
                let Some((_, form)) = forms.find(|(name, _)| *name == value) else {
                    return fail(format!("Unknown output format '{}'.", safe(&value)));
                };
                o.form = *form;
                // These are for programs, which want no hints.
                o.quiet |= matches!(
                    form,
                    Form::Export
                        | Form::Json
                        | Form::JsonPretty
                        | Form::JsonSse
                        | Form::JsonSeq
                        | Form::Cat
                );
            }
            "output-fields" => {
                let names = value.split(',').filter(|name| !name.is_empty());
                o.fields.extend(names.map(str::to_owned));
            }
            "truncate-newline" => o.first_line = true,
            "lines" => {
                o.lines = Some(crate::lines(&value)?);
                no_tail = false;
            }
            "no-tail" => no_tail = true,
            "reverse" => o.reverse = true,
            "follow" => o.follow = true,
            "show-cursor" => o.show_cursor = true,
            "utc" => o.utc = true,
            "catalog" => o.explain = true,
            "no-hostname" => o.no_host = true,
            "full" => o.cut = false,
            "no-full" => o.cut = true,
            "all" => o.all = true,
            "quiet" => o.quiet = true,
            "no-pager" => o.no_pager = true,
            "pager-end" => o.end = true,
            "interval" => {
                if bu_service::when::span(&value).is_none_or(|span| span <= 0) {
                    let value = safe(&value);
                    return fail(format!(
                        "Failed to parse sealing key change interval: {value}"
                    ));
                }
            }
            "verify-key" => {
                return fail(format!(
                    "{NAME}: no --verify-key: how the keys follow from it is not in the published \
                     format, so --verify checks that files are whole, and not their seals"
                ))
            }
            // Only --setup-keys asks for it.
            "force" => {}
            "fields" => o.what = Do::Fields,
            "field" => {
                o.what = Do::Values;
                o.field = text();
            }
            "list-boots" => o.what = Do::Boots,
            "list-invocations" => o.what = Do::Runs,
            "disk-usage" => o.what = Do::Usage,
            "header" => o.what = Do::Header,
            "verify" => o.what = Do::Verify,
            "list-namespaces" => o.what = Do::Namespaces,
            "list-catalog" => o.what = Do::ListCatalog,
            "dump-catalog" => o.what = Do::DumpCatalog,
            "update-catalog" => o.what = Do::UpdateCatalog,
            "setup-keys" => o.what = Do::Keys,
            "sync" => o.requests.push(daemon::Request::Sync),
            "flush" => o.requests.push(daemon::Request::Flush),
            "relinquish-var" => o.requests.push(daemon::Request::Relinquish),
            "smart-relinquish-var" => o.requests.push(daemon::Request::SmartRelinquish),
            "rotate" => o.requests.push(daemon::Request::Rotate),
            "vacuum-size" | "vacuum-files" | "vacuum-time" => {
                vacuum = true;
                if !o.limits.set(option.name, &value) {
                    let what = option.name.trim_start_matches("vacuum-");
                    let value = safe(&value);
                    return fail(format!("Failed to parse vacuum {what}: {value}"));
                }
            }
            _ => {}
        }
    }
    if let Some(name) = machine.filter(|name| name != ".host") {
        (o.root, o.container) = container(&name)?;
    }
    if (!o.requests.is_empty() || vacuum) && o.what == Do::Show {
        o.what = Do::Keep;
    }
    if let Some(root) = o.container.as_ref().filter(|_| o.what == Do::Keep) {
        // What removes files goes there itself, so that no link of the container leads it out.
        let there = bu_sys::change_directory(root.as_fd());
        if let Err(e) = there.and_then(|()| bu_sys::process::chroot(c".")) {
            return failed("Failed to go to the root of the machine", &e);
        }
        o.root = Some("/".into());
    }
    sources.dedup();
    if sources.len() > 1 {
        return fail("Please specify at most one of -D/--directory=, --file=, -M/--machine=, --root=, --image=.");
    }
    let since = o.since.zip(o.until);
    if since.is_some_and(|(since, until)| since > until) {
        return fail("--since= must be before --until=.");
    }
    let starts = [
        o.since.is_some(),
        o.cursor.is_some(),
        o.after.is_some(),
        o.cursor_file.is_some(),
    ];
    if starts.iter().filter(|&&given| given).count() > 1 {
        return fail(
            "Please specify only one of --since=, --cursor=, --cursor-file=, and --after-cursor=.",
        );
    }
    if o.follow && matches!(o.lines, Some(Lines::First(_))) {
        return fail(crate::FIRST);
    }
    if o.follow && o.reverse {
        return fail("Please specify either --reverse or --follow, not both.");
    }
    if (o.boot.is_some() || o.what == Do::Boots) && o.merge {
        return fail("Using --boot or --list-boots with --merge is not supported.");
    }
    o.words = parsed
        .operands
        .iter()
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let takes = matches!(o.what, Do::Show | Do::ListCatalog | Do::DumpCatalog);
    if let Some(word) = o.words.first().filter(|_| !takes) {
        return fail(format!(
            "Extraneous arguments starting with '{}'",
            safe(word)
        ));
    }
    if let Some(pattern) = pattern {
        let icase = !sensitive.unwrap_or_else(|| pattern.chars().any(char::is_uppercase));
        o.pattern = Some(crate::regex(&pattern, icase)?);
        // The last ones are looked for from the end, and shown as they are found.
        let last = matches!(o.lines, Some(Lines::Last(_)));
        o.reverse |= last && !o.follow;
    }
    if no_tail {
        o.lines = None;
    } else if o.follow && o.lines.is_none() {
        o.lines = Some(Lines::Last(10));
    }
    if o.end {
        // The pager is to begin near the end, and not to read years before it.
        o.lines = o.lines.or(Some(Lines::Last(1000)));
        if !boots && !o.merge {
            o.boot = Some(String::new());
        }
    }
    Ok(o)
}

pub fn main(args: &[OsString]) -> Did<u8> {
    let o = options(args)?;
    let done = run(&o);
    match done {
        Err(Error::Says(wrong)) => Err(wrong),
        Err(Error::Output(e)) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
        Err(Error::Output(e)) => fail(format!("{NAME}: {}", bu_sys::errno::reason(&e))),
        Ok(status) => Ok(status),
    }
}

/// What ends the command early.
enum Error {
    Says(Wrong),
    /// Nobody takes the output, or it has no room.
    Output(io::Error),
}
impl From<Wrong> for Error {
    fn from(wrong: Wrong) -> Self {
        Self::Says(wrong)
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Output(e)
    }
}

impl Options {
    fn root(&self) -> &Path {
        self.root.as_deref().unwrap_or(Path::new("/"))
    }
    fn places(&self) -> Places {
        let me = bu_sys::user_ids().1;
        // The programs of system users write to the system's own files.
        let real = me >= 1000;
        Places {
            folder: self.folder.clone(),
            root: self.root().to_owned(),
            merge: self.merge,
            namespace: self.namespace.clone(),
            which: Which {
                system: self.system || self.user && !real,
                user: Some(me).filter(|_| self.user && real),
            },
        }
    }
    /// Whether this is about the system that runs.
    fn here(&self) -> bool {
        self.folder.is_none() && self.root.is_none() && self.files.is_empty()
    }
    fn page(&self, write: impl FnOnce(&mut dyn io::Write) -> io::Result<()>) -> io::Result<()> {
        bu_page::show_from(!self.no_pager, self.end, write)
    }
    fn json(&self) -> bool {
        matches!(
            self.form,
            Form::Json | Form::JsonPretty | Form::JsonSse | Form::JsonSeq
        )
    }
}

fn run(o: &Options) -> Result<u8, Error> {
    match o.what {
        Do::Keys => {
            fail::<u8>(format!(
                "{NAME}: no --setup-keys: how sealing keys are made is not in the published format"
            ))?;
        }
        Do::ListCatalog | Do::DumpCatalog => return catalog::list(o),
        Do::UpdateCatalog => {
            if !o.quiet {
                bu_sys::eprintln!(
                    "{NAME}: nothing to build: this one reads the files of the catalog themselves"
                );
            }
            return Ok(0);
        }
        Do::Namespaces => return lists::namespaces(o),
        _ => {}
    }
    daemon::ask(o)?;
    if o.what == Do::Keep && o.limits.none() {
        return Ok(0);
    }
    let mut journal = open(o)?;
    let status = match o.what {
        Do::Keep => keep::clean(o)?,
        Do::Usage => lists::usage(&mut journal),
        Do::Header => lists::header(o, &mut journal)?,
        Do::Verify => lists::verify(&mut journal),
        Do::Fields => lists::fields(o, &mut journal)?,
        Do::Values => lists::values(o, &mut journal)?,
        Do::Boots => lists::boots(o, &mut journal)?,
        Do::Runs => lists::runs(o, &mut journal)?,
        _ => show::messages(o, &mut journal)?,
    };
    Ok(status)
}

/// Opens what is asked for, and tells of what cannot be read.
fn open(o: &Options) -> Did<Journal> {
    let mut journal = if o.files.is_empty() {
        match o.places().open() {
            Ok(journal) => journal,
            Err(e) => {
                let folder = o.folder.as_deref().unwrap_or(o.root());
                let folder = shown(folder);
                return failed(&format!("Failed to open {folder}"), &e);
            }
        }
    } else {
        let mut journal = Journal::new();
        for pattern in &o.files {
            for path in filter::paths(pattern) {
                journal.add(&path);
            }
            // One that somebody names has to be there.
            if let Some(path) = journal.denied.first() {
                let path = shown(path);
                return fail(format!("Failed to open files: {path}: Permission denied"));
            }
            if let Some((path, e)) = journal.wrong.first() {
                let path = shown(path);
                return fail(format!("Failed to open files: {path}: {}", reason(e)));
            }
            if journal.is_empty() || filter::paths(pattern).is_empty() {
                return fail("Failed to open files: No such file or directory");
            }
        }
        journal
    };
    for (path, e) in journal.wrong.drain(..) {
        let path = shown(&path);
        bu_sys::eprintln!("{NAME}: {path} is left out: {}", reason(&e));
    }
    if journal.denied.is_empty() {
        if journal.is_empty() && !o.quiet {
            bu_sys::eprintln!("No journal files were found.");
        }
    } else if journal.is_empty() {
        if !o.quiet {
            bu_sys::eprintln!(
                "Hint: Users in the groups 'adm' and 'systemd-journal' can read all messages."
            );
        }
        return fail("No journal files were opened due to insufficient permissions.");
    } else if !o.quiet && !o.user {
        bu_sys::eprintln!(
            "Hint: You are currently not seeing messages from other users and the system."
        );
        bu_sys::eprintln!(
            "      Users in the groups 'adm' and 'systemd-journal' can see all messages."
        );
        bu_sys::eprintln!("      Pass -q to turn off this notice.");
    }
    Ok(journal)
}

fn reason(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(_) => bu_sys::errno::reason(e),
        None => e.to_string(),
    }
}
