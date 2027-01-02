//! sudo(8): run a command as another user, as sudoers(5) allows it. Written
//! from the two manuals. Installed set-user-ID root, so everything before the
//! identity change treats the arguments, the environment, the limits, and the
//! signals as hostile.
//!
//! The order of the checks is fixed: the policy files, the caller's account,
//! the rule for this command, then the caller's password. A caller whose
//! command no rule allows types the password first and learns the answer
//! after it. The answers go to the auth log, or to syslogd when the file cannot be
//! written, and a command that is on record nowhere does not run.
#![forbid(unsafe_code)]
use std::os::unix::fs::OpenOptionsExt as _;

mod askpass;
mod edit;
mod env;
mod insult;
mod lecture;
mod list;
mod logfile;
mod notice;
mod request;
mod stamp;
mod tape;
mod wait;

use bu_accounts::{self as accounts, parse, parse::PasswordAge, Account, Database};
use bu_login::{
    input::{self, Held, Input, Modes, Stop},
    job,
    launch::{self, Ceilings, Limits, Session, Start},
    limits::Rules,
    pam::{self, Behind, Opened, Refused, Speaker, Way},
    session::{self, LoginDefs, Secret},
    su,
};
use bu_pam::{Code, Flags, Handle, Item};
use bu_sudoers::{
    root::{canonical, outside},
    Ceiling, Defaults, Descriptor, Digest, Error, Kind, Listing, Person, Policy, Roots, Site, Tag,
    Task, Wish,
};
use bu_sys::{
    handlers::caught,
    shell::{self, Fork},
    signal::{Sigaction, SIGHUP, SIGINT, SIGPIPE, SIGQUIT, SIGTERM, SIGTSTP},
    terminal::{lflag, TCSADRAIN},
    Termios,
};
use askpass::Helper;
use notice::Matter;
use request::{Mode, Refusal, Request, Shell};
use stamp::Stamp;
use std::{
    cell::{Cell, RefCell, RefMut},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::PermissionsExt,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

/// Whether the caller started sudoedit, which is another name for sudo -e.
static EDITS: OnceLock<bool> = OnceLock::new();
/// The name in messages and records.
fn name() -> &'static str {
    match EDITS.get() {
        Some(true) => "sudoedit",
        _ => "sudo",
    }
}
/// What the records say of a call that no rule allows.
const NOT_ALLOWED: &[u8] = b"command not allowed";
const REQUIRED: &[u8] = b"a password is required";
/// Why the account of a caller counts for nothing.
const LOCKED: &[u8] = b"account validation failure, is your account locked?";
const PROMPT: &[u8] = b"[sudo] password for %p: ";
/// What may end sudo while it waits for a password.
const ENDING: [i32; 4] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM];

fn root() -> &'static Path {
    Path::new("/")
}

/// One line on standard error, with the operands' own bytes.
fn say(parts: &[&[u8]]) {
    let line = [name().as_bytes(), b": ", &parts.concat(), b"\n"].concat();
    let _ = io::stderr().lock().write_all(&line);
}
/// The exit status of everything sudo itself refuses.
fn fail(parts: &[&[u8]]) -> u8 {
    say(parts);
    1
}

/// sudo, or sudoedit when the call has that name.
pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let name = argv.next().unwrap_or_default();
    let edits = Path::new(&name).file_name() == Some(OsStr::new("sudoedit"));
    start(argv, edits)
}
/// sudoedit, whatever the name of the call.
pub fn edit(argv: impl Iterator<Item = OsString>) -> ExitCode {
    start(argv.skip(1), true)
}

fn start(args: impl Iterator<Item = OsString>, edits: bool) -> ExitCode {
    bu_sys::rights::begin();
    bu_sys::quiet_sigpipe();
    let edits = *EDITS.get_or_init(|| edits);
    let args: Vec<_> = args.collect();
    let diag = bu_diag::Diagnostics(name());
    let (help, usage) = if edits {
        (request::EDIT_HELP, request::EDIT_USAGE)
    } else {
        (request::HELP, request::USAGE)
    };
    let request = match request::parse(&args, edits) {
        Ok(request) => request,
        Err(Refusal::Option(why)) => return fail(&[why.as_bytes()]).into(),
        Err(Refusal::Usage(why)) => {
            say(&[why.as_bytes()]);
            bu_sys::eprint!("{usage}");
            return ExitCode::FAILURE;
        }
    };
    if request.bare && bu_sys::user_ids().1 != 0 {
        return bare().into();
    }
    match request.mode {
        Mode::Help => return diag.report_help(help, 0),
        Mode::Version => {
            let status = diag.report_version(env!("CARGO_PKG_VERSION"), 0);
            if !cfg!(target_os = "macos") && bu_sys::user_ids().1 == 0 {
                idle(&request, &launch::raise_limits());
            }
            return status;
        }
        _ => {}
    }
    if cfg!(target_os = "macos") {
        return fail(&[bu_login::UNSUPPORTED.as_bytes()]).into();
    }
    if request.indirect {
        say(&[b"sudoedit doesn't need to be run via sudo"]);
    }
    if bu_sys::user_ids().1 != 0 {
        return fail(&[
            b"this copy does not run as root, so it cannot switch users; use the system's sudo",
        ])
        .into();
    }
    let umask = bu_sys::replace_umask(0o077);
    let limits = launch::raise_limits();
    run(&request, umask, &limits)
        .unwrap_or_else(|status| status)
        .into()
}

/// The answer to a call without a command.
fn bare() -> u8 {
    say(&[request::BARE.as_bytes()]);
    bu_sys::eprint!("{}", request::USAGE);
    1
}

/// Say what is wrong with the policy. A place in a file comes first, as from
/// a compiler, and a file as a whole has sudo's name in front.
fn report(errors: &[Error], files: &[bu_sudoers::File]) {
    for error in errors {
        let text = error.explain(files);
        if error.at.is_some() {
            let _ = io::stderr().lock().write_all(&[&text[..], b"\n"].concat());
        } else {
            say(&[&text]);
        }
    }
}

/// The full name of this host: the first one that /etc/hosts has for it. The
/// DNS has no say in who may do what.
fn full_name(hosts: &[u8], own: &[u8]) -> Option<Vec<u8>> {
    hosts.split(|&b| b == b'\n').find_map(|line| {
        let line = line.split(|&b| b == b'#').next()?;
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty());
        let address = std::str::from_utf8(words.next()?).ok()?;
        address.parse::<std::net::IpAddr>().ok()?;
        let names: Vec<_> = words.collect();
        let listed = names.iter().any(|name| name.eq_ignore_ascii_case(own));
        listed.then(|| names[0].to_vec())
    })
}

/// Why no lookup finds this host, which /etc/hosts does not have. The name servers are asked
/// for this message alone. A service of nsswitch.conf(5) that sudo does not ask could know
/// the host, and then there is nothing to say.
fn unresolved(host: &[u8]) -> Option<&'static str> {
    let config = fs::read(root().join("etc/nsswitch.conf")).unwrap_or_default();
    let services = bu_sudoers::services(&config, b"hosts", &["files", "dns"]);
    if services.iter().any(|service| !matches!(&service[..], "files" | "dns")) {
        return None;
    }
    if !services.iter().any(|service| service == "dns") {
        return Some(bu_inet::NO_HOST);
    }
    bu_inet::endpoints(host, 0).err().map(|why| bu_inet::lookup_reason(&why))
}

/// An account and what the rules need to know about it.
struct Known {
    account: Account,
    person: Person,
}
impl Known {
    fn new(db: &Database, account: Account) -> Self {
        let mut gids = account.groups.clone();
        gids.push(account.gid);
        let groups = db
            .group
            .lines()
            .filter_map(|line| parse::Group::parse(line.as_bytes()));
        let own = |group: &parse::Group| {
            let mut members = group.fields[3].split(|b| *b == b',');
            group.gid == account.gid || members.any(|name| name == account.name.as_bytes())
        };
        let person = Person {
            name: account.name.clone().into_bytes(),
            uid: account.uid,
            gids,
            groups: groups
                .filter(own)
                .map(|group| group.fields[0].to_vec())
                .collect(),
        };
        Self { account, person }
    }
    /// A name, or `#` and a number.
    fn look(db: &Database, word: &OsStr) -> Option<Self> {
        let text = word.to_str()?;
        let account = match text.strip_prefix('#') {
            Some(id) => session::account_by_uid(root(), accounts::parse::id(id.as_bytes())?),
            None => db.account(text),
        };
        Some(Self::new(db, account?))
    }
    fn find(db: &Database, word: &OsStr) -> Result<Self, u8> {
        Self::look(db, word).ok_or_else(|| fail(&[b"unknown user ", word.as_bytes()]))
    }
}

/// A group's name and ID.
type Group = (Vec<u8>, u32);

/// A group by name, or by `#` and a number.
fn group(word: &OsStr) -> Result<Group, u8> {
    let rows = fs::read(root().join("etc/group"))
        .map_err(|e| fail(&[b"/etc/group: ", bu_diag::file_error(&e).as_bytes()]))?;
    let id = word.as_bytes().strip_prefix(b"#").map(accounts::parse::id);
    rows.split(|&b| b == b'\n')
        .filter_map(accounts::parse::Group::parse)
        .find(|row| match id {
            Some(id) => id == Some(row.gid),
            None => row.fields[0] == word.as_bytes(),
        })
        .map(|row| (row.fields[0].to_vec(), row.gid))
        .ok_or_else(|| fail(&[b"unknown group ", word.as_bytes()]))
}

/// A command's file as found, and the same file with the symbolic links in
/// its directory resolved.
struct Found {
    /// The root directory in which the paths start.
    root: PathBuf,
    /// The whole path as named or as found in the search path.
    shown: PathBuf,
    /// The same as it was typed, which -l and a refusal print.
    named: PathBuf,
    /// The resolved path: the rules judge it, and it is what runs.
    real: PathBuf,
    /// Whether the search path has it through an entry for the current
    /// directory.
    here: bool,
}
impl Found {
    fn site(&self) -> Site<'_> {
        Site {
            root: &self.root,
            real: &self.real,
            typed: &self.shown,
        }
    }
}
/// A command that does not run because of its name: there is no such file, or
/// one in the current directory where that does not count. Or there is nothing
/// below its root directory, for this reason, which can be an unknown account.
enum Absent {
    Missing(OsString),
    Here(OsString),
    Root(Option<Vec<u8>>, Vec<u8>),
}

/// The file a command names below a root directory. A relative name has a
/// meaning only below the one that sudo itself has.
fn resolve(word: &OsStr, search: &OsStr, base: &Path) -> Option<Found> {
    let program = |path: PathBuf| {
        let file = if base == root() {
            path.clone()
        } else {
            outside(base, &canonical(base, &path).ok()?)
        };
        let meta = fs::metadata(file).ok()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
        let dir = canonical(base, path.parent()?).ok()?;
        let real = dir.join(path.file_name()?);
        Some(Found {
            root: base.to_owned(),
            named: path.clone(),
            shown: path,
            real,
            here: false,
        })
    };
    let here = std::env::current_dir().ok().filter(|_| base == root());
    if word.as_bytes().contains(&b'/') {
        return match here {
            Some(here) => program(here.join(word)).map(|found| Found {
                // An absolute name is shown as written; a relative one, resolved.
                shown: if Path::new(word).is_absolute() {
                    word.into()
                } else {
                    found.real.clone()
                },
                named: word.into(),
                ..found
            }),
            None => program(word.into()).filter(|_| Path::new(word).is_absolute()),
        };
    }
    let (mut dirs, mut last) = (Vec::new(), Vec::new());
    for dir in search.as_bytes().split(|&b| b == b':') {
        // sudo(8): the current directory comes last, wherever it is in PATH.
        if dir.is_empty() || dir == b"." {
            last.extend(here.clone());
        } else {
            dirs.extend(here.as_ref().map(|here| here.join(OsStr::from_bytes(dir))));
            if here.is_none() && dir.starts_with(b"/") {
                dirs.push(OsStr::from_bytes(dir).into());
            }
        }
    }
    let find = |dirs: Vec<PathBuf>| dirs.into_iter().find_map(|dir| program(dir.join(word)));
    find(dirs).or_else(|| {
        find(last).map(|found| Found {
            here: true,
            ..found
        })
    })
}
/// The same, where `ignore_dot` can leave the current directory out.
fn find(word: &OsStr, defaults: &Defaults, base: &Path) -> Result<Found, Absent> {
    match resolve(word, &env::search_path(defaults), base) {
        None => Err(Absent::Missing(word.to_owned())),
        Some(found) if found.here && defaults.ignore_dot => Err(Absent::Here(word.to_owned())),
        Some(found) => Ok(found),
    }
}

/// What a call names to run: the file, its arguments, its own name for it, and
/// the shell of -i or -s.
#[derive(Clone)]
struct Words {
    file: OsString,
    args: Vec<OsString>,
    arg0: OsString,
    shell: OsString,
}

/// A path of the policy or of an option, with a home directory in place of `~` or
/// `~NAME`. Without one there is no such path, and the error has the name of an
/// unknown account, if that is why.
fn expand<'a>(
    db: &Database,
    target: &Account,
    path: &'a [u8],
) -> Result<OsString, Option<&'a [u8]>> {
    let path = match path.strip_prefix(b"~") {
        None => path.to_vec(),
        Some(rest) => {
            let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
            let (name, rest) = rest.split_at(end);
            let home = if name.is_empty() {
                target.home.clone()
            } else {
                let account = std::str::from_utf8(name).ok();
                let account = account.and_then(|name| db.account(name));
                account.map(|account| account.home).ok_or(Some(name))?
            };
            [home.as_bytes(), rest].concat()
        }
    };
    if !path.starts_with(b"/") {
        return Err(None);
    }
    Ok(OsString::from_vec(path))
}

/// The files that a call can mean. A rule or a setting can give the command
/// another root directory, and the name can be that of another file there.
struct Choice {
    words: Words,
    /// The root directory from the settings, for a rule without CHROOT, and the
    /// file there.
    usual: Option<Vec<u8>>,
    own: Result<Found, Absent>,
    /// The same for each value of CHROOT in the caller's rules.
    rules: Vec<(Vec<u8>, Result<Found, Absent>)>,
    /// Which of `rules` the rule for this command has.
    picked: Option<usize>,
    /// Whether the policy does not say which root directory it is.
    doubt: bool,
}
impl Choice {
    /// What the policy says about the root directory.
    fn value(&self) -> Option<&[u8]> {
        match self.picked {
            Some(at) => Some(&self.rules[at].0),
            None => self.usual.as_deref(),
        }
    }
    /// The root directory that a record names.
    fn root<'a>(&'a self, asked: Option<&'a OsStr>) -> Option<&'a [u8]> {
        match self.value() {
            Some(b"*") => asked.map(OsStr::as_bytes),
            value => value,
        }
    }
    fn found(&self) -> &Result<Found, Absent> {
        match self.picked {
            Some(at) => &self.rules[at].1,
            None => &self.own,
        }
    }
    /// The files for the rules. An exclusion without CHROOT also holds for a path
    /// that is a file only below another root directory.
    fn roots(&self) -> Roots<'_> {
        fn site(found: &Result<Found, Absent>) -> Option<Site<'_>> {
            found.as_ref().ok().map(Found::site)
        }
        let rules = self.rules.iter();
        let rules: Vec<_> = rules.map(|(own, found)| (&own[..], site(found))).collect();
        let word = Path::new(&self.words.file);
        let absent = rules.iter().find_map(|(_, site)| *site).unwrap_or(Site {
            root: root(),
            real: word,
            typed: word,
        });
        Roots {
            own: site(&self.own).unwrap_or(Site {
                root: root(),
                ..absent
            }),
            chosen: self.picked.and_then(|at| rules[at].1),
            rules,
        }
    }
}

/// What a rule lets the caller do, with the settings behind its tags.
struct Permit {
    setenv: bool,
    noexec: bool,
    follow: bool,
    /// The root directory of the rule, as `runchroot` has it.
    root: Option<Vec<u8>>,
    /// Where the command runs, as `runcwd` has it.
    directory: Option<Vec<u8>>,
    /// The seconds that the command may take, where 0 has no end.
    timeout: u32,
    /// The streams that go into a log.
    logs: [bool; 5],
    /// What each rule says about the file.
    digests: Vec<Rc<Vec<Digest>>>,
}

/// One invocation, once its caller is known.
struct Call<'a> {
    request: &'a Request,
    /// The caller's resource limits.
    limits: &'a Limits,
    /// The caller's umask.
    mask: u32,
    policy: Policy,
    /// The settings for this caller, target, and command.
    defaults: Defaults,
    caller: Known,
    host: Vec<u8>,
    tty: Option<String>,
    defs: LoginDefs,
    /// Whose password sudo asks for.
    asked: Account,
    stamp: Option<Stamp>,
    /// The rules of /etc/pam.d for this call, once they are read.
    pam: RefCell<Option<Handle>>,
    /// For the log file, once there is a command.
    event: Option<logfile::Event>,
    /// Why no rule allows the call, for the records of it.
    verdict: Option<(Matter, &'static [u8])>,
    /// Whether the log file could not be written.
    unlogged: Cell<bool>,
    /// Whether the caller knows that the auth log cannot be written.
    elsewhere: Cell<bool>,
    /// For the records: the target and the command.
    target: String,
    command: Vec<u8>,
}

/// What -k, -K, and -V have to say about this host and about the policy, as the original
/// does. They need no policy, so they do not fail for want of a good one.
fn idle(request: &Request, limits: &Limits) {
    let Ok(db) = Database::read_for_login(root()) else {
        return;
    };
    let Some(account) = session::account_by_uid(root(), session::real_uid()) else {
        return;
    };
    let mut call = Call::new(request, limits, 0, Known::new(&db, account));
    let _ = call.read_policy();
}

fn run(asked: &Request, umask: u32, limits: &Limits) -> Result<u8, u8> {
    // The policy decides whether a call without a command starts a shell.
    let shell = Request {
        shell: Some(Shell::Caller),
        ..asked.clone()
    };
    let request = if asked.bare { &shell } else { asked };
    let uid = session::real_uid();
    let failed = |e: io::Error| {
        fail(&[
            b"remembered authentications: ",
            bu_diag::file_error(&e).as_bytes(),
        ])
    };
    let forgotten = match request.mode {
        Mode::Remove => Some(stamp::forget_all(uid)),
        Mode::Reset => Some(stamp::forget(uid)),
        _ => None,
    };
    if let Some(done) = forgotten {
        idle(request, limits);
        return done.map(|()| 0).map_err(failed);
    }
    let db = Database::read_for_login(root()).map_err(|why| fail(&[why.as_bytes()]))?;
    let caller = session::account_by_uid(root(), uid)
        .map(|account| Known::new(&db, account))
        .ok_or_else(|| fail(&[b"you do not exist in the passwd database"]))?;
    let mut call = Call::new(request, limits, umask, caller);
    call.read_policy().map_err(|why| call.refuse("policy", &[&why]))?;
    let doubts = call.policy.doubts(&call.caller.person);
    if !doubts.is_empty() {
        say(&[
            b"/etc/hosts has no full name for ",
            &call.host,
            b", so it is not known whether this host is ",
            &doubts.join(&b", "[..]),
        ]);
    }
    match request.mode {
        Mode::Validate => call.validate(&db),
        Mode::List => call.list(&db),
        Mode::Edit => call.edit(&db, umask),
        _ => call.start(&db, umask),
    }
}

impl<'a> Call<'a> {
    /// The call before anything is known of the policy.
    fn new(request: &'a Request, limits: &'a Limits, umask: u32, caller: Known) -> Self {
        let host = bu_sys::system_fields().map_or_else(
            |_| b"localhost".to_vec(),
            |fields| fields[1].as_bytes().to_vec(),
        );
        let words: Vec<_> = request.command.iter().map(|word| word.as_bytes()).collect();
        Self {
            request,
            limits,
            mask: umask,
            policy: Policy::default(),
            defaults: Defaults::default(),
            command: words.join(&b' '),
            target: request
                .user
                .as_deref()
                .map_or("root".into(), |user| user.to_string_lossy().into_owned()),
            tty: session::stdin_terminal(),
            defs: LoginDefs::read(root()),
            asked: caller.account.clone(),
            stamp: None,
            pam: RefCell::new(None),
            event: None,
            verdict: None,
            unlogged: Cell::new(false),
            elsewhere: Cell::new(false),
            caller,
            host,
        }
    }
    /// Read the policy, and name what is wrong with it. The answer says why there is none.
    fn read_policy(&mut self) -> Result<(), Vec<u8>> {
        const NONE: &[u8] = b"no valid sudoers sources found, quitting";
        match bu_sudoers::installed(root(), &self.host) {
            Ok(policy) => self.policy = policy,
            Err((files, errors)) => {
                self.own_up(&errors, &files, Defaults::default());
                return Err(NONE.into());
            }
        }
        // Without the addresses, a rule that leaves out a network would hold in it.
        // Settings can be for a network too, so this comes before any is read.
        self.policy
            .find_networks()
            .map_err(|e| [b"network interfaces: ", bu_diag::file_error(&e).as_bytes()].concat())?;
        self.policy.read_netgroups(root(), Some(&self.caller.person));
        let general = self.find_host();
        if let Some(host) = &self.request.host {
            // -l shows what the rules say on that host.
            self.policy.host = host.as_bytes().to_vec();
            self.policy.unnamed = false;
            self.host = self.policy.host.clone();
        }
        self.policy.fold_names();
        // A setting for this host or for the caller can say how netgroups match.
        let settled = self.policy.settle_netgroups(Some(&self.caller.person));
        let files = std::mem::take(&mut self.policy.files);
        let quiet = general.ignore_unknown_defaults;
        let mut mistakes = settled.as_ref().err().unwrap_or(&self.policy.mistakes).clone();
        mistakes.retain(|mistake| !(quiet && mistake.kind == Kind::Unknown));
        self.own_up(&mistakes, &files, general);
        self.policy.files = files;
        settled.map_err(|_| NONE.into())
    }
    /// Find the full name of this host, if `fqdn` is on. The answer is the settings for all.
    fn find_host(&mut self) -> Defaults {
        let general = self.policy.defaults(None);
        if general.fqdn {
            let hosts = fs::read(root().join("etc/hosts")).unwrap_or_default();
            if let Some(name) = full_name(&hosts, &self.host) {
                self.policy.host.clone_from(&name);
                self.host = name;
            } else if let Some(why) = unresolved(&self.host) {
                self.defaults = general.clone();
                self.warn(&[b"unable to resolve host ", &self.host[..], b": ", why.as_bytes()].concat());
            }
            self.policy.unnamed = !self.host.contains(&b'.');
        }
        general
    }
}
impl Call<'_> {
    /// Add a record to the auth log. The caller hears once that the file cannot be written.
    /// An error means that nothing has the record.
    fn log(&self, refused: Option<&str>) -> accounts::Result<()> {
        let record = accounts::session::Record {
            program: name(),
            user: &self.caller.account.name,
            target: &self.target,
            tty: self.tty.as_deref().unwrap_or("-"),
            refused,
            // The log keeps printable ASCII only.
            cmd: &String::from_utf8_lossy(&self.command),
        };
        let Err(missed) = accounts::log(root(), &record) else {
            return Ok(());
        };
        if !missed.elsewhere {
            let start = bu_diag::Message::from("auth log: ");
            return Err(start + missed.why);
        }
        if !self.elsewhere.replace(true) {
            say(&[b"unable to write log file ", &missed.why]);
        }
        Ok(())
    }
    /// A refusal that only the auth log hears of.
    fn refuse(&self, why: &str, parts: &[&[u8]]) -> u8 {
        self.refuse_as(why, Matter::Private, b"", parts)
    }
    /// A refusal for the other records too, which say `text`.
    fn refuse_as(&self, why: &str, matter: Matter, text: &[u8], parts: &[&[u8]]) -> u8 {
        let _ = self.log(Some(why));
        let mailed = self.tell(matter, Some(text));
        let rules = [
            Matter::NoUser,
            Matter::NoHost,
            Matter::NoRule,
            Matter::NoListing,
        ];
        if !rules.contains(&matter) {
            fail(parts);
            return if matter == Matter::Unasked {
                fail(&[REQUIRED])
            } else {
                1
            };
        }
        let mut answer = [&parts.concat(), &b"\n"[..]].concat();
        if mailed {
            answer.extend(b"This incident has been reported to the administrator.\n");
        }
        let _ = io::stderr().lock().write_all(&answer);
        1
    }

    /// The host name up to its first dot, which messages show.
    fn short(&self) -> &[u8] {
        self.host.split(|&b| b == b'.').next().unwrap_or_default()
    }

    /// Refuse a call that the policy has no answer for, and name the line.
    fn unanswered(&self, error: Error) -> u8 {
        let why = [&b"no answer from "[..], &error.bytes()].concat();
        report(&[error], &self.policy.files);
        self.refuse_as(
            "policy",
            Matter::Other,
            &why,
            &[b"the policy gives no answer for this command"],
        )
    }
    /// The settings for this caller, a target, and the command if there is one.
    fn settings(&self, target: &Person, task: Option<Task>) -> Result<Defaults, u8> {
        let mut defaults = self.policy.defaults(Some((&self.caller.person, target)));
        if let Some(task) = task {
            let done = self.policy.command_defaults(&mut defaults, task);
            done.map_err(|e| self.unanswered(e))?;
        }
        if self.exempt(&defaults) {
            defaults.secure_path = None;
        }
        Ok(defaults)
    }
    fn exempt(&self, defaults: &Defaults) -> bool {
        let group = defaults.exempt_group.as_ref();
        group.is_some_and(|name| self.caller.person.groups.contains(name))
    }
    /// Take these settings, and refuse what they refuse to everyone. They also
    /// say whose password counts and what is remembered, so those for a command
    /// have to be among them from the start.
    fn settle(&mut self, db: &Database, target: &Known, task: Option<Task>) -> Result<(), u8> {
        self.defaults = self.settings(&target.person, task)?;
        let list = matches!(self.request.mode, Mode::List);
        self.asked = if list {
            // What the caller may do is only the caller's to ask.
            self.caller.account.clone()
        } else if self.defaults.rootpw {
            Known::find(db, OsStr::new("root"))?.account
        } else if self.defaults.runaspw {
            Known::find(db, OsStr::from_bytes(&self.defaults.runas_default))?.account
        } else if self.defaults.targetpw {
            target.account.clone()
        } else {
            self.caller.account.clone()
        };
        let uid = self.caller.account.uid;
        self.stamp = Stamp::new(uid, self.asked.uid, self.defaults.timestamp_type);
        if self.caller.account.uid == 0 && !self.defaults.root_sudo {
            return Err(self.refuse(
                "root-sudo",
                &[b"sudoers specifies that root is not allowed to sudo"],
            ));
        }
        if self.defaults.requiretty && File::open("/dev/tty").is_err() {
            return Err(self.refuse_as(
                "terminal",
                Matter::Other,
                b"no tty",
                &[b"sorry, you must have a tty to run sudo"],
            ));
        }
        let other = self.request.close_from.is_some_and(|from| from != self.defaults.closefrom);
        if other && !self.defaults.closefrom_override {
            return Err(self.refuse_as(
                "close-from",
                Matter::Other,
                b"user not allowed to override closefrom limit",
                &[b"you are not permitted to use the -C option"],
            ));
        }
        Ok(())
    }
    /// Refuse a -T that the policy does not leave to the caller.
    fn check_timeout(&self) -> Result<(), u8> {
        if self.request.timeout.is_none() || self.defaults.user_command_timeouts {
            return Ok(());
        }
        Err(self.refuse_as(
            "command-timeout",
            Matter::Other,
            b"user not allowed to set a command timeout",
            &[b"sorry, you are not allowed set a command timeout"],
        ))
    }
    /// `runas_check_shell`: refuse a target without a login shell.
    fn check_shell(&self, target: &Account) -> Result<(), u8> {
        if !self.defaults.runas_check_shell || session::shells(root()).contains(&target.shell) {
            return Ok(());
        }
        let shell = target.shell.as_bytes();
        let why = [
            b"invalid shell for user ",
            target.name.as_bytes(),
            b": ",
            shell,
        ]
        .concat();
        Err(self.refuse_as("target-shell", Matter::Other, &why, &[&why]))
    }

    /// Whether -l or -v goes on without a password.
    fn free(&self, when: Listing) -> bool {
        let tags = || {
            self.policy
                .entries(&self.caller.person)
                .flat_map(|spec| &spec.commands)
                .filter(|command| !command.negated)
                .map(|command| command.tags.get(Tag::Passwd) == Some(false))
        };
        match when {
            Listing::Never => true,
            Listing::Always => false,
            _ if !self.defaults.authenticate => true,
            Listing::Any => tags().any(|free| free),
            // Also for a caller without a rule, who then hears of that at once.
            Listing::All => tags().all(|free| free),
        }
    }

    fn list(&mut self, db: &Database) -> Result<u8, u8> {
        let request = self.request;
        let (target, group) = self.target(db, None)?;
        let asked = std::mem::take(&mut self.command);
        self.record(&target, group.as_ref(), vec!["list".into()]);
        self.command = asked.clone();
        self.settle(db, &target, None)?;
        // As in the original, the target of a rule without a list is that of the
        // caller's settings, also with -U.
        let usual = self.usual(db, None)?;
        let other = request.other.as_deref();
        let subject = match other {
            Some(other) => Known::find(db, other)?,
            None => Known::new(db, self.caller.account.clone()),
        };
        let free = self.free(self.defaults.listpw);
        self.command.splice(0..0, *b"list ");
        if other.is_none() && request.command.is_empty() {
            self.known();
        }
        self.authenticate(!free, false)?;
        if subject.account.uid != self.caller.account.uid && self.caller.account.uid != 0 {
            let zero = Known::find(db, OsStr::new("root"))?;
            let mut all = false;
            for target in [&zero, &subject] {
                let wish = self.wish(&self.caller, target, None, usual);
                let grant = self.policy.decide(&wish, Task::List);
                all |= grant.map_err(|e| self.unanswered(e))?.is_some();
            }
            if !all {
                let blank: &[u8] = if asked.is_empty() { b"" } else { b" " };
                return Err(self.refuse_as(
                    "policy",
                    Matter::NoListing,
                    NOT_ALLOWED,
                    &[
                        b"Sorry, user ",
                        &self.caller.person.name,
                        b" is not allowed to execute 'list",
                        blank,
                        &asked,
                        b"' as ",
                        &subject.person.name,
                        b" on ",
                        self.short(),
                        b".",
                    ],
                ));
            }
        }
        self.flag_admin();
        self.check_timeout()?;
        let mut out = Vec::new();
        if request.command.is_empty() {
            let usual = self.defaults.runchroot.clone();
            self.check_root(usual.as_deref(), b"list")?;
            if self.policy.entries(&subject.person).next().is_none() {
                if other.is_none() && self.caller.account.uid != 0 {
                    return Err(self.may_not_run());
                }
                out = [
                    b"User ",
                    &subject.person.name[..],
                    b" is not allowed to run sudo on ",
                    self.short(),
                    b".\n",
                ]
                .concat();
                print(&out)?;
                return Ok(0);
            }
            out.extend(list::rules(
                &self.policy,
                &subject.person,
                self.short(),
                &self.defaults.runas_default,
                request.long,
                list::width(),
            ));
        } else {
            self.check_shell(&target.account)?;
            let args = &request.command[1..];
            let choice = self.choice(db, &subject, &target, group.as_ref())?;
            let wish = self.wish(&subject, &target, group.as_ref(), usual);
            let roots = choice.roots();
            let grant = self.policy.decide(&wish, Task::RunIn(&roots, args));
            let grant = grant.map_err(|e| self.unanswered(e))?;
            let found = choice.found().as_ref();
            let known = self.policy.entries(&subject.person).next().is_some();
            let found = match found {
                Err(absent) if known || self.defaults.path_info => return Err(self.missing(absent)),
                _ if !known && other.is_none() && self.caller.account.uid != 0 => {
                    return Err(self.may_not_run());
                }
                found => found.map_err(|absent| self.missing(absent))?,
            };
            let Some(grant) = grant else {
                return Ok(1);
            };
            self.check_root(choice.value(), b"list")?;
            let settings = self.settings(&target.person, Some(Task::RunIn(&roots, args)))?;
            self.check_single(&choice, grant.chroot().or(settings.runchroot.as_deref()))?;
            if request.long {
                out.extend(list::rule(&grant, &self.defaults.runas_default, &subject.person.name));
                out.extend(b"    Matched: ");
            }
            out.extend(found.named.as_os_str().as_bytes());
            for arg in args {
                out.push(b' ');
                out.extend(arg.as_bytes());
            }
            out.push(b'\n');
        }
        print(&out)?;
        Ok(0)
    }

    fn validate(&mut self, db: &Database) -> Result<u8, u8> {
        let (target, group) = self.target(db, None)?;
        self.record(&target, group.as_ref(), vec!["validate".into()]);
        self.settle(db, &target, None)?;
        let free = self.free(self.defaults.verifypw);
        let known = self.known();
        let shown = self.authenticate(!free, false)?;
        self.check_timeout()?;
        if !known && self.caller.account.uid != 0 {
            return Err(self.may_not_run());
        }
        self.check_root(self.defaults.runchroot.as_deref(), b"validate")?;
        self.flag_admin();
        // Only a password, given now or on record, is worth remembering.
        let keep = shown && !self.request.no_update && !self.request.fresh;
        if let Some(stamp) = self.stamp.as_ref().filter(|_| keep) {
            stamp.update().map_err(|e| {
                fail(&[
                    b"authentication not remembered: ",
                    bu_diag::file_error(&e).as_bytes(),
                ])
            })?;
        }
        Ok(0)
    }

    /// Whether the caller has a rule for this host. Otherwise -l and -v have
    /// nothing to say.
    fn known(&mut self) -> bool {
        let known = self.policy.entries(&self.caller.person).next().is_some();
        if !known {
            self.verdict = Some((Matter::NoListing, NOT_ALLOWED));
        }
        known
    }
    fn may_not_run(&self) -> u8 {
        self.refuse_as(
            "policy",
            Matter::NoListing,
            NOT_ALLOWED,
            &[
                b"Sorry, user ",
                &self.caller.person.name,
                b" may not run sudo on ",
                self.short(),
                b".",
            ],
        )
    }

    fn target(&self, db: &Database, task: Option<Task>) -> Result<(Known, Option<Group>), u8> {
        let group = self.request.group.as_deref().map(group).transpose()?;
        let target = match (&self.request.user, &group) {
            (Some(user), _) => Known::find(db, user)?,
            (None, Some(_)) => Known::new(db, self.caller.account.clone()),
            (None, None) => {
                let name = self.usual_name(db, task)?;
                let word = OsStr::from_bytes(&name);
                // As in the original, a name of no account leaves the target at
                // root, and a number does not.
                match Known::look(db, word) {
                    None if !name.starts_with(b"#") => Known::find(db, OsStr::new("root"))?,
                    None => return Err(fail(&[b"unknown user ", &name])),
                    Some(known) => known,
                }
            }
        };
        Ok((target, group))
    }
    /// What `runas_default` says to this caller for this command.
    fn usual_name(&self, db: &Database, task: Option<Task>) -> Result<Vec<u8>, u8> {
        let zero = db
            .account("root")
            .map(|account| Known::new(db, account).person);
        let settings = self.settings(&zero.unwrap_or_default(), task)?;
        Ok(settings.runas_default)
    }
    /// The user ID of that account, if it exists. Rules without a list of
    /// targets are for that one.
    fn usual(&self, db: &Database, task: Option<Task>) -> Result<Option<u32>, u8> {
        let name = self.usual_name(db, task)?;
        let known = Known::look(db, OsStr::from_bytes(&name));
        Ok(known.map(|known| known.account.uid))
    }
    fn wish<'a>(
        &self,
        caller: &'a Known,
        target: &'a Known,
        group: Option<&'a Group>,
        usual: Option<u32>,
    ) -> Wish<'a> {
        Wish {
            usual,
            caller: &caller.person,
            target: &target.person,
            group: group.map(|(name, gid)| (&name[..], *gid)),
        }
    }
    fn missing(&self, absent: &Absent) -> u8 {
        match absent {
            Absent::Root(unknown, why) => {
                unknown.iter().for_each(|line| say(&[line]));
                self.refuse("root-directory", &[why])
            }
            Absent::Missing(word) => {
                let status = self.refuse("not-found", &[word.as_bytes(), b": command not found"]);
                if word == "cd" && !matches!(self.request.mode, Mode::List) {
                    say(&[b"\"cd\" is a shell built-in command, it cannot be run directly."]);
                    say(&[b"the -s option may be used to run a privileged shell."]);
                    say(&[b"the -D option may be used to run a command in a specific directory."]);
                }
                status
            }
            Absent::Here(word) => {
                let word = word.as_bytes();
                let status = self.refuse("not-found", &[b"ignoring \"", word, b"\" found in '.'"]);
                let advice = [
                    b"Use \"sudo ./",
                    word,
                    b"\" if this is the \"",
                    word,
                    b"\" you wish to run.\n",
                ];
                let _ = io::stderr().lock().write_all(&advice.concat());
                status
            }
        }
    }
    /// The root directory that a value of CHROOT or of `runchroot` stands for.
    fn base(
        &self,
        db: &Database,
        target: &Account,
        value: Option<&[u8]>,
    ) -> Result<PathBuf, Absent> {
        let asked = self.request.chroot.as_deref().map(OsStr::as_bytes);
        let value = match value {
            Some(b"*") => asked,
            value => value,
        };
        let Some(value) = value else {
            return Ok(root().into());
        };
        let path = expand(db, target, value).map_err(|unknown| {
            let unknown = unknown.map(|name| [b"unknown user ", name].concat());
            let invalid = [b"invalid chroot directory: ", value].concat();
            Absent::Root(unknown, invalid)
        })?;
        // One name is resolved once, so what is judged is what the command gets.
        let found = fs::canonicalize(&path).and_then(|path| {
            let folder = fs::metadata(&path)?.is_dir();
            folder
                .then_some(path)
                .ok_or_else(|| io::ErrorKind::NotADirectory.into())
        });
        found.map_err(|e| {
            let why = bu_diag::file_error(&e);
            let line = [
                b"unable to change root to ",
                path.as_bytes(),
                b": ",
                why.as_bytes(),
            ];
            Absent::Root(None, line.concat())
        })
    }
    /// The files that the call can mean, and which of them the policy means. A
    /// call that no rule allows, or one whose rules give no answer, has none.
    fn choice(
        &self,
        db: &Database,
        caller: &Known,
        target: &Known,
        group: Option<&Group>,
    ) -> Result<Choice, u8> {
        let settings = self.settings(&target.person, None)?;
        let words = self.words(target);
        let find = |value: Option<&[u8]>| {
            let base = self.base(db, &target.account, value)?;
            find(&words.file, &settings, &base)
        };
        let rules = self.policy.chroots(&caller.person).into_iter();
        let rules = rules.map(|value| (value.to_vec(), find(Some(value)))).collect();
        let mut choice = Choice {
            own: find(settings.runchroot.as_deref()),
            usual: settings.runchroot.clone(),
            rules,
            picked: None,
            doubt: false,
            words: words.clone(),
        };
        // A setting for one command can give it another root directory, and then it
        // has to be a setting for the command there too.
        for _ in 0..2 {
            let roots = choice.roots();
            let task = Task::RunIn(&roots, &choice.words.args);
            let special = self.settings(&target.person, Some(task))?;
            let wish = self.wish(caller, target, group, self.usual(db, Some(task))?);
            let Ok(Some(grant)) = self.policy.decide(&wish, task) else {
                return Ok(choice);
            };
            if let Some(value) = grant.chroot() {
                choice.picked = choice.rules.iter().position(|(own, _)| own == value);
                return Ok(choice);
            }
            choice.doubt = special.unrooted;
            if special.runchroot == choice.usual {
                return Ok(choice);
            }
            choice.own = find(special.runchroot.as_deref());
            choice.usual = special.runchroot;
        }
        choice.doubt = true;
        Ok(choice)
    }
    /// Refuse a -R that the policy does not leave to the caller.
    fn check_root(&self, value: Option<&[u8]>, command: &[u8]) -> Result<(), u8> {
        let Some(asked) = self.request.chroot.as_ref().filter(|_| value != Some(b"*")) else {
            return Ok(());
        };
        Err(self.refuse_as(
            "root-directory",
            Matter::Other,
            &[
                b"user not allowed to change root directory to ",
                asked.as_bytes(),
            ]
            .concat(),
            &[b"you are not permitted to use the -R option with ", command],
        ))
    }
    /// Refuse a command whose file was found for another root directory than the
    /// policy gives it, or for one of several.
    fn check_single(&self, choice: &Choice, value: Option<&[u8]>) -> Result<(), u8> {
        if !choice.doubt && value == choice.value() {
            return Ok(());
        }
        Err(self.refuse_as(
            "root-directory",
            Matter::Other,
            b"no single root directory",
            &[b"the policy gives no single root directory for this command"],
        ))
    }
    /// What the call names to run.
    fn words(&self, target: &Known) -> Words {
        let request = self.request;
        let Some(kind) = request.shell else {
            // The command sees its name as it was typed.
            let file = request.command[0].clone();
            return Words {
                arg0: file.clone(),
                file,
                args: request.command[1..].to_vec(),
                shell: OsString::new(),
            };
        };
        let shell = match kind {
            Shell::Login => OsString::from(&target.account.shell),
            Shell::Caller => std::env::var_os("SHELL")
                .filter(|shell| !shell.is_empty())
                .unwrap_or_else(|| OsString::from(&self.caller.account.shell)),
        };
        let mut args = Vec::new();
        if !request.command.is_empty() {
            args = vec!["-c".into(), request::escaped(&request.command)];
        }
        Words {
            file: shell.clone(),
            args,
            arg0: match kind {
                Shell::Login => launch::arg0(&shell, true),
                Shell::Caller => shell.clone(),
            },
            shell,
        }
    }

    fn start(&mut self, db: &Database, umask: u32) -> Result<u8, u8> {
        let request = self.request;
        let (mut target, mut group) = self.target(db, None)?;
        let mut choice = self.choice(db, &self.caller, &target, group.as_ref())?;
        // The settings for the command can name another target, and -i runs the
        // shell of that one.
        let uid = target.account.uid;
        let named = Task::RunIn(&choice.roots(), &choice.words.args);
        (target, group) = self.target(db, Some(named))?;
        if target.account.uid != uid {
            choice = self.choice(db, &self.caller, &target, group.as_ref())?;
        }
        let roots = choice.roots();
        let task = Task::RunIn(&roots, &choice.words.args);
        if request.bare && !self.settings(&target.person, Some(task))?.shell_noargs {
            return Err(bare());
        }
        self.record(&target, group.as_ref(), request.command.clone());
        self.settle(db, &target, Some(task))?;
        let found = match choice.found() {
            Ok(found) => found,
            Err(absent) => {
                // What is there, below a directory of root's too, is for those whose
                // password and rules say that they may know.
                self.permit(db, &target, group.as_ref(), task, Some(absent))?;
                self.check_root(choice.value(), choice.words.file.as_bytes())?;
                return Err(self.missing(absent));
            }
        };
        let path = found.real.clone();
        let base = choice.root(request.chroot.as_deref());
        let named = found.named.as_os_str();
        let command = [&[named.into()], &choice.words.args[..]].concat();
        self.record(&target, group.as_ref(), command);
        if let Some(event) = &mut self.event {
            event.root = base.map(<[u8]>::to_vec);
            if request.shell == Some(Shell::Login) {
                event.dir = target.account.home.clone().into_bytes();
            }
        }
        let permit = self.permit(db, &target, group.as_ref(), task, None)?;
        // The auth log names the file that runs, and the others the one that was asked for or
        // that the rule names.
        let command = [&[path.clone().into()], &choice.words.args[..]].concat();
        self.command = command.join(OsStr::new(" ")).into_encoded_bytes();
        // A login shell knows itself by its name, but Bash with -c only by this option. The
        // rules are for the command without it.
        let named_bash = path.file_name() == Some(OsStr::new("bash"));
        let told = request.shell == Some(Shell::Login) && named_bash && !choice.words.args.is_empty();
        if let Some(event) = self.event.as_mut().filter(|_| told) {
            event.command.insert(1, "--login".into());
        }
        self.check_shell(&target.account)?;
        self.check_root(choice.value(), named.as_bytes())?;
        let value = permit.root.as_ref().or(self.defaults.runchroot.as_ref());
        self.check_single(&choice, value.map(Vec::as_slice))?;
        let directory = self.directory(db, &target.account, &permit, named)?;
        if let (Some(event), Some(directory)) = (&mut self.event, &directory) {
            event.dir = directory.as_bytes().to_vec();
            // A relative path is one from the caller's directory, and would name another file.
            let relative = |word: &&mut OsString| Path::new(word).is_relative();
            if let Some(word) = event.command.first_mut().filter(relative) {
                *word = path.clone().into();
            }
        }
        let Words {
            mut args, arg0, shell, ..
        } = choice.words.clone();
        let scene = env::Scene {
            request,
            defaults: &self.defaults,
            free: permit.setenv,
            caller: &self.caller.account,
            target: &target.account,
            shell: &shell,
            path: path.as_os_str(),
            args: &args,
            tty: self.tty.as_deref(),
        };
        let mut env = env::build(&scene, std::env::vars_os())
            .map_err(|why| self.refuse_as("environment", Matter::Other, &why, &[&why]))?;
        if told {
            args.insert(0, "--login".into());
        }

        let mut umask = self.umask(umask);
        if !self.defaults.umask_set && !pam::governs() {
            umask = self.defs.session_umask(root(), &target.account, umask);
        }
        // Before the log has files that the command does not get either.
        self.close()?;
        let words = [&[arg0.clone()], &args[..]].concat();
        let scene = tape::Scene {
            target: &target,
            group: group.as_ref(),
            path: &path,
            words: &words,
            env: &env,
        };
        let tape = self.tape(db, &permit, &scene)?;
        // Nothing follows in the log of a command that does not start.
        let over = |status| {
            self.untape(tape.as_deref());
            status
        };
        let rules = (!pam::governs()).then(|| Rules::read(name(), &target.account));
        self.regroup(&mut target.account, group);
        self.allowed().map_err(over)?;
        if request.background {
            match shell::fork()
                .map_err(|e| over(fail(&[b"fork: ", bu_diag::file_error(&e).as_bytes()])))?
            {
                Fork::Parent(_) => return Ok(0),
                Fork::Child => {}
            }
        }
        if let Some(rules) = &rules {
            launch::admit(name(), rules).map_err(over)?;
        }
        let mut limits = self.limits.clone();
        let opened = self.begin(&mut target.account, &mut umask, &mut limits).map_err(over)?;
        if let Some(opened) = &opened {
            // With groups of the caller or of the caller's choice, the command can do more than its user.
            let has_others = request.group.is_some() || request.preserve_groups || self.defaults.preserve_groups;
            let owner = Some(target.account.uid).filter(|_| !has_others);
            opened.add_variables(&mut env, owner, env::modules(request, &self.defaults));
        }
        let tell = |end| {
            self.untape(tape.as_deref());
            self.tell(Matter::Ended(end), None);
        };
        let (file, open) = self
            .open(&found.root, path, &permit.digests)
            .map_err(over)?;
        let start = Start {
            name: name(),
            account: &target.account,
            umask,
            limits: &limits,
            rules: rules.as_ref(),
            opened: opened.as_ref().map(|opened| opened as _),
            ceilings: &self.ceilings(),
            root: base.map(|_| found.root.as_os_str()),
            enter_home: request.shell == Some(Shell::Login) && directory.is_none(),
            directory: directory.as_deref(),
            timeout: self.timeout(&permit),
            env,
            file,
            open: open.as_ref(),
            arg0,
            args,
            greet: None,
            noexec: permit.noexec,
            shell_scripts: true,
            tape: tape.as_ref(),
            ended: Some(&tell),
        };
        // What goes over the terminal can only get into a log on another one.
        let wanted = self.defaults.use_pty || tape.is_some();
        let waits = self.defaults.mail_always || self.defaults.log_exit_status || tape.is_some() || opened.is_some();
        match job::terminal().filter(|_| wanted) {
            Some(tty) => Ok(over(start.run(Session::Job(tty, !request.background)))),
            None if waits || start.timeout.is_some() => {
                let run = |taps| {
                    start.run(Session::Taped(taps));
                    1
                };
                let failed = |e| fail(&[b"run the command: ", bu_diag::file_error(&e).as_bytes()]);
                let ran = wait::stand_by(run, start.timeout, start.tape);
                let job::Outcome { end, lost, .. } = ran.map_err(|e| over(failed(e)))?;
                tell(end);
                start.close();
                match lost {
                    Some(why) => Err(fail(&[why.as_bytes()])),
                    None => end.or_else(|sig| input::die(sig)),
                }
            }
            None => {
                // This returns only when the command could not start.
                start.run(Session::Same);
                Ok(1)
            }
        }
    }

    /// Open the session of the target, if modules do that here.
    fn begin(&self, target: &mut Account, umask: &mut u32, limits: &mut Limits) -> Result<Option<Opened<'static>>, u8> {
        let (credentials, session) = (self.defaults.pam_setcred, self.defaults.pam_session);
        if !pam::governs() || !(credentials || session) {
            return Ok(None);
        }
        drop(self.rules()?);
        let Some(mut handle) = self.pam.take() else {
            return Err(1);
        };
        handle.set(Item::User, Some(target.name.as_bytes()));
        let own = *umask;
        // Nobody is asked anything here.
        let talk = Speaker::new(|_, _| Err(Stop::End));
        let way = Way::Sudo { credentials, session, silent: self.defaults.pam_silent };
        let opened = Opened::begin(handle, talk, way, target, umask, limits).map_err(|refused| {
            let (what, code): (&[u8], _) = match refused {
                Refused::Credentials(code) => (b"unable to establish credentials: ", code),
                Refused::Session(code) => (b"pam_open_session: ", code),
            };
            let _ = self.log(Some(code.word()));
            fail(&[what, code.text().as_bytes()]);
            fail(&[b"policy plugin failed session initialization"])
        })?;
        if self.defaults.umask_set {
            *umask = own;
        }
        Ok(Some(opened))
    }
    /// The rules of /etc/pam.d for this call. Without rules that can be read nobody gets in.
    fn rules(&self) -> Result<RefMut<'_, Handle>, u8> {
        let mut own = self.pam.borrow_mut();
        if own.is_none() {
            let defaults = &self.defaults;
            let service = match self.request.shell {
                Some(Shell::Login) => &defaults.pam_login_service,
                _ => defaults.pam_askpass_service.as_ref().filter(|_| self.request.askpass).unwrap_or(&defaults.pam_service),
            };
            let service = String::from_utf8_lossy(service);
            // Also without a password there are modules to ask, which the caller must not stop.
            session::become_root().map_err(|error| fail(&[bu_diag::file_error(&error).as_bytes()]))?;
            let mut handle = Handle::start(name(), &service, Some(self.asked.name.as_bytes())).map_err(|code| {
                let why = [&b"unable to initialize PAM: "[..], code.text().as_bytes()].concat();
                self.refuse_as("no-rules", Matter::Other, &why, &[&why])
            })?;
            handle.called_by(self.caller.account.uid);
            let line = self.tty.as_ref().map(|tty| format!("/dev/{tty}"));
            handle.set(Item::Terminal, line.as_ref().map(String::as_bytes));
            handle.set(Item::RemoteUser, Some(self.caller.account.name.as_bytes()).filter(|_| defaults.pam_ruser));
            handle.set(Item::RemoteHost, Some(&self.host[..]).filter(|_| defaults.pam_rhost));
            *own = Some(handle);
        }
        RefMut::filter_map(own, Option::as_mut).map_err(|_| 1)
    }
    /// Have the modules say whether the account may be used now. `typed` is whether the
    /// caller has just shown the password. As in the original, one that is too old counts only
    /// then.
    fn approve(&self, typed: bool) -> Result<(), u8> {
        if !self.defaults.pam_acct_mgmt {
            return Ok(());
        }
        let mut talk = Speaker::new(|_, _| Err(Stop::End));
        let flags = Flags { silent: self.defaults.pam_silent, ..Flags::default() };
        let code = self.rules()?.account(&mut talk, flags);
        talk.release();
        let other = [&b"PAM account management error: "[..], code.text().as_bytes()].concat();
        let why = match code {
            Code::Success => return Ok(()),
            Code::NewAuthtokReqd | Code::AuthtokExpired if !typed => return Ok(()),
            Code::NewAuthtokReqd => return self.ask(true),
            Code::AuthErr => LOCKED,
            Code::AcctExpired => b"Account expired or PAM config lacks an \"account\" section for sudo, contact your system administrator",
            Code::AuthtokExpired => b"Password expired, contact your system administrator",
            _ => &other,
        };
        Err(self.refuse_as("caller", Matter::Unasked, REQUIRED, &[why]))
    }

    /// The umask for a caller with this one. sudoers(5): at least as strict as
    /// the caller's own, unless the policy overrides that.
    fn umask(&self, callers: u32) -> u32 {
        match self.defaults.umask {
            None => callers,
            Some(own) if self.defaults.umask_override => own,
            Some(own) => callers | own,
        }
    }
    /// The resource limits that the policy sets for a command. Where the system refuses them, the
    /// caller's hard limit is the most, as in the original.
    fn ceilings(&self) -> Ceilings {
        let callers = |which| {
            let raised = self.limits.iter().find(|(own, _)| *own == which);
            raised.map(|(_, values)| *values).or_else(|| shell::limit(which).ok())
        };
        let own = |&(which, ceiling): &(_, Ceiling)| {
            let callers = callers(which)?;
            let values = match ceiling {
                Ceiling::Caller => callers,
                Ceiling::Own(values) => values,
            };
            let lower = |hard: u64| values[0].map_or(hard, |soft| soft.min(hard));
            Some((which, [values, [callers[1].map(lower).or(values[0]), callers[1]]]))
        };
        self.defaults.limits.iter().filter_map(own).collect()
    }
    /// How long a command may take. The caller can only choose less.
    fn timeout(&self, permit: &Permit) -> Option<Duration> {
        let given = [permit.timeout, self.request.timeout.unwrap_or(0)];
        let least = given.into_iter().filter(|seconds| *seconds > 0).min();
        least.map(|seconds| Duration::from_secs(seconds.into()))
    }
    /// The directory for the command, if it is not the caller's or, with -i,
    /// the target's home.
    fn directory(
        &self,
        db: &Database,
        target: &Account,
        permit: &Permit,
        command: &OsStr,
    ) -> Result<Option<OsString>, u8> {
        let own = permit.directory.as_deref();
        let asked = self.request.directory.as_deref().map(OsStr::as_bytes);
        let directory = match (own, asked) {
            (Some(b"*"), asked) => asked,
            (own, None) => own,
            (_, Some(asked)) => {
                return Err(self.refuse_as(
                    "directory",
                    Matter::Other,
                    &[b"user not allowed to change directory to ", asked].concat(),
                    &[b"you are not permitted to use the -D option with ", command.as_bytes()],
                ));
            }
        };
        let Some(directory) = directory else {
            return Ok(None);
        };
        let path = expand(db, target, directory).map_err(|unknown| {
            if let Some(name) = unknown {
                say(&[b"unknown user ", name]);
            }
            fail(&[b"invalid working directory: ", directory])
        })?;
        Ok(Some(path))
    }
    /// The file to run. One with a digest is checked once more and then runs
    /// from the open file, so nobody can put another one in its place.
    fn open(
        &self,
        base: &Path,
        path: PathBuf,
        digests: &[Rc<Vec<Digest>>],
    ) -> Result<(OsString, Option<File>), u8> {
        let kept = match self.defaults.fdexec {
            Descriptor::Always => true,
            Descriptor::Digest => !digests.is_empty(),
            Descriptor::Never => false,
        };
        if digests.is_empty() && !kept {
            return Ok((path.into_os_string(), None));
        }
        let name = path.as_os_str().as_bytes();
        let failed = |e: io::Error| fail(&[name, b": ", bu_diag::file_error(&e).as_bytes()]);
        let file = canonical(base, &path).map(|path| outside(base, &path));
        let mut file = file.and_then(File::open).map_err(failed)?;
        if digests.iter().any(|own| !Digest::any(own, &mut file)) {
            return Err(fail(&[name, b": the file has changed"]));
        }
        if !kept {
            return Ok((path.into_os_string(), None));
        }
        // A script is read once more by its interpreter.
        let number = file.as_raw_fd();
        bu_sys::launch::inherit(number, false).map_err(failed)?;
        Ok((format!("/dev/fd/{number}").into(), Some(file)))
    }

    /// Close the descriptors that a command does not get.
    fn close(&self) -> Result<(), u8> {
        let lowest = self.request.close_from.unwrap_or(self.defaults.closefrom);
        bu_sys::accounts::session::close_from(lowest)
            .map_err(|e| fail(&[b"close files: ", bu_diag::file_error(&e).as_bytes()]))
    }
    /// Take down what the records are to say about the command.
    fn record(&mut self, target: &Known, group: Option<&Group>, command: Vec<OsString>) {
        let here = std::env::current_dir().unwrap_or_else(|_| "unknown".into());
        self.target = target.account.name.clone();
        self.command = command.join(OsStr::new(" ")).into_encoded_bytes();
        self.event = Some(logfile::Event {
            root: None,
            dir: here.into_os_string().into_encoded_bytes(),
            target: target.person.name.clone(),
            group: group.map(|(name, _)| name.clone()),
            log: None,
            set: self.request.set.clone(),
            command,
        });
    }
    /// Record a call that the rules allow. Without a record it does
    /// not go on.
    fn allowed(&self) -> Result<(), u8> {
        self.log(None).map_err(|why| fail(&[&why]))?;
        self.tell(Matter::Allowed, None);
        if self.unlogged.get() && !self.defaults.ignore_logfile_errors {
            return Err(1);
        }
        Ok(())
    }
    /// The groups that the command gets, with -P and -g.
    fn regroup(&self, account: &mut Account, group: Option<Group>) {
        if self.request.preserve_groups || self.defaults.preserve_groups {
            account.groups = session::groups();
        }
        if let Some((_, gid)) = group {
            account.gid = gid;
            if !account.groups.contains(&gid) {
                account.groups.push(gid);
            }
        }
    }

    /// Find the rule for this, and ask for the password if the rule says so. With
    /// `path_info`, a caller with other rules hears of a command that is absent and not
    /// that no rule has it.
    fn permit(
        &mut self,
        db: &Database,
        target: &Known,
        group: Option<&Group>,
        task: Task,
        absent: Option<&Absent>,
    ) -> Result<Permit, u8> {
        let usual = self.usual(db, Some(task))?;
        let wish = self.wish(&self.caller, target, group, usual);
        let found = self.policy.last_match(&wish, task);
        let found = found.map_err(|e| self.unanswered(e))?;
        if let Some((rule, _)) = &found {
            rule.mail(&mut self.defaults);
            // As in the original, the records have the rule's own path for the file.
            let word = self.event.as_mut().and_then(|event| event.command.first_mut());
            if let (Some(word), Some(path), None) = (word, &rule.path, absent) {
                *word = OsString::from_vec(path.clone());
            }
        }
        // A rule that forbids the command also says whether that takes a password.
        let asks = found
            .as_ref()
            .map_or(self.defaults.authenticate, |(rule, _)| {
                rule.needs_password(&self.defaults)
            });
        let grant = found.and_then(|(grant, allowed)| Some(grant).filter(|_| allowed));
        // Callers who keep their own identity need no password.
        let same = target.account.uid == self.caller.account.uid
            && group.is_none_or(|(_, gid)| self.caller.person.gids.contains(gid));
        self.verdict = if grant.is_some() {
            None
        } else if self.policy.entries(&self.caller.person).next().is_some() {
            Some((Matter::NoRule, NOT_ALLOWED))
        } else if self.policy.knows(&self.caller.person) {
            Some((Matter::NoHost, b"user NOT authorized on host"))
        } else {
            Some((Matter::NoUser, b"user NOT in sudoers"))
        };
        self.authenticate(asks, same)?;
        if let Some(grant) = grant {
            self.flag_admin();
            self.check_timeout()?;
            return Ok(Permit {
                setenv: grant.setenv(&self.defaults),
                noexec: grant.noexec(&self.defaults),
                follow: grant.follow(&self.defaults),
                root: grant.chroot().map(<[u8]>::to_vec),
                directory: grant.directory(&self.defaults).map(<[u8]>::to_vec),
                timeout: grant.timeout(&self.defaults),
                logs: grant.logs(&self.defaults),
                digests: grant.digests.into_iter().cloned().collect(),
            });
        }
        let (matter, record) = self.verdict.unwrap_or((Matter::NoRule, NOT_ALLOWED));
        let name = &self.caller.person.name;
        match matter {
            Matter::NoUser => {
                let words = [name, &b" is not in the sudoers file."[..]];
                return Err(self.refuse_as("policy", matter, record, &words));
            }
            Matter::NoHost => {
                let words = [
                    name,
                    &b" is not allowed to run sudo on "[..],
                    self.short(),
                    b".",
                ];
                return Err(self.refuse_as("policy", matter, record, &words));
            }
            _ => {}
        }
        let absent = absent.filter(|absent| !matches!(absent, Absent::Root(..)));
        if let Some(absent) = absent.filter(|_| self.defaults.path_info) {
            return Err(self.missing(absent));
        }
        let mut whom = target.person.name.clone();
        if let Some((name, _)) = group {
            whom.push(b':');
            whom.extend(name);
        }
        let status = self.refuse_as(
            "policy",
            matter,
            record,
            &[
                b"Sorry, user ",
                name,
                b" is not allowed to execute '",
                &self.command,
                b"' as ",
                &whom,
                b" on ",
                &self.host,
                b".",
            ],
        );
        if let Some(text) = &self.defaults.cmddenial_message {
            let _ = io::stderr().lock().write_all(&[&text[..], b"\n"].concat());
        }
        Err(status)
    }

    /// Leave the empty file of `admin_flag` for a caller in the group sudo or admin.
    /// Debian's /etc/bash.bashrc explains sudo to those who have none. A process with
    /// the caller's rights makes it, so that no link leads elsewhere, and a failure
    /// has no weight.
    fn flag_admin(&self) {
        let caller = &self.caller;
        let admin = |group: &Vec<u8>| matches!(&group[..], b"sudo" | b"admin");
        let Some(flag) = self.defaults.admin_flag.as_deref().filter(|_| caller.person.groups.iter().any(admin)) else {
            return;
        };
        let place = match flag.strip_prefix(b"~/") {
            Some(name) => Path::new(&caller.account.home).join(OsStr::from_bytes(name)),
            None => OsStr::from_bytes(flag).into(),
        };
        if !place.is_absolute() || fs::symlink_metadata(&place).is_ok() {
            return;
        }
        match shell::fork() {
            Ok(Fork::Child) => {
                let made = session::take_identity(&caller.account).is_ok() && {
                    bu_sys::replace_umask(self.mask);
                    let mut new = File::options();
                    new.write(true).create_new(true).mode(0o644).open(&place).is_ok()
                };
                std::process::exit((!made).into())
            }
            Ok(Fork::Parent(child)) => {
                let _ = shell::wait(child, true, false);
            }
            Err(_) => {}
        }
    }

    /// Make sure the caller is the account's owner, unless `needed` is false.
    /// The answer is whether a password showed it, now or on record.
    fn authenticate(&self, needed: bool, same: bool) -> Result<bool, u8> {
        let exempt = self.exempt(&self.defaults);
        let good = |name: &str| {
            let own = session::inspect(root(), name).ok();
            own.filter(|own| !own.expired).map(|own| own.age).filter(|age| *age != PasswordAge::Inactive)
        };
        // The account whose password counts has to be good for a login, whether or
        // not anybody types that password. That holds for root too. And an expired
        // account has no rights left to lend, whoever's password counts.
        let caller = &self.caller.account;
        let governed = pam::governs();
        let own = if governed { None } else { good(&self.asked.name) };
        let lends = caller.uid == 0 || caller.name == self.asked.name || good(&caller.name).is_some();
        let due = own == Some(PasswordAge::ChangeRequired);
        let able = |typed| match (governed, own.is_some()) {
            (true, _) if lends => self.approve(typed),
            (false, true) if lends => Ok(()),
            _ => Err(self.refuse_as("caller", Matter::Unasked, REQUIRED, &[LOCKED])),
        };
        if !needed || exempt {
            return able(false).map(|()| false);
        }
        if caller.uid == 0 || same {
            able(false)?;
            if due {
                self.ask(true)?;
            }
            return Ok(false);
        }
        let timeout = self.defaults.timestamp_timeout;
        let stamp = self.stamp.as_ref().filter(|_| !self.request.fresh);
        if stamp.is_some_and(|stamp| stamp.valid(timeout)) {
            able(false)?;
            if due {
                self.ask(true)?;
            }
            return Ok(true);
        }
        if self.request.non_interactive {
            // As in the original, a command that no rule allows is worth a record of this only with
            // mail_badpass, and then not for one whom no rule names.
            let runs = matches!(self.request.mode, Mode::Run | Mode::Edit);
            let worth = match self.verdict {
                None => true,
                Some((Matter::NoUser, _)) => false,
                Some(_) => self.defaults.mail_badpass,
            };
            let recorded = runs && worth;
            return Err(self.refuse_as(
                "password-required",
                if recorded { Matter::Password } else { Matter::Private },
                REQUIRED,
                &[REQUIRED],
            ));
        }
        // Only who knows the password hears about the account.
        self.ask(false)?;
        able(true)?;
        if let Some(stamp) = stamp.filter(|_| !self.request.no_update && timeout != 0.0) {
            if let Err(e) = stamp.update() {
                say(&[
                    b"authentication not remembered: ",
                    bu_diag::file_error(&e).as_bytes(),
                ]);
            }
        }
        Ok(true)
    }

    fn prompt(&self) -> Vec<u8> {
        let given = self.request.prompt.clone();
        let text = given.or_else(|| std::env::var_os("SUDO_PROMPT"));
        let own = self.defaults.passprompt.as_deref().unwrap_or(PROMPT);
        let text = text.as_deref().map_or(own, OsStr::as_bytes);
        let mut prompt = if self.request.bell {
            b"\x07".to_vec()
        } else {
            Vec::new()
        };
        let mut rest = text.iter().copied();
        while let Some(byte) = rest.next() {
            let mut next = rest.clone();
            let caller = &self.caller.person.name;
            let value = match next.next().filter(|_| byte == b'%') {
                Some(b'H') => &self.host[..],
                Some(b'h') => self.short(),
                Some(b'p') => self.asked.name.as_bytes(),
                Some(b'u') => caller,
                Some(b'U') => self.target.as_bytes(),
                Some(b'%') => b"%",
                _ => {
                    prompt.push(byte);
                    continue;
                }
            };
            prompt.extend(value);
            rest = next;
        }
        prompt
    }

    /// Have the password changed that sudo asked for, because it is too old.
    fn renew(&self, mut ask: impl FnMut(&[u8]) -> Result<Secret, Stop>) -> Result<(), u8> {
        say(&[b"Account or password is expired, reset your password and try again"]);
        let why = if pam::governs() {
            let mut talk = Speaker::new(|_, prompt| ask(prompt));
            let flags = Flags { expired_only: true, ..Flags::default() };
            let code = self.rules()?.password(&mut talk, flags);
            talk.wait_out();
            match (code, talk.stopped()) {
                (Code::Success, _) => return Ok(()),
                (_, Some(Stop::Signal(sig))) => input::die(sig),
                _ => code.text().into(),
            }
        } else {
            match bu_login::renew(&self.asked.name, ask) {
                Ok(()) => return Ok(()),
                Err(Stop::Signal(sig)) => input::die(sig),
                Err(Stop::Failed(why)) => why,
                Err(Stop::Timeout) => "timed out reading password".into(),
                Err(Stop::End) => "no password was provided".into(),
            }
        };
        let parts: [&[u8]; 2] = [b"unable to change expired password: ", why.as_bytes()];
        Err(self.refuse_as("password-expired", Matter::Unasked, REQUIRED, &parts))
    }

    /// Ask for the password until it is right or the tries are used. For a caller who
    /// needs to show none (`known`), only have the one changed that is due.
    fn ask(&self, known: bool) -> Result<(), u8> {
        const NO_PROGRAM: &[u8] = b"no askpass program specified, try setting SUDO_ASKPASS";
        const NO_TERMINAL: &[u8] = b"a terminal is required to read the password; either use the -S option to read from standard input or configure an askpass helper";
        let stdin = io::stdin();
        let mut program = None;
        // Why there is nobody to ask. The change that is due then fails for it.
        let mut nobody = None;
        let terminal = if self.request.stdin {
            None
        } else if self.request.askpass {
            program = askpass::program();
            if program.is_none() {
                if !known {
                    let _ = self.log(Some("terminal"));
                    self.tell(Matter::Unasked, Some(REQUIRED));
                    return Err(fail(&[NO_PROGRAM]));
                }
                nobody = Some(NO_PROGRAM);
            }
            None
        } else {
            let open = File::options().read(true).write(true).open("/dev/tty").ok();
            // A program without a terminal can have a screen.
            let screen = std::env::var_os("DISPLAY").is_some_and(|name| !name.is_empty());
            if open.is_none() && screen {
                program = askpass::program();
            }
            if open.is_none() && program.is_none() && !self.defaults.visiblepw {
                if !known {
                    return Err(self.refuse_as("terminal", Matter::Unasked, REQUIRED, &[NO_TERMINAL]));
                }
                nobody = Some(NO_TERMINAL);
            }
            open
        };
        let fd: BorrowedFd = terminal.as_ref().map_or(stdin.as_fd(), |tty| tty.as_fd());
        let error = |e: io::Error| fail(&[bu_diag::file_error(&e).as_bytes()]);
        // Nor may a message that nobody reads end sudo before the guesses are told of.
        let _pipe = Held::set(&[SIGPIPE], Sigaction::ignore()).map_err(error)?;
        let _stop = Held::set(&[SIGTSTP], Sigaction::counted()).map_err(error)?;
        let _ending = Held::set(&ENDING, Sigaction::counted()).map_err(error)?;
        // The caller may send signals to a process with the caller's real ID,
        // and a SIGKILL would hide a wrong guess from the log.
        session::become_root().map_err(error)?;
        let prompt = self.prompt();
        // sudoers has minutes, and 0 for no end.
        let patience = Some(self.defaults.passwd_timeout).filter(|minutes| *minutes > 0.0);
        let patience = patience.map(|minutes| Duration::from_secs_f64(minutes * 60.0));
        if let Some(text) = self.lecture().filter(|_| !known) {
            if terminal.is_none() {
                let _ = io::stderr().lock().write_all(&text);
            } else {
                Input::new(fd, None, &[]).print(&text);
            }
        }
        // By the program for it, the terminal, or standard input.
        let once = |prompt: &[u8]| -> Result<Result<Secret, Stop>, u8> {
            if self.request.non_interactive {
                return Ok(Err(Stop::End));
            }
            if let Some(why) = nobody {
                say(&[why]);
                return Ok(Err(Stop::End));
            }
            let deadline = patience.map(|wait| Instant::now() + wait);
            let start = |program: &OsString| {
                let prompt = prompt.strip_prefix(b"\x07").unwrap_or(prompt);
                Helper::start(self, program, prompt, deadline).map_err(error)
            };
            let helper = program.as_ref().map(start).transpose()?;
            let answer = helper.as_ref().and_then(|helper| helper.answer.as_ref());
            let input = Input::new(answer.map_or(fd, AsFd::as_fd), deadline, &ENDING);
            if helper.is_some() {
                return Ok(input.secret_line());
            }
            let input = input.stopped_by(SIGTSTP);
            Ok(if terminal.is_none() {
                // At a terminal the password would show. What is typed already counts, as in
                // the original.
                let hide = |t: &mut Termios| t.c_lflag &= !(lflag::ECHO | lflag::ECHONL);
                let hidden = bu_sys::isatty(fd).then(|| Modes::change(fd, TCSADRAIN, hide));
                let hidden = match hidden.transpose() {
                    Ok(hidden) => hidden,
                    Err(stop) => return Ok(Err(stop)),
                };
                // -B rings a terminal only.
                let prompt = prompt.strip_prefix(b"\x07").unwrap_or(prompt);
                let _ = io::stderr().lock().write_all(prompt);
                let answer = input.secret_line();
                if hidden.is_some() || matches!(answer, Err(Stop::End)) {
                    let _ = io::stderr().lock().write_all(b"\n");
                }
                answer
            } else if self.defaults.pwfeedback {
                input.starred(prompt)
            } else {
                input.secret(prompt)
            })
        };
        // The key that stops a job stops sudo as well, and it asks again when it goes on.
        let read = |prompt: &[u8]| loop {
            match once(prompt)? {
                Err(Stop::Signal(SIGTSTP)) => {
                    let _default = Held::set(&[SIGTSTP], Sigaction::default_action()).map_err(error)?;
                    bu_sys::signal::kill(std::process::id() as i32, SIGTSTP).map_err(error)?;
                }
                answer => return Ok::<_, u8>(answer),
            }
        };
        let change = || {
            self.renew(|prompt| read(prompt).unwrap_or(Err(Stop::End)))?;
            match ENDING.into_iter().find(|&sig| caught(sig) != 0) {
                Some(sig) => input::die(sig),
                None => Ok(()),
            }
        };
        if known {
            return change();
        }
        // After the right password.
        let passed = || {
            if let Some(sig) = ENDING.into_iter().find(|&sig| caught(sig) != 0) {
                input::die(sig)
            }
            self.learned();
            Ok(())
        };
        // Without an answer. The error is the status if this was the first try.
        let unanswered = |stop: Stop, wrong: u32| {
            let why = match &stop {
                Stop::Signal(sig) => input::die(*sig),
                Stop::Timeout => "timed out reading password",
                Stop::Failed(why) => why,
                _ => "no password was provided",
            };
            if wrong == 0 {
                return Err(self.refuse_as("password-input", Matter::Unasked, REQUIRED, &[why.as_bytes()]));
            }
            // The wrong passwords count for more.
            let _ = self.log(Some("password-input"));
            say(&[why.as_bytes()]);
            Ok(())
        };
        let mut talk = Speaker::new(|_, asked| {
            // sudoers(5): the prompt stands in for the usual one of a module.
            let usual = asked.strip_suffix(b" ").unwrap_or(asked);
            let own = [self.asked.name.as_bytes(), b"'s Password:"].concat();
            let own = self.defaults.passprompt_override || usual == b"Password:" || usual == own;
            // A status has had its message.
            read(if own { &prompt } else { asked }).unwrap_or(Err(Stop::End))
        });
        let mut wrong = 0;
        while wrong < self.defaults.passwd_tries {
            if pam::governs() {
                let flags = Flags { silent: self.defaults.pam_silent, ..Flags::default() };
                let code = self.rules()?.authenticate(&mut talk, flags);
                if code.is_success() {
                    talk.release();
                    return passed();
                }
                if let Some(stop) = talk.stopped() {
                    talk.release();
                    unanswered(stop, wrong)?;
                    break;
                }
                let logged = self.log(Some(code.word()));
                talk.wait_out();
                logged.map_err(|why| fail(&[&why]))?;
                let again = matches!(code, Code::AuthErr | Code::PermDenied | Code::MaxTries | Code::AuthinfoUnavail);
                if !again {
                    fail(&[b"PAM authentication error: ", code.text().as_bytes()]);
                    return Err(fail(&[REQUIRED]));
                }
            } else {
                let secret = match read(&prompt)? {
                    Ok(secret) => secret,
                    Err(stop) => {
                        unanswered(stop, wrong)?;
                        break;
                    }
                };
                // From here to the record a signal from the terminal has to wait.
                let unblock = input::all_signals().block().map_err(error)?;
                let found = session::inspect(root(), &self.asked.name);
                let checked = su::check(found, &secret);
                drop(secret);
                let why = match checked {
                    Err(why) => why,
                    Ok(status) => {
                        unblock.restore().map_err(error)?;
                        if status.age == PasswordAge::ChangeRequired {
                            // The right password, but it has to be changed first.
                            change()?;
                        }
                        return passed();
                    }
                };
                let logged = self.log(Some(&why.replace(' ', "-")));
                unblock.restore().map_err(error)?;
                logged.map_err(|why| fail(&[&why]))?;
                if [su::EXPIRED, su::LAPSED].contains(&&*why) {
                    fail(&[LOCKED]);
                    return Err(fail(&[REQUIRED]));
                }
                self.defs.fail_wait();
                if let Some(text) = su::unchecked(&why) {
                    // Another try would end the same way.
                    return Err(fail(&[text.as_bytes()]));
                }
            }
            wrong += 1;
            if wrong < self.defaults.passwd_tries {
                let text = if self.defaults.insults {
                    insult::random().as_bytes()
                } else {
                    &self.defaults.badpass_message[..]
                };
                let _ = io::stderr().lock().write_all(&[text, b"\n"].concat());
            }
        }
        let plural = if wrong == 1 { "" } else { "s" };
        let text = format!("{wrong} incorrect password attempt{plural}");
        self.tell_guesses(text.as_bytes());
        let shown = self.defaults.authfail_message.as_ref();
        Err(fail(&[
            &shown.map_or(text.into_bytes(), |own| counted(own, wrong))
        ]))
    }
}
/// `authfail_message` with the number of wrong passwords for `%d`.
fn counted(text: &[u8], count: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        match tail.first().filter(|_| byte == b'%') {
            Some(b'd') => out.extend(count.to_string().bytes()),
            Some(b'%') => out.push(b'%'),
            _ => {
                out.push(byte);
                continue;
            }
        }
        rest = &tail[1..];
    }
    out
}

fn print(text: &[u8]) -> Result<(), u8> {
    bu_diag::stdout(|out| out.write_all(text))
        .map_err(|e| fail(&[b"write error: ", bu_diag::file_error(&e).as_bytes()]))
}

#[test]
fn small_texts() {
    assert_eq!(counted(b"%d of %d%% %x %", 3), b"3 of 3% %x %");
    let hosts = b"# 1.2.3.4 a box\n127.0.0.1 localhost\nx y box\n10.0.0.1 box.lan BOX # c\n";
    assert_eq!(full_name(hosts, b"box").as_deref(), Some(&b"box.lan"[..]));
    assert_eq!(full_name(hosts, b"c"), None);
}

#[test]
fn a_named_path_is_shown_as_written_and_judged_resolved() {
    let base = std::env::temp_dir().join(format!("sudo-resolve-{}", std::process::id()));
    let real = base.join("usr/bin");
    fs::create_dir_all(&real).unwrap();
    let tool = real.join("tool");
    fs::write(&tool, b"").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("usr/bin", base.join("bin")).unwrap();
    let named = base.join("bin/tool");
    let found = resolve(named.as_os_str(), OsStr::new(""), root()).unwrap();
    let searched = resolve(OsStr::new("tool"), base.join("bin").as_os_str(), root()).unwrap();
    let canonical = fs::canonicalize(&tool).unwrap();
    fs::remove_dir_all(&base).unwrap();
    assert_eq!((found.shown, &found.real), (named, &canonical));
    assert_eq!(
        (searched.shown, searched.real),
        (base.join("bin/tool"), canonical)
    );
}
