//! crond, and cron, which is Debian's daemon.
//!
//! The daemon reads the system tables as root, because only root can write them. It
//! starts one worker for each account with work to do. The worker gives up root before
//! it parses a personal table or starts a command. Where the rules of PAM govern, a child of the
//! worker does, because the session of the jobs is root's to close.
#![forbid(unsafe_code)]
mod cronie;
mod startup;

use bu_login::{limits::Rules, pam};
use bu_opt::{Arg, Parsed, Spec};
use startup::{Fault, Item, Notes};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("foreground", Some('f'), Arg::Flag),
    Spec::short_only("front", 'n'),
    Spec::short_only("poll", 'i'),
    Spec::short_value("mailer", 'm'),
    Spec::short_only("permit", 'p'),
    Spec::short_only("path", 'P'),
    Spec::short_only("cluster", 'c'),
    Spec::short_only("syslog", 's'),
    Spec::short_value("debug", 'x'),
    Spec::new("loglevel", Some('L'), Arg::Required),
    Spec::new("spool", None, Arg::Required),
    Spec::new("once", None, Arg::Flag),
    Spec::new("dispatch", None, Arg::Required),
    Spec::new("table", None, Arg::Required),
    Spec::new("changed", None, Arg::Flag),
    Spec::new("seed", None, Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP:&str="Usage: crond [-fn] [-cipPs] [-m COMMAND] [-L MASK] [-x WORDS]\n       crond --spool DIR [-f] [--once]\nRun personal and system schedules. -f and -n keep the daemon attached, -s logs what the jobs print, and -m mails it with COMMAND, or not at all with off.\n-p takes tables of any owner and mode, -P inherits PATH, and -c leaves the personal tables to the host that .cron.hostname names. -i selects polling.\n-x also prints the log, and more about sch, proc, pars, and load. With test no command runs. -L adds 1 for start, 2 for end, 4 for failure, and 8 for PID.\n--spool DIR reads DIR/crontab as the invoking account. --once runs its startup jobs and exits.";
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.to_owned())
}
const CRON_HELP:&str="Usage: cron [-f] [-l] [-L MASK] [-n FQDN] [-iP] [--spool DIR --once]\n       cron -N\nRun personal and system schedules. -f stays attached, -l takes LSB names in /etc/cron.d, and -n names the host in the subject of mail.\n-N runs every job now and exits. -i selects polling, and -P inherits PATH.";
const CRON: &[Spec] = &[
    Spec::new("foreground", Some('f'), Arg::Flag),
    Spec::short_only("lsb", 'l'),
    Spec::short_value("host", 'n'),
    Spec::short_only("all", 'N'),
    Spec::short_only("poll", 'i'),
    Spec::new("spool", None, Arg::Required),
    Spec::new("once", None, Arg::Flag),
    Spec::new("dispatch", None, Arg::Required),
    Spec::new("table", None, Arg::Required),
    Spec::new("changed", None, Arg::Flag),
    Spec::new("loglevel", Some('L'), Arg::Required),
    Spec::short_only("path", 'P'),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    command("crond", env!("CARGO_PKG_VERSION"), argv)
}
pub fn cron(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    command("cron", version, argv)
}
fn command(name: &'static str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(if name == "cron" { CRON } else { OPTIONS }, &args) {
        Ok(p) => p,
        Err(e) => {
            let mut out = io::stderr().lock();
            let _ = write!(out, "{name}: ");
            let _ = out.write_all(e.as_bytes());
            // The reference follows the diagnostic with its usage.
            let _ = writeln!(out, "\n{}", if name == "cron" { CRON_HELP } else { HELP });

            return ExitCode::from(1);
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => {
                return bu_sys::finish(
                    name,
                    writeln!(
                        bu_sys::stdout(),
                        "{}",
                        if name == "cron" { CRON_HELP } else { HELP }
                    ),
                )
            }
            "version" => return bu_sys::finish(name, bu_diag::print_version(name, version)),
            _ => (),
        }
    }
    match run(parsed, &args, name) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            let _ = writeln!(io::stderr(), "{name}: {}", bu_diag::file_error(&e));
            ExitCode::from(1)
        }
    }
}

use bu_cron::{mail, spool, Env, Job};
use bu_sys::procctl::{wait_exits, Watch};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File},
    io::{BufRead, BufReader, Seek},
    os::{
        fd::AsFd,
        unix::{
            fs::{FileExt, MetadataExt, OpenOptionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
/// The log of the daemon, or of a worker, which signs with the name in capitals.
fn log(tag: &str, message: &[u8]) {
    let tag = format!("{tag}[{}]", std::process::id());
    // LOG_CRON | LOG_INFO. macOS forgets messages below LOG_NOTICE soon.
    let priority = if cfg!(target_os = "macos") { 77 } else { 78 };
    let said = cronie::echo(&tag, message);
    if bu_syslog::local(priority, tag.as_bytes(), message).is_err() && !said {
        // In one write: the workers share this file.
        let _ = io::stderr().write_all(&[message, b"\n"].concat());
    }
}
/// What each job of one worker needs besides its own line.
#[derive(Clone)]
struct Setting {
    tag: String,
    level: u8,
    /// A private table runs as the caller, whose streams carry the output.
    scratch: bool,
    inherit: bool,
    host: Vec<u8>,
    charset: &'static str,
    /// The user and the table that an error is about.
    user: String,
    table: String,
    /// The variables of the session, if PAM opened one.
    session: Vec<(Vec<u8>, Vec<u8>)>,
    /// What crond does as cronie's, and cron does not.
    cronie: Option<cronie::Ways>,
    /// -x test: say what would run, and change nothing.
    test: bool,
}
impl Setting {
    fn system(&self, path: &Path) -> io::Result<Vec<u8>> {
        match &self.cronie {
            Some(ways) => spool::read_cronie(path, 0, ways.permit),
            None => spool::read_system(path),
        }
    }
    fn log(&self, message: &[u8]) {
        log(&self.tag, message)
    }
    fn error(&self, e: &io::Error, command: &[u8]) {
        let text = format!("({}) ERROR ({}) ({}", self.user, bu_diag::file_error(e), self.table);
        let command = if command.is_empty() { Vec::new() } else { [b": ", command].concat() };
        self.log(&[text.as_bytes(), &command, b")"].concat())
    }
}
/// A file without a name for the output, which waits there for the exit status.
fn anonymous() -> io::Result<File> {
    let mut bytes = [0u8; 16];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let path = std::env::temp_dir().join(format!(".cron-{:032x}", u128::from_ne_bytes(bytes)));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    fs::remove_file(path)?;
    Ok(file)
}
const MAILER: &str = "/usr/sbin/sendmail";
fn send(message: &mail::Message<'_>, mut output: File, set: &Setting) -> io::Result<()> {
    output.rewind()?;
    let mut body = BufReader::new(output);
    if body.fill_buf()?.is_empty() {
        return Ok(());
    }
    // Without MAILTO it goes to the account.
    let own = message.to == message.user && mail::named(message.to);
    if let Some(ways) = &set.cronie {
        return ways.send(message, own, body, set);
    }
    if !own && !mail::safe(message.to) {
        let mut text = [b"(", message.user, b") UNSAFE MAIL ("].concat();
        text.extend_from_slice(message.to);
        text.push(b')');
        set.log(&text);
        return Ok(());
    }
    if !Path::new(MAILER).exists() {
        set.log(b"(CRON) info (No MTA installed, discarding output)");
        return Ok(());
    }
    let mut sender = Command::new(MAILER)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["-FCronDaemon", "-i", "-B8BITMIME", "-oem"])
        .arg(OsStr::from_bytes(message.to))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = io::BufWriter::new(sender.stdin.take().unwrap());
    let written = message.write(body, &mut input).and_then(|_| input.flush());
    drop(input);
    let status = sender.wait()?;
    written?;
    if !status.success() {
        return Err(bad("mail delivery failed"));
    }
    Ok(())
}
fn execute(job: Job, set: &Setting) -> io::Result<bool> {
    if set.test {
        set.log(&[b"(", set.user.as_bytes(), b") CMDOUT (not run, because of -x test: ", &job.command, b")"].concat());
        return Ok(true);
    }
    let user = bu_sys::identity::session::account_by_uid(Path::new("/"), bu_sys::user_ids().0);
    if user.is_none() && !set.scratch {
        return Err(bad(&format!("user ID {} has no account", bu_sys::user_ids().0)));
    }
    // They are text on Breenix, and not elsewhere.
    let owned = |s: &OsStr| s.to_owned();
    let (name, home) = user.map_or_else(Default::default, |a| {
        (owned(OsStr::new(&a.name)), owned(OsStr::new(&a.home)))
    });
    // crontab(5): a table can set SHELL, HOME, and PATH, but not LOGNAME.
    let mut env = Env::new();
    for (key, value) in &set.session {
        if !["SHELL", "HOME", "PATH", "LOGNAME"].map(str::as_bytes).contains(&&key[..]) {
            env.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in job.env.iter() {
        env.insert(key.to_vec(), value.to_vec());
    }
    let usual = if set.cronie.is_some() { cronie::PATH } else { "/usr/bin:/bin" };
    let path = std::env::var_os("PATH")
        .filter(|_| set.inherit)
        .unwrap_or_else(|| usual.into());
    for (key, value) in [
        ("SHELL", OsStr::new("/bin/sh")),
        ("HOME", &home),
        ("PATH", &path),
    ] {
        if env.get(key.as_bytes()).is_none() && !value.is_empty() {
            env.insert(key.into(), value.as_bytes().to_vec());
        }
    }
    if !name.is_empty() {
        env.insert(b"LOGNAME".to_vec(), name.as_bytes().to_vec());
        if set.cronie.is_some() {
            env.insert(b"USER".to_vec(), name.as_bytes().to_vec());
        }
    }
    let shell = env.get(b"SHELL").cloned().unwrap_or_default();
    let mut c = Command::new(OsStr::from_bytes(&shell));
    c.env_clear();
    for (key, value) in env.iter() {
        c.env(OsStr::from_bytes(key), OsStr::from_bytes(value));
    }
    if !set.scratch {
        // A home that cannot be entered does not stop the job, as with the reference.
        let home = env.get(b"HOME").map(|h| Path::new(OsStr::from_bytes(h)));
        let home = home.filter(|h| h.is_absolute() && h.join(".").is_dir());
        c.current_dir(home.unwrap_or(Path::new("/")));
        bu_sys::launch::new_session(&mut c, false);
    }
    let recipient = env
        .get(b"MAILTO")
        .cloned()
        .unwrap_or_else(|| name.as_bytes().to_vec());
    let recipient = if set.cronie.is_some() { mail::expand(&recipient, &env) } else { recipient };
    let ways = set.cronie.as_ref();
    let logs = ways.is_some_and(cronie::Ways::logs);
    let wanted = logs || !recipient.is_empty() && ways.is_none_or(cronie::Ways::mails);
    let output = if !set.scratch && wanted {
        let (read, write) = io::pipe()?;
        c.stdout(write.try_clone()?).stderr(write);
        Some(read)
    } else {
        if !set.scratch {
            c.stdout(Stdio::null()).stderr(Stdio::null());
        }
        None
    };
    let child = c.arg("-c").arg(OsStr::from_bytes(&job.command)).stdin(Stdio::piped()).spawn();
    drop(c); // Release both parent copies of the output writer before reading.
    let label = |child: &Child| {
        if set.level & 8 != 0 {
            format!("[{}] ", child.id())
        } else {
            String::new()
        }
    };
    let note = |what: &str, label: &str| {
        if ways.is_some() && job.quiet() {
            return;
        }
        let what = if ways.is_some() && what == "END" { "CMDEND" } else { what };
        let head = format!("({}) {what} ({label}", name.display());
        set.log(&[head.as_bytes(), &job.command, b")"].concat())
    };
    // Without a file for the output it is lost, and the job runs all the same.
    let said = |text: &[u8]| set.log(&[b"(", name.as_bytes(), b") CMDOUT (", text, b")"].concat());
    let (mut kept, unkept) = match output.as_ref().filter(|_| !logs).map(|_| anonymous()).transpose() {
        Ok(kept) => (kept, None),
        Err(e) => (None, Some(e)),
    };
    let failed = match child {
        Err(e) => {
            let text = [&shell, &b": execle: "[..], bu_diag::file_error(&e).as_bytes(), b"\n"].concat();
            if logs {
                said(&text[..text.len() - 1])
            } else if !kept.as_mut().is_some_and(|file| file.write_all(&text).is_ok()) {
                set.log(&text[..text.len() - 1])
            }
            true
        }
        Ok(mut child) => {
            let label = label(&child);
            if set.level & 1 != 0 {
                note("CMD", &label)
            }
            let mut pipe = child.stdin.take().unwrap();
            let (status, copied) = std::thread::scope(|s| {
                let writer = s.spawn(|| {
                    let result = pipe.write_all(&job.input);
                    drop(pipe);
                    result
                });
                // A full disk must not stop the job, so the rest is read and dropped.
                let copied = output.map_or(Ok(()), |mut from| {
                    if logs {
                        return cronie::lines(BufReader::new(from), said);
                    }
                    let done = match kept.as_mut() {
                        Some(file) => io::copy(&mut from, file).map(|_| ()),
                        None => Ok(()),
                    };
                    let rest = io::copy(&mut from, &mut io::sink());
                    match unkept {
                        Some(e) if rest.is_ok_and(|n| n > 0) => Err(e),
                        _ => done,
                    }
                });
                let status = child.wait();
                if let Err(e) = writer.join().unwrap() {
                    if e.kind() != io::ErrorKind::BrokenPipe {
                        return Err(e);
                    }
                }
                status.map(|status| (status, copied))
            })?;
            if !status.success() && set.level & 4 != 0 {
                let id = child.id();
                let how = match (status.code(), status.signal()) {
                    (Some(n), _) => format!("failed with exit status {n}"),
                    (_, n) => format!("terminated by signal {}", n.unwrap_or_default()),
                };
                set.log(format!("(CRON) error (grandchild #{id} {how})").as_bytes())
            }
            if set.level & 2 != 0 {
                note("END", &label)
            }
            if let Err(e) = copied {
                set.log(format!("(CRON) error (cannot keep the output of a job: {})", bu_diag::file_error(&e)).as_bytes())
            }
            !status.success()
        }
    };
    if let Some(file) = kept {
        let from = set.cronie.as_ref().map(|_| cronie::sender(&env, name.as_bytes()));
        let message = mail::Message {
            from: from.as_deref(),
            env: &env,
            to: &recipient,
            user: name.as_bytes(),
            host: &set.host,
            command: &job.command,
            failed: failed && set.level & 4 != 0,
            charset: set.charset,
        };
        send(&message, file, set)?;
    }
    Ok(!failed)
}
/// Start the jobs. At the start of the system the daemon notes each one just before, and one that is
/// noted already is left out.
fn perform(jobs: Vec<Job>, set: &Setting, wait: bool, startup: bool) -> u8 {
    let mut tasks = Vec::new();
    let mut failed = false;
    let mut texts = Vec::new();
    for job in jobs {
        if startup {
            let number = texts.iter().filter(|text| **text == job.text).count();
            texts.push(job.text.clone());
            match startup::ask(&[number.to_string().as_bytes(), &job.text].join(&0)) {
                Ok(true) => (),
                Ok(false) => continue,
                Err(_) => break,
            }
        }
        let own = set.clone();
        match std::thread::Builder::new().spawn(move || {
            let command = job.command.clone();
            execute(job, &own).map_err(|e| own.error(&e, &command)).unwrap_or(false)
        }) {
            Ok(handle) => tasks.push(handle),
            Err(e) => {
                failed = true;
                set.error(&e, b"")
            }
        }
    }
    if startup {
        let _ = startup::ask(b"");
    }
    if wait {
        for task in tasks {
            failed |= !task.join().unwrap_or(false)
        }
    }
    u8::from(failed)
}
/// The jobs of a table that are due: at startup, at the last of `times`, or all.
fn due(jobs: Vec<Job>, times: &[i64], all: bool) -> io::Result<Vec<Job>> {
    let mut out = Vec::new();
    for job in jobs {
        let late = cronie::delay(&job);
        let late: Vec<_> = times.iter().map(|time| time - late).collect();
        if all && !job.reboot() || !all && job.scheduled(&late)? {
            out.push(job)
        }
    }
    Ok(out)
}
/// LANG, LC_ALL, and LC_CTYPE choose the character set of mail (cron(8)): the
/// daemon's own, then /etc/environment, and then /etc/default/locale.
fn charset() -> &'static str {
    const NAMES: [&str; 3] = ["LC_ALL", "LC_CTYPE", "LANG"];
    let mut values = NAMES.map(|name| std::env::var(name).unwrap_or_default());
    for file in ["/etc/environment", "/etc/default/locale"] {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for (key, value) in text.lines().filter_map(|l| l.trim().split_once('=')) {
            if let Some(i) = NAMES.iter().position(|n| *n == key.trim_end()) {
                value
                    .trim()
                    .trim_matches(['"', '\''])
                    .clone_into(&mut values[i]);
            }
        }
    }
    let locale = values.iter().find(|v| !v.is_empty());
    let locale = locale.map_or(String::new(), |v| v.to_ascii_lowercase());
    if locale.contains("utf-8") || locale.contains("utf8") {
        "UTF-8"
    } else {
        "US-ASCII"
    }
}
struct Dispatch<'a> {
    name: &'a OsStr,
    table: Option<&'a Path>,
    times: Vec<i64>,
    all: bool,
    changed: bool,
}
fn dispatch(order: &Dispatch<'_>, set: &Setting) -> io::Result<u8> {
    use bu_sys::process::{setresgid, setresuid, take_account_groups};
    if bu_sys::user_ids() != (0, 0) {
        return Err(bad("only root can run another account's commands"));
    }
    let name = order.name;
    let (path, uid) = spool::account(Some(name), 0).ok_or_else(|| bad("no such account"))?;
    // Without a time it is the start of the system.
    let startup = order.times.is_empty() && !order.all;
    let handled = |status| {
        if startup {
            let _ = startup::ask(b"");
        }
        Ok(status)
    };
    let (path, data) = match order.table {
        Some(path) => (path, set.system(path)),
        None => {
            spool::installed()?;
            (path.as_path(), match &set.cronie {
                Some(ways) => spool::read_cronie(&path, uid, ways.permit),
                None => spool::read_personal(&path, uid),
            })
        }
    };
    let data = match data {
        Ok(data) => data,
        // The table went away since the daemon listed it.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return handled(0),
        Err(e) => {
            // The daemon asks again each minute for the start of the system.
            if !startup || order.changed {
                set.log(format!("({}) {e} ({})", name.display(), shown(path), e = bu_diag::file_error(&e)).as_bytes());
            }
            return Ok(1);
        }
    };
    let user = bu_sys::identity::session::account_by_uid(Path::new("/"), uid)
        .filter(|user| OsStr::new(&user.name) == name)
        .ok_or_else(|| bad(&format!("user ID {uid} has no account, or another name's")))?;
    let changed = |what: &str, e: io::Error| io::Error::new(e.kind(), format!("cannot set the {what}: {}", bu_diag::file_error(&e)));
    // Only then does anything look at what the user wrote.
    let become_user = |has_groups: bool| {
        if !has_groups {
            take_account_groups(name.as_bytes(), user.gid, &user.groups).map_err(|e| changed("groups", e))?;
        }
        setresgid(user.gid, user.gid, user.gid).map_err(|e| changed("group ID", e))?;
        setresuid(uid, uid, uid).map_err(|e| changed("user ID", e))?;
        if bu_sys::user_ids() != (uid, uid) || bu_sys::effective_gid() != user.gid {
            return Err(bad("the user and group IDs did not change"));
        }
        Ok(())
    };
    // The jobs that are due, or nothing if the table is ignored.
    let jobs = || {
        let jobs = if let Some(ways) = &set.cronie {
            let system = order.table.is_some();
            let (mut jobs, faults) = bu_cron::valid_for(&data, system, system || uid == 0, ways.seed_of(path))?;
            jobs.retain(|job| !system || job.user == name.as_bytes());
            if order.changed && !system {
                cronie::told(&set.tag, path, &faults);
                cronie::loaded(path, &jobs);
            }
            jobs
        } else if order.table.is_some() {
            let mut jobs = bu_cron::parse_system(&data)?;
            jobs.retain(|j| j.user == name.as_bytes());
            jobs
        } else {
            match bu_cron::parse(&data) {
                Ok(jobs) => jobs,
                Err(e) => {
                    if order.changed {
                        let what = format!("crontab for user {}", name.display());
                        ignored(&set.tag, &name.display().to_string(), &what, &e)
                    }
                    return Ok(None);
                }
            }
        };
        due(jobs, &order.times, order.all).map(Some)
    };
    // A session leaves traces of its own.
    if set.test || !pam::governs() {
        if !set.test {
            Rules::take_for_job(&set.tag, name.as_bytes(), uid, user.gid).map_err(io::Error::other)?;
        }
        become_user(false)?;
        return match jobs()? {
            Some(jobs) => Ok(perform(jobs, set, true, startup)),
            None => handled(1),
        };
    }
    // This process stays root's, to close the session. So a child looks for jobs that are due, and
    // without one no rule is asked.
    const FAILED: u8 = 2;
    const DUE: u8 = 3;
    let found = pam::apart(bu_sys::SignalSet::current()?, || {
        let found = become_user(false).and_then(|()| jobs());
        found.map_or_else(
            |e| {
                set.error(&e, b"");
                FAILED
            },
            |jobs| jobs.map_or(1, |jobs| if jobs.is_empty() { 0 } else { DUE }),
        )
    })?;
    match found.code().map(|code| code as u8) {
        Some(DUE) => (),
        Some(status @ (0 | 1)) => return handled(status),
        _ => return Ok(1),
    }
    let session = match pam::Unattended::open(&set.tag, "cron", Some("cron"), name.as_bytes(), &user.groups) {
        Ok(session) => session,
        Err(why) => {
            set.error(&io::Error::other(format!("no job runs, because PAM says: {why}")), b"");
            return handled(1);
        }
    };
    let set = Setting { session: session.variables(uid).to_vec(), ..set.clone() };
    let status = session.run(|| {
        let jobs = become_user(true).and_then(|()| jobs());
        jobs.map(|jobs| perform(jobs.unwrap_or_default(), &set, true, startup)).unwrap_or_else(|e| {
            set.error(&e, b"");
            1
        })
    })?;
    Ok(u8::from(!status.success()))
}
/// The spool's files are named from its parent, as the reference names them.
fn shown(path: &Path) -> String {
    path.strip_prefix(spool::PARENT)
        .unwrap_or(path)
        .display()
        .to_string()
}
/// Log why a table is ignored as a whole.
fn ignored(tag: &str, owner: &str, what: &str, error: &io::Error) {
    let fault = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<bu_cron::Fault>());
    if fault.is_some_and(|f| f.reason == bu_cron::NO_NEWLINE) {
        let text = "ERROR (Missing newline before EOF, this crontab file will be ignored)";
        return log(tag, format!("({owner}) {text}").as_bytes());
    }
    let (reason, line) = fault.map_or((bu_diag::file_error(&error), String::new()), |f| {
        (f.reason.to_owned(), format!(", line {}", f.line))
    });
    log(
        tag,
        format!("Error: {reason}; while reading {what}{line}").as_bytes(),
    );
    let text = "ERROR (Syntax error, this crontab file will be ignored)";
    log(tag, format!("({owner}) {text}").as_bytes());
}
/// run-parts(8): letters, digits, underscores, and hyphens, or with `lsb` the LSB's
/// names too, which have dots before their last hyphen.
fn table_name(name: &[u8], lsb: bool) -> bool {
    let word = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-');
    if name.is_empty() {
        return false;
    }
    if name.iter().all(word) {
        return true;
    }
    let low = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let mut parts = name.rsplit(|c| *c == b'-');
    let last = parts.next().unwrap_or_default();
    lsb && name.contains(&b'-')
        && ![&b".dpkg-old"[..], b".dpkg-dist", b".dpkg-new", b".dpkg-tmp"]
            .iter()
            .any(|end| name.ends_with(end))
        && !last.is_empty()
        && last.iter().all(low)
        && parts.all(|p| !p.is_empty() && p.iter().all(|c| low(c) || matches!(c, b'_' | b'.')))
}
type Stamp = (u64, u64, i64, i64, i64, i64);
fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some((
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}
/// The daemon's view of the installed tables.
struct Tables<'a> {
    program: &'static str,
    set: Setting,
    lsb: bool,
    all: bool,
    host: Option<&'a OsStr>,
    seen: BTreeMap<PathBuf, Option<Stamp>>,
    /// The files of /etc/cron.d whose names the log has told of.
    named: BTreeSet<OsString>,
    /// What waited at the start of the system and was tried.
    tried: Vec<Item>,
    workers: Vec<Worker>,
}
/// A worker that runs, and what tells of its end.
struct Worker {
    child: Child,
    watch: Option<Watch>,
    /// What it starts for the start of the system.
    item: Option<Item>,
}
/// So many workers have a descriptor that tells of their end. More would only be there if many hang,
/// and must not take the descriptors that new workers need. Those are looked at each minute.
const WATCHED: usize = 256;
fn start(mut worker: Command, workers: &mut Vec<Worker>) -> io::Result<()> {
    let child = worker.spawn()?;
    cronie::debug("proc", || format!("worker {} begins", child.id()));
    let watch = (workers.len() < WATCHED).then(|| Watch::open(child.id() as i32).ok());
    workers.push(Worker { child, watch: watch.flatten(), item: None });
    Ok(())
}
/// Let the time pass, and take each worker off the list of processes as soon as it ends. One that
/// does not end holds up nothing.
fn rest(workers: &mut Vec<Worker>, time: Duration) -> io::Result<()> {
    let end = Instant::now() + time;
    loop {
        workers.retain_mut(|w| {
            let runs = matches!(w.child.try_wait(), Ok(None));
            if !runs {
                cronie::debug("proc", || format!("worker {} ended", w.child.id()));
            }
            runs
        });
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        let watches: Vec<_> = workers.iter().filter_map(|w| w.watch.as_ref()).collect();
        wait_exits(&watches, Some(left))?;
    }
}
impl Tables<'_> {
    /// Whether the file is new or was written since the last look, and whether it is new.
    fn changed(&mut self, path: &Path) -> (bool, bool) {
        let now = stamp(path);
        let before = self.seen.insert(path.to_owned(), now);
        (before != Some(now), before.is_none())
    }
    fn spawn(&mut self, name: &OsStr, table: Option<&Path>, changed: bool, times: &[i64]) {
        // One worker per account drops all credentials before it parses the
        // user's calendar, environment, timezone, or shell command.
        let command = || -> io::Result<Command> {
            let mut worker = bu_sys::again(self.program)?;
            if times.is_empty() && !self.all {
                worker.stdin(Stdio::piped()).stdout(Stdio::piped());
            }
            worker
                .env_clear()
                .arg("-L")
                .arg(self.set.level.to_string());
            if let Some(ways) = &self.set.cronie {
                ways.pass(&mut worker);
            }
            for name in ["TZ", "LANG", "LC_ALL", "LC_CTYPE"] {
                if let Some(value) = std::env::var_os(name) {
                    worker.env(name, value);
                }
            }
            if self.set.inherit {
                worker
                    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                    .arg("-P");
            }
            if let Some(host) = self.host {
                worker.arg("-n").arg(host);
            }
            if let Some(table) = table {
                worker.arg("--table").arg(table);
            }
            if changed {
                worker.arg("--changed");
            }
            if self.all {
                worker.arg("-N");
            }
            worker.arg("--dispatch").arg(name).arg("--");
            worker.args(times.iter().map(i64::to_string));
            Ok(worker)
        };
        if let Err(e) = command().and_then(|worker| start(worker, &mut self.workers)) {
            let table = table.map_or_else(|| shown(&Path::new(spool::ROOT).join(name)), shown);
            let text = format!("({}) ERROR ({}) ({table})", name.display(), bu_diag::file_error(&e));
            log(self.program, text.as_bytes())
        }
    }
    /// The accounts with jobs that are due in a system table, or nothing if it cannot be
    /// read, which the log tells unless it is `known`.
    fn system(&mut self, path: &Path, times: &[i64], known: bool) -> Option<BTreeSet<Vec<u8>>> {
        let file = path.file_name().filter(|_| path.starts_with(DROP_IN));
        let owner = format!("*system*{}", file.unwrap_or_default().display());
        let (changed, new) = self.changed(path);
        let data = match self.set.system(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(BTreeSet::new()),
            Err(e) => {
                if !known && (changed || self.set.cronie.is_none()) {
                    log(
                        self.program,
                        format!("({owner}) {e} ({})", path.display(), e = bu_diag::file_error(&e)).as_bytes(),
                    );
                }
                return None;
            }
        };
        if changed && !new {
            log(
                self.program,
                format!("({owner}) RELOAD ({})", path.display()).as_bytes(),
            );
        }
        let known = |user: &[u8]| bu_sys::accounts::user(user).is_some();
        let cronie = self.set.cronie.as_ref().map(|ways| {
            let (mut jobs, faults) = bu_cron::valid_for(&data, true, true, ways.seed_of(path))?;
            if changed {
                cronie::told(self.program, path, &faults);
                cronie::loaded(path, &jobs);
            }
            jobs.retain(|job| {
                let known = known(&job.user);
                if changed && !known {
                    log(self.program, &[b"(", &job.user[..], b") ERROR (no such account)"].concat());
                }
                known
            });
            Ok(jobs)
        });
        let jobs = cronie.unwrap_or_else(|| bu_cron::parse_system(&data).and_then(|jobs| {
            let users: BTreeSet<_> = jobs.iter().map(|job| &job.user[..]).collect();
            match users.iter().find(|user| !known(user)) {
                Some(user) => Err(bad(&format!("bad username ({})", OsStr::from_bytes(user).display()))),
                None => Ok(jobs),
            }
        }));
        let jobs = match jobs {
            Ok(jobs) => jobs,
            Err(e) => {
                if changed {
                    ignored(self.program, &owner, &path.display().to_string(), &e)
                }
                return Some(BTreeSet::new());
            }
        };
        let users = due(jobs, times, self.all).map(|jobs| jobs.into_iter().map(|j| j.user).collect());
        Some(users.unwrap_or_else(|e| {
            log(self.program, format!("({}) {}", path.display(), bu_diag::file_error(&e)).as_bytes());
            BTreeSet::new()
        }))
    }
    /// The tables in /etc/cron.d. The log tells once of each file that crond leaves out because of
    /// its name, and of each that it reads and cron does not.
    fn drop_ins(&mut self) -> io::Result<Vec<PathBuf>> {
        let mut names = names(Path::new(DROP_IN))?;
        if self.set.cronie.is_none() {
            names.retain(|name| table_name(name.as_bytes(), self.lsb));
        } else {
            self.named.retain(|name| names.contains(name));
            names.retain(|name| {
                let is_table = !spool::copy(name.as_bytes());
                let is_plain = table_name(name.as_bytes(), false);
                let path = Path::new(DROP_IN).join(name);
                if !(is_table && is_plain) && !path.is_dir() && self.named.insert(name.clone()) {
                    let what = if is_table { "read, whose name cron leaves out" } else { "left out because of its name" };
                    log(self.program, format!("(CRON) INFO ({}: {what})", path.display()).as_bytes());
                }
                is_table
            });
        }
        Ok(names.iter().map(|name| Path::new(DROP_IN).join(name)).collect())
    }
    /// The accounts with a personal table, and whether it was written since the last look.
    fn personal(&mut self) -> io::Result<Vec<(OsString, bool)>> {
        let mut found = Vec::new();
        match spool::installed() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
            folder => folder?,
        };
        if self.set.cronie.as_ref().is_some_and(|ways| ways.cluster && !cronie::ours()) {
            return Ok(found);
        }
        for name in names(Path::new(spool::ROOT))? {
            // crontab(1) writes a new table under such a name first.
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            let (changed, _) = self.changed(&Path::new(spool::ROOT).join(&name));
            if spool::account(Some(&name), 0).is_none() {
                if changed {
                    // A directory that is down may have the account. It is asked again each minute.
                    let why = match bu_sys::accounts::database::find_user(name.as_bytes()) {
                        Err(e) => format!("ERROR (cannot look up the account: {})", bu_diag::file_error(&e)),
                        Ok(_) => "ORPHAN (no passwd entry)".into(),
                    };
                    log(self.program, format!("({}) {why}", name.display()).as_bytes());
                }
                continue;
            }
            found.push((name, changed));
        }
        Ok(found)
    }
    /// Tell of a folder that cannot be read. The tables elsewhere still count.
    fn closed(&self, folder: &str, e: io::Error, known: bool) -> io::Error {
        let why = format!("{folder}: {}", bu_diag::file_error(&e));
        if !known {
            let text = match folder {
                // The original's words.
                DROP_IN => format!("(CRON) OPENDIR FAILED ({folder})"),
                _ => format!("(CRON) error ({why})"),
            };
            log(self.program, text.as_bytes());
        }
        io::Error::new(e.kind(), why)
    }
    /// Start the jobs that are due. A table or a folder that cannot be read is logged, and
    /// the others' jobs still run. The answer is the last folder that could not.
    fn round(&mut self, times: &[i64]) -> io::Result<()> {
        self.seen
            .retain(|path, _| fs::symlink_metadata(path).is_ok());
        let mut result = Ok(());
        let more = self.drop_ins().unwrap_or_else(|e| {
            result = Err(self.closed(DROP_IN, e, false));
            Vec::new()
        });
        for path in [PathBuf::from(CRONTAB)].into_iter().chain(more) {
            for user in self.system(&path, times, false).unwrap_or_default() {
                self.spawn(OsStr::from_bytes(&user), Some(&path), false, times);
            }
        }
        match self.personal() {
            Ok(found) => {
                for (name, changed) in found {
                    self.spawn(&name, None, changed, times);
                }
            }
            Err(e) => result = Err(self.closed(spool::ROOT, e, false)),
        }
        result
    }
    /// Start the @reboot jobs that have not started since the system did. The answer is
    /// whether none is left. What cannot be read now is tried again each minute.
    fn startup(&mut self, shared: &Arc<Mutex<Notes>>) -> bool {
        let notes = || shared.lock().unwrap_or_else(|e| e.into_inner());
        notes().write();
        let mut waiting: VecDeque<_> = notes().waiting().into();
        while let Some(item) = waiting.pop_front() {
            if self.workers.iter().any(|w| w.item.as_ref() == Some(&item)) {
                continue;
            }
            let known = self.tried.contains(&item);
            if !known {
                self.tried.push(item.clone());
            }
            let found = if !item.user.is_empty() {
                // Its worker has what it starts noted, and when it has seen to all of it.
                let table = Some(&*item.path).filter(|path| !path.starts_with(spool::ROOT));
                let before = self.workers.len();
                self.spawn(&item.user, table, !known, &[]);
                if let Some(worker) = self.workers.get_mut(before) {
                    if let (Some(from), Some(to)) = (worker.child.stdout.take(), worker.child.stdin.take()) {
                        let (shared, item) = (shared.clone(), item.clone());
                        // Without one the worker starts nothing, and the next minute tries again.
                        let heard = std::thread::Builder::new().spawn(move || startup::hear(&shared, &item, from, to));
                        if let Err(e) = heard {
                            let text = format!("(CRON) error ({})", bu_diag::file_error(&e));
                            log(self.program, text.as_bytes())
                        }
                    }
                    worker.item = Some(item);
                }
                continue;
            } else if item.path == Path::new(DROP_IN) {
                let found = self.drop_ins();
                let found = found.map_err(|e| self.closed(DROP_IN, e, known));
                found.map(|tables| tables.into_iter().map(|path| Item::new(path, "")).collect())
            } else if item.path == Path::new(spool::ROOT) {
                let found = self.personal().map_err(|e| self.closed(spool::ROOT, e, known));
                let own = |(name, _): (OsString, _)| Item::new(item.path.join(&name), name);
                found.map(|names| names.into_iter().map(own).collect())
            } else {
                let users = self.system(&item.path, &[], known);
                let own = |user: Vec<u8>| Item::new(&item.path, OsStr::from_bytes(&user));
                let users = users.map(|users| users.into_iter().map(own).collect());
                users.ok_or_else(|| io::ErrorKind::InvalidData.into())
            };
            if let Ok(found) = found {
                let found: Vec<Item> = found;
                notes().done(&item, &found);
                waiting.extend(found);
            }
        }
        let none = notes().waiting().is_empty();
        none
    }
}
const CRONTAB: &str = "/etc/crontab";
const DROP_IN: &str = "/etc/cron.d";
fn names(folder: &Path) -> io::Result<Vec<OsString>> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut names = entries
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}
const PID_FILE: &str = "/run/crond.pid";
const BOOTED: &str = "/run/crond.reboot";
/// Whether /run is empty each time the system starts, so that a file there tells of this
/// start alone. macOS and FreeBSD have no such folder.
const RUN_IS_NEW: bool = cfg!(any(target_os = "linux", target_os = "breenix"));
/// The notes on the @reboot jobs, until all of them have started.
const STARTING: &str = if RUN_IS_NEW { "/run/crond.starting" } else { "/var/run/crond.starting" };
/// What keeps a second daemon from running every job twice: a lock on the folder of the spool, which
/// needs no room, and one on the file with the process ID, which other crons know too.
struct Only {
    folder: Option<File>,
    file: Option<File>,
    named: bool,
    fault: Fault,
}
impl Only {
    fn hold(program: &'static str) -> io::Result<Self> {
        let folder = File::open(spool::PARENT).and_then(|folder| {
            bu_sys::lock_exclusive(folder.as_fd())?;
            Ok(folder)
        });
        if folder.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock) {
            return Err(held(File::open(PID_FILE).ok(), &io::ErrorKind::WouldBlock.into()));
        }
        let mut only = Self {
            folder: folder.ok(),
            file: None,
            named: false,
            fault: Fault::new(program, PID_FILE),
        };
        match only.open() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || only.folder.is_none() => Err(e),
            _ => Ok(only),
        }
    }
    fn open(&mut self) -> io::Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o644)
            .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32)
            .open(PID_FILE)?;
        if let Err(e) = bu_sys::lock_exclusive(file.as_fd()) {
            return Err(held(Some(file), &e));
        }
        self.file = Some(file);
        Ok(())
    }
    /// Write the process ID, now or as soon as there is room.
    fn name(&mut self) {
        if self.named {
            return;
        }
        let done = self.open().and_then(|()| match &self.file {
            Some(file) => {
                // The ID of a daemon that ended can be another process's by now.
                file.set_len(0)?;
                file.write_all_at(format!("{}\n", std::process::id()).as_bytes(), 0)
            }
            None => Ok(()),
        });
        self.named = done.is_ok();
        self.fault.tell(done);
    }
}
/// The refusal of a second daemon, which names the first.
fn held(file: Option<File>, e: &io::Error) -> io::Error {
    let mut other = String::new();
    if let Some(mut file) = file {
        let _ = io::Read::read_to_string(&mut file, &mut other);
    }
    io::Error::new(
        e.kind(),
        format!(
            "can't lock {PID_FILE}, otherpid may be {}: {}",
            other.trim(),
            match e.kind() {
                io::ErrorKind::WouldBlock => "Resource temporarily unavailable".to_owned(),
                _ => bu_diag::file_error(e),
            }
        ),
    )
}
/// The notes on the @reboot jobs, unless all of them have started since the system did.
fn since_boot(program: &'static str, test: bool) -> Option<Notes> {
    // Elsewhere each daemon counts as a start.
    if RUN_IS_NEW && fs::symlink_metadata(BOOTED).is_ok() {
        return None;
    }
    let first = [CRONTAB, DROP_IN, spool::ROOT].map(|path| Item::new(path, ""));
    Some(Notes::open(Path::new(STARTING), &first, !RUN_IS_NEW, Fault::new(program, STARTING), test))
}
/// Leave the original's mark in place of the notes, as nothing waits any more.
fn all_started() -> io::Result<()> {
    if RUN_IS_NEW {
        File::options().write(true).create(true).truncate(false).mode(0o000).open(BOOTED)?;
    }
    match fs::remove_file(STARTING) {
        // A disk without room never had them.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}
fn now() -> io::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs())
}
fn run(p: Parsed<'_>, args: &[OsString], program: &'static str) -> io::Result<u8> {
    // A service outlives whoever reads its messages.
    bu_sys::ignore_sigpipe()?;
    let has = |key| p.options.iter().any(|o| o.name == key);
    let value = |key| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == key)
            .and_then(|o| o.value)
    };
    let crond = program == "crond";
    let level = value("loglevel")
        .unwrap_or(OsStr::new(if crond { "3" } else { "1" }))
        .to_str()
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|x| *x <= 15)
        .ok_or_else(|| bad("invalid log level"))?;
    let ways = crond.then(|| cronie::Ways::new(&p)).transpose()?;
    let setting = |scratch| -> io::Result<Setting> {
        let host = match value("host") {
            Some(name) => name.as_bytes().to_vec(),
            None => {
                let fields = bu_sys::system_fields()?;
                let name = fields[1].as_bytes();
                name.split(|c| *c == b'.').next().unwrap_or(name).to_vec()
            }
        };
        Ok(Setting {
            tag: program.to_ascii_uppercase(),
            level,
            scratch,
            inherit: has("path"),
            host,
            charset: charset(),
            user: "CRON".to_owned(),
            table: String::new(),
            session: Vec::new(),
            cronie: ways.clone().filter(|_| !scratch),
            test: ways.as_ref().is_some_and(|ways| ways.test),
        })
    };
    if let Some(name) = value("dispatch") {
        let times = p
            .operands
            .iter()
            .map(|s| {
                s.to_str()
                    .and_then(|t| t.parse().ok())
                    .ok_or_else(|| bad("invalid minute"))
            })
            .collect::<io::Result<Vec<i64>>>()?;
        let order = Dispatch {
            name,
            table: value("table").map(Path::new),
            times,
            all: has("all"),
            changed: has("changed"),
        };
        let table = order.table.map_or_else(|| Path::new(spool::ROOT).join(name), Path::to_owned);
        let set = Setting { user: name.display().to_string(), table: shown(&table), ..setting(false)? };
        return Ok(dispatch(&order, &set).unwrap_or_else(|e| {
            set.error(&e, b"");
            1
        }));
    }
    let scratch = value("spool").map(Path::new);
    if !p.operands.is_empty() || has("once") && scratch.is_none() {
        let what = match p.operands.first() {
            Some(operand) => format!("{} is no option (a private table: --spool DIR)", operand.display()),
            None => "expected a private spool".to_owned(),
        };
        return Err(bad(&what));
    }
    let mut times = Vec::<i64>::new();
    let mut tables = Tables {
        program,
        set: setting(false)?,
        lsb: has("lsb"),
        all: has("all"),
        host: value("host"),
        seen: BTreeMap::new(),
        named: BTreeSet::new(),
        tried: Vec::new(),
        workers: Vec::new(),
    };
    if scratch.is_none() && bu_sys::user_ids() != (0, 0) {
        return Err(bad(&format!(
            "only root can run the system's tables (a private one: {})",
            "--spool DIR"
        )));
    }
    if tables.all && scratch.is_none() {
        let result = tables.round(&times);
        for mut worker in tables.workers {
            worker.child.wait()?;
        }
        return result.map(|()| 0);
    }
    // A test writes no file, and starts nothing that a second daemon could start twice.
    let test = tables.set.test;
    let mut lock = if scratch.is_none() && RUN_IS_NEW && !test { Some(Only::hold(program)?) } else { None };
    if !["foreground", "front", "debug", "once"].iter().any(|key| has(key)) {
        // The daemon takes the lock again for itself. What is wrong with a
        // private table is said while somebody can still read it.
        drop(lock);
        if let Some(dir) = scratch {
            private(dir)?;
        }
        detach(args, program, scratch.is_none_or(Path::is_absolute))?;
        return Ok(0);
    }
    if let Some(lock) = &mut lock {
        lock.name();
    }
    let notes = if scratch.is_none() { since_boot(program, test) } else { None };
    let mut notes = notes.map(|notes| Arc::new(Mutex::new(notes)));
    let mut mark = Fault::new(program, BOOTED);
    if scratch.is_none() {
        log(program, match notes {
            Some(_) => b"(CRON) INFO (Running @reboot jobs)",
            None => b"(CRON) INFO (Skipping @reboot jobs -- not system startup)",
        });
        if let Some(ways) = &tables.set.cronie {
            ways.begin(program)?;
        }
    }
    loop {
        if let Some(dir) = scratch {
            let jobs = private(dir)?;
            let table = dir.join("crontab").display().to_string();
            let caller = bu_sys::accounts::user_by_id(bu_sys::user_ids().0);
            let user = caller.map_or("CRON".into(), |user| String::from_utf8_lossy(&user.name).into_owned());
            let set = Setting { user, table, ..setting(true)? };
            let status = perform(due(jobs, &times, false)?, &set, has("once"), false);
            if has("once") {
                return Ok(status);
            }
        } else {
            if let Some(lock) = &mut lock {
                lock.name();
            }
            if notes.as_ref().is_some_and(|notes| tables.startup(notes)) {
                let done = if test { Ok(()) } else { all_started() };
                if done.is_ok() {
                    notes = None;
                }
                mark.tell(done);
            }
            // No minute has begun since the daemon started. What cannot be read is told.
            if let Some(minute) = times.last() {
                cronie::debug("sch", || format!("the minute of @{minute}"));
                let _ = tables.round(&times);
            }
        }
        let start = now()?;
        if times.is_empty() {
            times.push(start as i64);
        }
        rest(&mut tables.workers, Duration::from_secs(60 - start % 60))?;
        if times.len() == 181 {
            times.remove(0);
        }
        times.push(now()? as i64);
    }
}
/// The jobs of a private spool.
fn private(dir: &Path) -> io::Result<Vec<Job>> {
    let uid = bu_sys::user_ids().0;
    spool::directory(dir, uid)?;
    bu_cron::parse(&spool::read(&dir.join("crontab"), uid)?)
}
/// Start the daemon in the background. It leaves the folder it was started in,
/// unless a relative name of its spool needs that.
fn detach(args: &[OsString], program: &str, leave: bool) -> io::Result<()> {
    let mut c = bu_sys::again(program)?;
    c.arg("-f")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if leave {
        c.current_dir("/");
    }
    bu_sys::launch::new_session(&mut c, false);
    c.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Only there does a descriptor tell of the end. Elsewhere it is found at the next minute.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    #[test]
    fn fifty_workers_that_hang_hold_up_neither_another_one_nor_the_minute() {
        // Each ends when it reads the end of its input.
        let worker = |input: &io::PipeReader| {
            let mut worker = Command::new("/bin/sh");
            worker.args(["-c", "read -r _"]).stdin(input.try_clone().unwrap());
            worker
        };
        let mut workers = Vec::new();
        let (hang, hanging) = io::pipe().unwrap();
        for _ in 0..50 {
            start(worker(&hang), &mut workers).unwrap();
        }
        let (input, open) = io::pipe().unwrap();
        start(worker(&input), &mut workers).unwrap();
        let pid = workers[50].child.id() as i32;
        let minute = Duration::from_secs(4);
        let began = Instant::now();
        let ends = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            bu_sys::process::kill(pid, 0).unwrap();
            drop(open);
            // A zombie would still take a signal.
            while bu_sys::process::kill(pid, 0).is_ok() {
                std::thread::sleep(Duration::from_millis(5));
            }
            began.elapsed()
        });
        rest(&mut workers, minute).unwrap();
        assert!((minute..2 * minute).contains(&began.elapsed()));
        assert!(ends.join().unwrap() < minute / 2);
        assert_eq!(workers.len(), 50);
        drop(hanging);
        rest(&mut workers, Duration::from_secs(2)).unwrap();
        assert!(workers.is_empty());
    }
    #[test]
    fn drop_in_names() {
        for name in ["anacron", "e2scrub_all", "A-b_9"] {
            assert!(table_name(name.as_bytes(), false), "{name}");
        }
        for name in ["", "with.dot", ".placeholder", "x.dpkg-new", "a~", "#a#"] {
            assert!(!table_name(name.as_bytes(), false), "{name}");
        }
        for name in ["org.example-job", "_a.b-c-9"] {
            assert!(table_name(name.as_bytes(), true), "{name}");
        }
        for name in ["with.dot", "x.dpkg-new", "a.b-", "A.b-c", "a.b--c"] {
            assert!(!table_name(name.as_bytes(), true), "{name}");
        }
    }
}
