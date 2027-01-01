//! mount(8), fstab(5), and mount(2).
#![forbid(unsafe_code)]
mod attach;
mod image;
mod options;
mod request;
use bu_diag::Diagnostics;
use bu_mount::Mount;
use bu_opt::{Arg, Parsed, Spec};
use bu_probe::tags;
use options::{Mode, Options, BIND, MOVE, REMOUNT};
use request::{already_mounted, canonical, Failure, Manner, Request};
use std::{
    cell::LazyCell,
    collections::HashSet,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
};
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("test-opts", Some('O'), Arg::Required),
    Spec::new("options", Some('o'), Arg::Required),
    Spec::new("options-mode", None, Arg::Required),
    Spec::new("options-source", None, Arg::Required),
    Spec::new("options-source-force", None, Arg::Flag),
    Spec::new("source", None, Arg::Required),
    Spec::new("target", None, Arg::Required),
    Spec::new("target-prefix", None, Arg::Required),
    Spec::new("label", Some('L'), Arg::Required),
    Spec::new("uuid", Some('U'), Arg::Required),
    Spec::new("bind", Some('B'), Arg::Flag),
    Spec::new("rbind", Some('R'), Arg::Flag),
    Spec::new("move", Some('M'), Arg::Flag),
    Spec::new("make-shared", None, Arg::Flag),
    Spec::new("make-slave", None, Arg::Flag),
    Spec::new("make-private", None, Arg::Flag),
    Spec::new("make-unbindable", None, Arg::Flag),
    Spec::new("make-rshared", None, Arg::Flag),
    Spec::new("make-rslave", None, Arg::Flag),
    Spec::new("make-rprivate", None, Arg::Flag),
    Spec::new("make-runbindable", None, Arg::Flag),
    Spec::new("mkdir", Some('m'), Arg::Optional),
    Spec::new("onlyonce", None, Arg::Flag),
    Spec::new("namespace", Some('N'), Arg::Required),
    Spec::new("map-users", None, Arg::Required),
    Spec::new("map-groups", None, Arg::Required),
    Spec::new("fake", Some('f'), Arg::Flag),
    Spec::new("", Some('s'), Arg::Flag),
    Spec::new("fork", Some('F'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("show-labels", Some('l'), Arg::Flag),
    Spec::new("fstab", Some('T'), Arg::Required),
    Spec::new("read-only", Some('r'), Arg::Flag),
    Spec::new("ro", None, Arg::Flag),
    Spec::new("read-write", None, Arg::Flag),
    Spec::new("rw", Some('w'), Arg::Flag),
    Spec::new("internal-only", Some('i'), Arg::Flag),
    Spec::new("no-canonicalize", Some('c'), Arg::Flag),
    Spec::new("no-mtab", Some('n'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: mount [-l] [-t TYPE]
       mount -a [-t TYPE] [-O OPTIONS]
       mount [OPTION]... SOURCE | TARGET
       mount [OPTION]... SOURCE TARGET
       mount --make-... TARGET
With no operands, list mounted filesystems.
  -l, --show-labels  Add labels to the list
  -a, --all          Attach automatic entries from fstab
  -F, --fork         With -a, attach them all at once
  -O, --test-opts LIST  With -a, only entries that have these options
  -T, --fstab FILE   Read this configuration instead
  -t, --types LIST   Set the type or filter the table
  -o, --options LIST  Set comma-separated flags and filesystem options
      --options-mode HOW  Combine them with those in fstab: ignore the ones in
                     fstab, append those, prepend those (the default), or
                     replace the given ones with those
      --options-source LIST  Look in fstab, mtab, or both, or in neither
                     (disable)
      --options-source-force  Look even when both operands are given
      --source SOURCE  Name the source: a device, LABEL=, UUID=, or a path
  -L, --label LABEL  The same as --source LABEL=LABEL
  -U, --uuid UUID    The same as --source UUID=UUID
      --target DIR   Name the mount point
      --target-prefix DIR  Put every mount point below DIR
  -m, --mkdir[=MODE]  Make the mount point if it is missing
  -B, --bind         Attach an existing file or directory elsewhere
  -R, --rbind        The same, with everything mounted below it
  -M, --move         Relocate a mount
      --make-shared, --make-slave, --make-private, --make-unbindable
                     Change how a mount passes on mounts below it
      --make-rshared, --make-rslave, --make-rprivate, --make-runbindable
                     The same for every mount below it too
      --onlyonce     Refuse what is already mounted there
      --map-users FROM:TO:COUNT, --map-groups FROM:TO:COUNT
                     Show the owners FROM and up as TO and up, or as the user
                     namespace that a path names has them
  -r, --read-only, --ro  Request read-only access
  -w, --rw, --read-write  Request writable access
  -N, --namespace NS  Work in the mount namespace of a process ID or a file
  -i, --internal-only  Do not run /sbin/mount.TYPE
  -s                 Have the helper let unknown options pass
  -c, --no-canonicalize  Keep operand paths as given
  -f, --fake         Plan without changing the mount table
  -n, --no-mtab      Write no /etc/mtab, as in any case
  -v, --verbose      Describe each action
  -h, --help         Show this guide
  -V, --version      Show the version
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("mount");
    // What /etc/fstab lets an ordinary user do is not known here, so the system decides with the
    // rights of the caller alone.
    if let Err(e) = bu_sys::rights::refuse() {
        return diag.error(e, 1);
    }
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    for group in [&["bind", "move", "rbind"], &["label", "uuid", "source"]] {
        let given = |name: &&&str| p.options.iter().any(|o| o.name == **name);
        if group.iter().filter(given).count() > 1 {
            let group = group.join(" --");
            return diag.error(format_args!("mutually exclusive arguments: --{group}"), 1);
        }
    }
    let maps = |o: &&bu_opt::OptionValue<'_>| o.name.starts_with("map-");
    let mut maps = p.options.iter().filter(maps).filter_map(|o| o.value);
    if maps.clone().count() > 1 && maps.any(|v| v.as_bytes().starts_with(b"/")) {
        return diag.usage("bad usage", 1);
    }
    let Some(plan) = Plan::new(&p) else {
        return diag.usage("bad usage", 1);
    };
    let mut out = bu_sys::stdout();
    match plan.run(&mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

fn say(text: &[u8]) {
    // Some have several lines.
    let lines: Vec<_> = text.split(|&b| b == b'\n').map(safe).collect();
    let _ = io::stderr().write_all(&[b"mount: ", &lines.join(&b'\n')[..], b"\n"].concat());
}

/// A name for a terminal, with a question mark for each control character. Anyone may have
/// chosen those of the mounts.
fn safe(name: &[u8]) -> Vec<u8> {
    let safe = |&b: &u8| if b.is_ascii_control() { b'?' } else { b };
    name.iter().map(safe).collect()
}

/// Report a failure, and give the status it ends in.
fn status(result: Result<(), Failure>) -> u8 {
    match result {
        Ok(()) => 0,
        Err(Failure::Helper(status)) => status,
        Err(Failure::Absent) => 0,
        Err(Failure::Said(status, text)) => {
            say(&text);
            status
        }
        Err(Failure::Other(e)) => {
            Diagnostics("mount").error(bu_diag::file_error(&e), 32);
            32
        }
    }
}

/// The current mounts, or the table that stands in for them in a test.
fn listing() -> io::Result<Vec<Mount>> {
    match std::env::var_os("LIBMOUNT_MTAB") {
        Some(path) => bu_mount::read(&path, true),
        None => bu_mount::mounts(),
    }
}

struct Plan<'a> {
    p: &'a Parsed<'a>,
    types: Option<&'a OsStr>,
    source: Option<OsString>,
    target: Option<OsString>,
    /// A lone operand, which may name either.
    either: Option<&'a OsStr>,
    mode: Mode,
    /// Whether to look in fstab, and at what is mounted.
    tables: (bool, bool),
}

impl<'a> Plan<'a> {
    /// `None` when the options or operands do not make sense.
    fn new(p: &'a Parsed<'a>) -> Option<Self> {
        let val = |key: &str| {
            let mut all = p.options.iter().rev();
            all.find(|o| o.name == key).and_then(|o| o.value)
        };
        let tag = |name: &str, value: &OsStr| {
            let mut source = OsString::from(name);
            source.push(value);
            source
        };
        let mut source = val("source")
            .map(OsStr::to_owned)
            .or_else(|| val("label").map(|v| tag("LABEL=", v)))
            .or_else(|| val("uuid").map(|v| tag("UUID=", v)));
        let mut target = val("target").map(OsStr::to_owned);
        let mut either = None;
        match (&p.operands[..], source.is_some(), target.is_some()) {
            ([], ..) => {}
            ([one], true, false) => target = Some(one.into()),
            ([one], false, true) => source = Some(one.into()),
            ([one], false, false) => either = Some(*one),
            ([from, to], false, false) => (source, target) = (Some(from.into()), Some(to.into())),
            // -a goes by the table alone.
            _ if p.options.iter().any(|o| o.name == "all") => {}
            _ => return None,
        }
        let mode = match val("options-mode").map(OsStr::as_bytes) {
            Some(b"ignore") => Mode::Ignore,
            Some(b"append") => Mode::Append,
            None | Some(b"prepend") => Mode::Prepend,
            Some(b"replace") => Mode::Replace,
            _ => return None,
        };
        let mut tables = (true, true);
        if let Some(list) = val("options-source") {
            tables = (false, false);
            for word in list.as_bytes().split(|&b| b == b',') {
                match word {
                    b"fstab" => tables.0 = true,
                    b"mtab" => tables.1 = true,
                    b"disable" => {}
                    _ => return None,
                }
            }
        }
        let plan = Self {
            p,
            types: val("types"),
            source,
            target,
            either,
            mode,
            tables,
        };
        let makes = p.options.iter().any(|o| o.name.starts_with("make-"));
        let bare = plan.source.is_none() && plan.target.is_none() && either.is_none();
        (!(makes && bare)).then_some(plan)
    }

    fn has(&self, key: &str) -> bool {
        self.p.options.iter().any(|o| o.name == key)
    }

    fn value(&self, key: &str) -> Option<&'a OsStr> {
        let mut all = self.p.options.iter().rev();
        all.find(|o| o.name == key).and_then(|o| o.value)
    }

    fn matches(&self, kind: &OsStr) -> bool {
        self.types.is_none_or(|t| bu_mount::matches(t, kind))
    }

    fn options(&self, base: &OsStr) -> Options {
        Options::parse(self.p, base, self.mode)
    }

    fn given(&self) -> Options {
        Options::parse(self.p, OsStr::new(""), Mode::Ignore)
    }

    fn run(&self, out: &mut impl Write) -> io::Result<u8> {
        let namespace = self.value("namespace");
        // A helper runs where mount came from.
        let home = namespace.and_then(|_| std::fs::File::open("/proc/self/ns/mnt").ok());
        if let Some(namespace) = namespace {
            if let Err((file, e)) = bu_mount::enter(namespace) {
                let what = b"failed to set target namespace to ";
                let error = bu_diag::file_error(&e);
                say(&[what, file.as_bytes(), b": ", error.as_bytes()].concat());
                return Ok(2);
            }
        }
        let manner = Manner {
            fake: self.has("fake"),
            literal: self.has("no-canonicalize"),
            once: self.has("onlyonce"),
            internal: self.has("internal-only"),
            quoted: self.has("label") || self.has("uuid"),
            verbose: self.has("verbose") && !self.has("all"),
            prefix: self.value("target-prefix"),
            loud: self.has("verbose"),
            sloppy: self.has(""),
            no_table: self.has("no-mtab"),
            namespace: namespace.map(|name| (home, name)),
        };
        if self.has("all") {
            if self.given().flags & (REMOUNT | BIND) == REMOUNT {
                return self.remount_all(&manner, out);
            }
            return self.all(&manner, out);
        }
        let nothing = OsStr::new("");
        match (&self.source, &self.target, self.either) {
            (None, None, None) => return self.list(out),
            (Some(source), Some(target), _) if !self.has("options-source-force") => {
                let opts = self.given();
                let plain = opts.flags & (BIND | MOVE | REMOUNT) == 0;
                let request = Request {
                    source,
                    target,
                    kind: self.types.unwrap_or(nothing),
                    typed: self.types.is_some(),
                    propagation_only: plain
                        && !opts.propagation.is_empty()
                        && self.types.is_none()
                        && source == "none",
                    opts,
                };
                return go(&request, &manner, out);
            }
            (None, target, either) => {
                let opts = self.given();
                let makes = |o: &bu_opt::OptionValue<'_>| o.name.starts_with("make-");
                if opts.flags & (BIND | MOVE | REMOUNT) == 0 && self.p.options.iter().any(makes) {
                    let request = Request {
                        source: OsStr::new("none"),
                        target: target.as_deref().or(either).unwrap_or(nothing),
                        kind: nothing,
                        typed: false,
                        opts,
                        propagation_only: true,
                    };
                    return go(&request, &manner, out);
                }
            }
            _ => {}
        }
        self.one(&manner, out)
    }

    fn list(&self, out: &mut impl Write) -> io::Result<u8> {
        let live = std::env::var_os("LIBMOUNT_MTAB").is_none();
        for mut m in listing()? {
            let device = m.source.clone();
            if let Some(file) = image::listed(&device).filter(|_| live) {
                m.source = file;
            }
            let kind = if m.kind == "ufs" && m.source.as_bytes().starts_with(b"//") {
                OsStr::new("smb")
            } else {
                &m.kind
            };
            if !self.matches(kind) {
                continue;
            }
            let label = if self.has("show-labels") {
                tags::of(&device, "LABEL").filter(|label| !label.is_empty())
            } else {
                None
            };
            let label = label.map_or_else(Vec::new, |l| [b" [", &l[..], b"]"].concat());
            let line = [
                m.source.as_bytes(),
                b" on ",
                m.target.as_bytes(),
                b" type ",
                kind.as_bytes(),
                b" (",
                m.options.as_bytes(),
                b")",
                &label,
            ]
            .concat();
            out.write_all(&[&safe(&line)[..], b"\n"].concat())?;
        }
        Ok(0)
    }

    /// The rows of fstab. A missing /etc/fstab is an empty one if `lenient`.
    fn configured(&self, lenient: bool) -> io::Result<Vec<Mount>> {
        if !self.tables.0 {
            return Ok(Vec::new());
        }
        let named = self.p.options.iter().filter(|o| o.name == "fstab");
        let mut files: Vec<OsString> = named.filter_map(|o| o.value).map(Into::into).collect();
        let mut standard = false;
        if files.is_empty() {
            files.push(std::env::var_os("LIBMOUNT_FSTAB").unwrap_or_else(|| {
                standard = true;
                "/etc/fstab".into()
            }));
        }
        let mut rows = Vec::new();
        for file in &files {
            let failed = |e| {
                let (path, e) = (file.to_string_lossy(), bu_diag::file_error(&e));
                io::Error::other(format!("{path}: failed to parse: {e}"))
            };
            for path in tables_below(file).map_err(failed)? {
                let mut ignored = |line| {
                    let text = format!(": parse error at line {line} -- ignored");
                    // A file of a directory goes by its name alone.
                    let shown = path.strip_prefix(file).ok().filter(|p| *p != Path::new(""));
                    let shown = shown.unwrap_or(&path).as_os_str();
                    say(&[shown.as_bytes(), text.as_bytes()].concat());
                };
                match bu_mount::read_fstab_with(path.as_os_str(), &mut ignored) {
                    Err(e) if lenient && standard && e.kind() == io::ErrorKind::NotFound => {}
                    all => rows.extend(all.map_err(failed)?),
                }
            }
        }
        Ok(rows)
    }

    /// The row that the operands name. A mount point counts before a source, and a name as it is
    /// written before one that a link or a tag leads to. With both, it is the first row that fits,
    /// in whatever way.
    fn named<'r>(&self, rows: impl Iterator<Item = &'r Mount> + Clone) -> Option<&'r Mount> {
        let find = |tests: &[Test<'_>]| {
            tests
                .iter()
                .find_map(|test| rows.clone().find(|row| test(row)))
        };
        match (self.either, self.source.as_deref(), self.target.as_deref()) {
            (Some(name), ..) => {
                find(&self.targets(name)).or_else(|| find(&self.sources(name, false)))
            }
            (_, Some(from), Some(to)) => {
                let (from, to) = (self.sources(from, true), self.targets(to));
                let both = |row: &Mount| from.iter().any(|t| t(row)) && to.iter().any(|t| t(row));
                rows.clone().find(|row| both(row))
            }
            (_, Some(name), None) => find(&self.sources(name, false)),
            (_, None, Some(name)) => find(&self.targets(name)),
            _ => None,
        }
    }

    /// The ways in which the mount point of a row is this one, the closest first. Looking where a
    /// name leads can hang on a server that is away, so that waits until a test needs it.
    fn targets<'n>(&self, name: &'n OsStr) -> Vec<Test<'n>> {
        let literal = self.has("no-canonicalize");
        let own = std::path::absolute(name).unwrap_or_default();
        let mut tests: Vec<Test<'n>> = vec![
            Box::new(move |row| Path::new(name) == Path::new(&row.target)),
            Box::new(move |row| own == Path::new(&row.target)),
        ];
        if !literal {
            let full = Rc::new(LazyCell::new(move || canonical(name)));
            let own = full.clone();
            tests.push(Box::new(move |row| {
                Path::new(&**own) == Path::new(&row.target)
            }));
            tests.push(Box::new(move |row| **full == canonical(&row.target)));
        }
        tests
    }

    /// The same for its source. A source such as none or tmpfs is no file, and next to a mount
    /// point (`pair`) no name leads there either. That goes by the type alone.
    fn sources<'n>(&self, name: &'n OsStr, pair: bool) -> Vec<Test<'n>> {
        let mut tests: Vec<Test<'n>> = vec![
            Box::new(move |row| name == row.source),
            Box::new(move |row| {
                image::is_named_by_path(&row.kind) && slashes(name).eq(slashes(&row.source))
            }),
        ];
        if !self.has("no-canonicalize") {
            let real = |name: &OsStr| Path::new(name).canonicalize().ok();
            let full = Rc::new(LazyCell::new(move || {
                tags::device(name).or_else(|| real(name))
            }));
            let (own, other) = (full.clone(), full.clone());
            tests.push(Box::new(move |row| {
                (!pair || image::follows_links(&row.kind))
                    && (**own).as_deref().map(Path::as_os_str) == Some(&row.source)
            }));
            tests.push(Box::new(move |row| {
                other.is_some() && tags::device(&row.source) == **other
            }));
            tests.push(Box::new(move |row| {
                image::follows_links(&row.kind) && full.is_some() && real(&row.source) == **full
            }));
        }
        tests
    }

    /// Fill in what is missing from fstab, or from the mounts for a remount. A remount is one
    /// of what is there, whatever type the command line has, as in the reference. Otherwise one
    /// type there takes the place of that in fstab, and a list or no... does not count.
    fn one(&self, manner: &Manner<'_>, out: &mut impl Write) -> io::Result<u8> {
        let remount = self.given().flags & REMOUNT != 0;
        let typed = self.types.filter(|kind| {
            let kind = kind.as_bytes();
            !remount && !kind.contains(&b',') && !kind.starts_with(b"no")
        });
        if let Some(row) = self.named(self.configured(remount)?.iter()) {
            let request = Request {
                source: &row.source,
                target: &row.target,
                kind: typed.unwrap_or(&row.kind),
                typed: typed.is_some(),
                opts: self.options(&row.options),
                propagation_only: false,
            };
            return go(&request, manner, out);
        }
        if remount && self.tables.1 {
            let live = if manner.fake {
                listing()?
            } else {
                bu_mount::mounts()?
            };
            if let Some(m) = self.named(live.iter().rev()) {
                let request = Request {
                    source: &m.source,
                    target: &m.target,
                    kind: &m.kind,
                    typed: false,
                    opts: self.options(&kept(m)),
                    propagation_only: false,
                };
                return go(&request, manner, out);
            }
        }
        // Without a table, the kernel still knows what is mounted there.
        if remount {
            if let Some(target) = self.target.as_deref().or(self.either) {
                let request = Request {
                    source: OsStr::new("none"),
                    target,
                    kind: OsStr::new(""),
                    typed: false,
                    opts: self.given(),
                    propagation_only: false,
                };
                return go(&request, manner, out);
            }
        }
        // The reference names /etc/fstab here even when -T chose the table.
        let (name, what): (&OsStr, &[u8]) = match (&self.source, &self.target, self.either) {
            (None, Some(target), _) => (target, b"mount point "),
            (Some(source), None, _) => (source, b"mount source "),
            (_, target, either) => (target.as_deref().or(either).unwrap_or_default(), b""),
        };
        let mut text = [name.as_bytes(), b": can't find ", what].concat();
        if self.source.is_some() && self.target.is_none() {
            text.extend([name.as_bytes(), b" "].concat());
        }
        text.extend(b"in /etc/fstab.");
        say(&text);
        Ok(1)
    }

    /// Remount everything that is mounted and that -t and -O leave in.
    fn remount_all(&self, manner: &Manner<'_>, out: &mut impl Write) -> io::Result<u8> {
        let configured = self.configured(true)?;
        let (mut fine, mut failed) = (false, false);
        for m in &bu_mount::mounts()? {
            let wanted = self
                .value("test-opts")
                .is_none_or(|list| bu_mount::options_match(list.as_bytes(), m.options.as_bytes()));
            let note = if !wanted || !self.matches(&m.kind) {
                "ignored"
            } else {
                let row = configured.iter().find(|row| row.target == m.target);
                let request = Request {
                    source: &m.source,
                    target: &m.target,
                    kind: &m.kind,
                    typed: false,
                    opts: self.options(&row.map_or_else(|| kept(m), |row| row.options.clone())),
                    propagation_only: false,
                };
                if status(request.perform(manner, out)) != 0 {
                    failed = true;
                    continue;
                }
                fine = true;
                "successfully remounted"
            };
            self.report(&m.target, note, out)?;
        }
        Ok(outcome(failed, fine))
    }

    /// The line of -a and -v for one mount point.
    fn report(&self, target: &OsStr, note: &str, out: &mut impl Write) -> io::Result<()> {
        if self.has("verbose") {
            out.write_all(&safe(target.as_bytes()))?;
            let width = 25usize.saturating_sub(target.len());
            writeln!(out, "{:width$}: {note}", "")?;
        }
        Ok(())
    }

    fn all(&self, manner: &Manner<'_>, out: &mut impl Write) -> io::Result<u8> {
        let configured = self.configured(true)?;
        let active = if !manner.fake && !configured.is_empty() {
            bu_mount::mounts()?
        } else {
            Vec::new()
        };
        let (mut fine, mut failed) = (false, false);
        let mut done = HashSet::new();
        let mut forked = Vec::new();
        for row in &configured {
            let request = Request {
                source: &row.source,
                target: &row.target,
                kind: &row.kind,
                typed: false,
                opts: self.options(&row.options),
                propagation_only: false,
            };
            let wanted = self.value("test-opts").is_none_or(|list| {
                bu_mount::options_match(list.as_bytes(), row.options.as_bytes())
            });
            let key = (row.source.clone(), canonical(&manner.target(&row.target)));
            let known = || {
                already_mounted(&active, &key.0, &key.1, request.opts.flags)
                    || request.is_image_on(&key.1, &active)
            };
            let note =
                if request.opts.noauto || row.kind == "swap" || !wanted || !self.matches(&row.kind)
                {
                    "ignored"
                } else if done.contains(&key) || known() {
                    "already mounted"
                } else if request.opts.nofail && is_missing(&row.source) {
                    // This counts as a mount that worked.
                    fine = true;
                    continue;
                } else if self.has("fork") {
                    done.insert(key);
                    forked.push(request);
                    "mount successfully forked"
                } else {
                    let result = request.perform(manner, out);
                    // One without its device counts as a mount that worked.
                    let absent = matches!(result, Err(Failure::Absent));
                    let worked = status(result) == 0;
                    fine |= worked;
                    failed |= !worked;
                    if absent || !worked {
                        continue;
                    }
                    done.insert(key);
                    "successfully mounted"
                };
            self.report(&row.target, note, out)?;
        }
        out.flush()?;
        // The caller holds the lock of standard output, which a thread must not wait
        // for, not even to flush it for a helper. So this thread writes for them.
        std::thread::scope(|scope| {
            let started: Vec<_> = forked
                .iter()
                .map(|r| {
                    scope.spawn(|| {
                        let mut said = Vec::new();
                        (status(r.perform(manner, &mut said)) == 0, said)
                    })
                })
                .collect();
            for one in started {
                let (worked, said) = one.join().unwrap_or_default();
                fine |= worked;
                failed |= !worked;
                out.write_all(&said)?;
            }
            out.flush()
        })?;
        // Breenix's /etc/shares table belongs to the SMB helper, which reports
        // its own lines and failures.
        #[cfg(target_os = "breenix")]
        if self.value("fstab").is_none()
            && !manner.fake
            && !manner.internal
            && self.matches(OsStr::new("smb"))
        {
            match request::smb_helper(&[OsStr::new("--mount-all")], out) {
                Ok(()) => {}
                // The helper prints its own diagnostics; a helper that could not
                // start has printed nothing.
                Err(e) => {
                    if let Failure::Other(e) = e {
                        let helper = request::SMB_HELPER;
                        say(format!("{helper}: {}", bu_diag::file_error(&e)).as_bytes());
                    }
                    return Ok(1);
                }
            }
        }
        Ok(outcome(failed, fine))
    }
}

/// The parts of a source between its slashes. A server's HOST:/DIR and HOST:/DIR/ have the same.
fn slashes(name: &OsStr) -> impl Iterator<Item = &[u8]> {
    let parts = name.as_bytes().split(|&b| b == b'/');
    // One at the start tells a path from a name.
    let first = name.as_bytes().starts_with(b"/").then_some(&b"/"[..]);
    first.into_iter().chain(parts.filter(|part| !part.is_empty()))
}

/// Whether a row of a table is the one that is looked for.
type Test<'n> = Box<dyn Fn(&Mount) -> bool + 'n>;

/// The status of -a.
fn outcome(failed: bool, fine: bool) -> u8 {
    match (failed, fine) {
        (false, _) => 0,
        (true, false) => 32,
        (true, true) => 64,
    }
}

/// What a remount keeps of a mount: its own options, and ro if the filesystem is
/// read-only. Its mapping stays by itself, and idmapped is no option.
fn kept(m: &Mount) -> OsString {
    let words = m.vfs.as_bytes().split(|&b| b == b',');
    let words: Vec<_> = words.filter(|&word| word != b"idmapped").collect();
    let mut options = words.join(&b',');
    let read_only = m
        .super_options
        .as_bytes()
        .split(|&b| b == b',')
        .any(|o| o == b"ro");
    if read_only && options.starts_with(b"rw") {
        options[1] = b'o';
    }
    OsStr::from_bytes(&options).to_owned()
}

/// The files that an fstab stands for: itself, or those of a directory. Nothing else is one,
/// so that a disk after -T is not read as a list of what to mount.
fn tables_below(path: &OsStr) -> io::Result<Vec<PathBuf>> {
    let path = Path::new(path);
    if !path.is_dir() {
        if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
            return Err(io::Error::other("not a regular file"));
        }
        return Ok(vec![path.into()]);
    }
    let names = bu_mount::order::tables(path)?;
    Ok(names.into_iter().map(|name| path.join(name)).collect())
}

/// Do one mount, unless its device is missing and may be.
fn go(request: &Request<'_>, manner: &Manner<'_>, out: &mut impl Write) -> io::Result<u8> {
    if request.opts.nofail && is_missing(request.source) {
        return Ok(0);
    }
    Ok(status(request.perform(manner, out)))
}

/// A tag that names no device, which nofail lets pass. A path is tried first.
fn is_missing(source: &OsStr) -> bool {
    tags::split(source).is_some() && tags::device(source).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_no_fstab() {
        assert!(tables_below(OsStr::new("/dev/null")).is_err());
    }

    /// As Debian's mount chose, with a helper that showed the options it got.
    #[test]
    fn two_operands_name_the_first_row_that_fits() {
        let dir = std::env::temp_dir().join(format!("mount-rows-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("to")).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("disk"), "").unwrap();
        std::os::unix::fs::symlink("disk", dir.join("link")).unwrap();
        let path = |name: &str| dir.join(name).into_os_string();
        let chosen = |kind: &str, names: [&str; 2], args: &[&OsStr]| {
            let rows = names.map(|name| Mount {
                source: path(name),
                target: path("to"),
                kind: kind.into(),
                ..Mount::default()
            });
            let args = Vec::from_iter(args.iter().map(|arg| arg.to_os_string()));
            let p = bu_opt::getopt_native(OPTIONS, &args).ok().unwrap();
            let plan = Plan::new(&p).unwrap();
            let row = plan.named(rows.iter()).unwrap();
            rows.iter().position(|other| std::ptr::eq(other, row))
        };
        let (disk, link, to) = (path("disk"), path("link"), path("to"));
        let rows = ["link", "disk"];
        assert_eq!(chosen("ext4", rows, &[&disk, &to]), Some(0));
        assert_eq!(chosen("tmpfs", rows, &[&disk, &to]), Some(1));
        assert_eq!(
            chosen("ext4", rows, &[OsStr::new("-c"), &disk, &to]),
            Some(1)
        );
        let source = OsStr::new("--source");
        assert_eq!(chosen("ext4", rows, &[source, &disk]), Some(1));
        let rows = ["disk", "link"];
        assert_eq!(chosen("ext4", rows, &[&link, &to]), Some(0));
        assert_eq!(chosen("tmpfs", rows, &[&link, &to]), Some(1));
        let followed = ["ext4", "fuseblk", "fuse.bindfs", "fuse.NAME", "ceph", "unheard"];
        let literal = ["tmpfs", "overlay", "nfs", "nfs4", "cifs", "fuse", "fuse.sshfs"];
        for (kinds, row) in [(&followed[..], Some(0)), (&literal[..], Some(1))] {
            for kind in kinds {
                assert_eq!(chosen(kind, rows, &[&link, &to]), row, "{kind}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn help_lists_every_option() {
        assert!(bu_opt::unlisted(OPTIONS, HELP).is_empty());
    }
}
