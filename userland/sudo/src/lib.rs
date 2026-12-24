//! sudo(8): run a command as another user, as sudoers(5) allows it. Written
//! from the two manuals. Installed set-user-ID root, so everything before the
//! identity change treats the arguments, the environment, the limits, and the
//! signals as hostile.
//!
//! The order of the checks is fixed: the policy files, the caller's account,
//! the rule for this command, then the caller's password. A caller whose
//! command no rule allows types the password first and learns the answer
//! after it. The answers go to the auth log, and a command whose record cannot
//! be written does not run.
#![forbid(unsafe_code)]
mod env;
mod list;
mod logfile;
mod request;
mod stamp;

use bu_accounts::{self as accounts, parse::PasswordAge, policy, Account, Database};
use bu_login::{
    input::{self, Held, Input, Stop},
    job,
    launch::{self, Limits, Session, Start},
    session::{self, LoginDefs},
    su,
};
use bu_sudoers::{Defaults, Grant, Listing, Person, Policy, Wish};
use bu_sys::{
    handlers::caught,
    shell::{self, Fork},
    signal::{Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP},
};
use request::{Mode, Refusal, Request, Shell};
use stamp::Stamp;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const NAME: &str = "sudo";
const PROMPT: &[u8] = b"[sudo] password for %p: ";
/// What may end sudo while it waits for a password.
const ENDING: [i32; 4] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM];

fn root() -> &'static Path {
    Path::new("/")
}

/// One line on standard error, with the operands' own bytes.
fn say(parts: &[&[u8]]) {
    let line = [b"sudo: ", &parts.concat()[..], b"\n"].concat();
    let _ = io::stderr().lock().write_all(&line);
}
/// The exit status of everything sudo itself refuses.
fn fail(parts: &[&[u8]]) -> u8 {
    say(parts);
    1
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics(NAME);
    let request = match request::parse(&args) {
        Ok(request) => request,
        Err(Refusal::Policy(why)) => return fail(&[why.as_bytes()]).into(),
        Err(Refusal::Usage(why)) => {
            say(&[why.as_bytes()]);
            eprint!("{}", request::USAGE);
            return ExitCode::FAILURE;
        }
    };
    match request.mode {
        Mode::Help => return diag.report_help(request::HELP, 0),
        Mode::Version => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
        _ => {}
    }
    if bu_sys::user_ids().1 != 0 {
        return fail(&[b"this copy does not run as root, so it cannot switch users; use the system's sudo"]).into();
    }
    let umask = bu_sys::replace_umask(0o077);
    let limits = launch::raise_limits();
    run(&request, umask, &limits)
        .unwrap_or_else(|status| status)
        .into()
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
        let groups = policy::group_names(&db.group, &account.name, account.gid);
        let person = Person {
            name: account.name.clone().into_bytes(),
            uid: account.uid,
            gids,
            groups: groups.into_iter().map(String::into_bytes).collect(),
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
    /// The path as named or as found in the search path, which -l prints.
    shown: PathBuf,
    /// The resolved path: the rules judge it, and it is what runs.
    real: PathBuf,
}

/// The file a command names.
fn resolve(word: &OsStr, search: &OsStr) -> Option<Found> {
    let program = |path: PathBuf| {
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
        let dir = fs::canonicalize(path.parent()?).ok()?;
        let real = dir.join(path.file_name()?);
        Some(Found { shown: path, real })
    };
    let here = std::env::current_dir().ok();
    if word.as_bytes().contains(&b'/') {
        return match here {
            Some(here) => program(here.join(word)).map(|found| Found {
                // An absolute name is shown as written; a relative one, resolved.
                shown: if Path::new(word).is_absolute() { word.into() } else { found.real.clone() },
                real: found.real,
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
    dirs.into_iter()
        .chain(last)
        .find_map(|dir| program(dir.join(word)))
}

/// What a call runs: the file, its arguments, its own name for it, and the shell
/// of -i or -s.
struct Program {
    path: PathBuf,
    args: Vec<OsString>,
    arg0: OsString,
    shell: OsString,
}

/// One invocation, once its caller is known.
struct Call<'a> {
    request: &'a Request,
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
    /// For the log file, once there is a command.
    event: Option<logfile::Event>,
    /// For the records: the target and the command.
    target: String,
    command: Vec<u8>,
}

fn run(request: &Request, umask: u32, limits: &Limits) -> Result<u8, u8> {
    let uid = session::real_uid();
    let failed = |e: io::Error| fail(&[b"remembered authentications: ", e.to_string().as_bytes()]);
    match request.mode {
        Mode::Remove => return stamp::forget_all(uid).map(|()| 0).map_err(failed),
        Mode::Reset => return stamp::forget(uid).map(|()| 0).map_err(failed),
        _ => {}
    }
    let db = Database::read_for_login(root()).map_err(|why| fail(&[why.as_bytes()]))?;
    let caller = session::account_by_uid(root(), uid)
        .map(|account| Known::new(&db, account))
        .ok_or_else(|| fail(&[b"you do not exist in the passwd database"]))?;
    let host = bu_sys::system_fields().map_or_else(
        |_| b"localhost".to_vec(),
        |fields| fields[1].as_bytes().to_vec(),
    );
    let words: Vec<_> = request.command.iter().map(|word| word.as_bytes()).collect();
    let mut call = Call {
        request,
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
        event: None,
        caller,
        host,
    };
    call.policy = bu_sudoers::installed(root(), &call.host).map_err(|(_, errors)| {
        for error in errors {
            say(&[&error.bytes()]);
        }
        call.refuse("policy", &[b"no valid sudoers sources found, quitting"])
    })?;
    if let Some(host) = &request.host {
        // -l shows what the rules say on that host.
        call.policy.host = host.as_bytes().to_vec();
        call.host = call.policy.host.clone();
    }
    if uid != 0 {
        // An expired account, or one without a login shell, has no rights
        // left to lend, with or without a password.
        session::validate(root(), &call.caller.account.name)
            .map_err(|_| call.refuse("caller", &[b"your account may not use sudo"]))?;
    }
    match request.mode {
        Mode::Validate => call.validate(&db),
        Mode::List => call.list(&db),
        _ => call.start(&db, umask, limits),
    }
}

impl Call<'_> {
    fn log(&self, refused: Option<&str>) -> accounts::Result<()> {
        accounts::log(
            root(),
            &accounts::session::Record {
                program: NAME,
                user: &self.caller.account.name,
                target: &self.target,
                tty: self.tty.as_deref().unwrap_or("-"),
                refused,
                // The log keeps printable ASCII only.
                cmd: &String::from_utf8_lossy(&self.command),
            },
        )
    }
    fn refuse(&self, why: &str, parts: &[&[u8]]) -> u8 {
        self.refuse_as(why, &parts.concat(), parts)
    }
    /// The same, with other words in the log file.
    fn refuse_as(&self, why: &str, text: &[u8], parts: &[&[u8]]) -> u8 {
        let _ = self.log(Some(why));
        // As in the original, a command that does not exist is no event there.
        if why != "not-found" {
            self.note(Some(text));
        }
        fail(parts)
    }

    /// The host name up to its first dot, which messages show.
    fn short(&self) -> &[u8] {
        self.host.split(|&b| b == b'.').next().unwrap_or_default()
    }

    /// The settings for this caller, a target, and the command if there is one.
    fn settings(&self, target: &Person, program: Option<&Program>) -> Defaults {
        let mut defaults = self.policy.defaults(Some((&self.caller.person, target)));
        if let Some(Program { path, args, .. }) = program {
            self.policy.command_defaults(&mut defaults, path, args);
        }
        defaults
    }
    /// Take these settings, and refuse what they refuse to everyone. They also
    /// say whose password counts and what is remembered, so those for a command
    /// have to be among them from the start.
    fn settle(
        &mut self,
        db: &Database,
        target: &Known,
        program: Option<&Program>,
    ) -> Result<(), u8> {
        self.defaults = self.settings(&target.person, program);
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
                b"no tty",
                &[b"sorry, you must have a tty to run sudo"],
            ));
        }
        Ok(())
    }

    /// Whether -l or -v goes on without a password.
    fn free(&self, when: Listing) -> bool {
        let tags = || {
            self.policy
                .entries(&self.caller.person)
                .flat_map(|spec| &spec.commands)
                .filter(|command| !command.negated)
                .map(|command| command.passwd == Some(false))
        };
        match when {
            Listing::Never => true,
            Listing::Always => false,
            _ if !self.defaults.authenticate => true,
            Listing::Any => tags().any(|free| free),
            Listing::All => tags().next().is_some() && tags().all(|free| free),
        }
    }

    fn list(&mut self, db: &Database) -> Result<u8, u8> {
        let request = self.request;
        let (target, group) = self.target(db, None)?;
        self.settle(db, &target, None)?;
        // As in the original, the target of a rule without a list is that of the
        // caller's settings, also with -U.
        let usual = self.usual(db, None);
        let other = request.other.as_deref();
        let subject = match other {
            Some(other) => Known::find(db, other)?,
            None => Known::new(db, self.caller.account.clone()),
        };
        let free = self.free(self.defaults.listpw);
        self.command.splice(0..0, *b"list ");
        self.authenticate(!free)?;
        if subject.account.uid != self.caller.account.uid && self.caller.account.uid != 0 {
            let zero = Known::find(db, OsStr::new("root"))?;
            let all = [&zero, &subject].iter().any(|target| {
                let wish = self.wish(&self.caller, target, None, usual);
                self.policy.allows_everything(&wish)
            });
            if !all {
                let whose = subject.person.name;
                return Err(self.refuse(
                    "policy",
                    &[
                        b"Sorry, user ",
                        &self.caller.person.name,
                        b" is not allowed to list the rules of ",
                        &whose,
                        b" on ",
                        self.short(),
                        b".",
                    ],
                ));
            }
        }
        let mut out = Vec::new();
        if request.command.is_empty() {
            if self.policy.entries(&subject.person).next().is_none() {
                out = [
                    b"User ",
                    &subject.person.name[..],
                    b" is not allowed to run sudo on ",
                    self.short(),
                    b".\n",
                ]
                .concat();
                // The answer about oneself is also the exit status.
                print(&out)?;
                return Ok(u8::from(other.is_none()));
            }
            out.extend(list::rules(
                &self.policy,
                &subject.person,
                self.short(),
                &self.defaults.runas_default,
                request.long,
            ));
        } else {
            let word = &request.command[0];
            let found = resolve(word, &env::search_path(&self.defaults))
                .ok_or_else(|| self.missing(word))?;
            let args = &request.command[1..];
            let wish = self.wish(&subject, &target, group.as_ref(), usual);
            let Some(grant) = self.policy.decide(&wish, &found.real, args) else {
                return Ok(1);
            };
            if request.long {
                out.extend(list::rule(&grant, &self.defaults.runas_default));
            }
            out.extend(found.shown.as_os_str().as_bytes());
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
        let (target, _) = self.target(db, None)?;
        self.settle(db, &target, None)?;
        self.command = b"validate".to_vec();
        let free = self.free(self.defaults.verifypw);
        let known = self.policy.entries(&self.caller.person).next().is_some();
        let shown = self.authenticate(!free)?;
        if !known && self.caller.account.uid != 0 {
            return Err(self.unknown());
        }
        // Only a password, given now or on record, is worth remembering.
        let keep = shown && !self.request.no_update && !self.request.fresh;
        if let Some(stamp) = self.stamp.as_ref().filter(|_| keep) {
            stamp.update().map_err(|e| {
                fail(&[b"authentication not remembered: ", e.to_string().as_bytes()])
            })?;
        }
        Ok(0)
    }

    fn unknown(&self) -> u8 {
        self.refuse_as(
            "policy",
            b"user NOT in sudoers",
            &[&self.caller.person.name, b" is not in the sudoers file."],
        )
    }

    fn target(
        &self,
        db: &Database,
        program: Option<&Program>,
    ) -> Result<(Known, Option<Group>), u8> {
        let group = self.request.group.as_deref().map(group).transpose()?;
        let target = match (&self.request.user, &group) {
            (Some(user), _) => Known::find(db, user)?,
            (None, Some(_)) => Known::new(db, self.caller.account.clone()),
            (None, None) => {
                let name = self.usual_name(db, program);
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
    fn usual_name(&self, db: &Database, program: Option<&Program>) -> Vec<u8> {
        let zero = db
            .account("root")
            .map(|account| Known::new(db, account).person);
        self.settings(&zero.unwrap_or_default(), program)
            .runas_default
    }
    /// The user ID of that account, if it exists. Rules without a list of
    /// targets are for that one.
    fn usual(&self, db: &Database, program: Option<&Program>) -> Option<u32> {
        let name = self.usual_name(db, program);
        Some(Known::look(db, OsStr::from_bytes(&name))?.account.uid)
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
    fn missing(&self, word: &OsStr) -> u8 {
        self.refuse("not-found", &[word.as_bytes(), b": command not found"])
    }
    /// What to run, or the word that names no file.
    fn program(&self, target: &Known) -> Result<Program, OsString> {
        let request = self.request;
        let search = env::search_path(&self.settings(&target.person, None));
        let find = |word: &OsStr| match resolve(word, &search) {
            Some(found) => Ok(found.real),
            None => Err(word.to_owned()),
        };
        let Some(kind) = request.shell else {
            // The command sees its name as it was typed.
            let arg0 = request.command[0].clone();
            return Ok(Program {
                path: find(&arg0)?,
                args: request.command[1..].to_vec(),
                arg0,
                shell: OsString::new(),
            });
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
        Ok(Program {
            path: find(&shell)?,
            args,
            arg0: launch::arg0(&shell, kind == Shell::Login),
            shell,
        })
    }

    fn start(&mut self, db: &Database, umask: u32, limits: &Limits) -> Result<u8, u8> {
        let request = self.request;
        let (mut target, mut group) = self.target(db, None)?;
        let mut program = self.program(&target);
        if let Ok(found) = &program {
            // The settings for the command can name another target, and -i runs
            // the shell of that one.
            let uid = target.account.uid;
            (target, group) = self.target(db, Some(found))?;
            if target.account.uid != uid {
                program = self.program(&target);
            }
        }
        self.target = target.account.name.clone();
        let here = std::env::current_dir().unwrap_or_else(|_| "unknown".into());
        self.event = Some(logfile::Event {
            dir: here.into_os_string().into_encoded_bytes(),
            target: target.person.name.clone(),
            group: group.as_ref().map(|(name, _)| name.clone()),
            set: request.set.clone(),
            command: request.command.clone(),
        });
        self.settle(db, &target, program.as_ref().ok())?;
        let program = program.map_err(|word| self.missing(&word))?;
        let usual = self.usual(db, Some(&program));
        let Program {
            path,
            args,
            arg0,
            shell,
        } = program;
        self.command = path.as_os_str().as_bytes().to_vec();
        for arg in &args {
            self.command.push(b' ');
            self.command.extend(arg.as_bytes());
        }
        if let Some(event) = &mut self.event {
            event.command = vec![path.clone().into_os_string()];
            event.command.extend(args.iter().cloned());
        }

        let wish = self.wish(&self.caller, &target, group.as_ref(), usual);
        let grant = self.policy.decide(&wish, &path, &args);
        // Callers who keep their own identity need no password.
        let same = target.account.uid == self.caller.account.uid
            && group
                .as_ref()
                .is_none_or(|(_, gid)| self.caller.person.gids.contains(gid));
        let needs = !same || grant.is_none();
        let asks = |grant: &Grant| grant.needs_password(&self.defaults);
        // Without a rule there is nothing to tell a caller who did not show
        // the password, unless the settings ask nobody for one.
        let asks = grant.as_ref().map_or(self.defaults.authenticate, asks);
        self.authenticate(needs && asks)?;
        let Some(grant) = grant else {
            if self.policy.entries(&self.caller.person).next().is_none() {
                return Err(self.unknown());
            }
            let mut whom = target.person.name.clone();
            if let Some((name, _)) = &group {
                whom.push(b':');
                whom.extend(name);
            }
            return Err(self.refuse_as(
                "policy",
                b"command not allowed",
                &[
                    b"Sorry, user ",
                    &self.caller.person.name,
                    b" is not allowed to execute '",
                    &self.command,
                    b"' as ",
                    &whom,
                    b" on ",
                    self.short(),
                    b".",
                ],
            ));
        };

        let scene = env::Scene {
            request,
            defaults: &self.defaults,
            free: grant.setenv(&self.defaults),
            caller: &self.caller.account,
            target: &target.account,
            shell: &shell,
            path: path.as_os_str(),
            args: &args,
            tty: self.tty.as_deref(),
        };
        let env = env::build(&scene, std::env::vars_os())
            .map_err(|why| self.refuse("environment", &[&why]))?;

        let account = &mut target.account;
        if request.preserve_groups || self.defaults.preserve_groups {
            account.groups = session::groups();
        }
        if let Some((_, gid)) = group {
            account.gid = gid;
            if !account.groups.contains(&gid) {
                account.groups.push(gid);
            }
        }
        // Without a record the command does not run.
        self.log(None)
            .map_err(|why| fail(&[b"auth log: ", why.as_bytes()]))?;
        self.note(None);
        if request.background {
            match shell::fork().map_err(|e| fail(&[b"fork: ", e.to_string().as_bytes()]))? {
                Fork::Parent(_) => return Ok(0),
                Fork::Child => {}
            }
        }
        // The command gets the standard streams only.
        bu_sys::accounts::session::close_from(3)
            .map_err(|e| fail(&[b"close files: ", e.to_string().as_bytes()]))?;
        let start = Start {
            name: NAME,
            account: &target.account,
            // sudoers(5): at least as strict as the caller's own mask, unless
            // the policy overrides that.
            umask: match self.defaults.umask {
                None => umask,
                Some(own) if self.defaults.umask_override => own,
                Some(own) => umask | own,
            },
            limits,
            enter_home: request.shell == Some(Shell::Login),
            env,
            file: path.into_os_string(),
            arg0,
            args,
            greet: None,
        };
        let wanted = self.defaults.use_pty;
        match job::terminal().filter(|_| wanted) {
            Some(tty) => Ok(start.run(Session::Job(tty, !request.background))),
            None => {
                // This returns only when the command could not start.
                start.run(Session::Same);
                Ok(1)
            }
        }
    }

    /// Make sure the caller is the account's owner, unless `needed` is false.
    /// The answer is whether a password showed it, now or on record.
    fn authenticate(&self, needed: bool) -> Result<bool, u8> {
        let exempt = |name: &Vec<u8>| self.caller.person.groups.contains(name);
        let exempt = self.defaults.exempt_group.as_ref().is_some_and(exempt);
        if !needed || exempt || self.caller.account.uid == 0 {
            return Ok(false);
        }
        let timeout = self.defaults.timestamp_timeout;
        let stamp = self.stamp.as_ref().filter(|_| !self.request.fresh);
        if stamp.is_some_and(|stamp| stamp.valid(timeout)) {
            return Ok(true);
        }
        if self.request.non_interactive {
            return Err(self.refuse("password-required", &[b"a password is required"]));
        }
        self.ask()?;
        if let Some(stamp) = stamp.filter(|_| !self.request.no_update && timeout != 0.0) {
            if let Err(e) = stamp.update() {
                say(&[b"authentication not remembered: ", e.to_string().as_bytes()]);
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

    /// Ask for the password until it is right or the tries are used.
    fn ask(&self) -> Result<(), u8> {
        let terminal;
        let stdin = io::stdin();
        let fd: BorrowedFd = if self.request.stdin {
            stdin.as_fd()
        } else {
            terminal = File::options()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .map_err(|_| {
                    self.refuse_as("terminal", b"a password is required", &[
                        b"a terminal is required to read the password; use the -S option to read it from standard input",
                    ])
                })?;
            terminal.as_fd()
        };
        let error = |e: io::Error| fail(&[e.to_string().as_bytes()]);
        let _stop = Held::set(&[SIGTSTP], Sigaction::ignore()).map_err(error)?;
        let _ending = Held::set(&ENDING, Sigaction::counted()).map_err(error)?;
        // The caller may send signals to a process with the caller's real ID,
        // and a SIGKILL would hide a wrong guess from the log.
        bu_sys::process::setuid(0).map_err(error)?;
        let prompt = self.prompt();
        // sudoers has minutes, and 0 for no end.
        let patience = Some(self.defaults.passwd_timeout).filter(|minutes| *minutes > 0.0);
        let patience = patience.map(|minutes| Duration::from_secs_f64(minutes * 60.0));
        let mut wrong = 0;
        while wrong < self.defaults.passwd_tries {
            let input = Input::new(fd, patience.map(|wait| Instant::now() + wait), &ENDING);
            let typed = if self.request.stdin {
                let _ = io::stderr().lock().write_all(&prompt);
                input.secret_line()
            } else {
                input.secret(&prompt)
            };
            let secret = match typed {
                Ok(secret) => secret,
                Err(Stop::Signal(sig)) => input::die(sig),
                Err(stop) => {
                    let why = match &stop {
                        Stop::Timeout => "timed out reading password",
                        Stop::Failed(why) => why,
                        _ => "no password was provided",
                    };
                    return Err(self.refuse("password-input", &[why.as_bytes()]));
                }
            };
            // From here to the record a signal from the terminal has to wait.
            let unblock = input::all_signals().block().map_err(error)?;
            let found = session::inspect(root(), &self.asked.name);
            let checked = su::check(found, &secret).and_then(|status| {
                if status.age == PasswordAge::Current && status.entry.password_matches(&secret.0) {
                    return Ok(());
                }
                // The right password, but it has to be changed first.
                Err("password expired".into())
            });
            drop(secret);
            let Err(why) = checked else {
                unblock.restore().map_err(error)?;
                return match ENDING.into_iter().find(|&sig| caught(sig) != 0) {
                    Some(sig) => input::die(sig),
                    None => Ok(()),
                };
            };
            let logged = self.log(Some(&why.replace(' ', "-")));
            unblock.restore().map_err(error)?;
            logged.map_err(|why| fail(&[b"auth log: ", why.as_bytes()]))?;
            if why == "password expired" {
                return Err(fail(&[b"your password has expired; change it with passwd"]));
            }
            self.defs.fail_wait();
            wrong += 1;
            if wrong < self.defaults.passwd_tries {
                let text = [&self.defaults.badpass_message[..], b"\n"].concat();
                let _ = io::stderr().lock().write_all(&text);
            }
        }
        let plural = if wrong == 1 { "" } else { "s" };
        let text = format!("{wrong} incorrect password attempt{plural}");
        self.note(Some(text.as_bytes()));
        Err(fail(&[text.as_bytes()]))
    }
}

fn print(text: &[u8]) -> Result<(), u8> {
    bu_io::stdout(|out| out.write_all(text))
        .map_err(|e| fail(&[b"write error: ", bu_diag::file_error(&e).as_bytes()]))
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
    let found = resolve(named.as_os_str(), OsStr::new("")).unwrap();
    let searched = resolve(OsStr::new("tool"), base.join("bin").as_os_str()).unwrap();
    let canonical = fs::canonicalize(&tool).unwrap();
    fs::remove_dir_all(&base).unwrap();
    assert_eq!((found.shown, &found.real), (named, &canonical));
    assert_eq!((searched.shown, searched.real), (base.join("bin/tool"), canonical));
}
