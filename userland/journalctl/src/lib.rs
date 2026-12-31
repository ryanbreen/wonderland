//! journalctl(1) over the logs of Breenix: /var/log has the kernel's messages, the output of each
//! service, and what programs sent to syslogd, and this shows them as one journal, with the options
//! and the layout of systemd's command. Where systemd runs, or a folder has files of its journal, it
//! reads those.
#![forbid(unsafe_code)]
use bu_journal::{Entry, Format, Journal};
use bu_opt::{Arg, Spec};
use bu_pcre::Regex;
use bu_time::Zone;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};
use systemd::Limits;

mod cursors;
mod keep;
mod output;
mod systemd;

const NAME: &str = "journalctl";
const HELP: &str = "\
Usage: journalctl [OPTION]... [FIELD=VALUE]...
Show the logs of the system in the order in which they were written: the messages of
the kernel, the output of the services, and what programs sent to syslogd.

Which messages:
  -u, --unit=NAME          of a service, as sshd or sshd.service, or of a pattern
  -t, --identifier=NAME    with this name before the text, which its sender chose
  -T, --exclude-identifier=NAME  without this name
  -k, --dmesg              of the kernel, since the system started
  -b, --boot[=WHICH]       since the system started, or of the start -1, -2, or an ID
  -S, --since=TIME         not older: '2026-12-29 10:00', today, '1h ago', -5min, @SECONDS
  -U, --until=TIME         older than this
  -p, --priority=LEVEL     of this level and those above: emerg, alert, crit, err,
                           warning, notice, info, debug, or 0 to 7, or a range A..B
      --facility=NAME,...  of these facilities; help lists them
  -c, --cursor=CURSOR      from this message on
      --after-cursor=CURSOR  from the next one on
      --cursor-file=FILE   after the cursor in FILE, which then gets the last one
  -g, --grep=PATTERN       whose text matches this pattern of Perl
      --case-sensitive[=yes|no]  for -g, where only capitals make it so
  -n, --lines[=N]          the last N (10), the first with +N, or all
  FIELD=VALUE              with this value, as -o json has them; + means or

How to show them:
  -o, --output=FORMAT      short, short-full, short-iso, short-iso-precise,
                           short-precise, short-unix, short-monotonic, verbose, json,
                           json-pretty, json-sse, json-seq, cat, with-unit, or export
      --output-fields=NAME,...  only these fields in verbose, json, and export
      --show-cursor        the cursor of the last message
  -r, --reverse            the newest first
  -f, --follow             wait for more, also when a log is rotated
      --no-tail            all lines with -f, and not the last 10
  -e, --pager-end          begin at the end in the pager
  -a, --all                long texts and control characters too
  -l, --full               do not cut lines, as is usual; --no-full cuts them
      --utc                times in UTC
      --no-hostname        no name of the host
  -q, --quiet              fewer messages of its own
      --no-pager           no pager

Instead:
      --list-boots         the starts of the system that the logs know
      --disk-usage         the size of the logs
  -N, --fields             the fields there are
  -F, --field=NAME         the values of a field

The files of the logs, which only root can change:
      --rotate             begin new files
      --vacuum-size=SIZE   remove old files until they take no more than this, as 20M
      --vacuum-files=N     until there are no more than this
      --vacuum-time=TIME   those that began earlier, as 2weeks

  -D, --directory=DIR      the logs in this folder
      --root=DIR           the logs of the system below DIR
      --image=FILE         the same in a disk image, which only root can mount
      --system             the logs of the system, the only ones here
  -h, --help
      --version
";

const OPTIONS: &[Spec] = &[
    Spec::new("unit", Some('u'), Arg::Required),
    Spec::new("identifier", Some('t'), Arg::Required),
    Spec::new("exclude-identifier", Some('T'), Arg::Required),
    Spec::new("dmesg", Some('k'), Arg::Flag),
    Spec::new("boot", Some('b'), Arg::Optional),
    Spec::new("since", Some('S'), Arg::Required),
    Spec::new("until", Some('U'), Arg::Required),
    Spec::new("priority", Some('p'), Arg::Required),
    Spec::new("facility", None, Arg::Required),
    Spec::new("grep", Some('g'), Arg::Required),
    Spec::new("case-sensitive", None, Arg::Optional),
    Spec::new("lines", Some('n'), Arg::Optional),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-fields", None, Arg::Required),
    Spec::new("reverse", Some('r'), Arg::Flag),
    Spec::new("follow", Some('f'), Arg::Flag),
    Spec::new("no-tail", None, Arg::Flag),
    Spec::new("pager-end", Some('e'), Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("full", Some('l'), Arg::Flag),
    Spec::new("no-full", None, Arg::Flag),
    Spec::new("utc", None, Arg::Flag),
    Spec::new("no-hostname", None, Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("no-pager", None, Arg::Flag),
    Spec::new("list-boots", None, Arg::Flag),
    Spec::new("disk-usage", None, Arg::Flag),
    Spec::new("fields", Some('N'), Arg::Flag),
    Spec::new("field", Some('F'), Arg::Required),
    Spec::new("directory", Some('D'), Arg::Required),
    Spec::new("root", None, Arg::Required),
    Spec::new("image", None, Arg::Required),
    Spec::new("cursor", Some('c'), Arg::Required),
    Spec::new("after-cursor", None, Arg::Required),
    Spec::new("cursor-file", None, Arg::Required),
    Spec::new("show-cursor", None, Arg::Flag),
    Spec::new("rotate", None, Arg::Flag),
    Spec::new("vacuum-size", None, Arg::Required),
    Spec::new("vacuum-files", None, Arg::Required),
    Spec::new("vacuum-time", None, Arg::Required),
    Spec::new("system", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// Options of systemd's command that have no meaning here, and what to use.
const FOREIGN: &[(Spec, &str)] = &[
    (Spec::new("catalog", Some('x'), Arg::Flag), CATALOG),
    (Spec::new("list-catalog", None, Arg::Flag), CATALOG),
    (Spec::new("dump-catalog", None, Arg::Flag), CATALOG),
    (Spec::new("update-catalog", None, Arg::Flag), CATALOG),
    (Spec::new("user", None, Arg::Flag), USER),
    (Spec::new("user-unit", None, Arg::Required), USER),
    (
        Spec::new("machine", Some('M'), Arg::Required),
        "Breenix has no containers",
    ),
    (
        Spec::new("merge", Some('m'), Arg::Flag),
        "there is one set of logs; use -D for another one",
    ),
    (
        Spec::new("namespace", None, Arg::Required),
        "there is one set of logs; use -D for another one",
    ),
    (
        Spec::new("list-namespaces", None, Arg::Flag),
        "there is one set of logs",
    ),
    (
        Spec::new("file", Some('i'), Arg::Required),
        "use -D with the folder of the logs",
    ),
    (
        Spec::new("image-policy", None, Arg::Required),
        "nothing here checks how an image is protected",
    ),
    (Spec::new("invocation", None, Arg::Required), RUNS),
    (Spec::short_only("I", 'I'), RUNS),
    (Spec::new("list-invocations", None, Arg::Flag), RUNS),
    (
        Spec::new("truncate-newline", None, Arg::Flag),
        "a message here is one line",
    ),
    (
        Spec::new("sync", None, Arg::Flag),
        "the logs are files, and sync(1) writes files to the disk",
    ),
    (
        Spec::new("flush", None, Arg::Flag),
        "the logs are in /var/log from the start",
    ),
    (
        Spec::new("relinquish-var", None, Arg::Flag),
        "the logs are in /var/log from the start",
    ),
    (
        Spec::new("smart-relinquish-var", None, Arg::Flag),
        "the logs are in /var/log from the start",
    ),
    (
        Spec::new("header", None, Arg::Flag),
        "the logs are text; head(1) shows how one begins",
    ),
    (Spec::new("verify", None, Arg::Flag), SEAL),
    (Spec::new("verify-key", None, Arg::Required), SEAL),
    (Spec::new("setup-keys", None, Arg::Flag), SEAL),
    (Spec::new("interval", None, Arg::Required), SEAL),
    (Spec::new("force", None, Arg::Flag), SEAL),
];
const CATALOG: &str =
    "there is no catalog of explanations; use man(1) with the name of the program";
const USER: &str = "programs of users write to the one system log; use -t NAME";
const RUNS: &str = "the logs do not number the runs of a service; use --since";
const SEAL: &str = "the logs are text without seals";

const LEVELS: [&str; 8] = [
    "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
];
const FACILITIES: [&str; 24] = [
    "kern", "user", "mail", "daemon", "auth", "syslog", "lpr", "news", "uucp", "cron", "authpriv",
    "ftp", "12", "13", "14", "15", "local0", "local1", "local2", "local3", "local4", "local5",
    "local6", "local7",
];
const FIELDS: [&str; 15] = [
    "__CURSOR",
    "__REALTIME_TIMESTAMP",
    "__MONOTONIC_TIMESTAMP",
    "__SEQNUM",
    "_BOOT_ID",
    "_TRANSPORT",
    "PRIORITY",
    "SYSLOG_FACILITY",
    "SYSLOG_PID",
    "_PID",
    "_UID",
    "_SYSTEMD_UNIT",
    "_HOSTNAME",
    "SYSLOG_IDENTIFIER",
    "MESSAGE",
];

#[derive(Clone, Copy, PartialEq)]
enum Lines {
    All,
    Last(usize),
    First(usize),
}

enum Do {
    Show,
    Boots,
    Usage,
    Fields,
    Values(String),
    /// Begin new files, and remove old ones.
    Keep,
}

struct Options {
    units: Vec<String>,
    tags: Vec<String>,
    not: Vec<String>,
    kernel: bool,
    boot: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
    levels: (u8, u8),
    /// A bit for each.
    facilities: u32,
    pattern: Option<Regex>,
    lines: Option<Lines>,
    format: Format,
    fields: Vec<String>,
    reverse: bool,
    follow: bool,
    all: bool,
    cut: bool,
    utc: bool,
    host: bool,
    quiet: bool,
    pager: bool,
    end: bool,
    what: Do,
    /// A place in the logs, and whether the message there is one of those that are asked for.
    from: Option<(String, bool)>,
    cursor_file: Option<PathBuf>,
    show_cursor: bool,
    rotate: bool,
    limits: Limits,
    folder: Option<PathBuf>,
    root: Option<PathBuf>,
    /// Alternatives, each with the values that fields must have.
    matches: Vec<Vec<(String, String)>>,
}

enum Wrong {
    Says(String),
    /// Printed already.
    Said(u8),
}

fn safe(text: &str) -> String {
    String::from_utf8_lossy(&bu_quote::shown(text.as_bytes(), true)).into_owned()
}

/// Whether a word names a start of the system: 0, -1, +2, all, or an identifier with or without
/// such a number.
fn is_boot(word: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let id = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'+';
    word == "all"
        || number(word.strip_prefix(['+', '-']).unwrap_or(word))
        || (word.len() >= 16 && word.bytes().all(id))
}

fn is_lines(word: &str) -> bool {
    let digits = word.strip_prefix('+').unwrap_or(word);
    word == "all" || (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The value of -n and -b may be the next word, if it can be one.
fn joined(args: Vec<OsString>) -> Vec<OsString> {
    // The letters that take no value, and so can stand before one that does.
    let flags = |word: &str| word.chars().all(|c| "krfealqNxmI".contains(c));
    let mut out: Vec<OsString> = Vec::new();
    let mut words = args.into_iter().peekable();
    while let Some(mut word) = words.next() {
        if word == "--" {
            out.push(word);
            break;
        }
        let text = word.to_str().unwrap_or("").to_owned();
        let last = text.strip_prefix('-').and_then(|rest| {
            rest.char_indices()
                .next_back()
                .map(|(at, c)| (&rest[..at], c))
        });
        let kind = match (&*text, last) {
            ("--boot", _) => Some(("=", true)),
            (_, Some((before, 'b'))) if flags(before) => Some(("", true)),
            (_, Some((before, 'n'))) if flags(before) => Some(("", false)),
            _ => None,
        };
        if let Some((equals, boot)) = kind {
            let good = |next: &&str| if boot { is_boot(next) } else { is_lines(next) };
            if words
                .peek()
                .and_then(|next| next.to_str())
                .filter(good)
                .is_some()
            {
                word.push(equals);
                word.push(words.next().unwrap_or_default());
            }
        }
        out.push(word);
    }
    out.extend(words);
    out
}

fn level(name: &str) -> Result<u8, Wrong> {
    let number = LEVELS
        .iter()
        .position(|known| *known == name)
        .or_else(|| name.parse().ok().filter(|&n| n < 8));
    number
        .map(|n| n as u8)
        .ok_or_else(|| Wrong::Says(format!("Unknown log level {}", safe(name))))
}

fn lines(value: &str) -> Result<Lines, Wrong> {
    let digits = value.strip_prefix('+').unwrap_or(value);
    match digits.parse() {
        _ if value.is_empty() => Ok(Lines::Last(10)),
        _ if value == "all" => Ok(Lines::All),
        Ok(count) if value.starts_with('+') => Ok(Lines::First(count)),
        Ok(count) => Ok(Lines::Last(count)),
        Err(_) => Err(Wrong::Says(format!(
            "Failed to parse --lines='{}'.",
            safe(value)
        ))),
    }
}

fn regex(pattern: &str, icase: bool) -> Result<Regex, Wrong> {
    let options = bu_pcre::Options {
        charset: bu_glob::Charset::Utf8,
        icase,
        whole: false,
    };
    Regex::with_options(pattern.as_bytes(), options)
        .map_err(|e| Wrong::Says(format!("Bad pattern \"{}\": {e}", safe(pattern))))
}

fn options(args: &[OsString]) -> Result<Options, Wrong> {
    let table: Vec<_> = OPTIONS
        .iter()
        .copied()
        .chain(FOREIGN.iter().map(|(spec, _)| *spec))
        .collect();
    let parsed = bu_opt::getopt_native(&table, args)
        .map_err(|e| Wrong::Says(format!("{NAME}: {}", safe(&e.to_string_lossy()))))?;
    let mut o = Options {
        units: Vec::new(),
        tags: Vec::new(),
        not: Vec::new(),
        kernel: false,
        boot: None,
        since: None,
        until: None,
        levels: (0, 7),
        facilities: 0,
        pattern: None,
        lines: None,
        format: Format::Short,
        fields: Vec::new(),
        reverse: false,
        follow: false,
        all: false,
        cut: false,
        utc: false,
        host: true,
        quiet: false,
        pager: true,
        end: false,
        what: Do::Show,
        from: None,
        cursor_file: None,
        show_cursor: false,
        rotate: false,
        limits: Limits::default(),
        folder: None,
        root: None,
        matches: Vec::new(),
    };
    let says = |text: String| Err(Wrong::Says(text));
    let (mut pattern, mut sensitive, mut tail) = (None, None, true);
    let mut places = [false; 3];
    let mut vacuum = false;
    let now = bu_service::now() as i64 * 1000;
    let local = zone(false);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        let path = || Some(PathBuf::from(option.value.unwrap_or_default()));
        if let Some((spec, why)) = FOREIGN.iter().find(|(spec, _)| spec.name() == option.name) {
            let dashes = if spec.name().len() > 1 { "--" } else { "-" };
            return says(format!("{NAME}: no {dashes}{}: {why}", spec.name()));
        }
        let time = || {
            let at = bu_service::when::parse(&value, &local, now);
            at.ok_or_else(|| Wrong::Says(format!("Failed to parse timestamp: {}", safe(&value))))
        };
        match option.name {
            "help" => {
                return Err(Wrong::Said(told(
                    bu_diag::Diagnostics(NAME).help(HELP.trim_end(), 0),
                )))
            }
            "version" => {
                let version = bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
                return Err(Wrong::Said(told(version)));
            }
            "unit" if value.is_empty() => {
                return says("Failed to add filter for units: Invalid argument".into())
            }
            "unit" => o.units.push(value.into()),
            "identifier" => o.tags.push(value.into()),
            "exclude-identifier" => o.not.push(value.into()),
            "dmesg" => o.kernel = true,
            "boot" => {
                if !value.is_empty() && !is_boot(&value) {
                    return says(format!(
                        "Failed to parse boot descriptor '{}'",
                        safe(&value)
                    ));
                }
                o.boot = Some(if value.is_empty() {
                    "0".into()
                } else {
                    value.into()
                });
            }
            "since" => o.since = Some(time()?),
            "until" => o.until = Some(time()?),
            "priority" => {
                let range = value.split_once("..");
                let (a, b) = range.map_or_else(
                    || Ok((0, level(&value)?)),
                    |(a, b)| Ok((level(a)?, level(b)?)),
                )?;
                o.levels = (a.min(b), a.max(b));
            }
            "facility" if value == "help" => {
                bu_sys::println!("Available facilities:\n{}", FACILITIES.join("\n"));
                return Err(Wrong::Said(0));
            }
            "facility" => {
                for word in value.split(',') {
                    let known = FACILITIES.iter().position(|name| *name == word);
                    let known =
                        known.or_else(|| word.parse().ok().filter(|&n| n < FACILITIES.len()));
                    let Some(known) = known else {
                        return says(format!("Bad --facility= argument \"{}\".", safe(word)));
                    };
                    o.facilities |= 1 << known;
                }
            }
            "grep" => pattern = Some(value.into_owned()),
            "case-sensitive" => {
                sensitive = match &*value {
                    "" | "yes" | "true" | "1" | "on" => Some(true),
                    "no" | "false" | "0" | "off" => Some(false),
                    _ => return says("Failed to parse argument to --case-sensitive=.".into()),
                }
            }
            "lines" => o.lines = Some(lines(&value)?),
            "output" if value == "help" => {
                bu_journal::FORMATS
                    .iter()
                    .for_each(|(name, _)| bu_sys::println!("{name}"));
                return Err(Wrong::Said(0));
            }
            "output" => {
                if let Some((name, why)) =
                    bu_journal::REFUSED.iter().find(|(name, _)| *name == value)
                {
                    return says(format!("{NAME}: no -o {name}: {why}"));
                }
                let known = bu_journal::FORMATS.iter().find(|(name, _)| *name == value);
                let Some((_, format)) = known else {
                    return says(format!("Unknown output format '{}'.", safe(&value)));
                };
                o.format = *format;
            }
            "output-fields" => o.fields.extend(value.split(',').map(str::to_owned)),
            "reverse" => o.reverse = true,
            "follow" => o.follow = true,
            "no-tail" => tail = false,
            "pager-end" => o.end = true,
            "all" => o.all = true,
            "full" => o.cut = false,
            "no-full" => o.cut = true,
            "utc" => o.utc = true,
            "no-hostname" => o.host = false,
            "quiet" => o.quiet = true,
            "no-pager" => o.pager = false,
            "list-boots" => o.what = Do::Boots,
            "disk-usage" => o.what = Do::Usage,
            "fields" => o.what = Do::Fields,
            "field" => o.what = Do::Values(value.into()),
            "cursor" | "after-cursor" => {
                let inclusive = option.name == "cursor";
                places[usize::from(inclusive)] = true;
                o.from = Some((value.into(), inclusive));
            }
            "cursor-file" => {
                places[2] = true;
                o.cursor_file = path();
            }
            "show-cursor" => o.show_cursor = true,
            "rotate" => o.rotate = true,
            "vacuum-size" | "vacuum-files" | "vacuum-time" => {
                if !o.limits.set(option.name, &value) {
                    let what = option.name.trim_start_matches("vacuum-");
                    return says(format!("Failed to parse vacuum {what}: {}", safe(&value)));
                }
                vacuum = true;
            }
            "directory" => o.folder = path(),
            "root" => o.root = path(),
            // --system: there are no others. --image: it is mounted by now, and --root names it.
            _ => {}
        }
    }
    if o.follow && matches!(o.lines, Some(Lines::First(_))) {
        return says(FIRST.into());
    }
    if o.follow && o.reverse {
        return says("Please specify either --reverse or --follow, not both.".into());
    }
    if o.since
        .zip(o.until)
        .is_some_and(|(since, until)| since > until)
    {
        return says("--since= must be before --until=.".into());
    }
    let places = places.iter().filter(|&&given| given).count();
    if places + usize::from(o.since.is_some()) > 1 {
        return says(
            "Please specify only one of --since=, --cursor=, --cursor-file=, and --after-cursor=."
                .into(),
        );
    }
    if (o.rotate || vacuum) && matches!(o.what, Do::Show) {
        o.what = Do::Keep;
    }
    if let Some(pattern) = pattern {
        let icase = !sensitive.unwrap_or_else(|| pattern.chars().any(char::is_uppercase));
        o.pattern = Some(regex(&pattern, icase)?);
    }
    if o.follow && o.lines.is_none() && tail {
        o.lines = Some(Lines::Last(10));
    }
    if o.end && o.lines.is_none() {
        o.lines = Some(Lines::Last(1000));
    }
    if let (Do::Values(_) | Do::Keep, Some(word)) = (&o.what, parsed.operands.first()) {
        return says(format!(
            "Extraneous arguments starting with '{}'",
            safe(&word.to_string_lossy())
        ));
    }
    for word in &parsed.operands {
        let word = word.to_string_lossy();
        if word == "+" {
            o.matches.push(Vec::new());
            continue;
        }
        if word.starts_with('/') {
            return says(format!(
                "{NAME}: no matches by the path of a program: the logs have its name alone; use -t"
            ));
        }
        let good = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
        let found = word
            .split_once('=')
            .filter(|(field, _)| !field.is_empty() && field.bytes().all(good));
        let Some((field, value)) = found else {
            return says(format!(
                "Failed to add match '{}': Invalid argument",
                safe(&word)
            ));
        };
        known(field)?;
        if o.matches.is_empty() {
            o.matches.push(Vec::new());
        }
        o.matches
            .last_mut()
            .into_iter()
            .for_each(|all| all.push((field.into(), value.into())));
    }
    Ok(o)
}

fn known(field: &str) -> Result<(), Wrong> {
    if FIELDS.contains(&field) {
        return Ok(());
    }
    let field = safe(field);
    Err(Wrong::Says(format!(
        "{NAME}: no field {field} in these logs: 'journalctl -N' lists those there are"
    )))
}

fn zone(utc: bool) -> Zone {
    let set = std::env::var("TZ").ok();
    if utc {
        return Zone::utc();
    }
    Zone::load(set.as_deref()).unwrap_or_else(|_| Zone::utc())
}

fn told(code: ExitCode) -> u8 {
    u8::from(code != ExitCode::SUCCESS)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut args = joined(argv.skip(1).collect());
    // Only --vacuum-size and the like change something in it. It is mounted until this function ends.
    let writes = |parsed: &bu_opt::Parsed<'_>| {
        let mut options = parsed.options.iter();
        options.any(|option| option.name.starts_with("vacuum-"))
    };
    let _image = match bu_image::given(&systemd::table(), &mut args, writes) {
        Ok(image) => image,
        Err(text) => {
            bu_sys::eprintln!("{text}");
            return ExitCode::FAILURE;
        }
    };
    let result = if systemd::speaks(&args) {
        systemd::main(&args)
    } else {
        options(&args).and_then(|options| {
            run(options).or_else(|e| match e {
                Failed::Says(wrong) => Err(wrong),
                Failed::Io(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
                Failed::Io(e) => Err(Wrong::Said(told(bu_sys::finish(NAME, Err(e))))),
            })
        })
    };
    match result {
        Ok(status) | Err(Wrong::Said(status)) => ExitCode::from(status),
        Err(Wrong::Says(text)) => {
            bu_sys::eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

impl Options {
    /// Whether a message is one of those that are asked for, but for the start of the system.
    fn takes(&self, entry: &Entry) -> bool {
        let named = |names: &[String]| names.iter().any(|name| name.as_bytes() == &*entry.tag);
        let (low, high) = self.levels;
        let level = (low, high) == (0, 7)
            || entry
                .level
                .is_some_and(|level| (low..=high).contains(&level));
        let facility = self.facilities == 0
            || entry
                .facility
                .is_some_and(|f| self.facilities >> f & 1 == 1);
        let time = |bound: Option<i64>, good: fn(i64, i64) -> bool| {
            bound.is_none_or(|bound| entry.at.is_some_and(|at| good(at, bound)))
        };
        let kernel = !self.kernel || entry.transport == "kernel";
        level
            && facility
            && kernel
            && time(self.since, |at, since| at >= since)
            && time(self.until, |at, until| at < until)
            && (self.tags.is_empty() || named(&self.tags))
            && !named(&self.not)
            && (self.units.is_empty() || entry.concerns(&|name| self.of_unit(name)))
            && self.has(entry)
            && self
                .pattern
                .as_ref()
                .is_none_or(|p| p.is_match_bytes(&entry.text).unwrap_or(false))
    }

    /// The matches: values of the same field are alternatives, and different fields all count.
    fn has(&self, entry: &Entry) -> bool {
        if self.matches.is_empty() {
            return true;
        }
        let fields = entry.fields();
        let is = |(name, value): &(String, String)| {
            fields
                .iter()
                .any(|(n, v)| n == name && v == value.as_bytes())
        };
        let all = |group: &Vec<(String, String)>| {
            group
                .iter()
                .all(|(name, _)| group.iter().any(|wanted| wanted.0 == *name && is(wanted)))
        };
        self.matches.iter().any(all)
    }

    /// The logs that can have such messages.
    fn logs(&self, name: &str) -> bool {
        if self.kernel {
            return name == bu_journal::KERNEL;
        }
        let all = [bu_journal::INIT, bu_journal::STORE].contains(&name);
        all || self.units.is_empty() || self.of_unit(name.as_bytes())
    }

    /// Whether -u has this service.
    fn of_unit(&self, service: &[u8]) -> bool {
        self.units.iter().any(|unit| {
            if !unit.contains(['*', '?', '[']) {
                return unit.as_bytes() == service;
            }
            let pattern = bu_glob::Pattern::plain(unit.as_bytes(), bu_glob::Charset::Utf8);
            pattern.matches(&[service, b".service"].concat())
        })
    }
}

/// Why -f takes no `-n +N`.
const FIRST: &str = "--lines=+N is unsupported when --reverse or --follow is specified.";

/// Why a call ends early.
enum Failed {
    Says(Wrong),
    Io(io::Error),
}
impl From<Wrong> for Failed {
    fn from(wrong: Wrong) -> Self {
        Self::Says(wrong)
    }
}
impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn run(mut o: Options) -> Result<u8, Failed> {
    let root = o.root.as_deref().unwrap_or(Path::new("/"));
    let (folder, journal, system) = match &o.folder {
        Some(folder) => (folder.clone(), Journal::open(folder), None),
        None if o.root.is_none() && !bu_service::here() => {
            bu_sys::eprintln!("{}", bu_service::stranger(NAME));
            return Ok(1);
        }
        None => (
            bu_service::below(root, bu_journal::LOGS),
            Journal::of(root),
            Some(bu_service::System::read(root)?),
        ),
    };
    let mut journal = match journal {
        Ok(journal) => journal,
        Err(e) => {
            bu_sys::eprintln!(
                "Failed to open {}: {}",
                safe(&folder.display().to_string()),
                bu_sys::errno::reason(&e)
            );
            return Ok(1);
        }
    };
    if matches!(o.what, Do::Keep) || o.rotate || !o.limits.none() {
        let status = keep::keep(&o, &mut journal, &folder)?;
        if matches!(o.what, Do::Keep) || status != 0 {
            return Ok(status);
        }
    }
    if journal.refused() {
        bu_sys::eprintln!("No journal files were opened due to insufficient permissions.");
        if !o.quiet {
            bu_sys::eprintln!("Users in the group 'adm' can read the logs.");
        }
        return Ok(1);
    }
    if !o.quiet {
        for path in &journal.packed {
            bu_sys::eprintln!(
                "{NAME}: {} is left out: only gzip is unpacked here",
                safe(&path.display().to_string())
            );
        }
        if !journal.denied.is_empty() {
            bu_sys::eprintln!(
                "Hint: You are currently not seeing messages of {} logs.",
                journal.denied.len()
            );
            bu_sys::eprintln!(
                "      Users in the group 'adm' can read them. Pass -q to turn off this notice."
            );
        }
        if journal.is_empty() {
            bu_sys::eprintln!("No journal files were found.");
        } else if system.is_some() && o.root.is_none() && !journal.is_begun() {
            bu_sys::eprintln!(
                "Hint: The messages to syslogd are not here yet: its next start begins the journal."
            );
        }
    }
    for unit in &mut o.units {
        let found = system.as_ref().and_then(|system| system.find(unit));
        let bare = unit.strip_suffix(".service").unwrap_or(unit).to_owned();
        if !unit.contains(['*', '?', '[']) {
            *unit = found.map_or(bare, |service| service.name.clone());
        }
    }
    output::show(&o, &mut journal)
}

#[cfg(test)]
mod tests;
