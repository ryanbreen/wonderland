//! su and runuser: run a shell or a command as another account. su is
//! installed set-user-ID root, so everything before the identity change treats
//! the arguments, the environment, the limits, and the signals as hostile.
use super::{
    complain,
    config::Config,
    decoy, has,
    input::{self, Held, Input, Stop},
    launch::{self, Env, Limits, Session, Start},
    limits::Rules,
    log, log_somewhere, parse, renew, root,
    session::{self, LoginDefs, Secret, Status},
    value, UNSUPPORTED,
};
use bu_accounts::{parse::PasswordAge, session::Record, Account};
use bu_opt::{Arg, Parsed, Spec};
use bu_sys::{
    shell::{self, Limit},
    signal::{Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP},
};
use bu_utmp::session::{Origin, Store};
use std::{
    ffi::{OsStr, OsString},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::ExitCode,
};

const SU_HELP: &str = "\
Usage: su [OPTION]... [-] [USER [ARGUMENT]...]
Run a shell as USER, or as root when no USER is given.

  -, -l, --login               start a login shell with a fresh environment
  -c, --command=COMMAND        run COMMAND with the shell's -c option
      --session-command=COMMAND
                               like -c, but stay in the caller's session
  -s, --shell=SHELL            run SHELL instead of the one in the account
  -m, -p, --preserve-environment
                               keep HOME, SHELL, USER, LOGNAME, and PATH
  -w, --whitelist-environment=LIST
                               with --login, also keep these variables
                                 (names separated by commas)
  -f, --fast                   pass -f to the shell
  -g, --group=GROUP            use this primary group (root only)
  -G, --supp-group=GROUP       use this supplementary group (root only,
                                 repeatable)
  -P, --pty                    run on a new pseudoterminal
  -T, --no-pty                 do not create a pseudoterminal
  -h, --help                   show this help and exit
  -V, --version                show version information and exit

ARGUMENTs go to the shell. A caller other than root needs USER's password, which
su reads from standard input.
";
const RUNUSER_HELP: &str = "\
Usage: runuser [OPTION]... -u USER [--] COMMAND [ARGUMENT]...
  or:  runuser [OPTION]... [-] [USER [ARGUMENT]...]
Run a command, or a shell, as USER without asking for a password.
Only root may use runuser.

  -u, --user=USER              run COMMAND directly, without a shell
  -, -l, --login               start a login shell with a fresh environment
  -c, --command=COMMAND        run COMMAND with the shell's -c option
      --session-command=COMMAND
                               like -c, but stay in the caller's session
  -s, --shell=SHELL            run SHELL instead of the one in the account
  -m, -p, --preserve-environment
                               keep HOME, SHELL, USER, LOGNAME, and PATH
  -w, --whitelist-environment=LIST
                               with --login, also keep these variables
                                 (names separated by commas)
  -f, --fast                   pass -f to the shell
  -g, --group=GROUP            use this primary group
  -G, --supp-group=GROUP       use this supplementary group (repeatable)
  -P, --pty                    run on a new pseudoterminal
  -T, --no-pty                 do not create a pseudoterminal
  -h, --help                   show this help and exit
  -V, --version                show version information and exit
";
const SPECS: &[Spec] = &[
    Spec::new("login", Some('l'), Arg::Flag),
    Spec::new("command", Some('c'), Arg::Required),
    Spec::new("session-command", None, Arg::Required),
    Spec::new("shell", Some('s'), Arg::Required),
    Spec::new("preserve-environment", Some('p'), Arg::Flag),
    Spec::short_only("preserve-environment", 'm'),
    Spec::new("whitelist-environment", Some('w'), Arg::Required),
    Spec::new("fast", Some('f'), Arg::Flag),
    Spec::new("group", Some('g'), Arg::Required),
    Spec::new("supp-group", Some('G'), Arg::Required),
    Spec::new("pty", Some('P'), Arg::Flag),
    Spec::new("no-pty", Some('T'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    // Last, so su's table can leave it out.
    Spec::new("user", Some('u'), Arg::Required),
];

/// An account nobody here can name.
const UNKNOWN: &str = "does not exist or the user entry does not contain all the required fields";
/// What may end su while it waits for a password.
const ENDING: [i32; 4] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM];

pub fn su(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    main("su", version, argv)
}
pub fn runuser(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    main("runuser", version, argv)
}
fn main(name: &'static str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let (help, specs) = match name {
        "su" => (SU_HELP, &SPECS[..SPECS.len() - 1]),
        _ => (RUNUSER_HELP, SPECS),
    };
    let parsed = match parse(name, version, help, specs, &args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    if cfg!(target_os = "macos") {
        complain(name, &[UNSUPPORTED.as_bytes()]);
        return ExitCode::FAILURE;
    }
    let caller = Caller::new(name);
    caller.run(&parsed).unwrap_or_else(|status| status).into()
}

struct Caller {
    name: &'static str,
    uid: u32,
    umask: u32,
    limits: Limits,
}

/// The arguments, resolved.
struct Request<'a> {
    target: &'a OsStr,
    login: bool,
    preserve: bool,
    command: Option<&'a OsStr>,
    operands: &'a [&'a OsStr],
    /// runuser -u: run the operands without a shell.
    direct: bool,
}

impl Caller {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            uid: session::real_uid(),
            umask: bu_sys::replace_umask(0o077),
            limits: launch::raise_limits(),
        }
    }
    fn fail(&self, parts: &[&[u8]]) -> u8 {
        complain(self.name, parts);
        1
    }

    fn run(&self, parsed: &Parsed) -> Result<u8, u8> {
        let request = self.request(parsed)?;
        if self.uid != 0 && (has(parsed, "group") || has(parsed, "supp-group")) {
            return Err(self.fail(&[b"only root can specify alternative groups"]));
        }
        let (_, effective) = bu_sys::user_ids();
        if self.name == "runuser" && (self.uid, effective) != (0, 0) {
            return Err(self.fail(&[b"may not be used by non-root users"]));
        }
        if effective != 0 {
            return Err(self.fail(&[
                b"this copy does not run as root, so it cannot switch users; use the system's su",
            ]));
        }
        let defs = LoginDefs::read(root());
        let mut status = self.authorize(&request, &defs)?;
        let account = &mut status.entry.account;
        // runuser(8) leaves the umask alone.
        let umask = match self.name {
            "su" => defs.session_umask(root(), account, self.umask),
            _ => self.umask,
        };
        let rules = Rules::read(self.name, account);
        if let Err(status) = launch::admit(self.name, &rules) {
            let tty = session::stdin_terminal().unwrap_or_else(|| "-".into());
            let caller = session::caller_name(root());
            let _ = log(self.name, &caller, &account.name, &tty, Some("too-many-logins"), "");
            return Err(status);
        }
        self.groups(parsed, account)?;
        let config = Config::load(match self.name {
            "su" => &["etc/login.defs", "etc/default/su"],
            _ => &["etc/login.defs", "etc/default/runuser"],
        });
        // The account's own shell, unless the caller may choose another.
        let wanted = value(parsed, "shell").map(OsStr::to_owned);
        let inherited = || std::env::var_os("SHELL").filter(|_| request.preserve);
        let own = OsString::from(&account.shell);
        let mut shell = wanted
            .or_else(inherited)
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| own.clone());
        if self.uid != 0 && !status.shell_listed && shell != own {
            complain(self.name, &[b"using restricted shell ", own.as_bytes()]);
            shell = own;
        }
        let mut env = self.environment(&request, account, &shell, &config, parsed);
        // Also with --preserve-environment, as the original has it.
        if self.name == "su" {
            launch::add_system_variables(&mut env, account);
        }

        let mut args: Vec<OsString> = Vec::new();
        if has(parsed, "fast") && !request.direct {
            args.push("-f".into());
        }
        if let Some(command) = request.command {
            args.extend(["-c".into(), command.to_owned()]);
        }
        let mut operands = request.operands.iter().map(|&word| word.to_owned());
        let (file, arg0) = if request.direct {
            let command = operands.next().unwrap_or_default();
            (command.clone(), command)
        } else {
            let arg0 = launch::arg0(&shell, request.login);
            // A bare name is a file here, not a search through PATH.
            let bare = !shell.as_bytes().contains(&b'/');
            let mut file = OsString::from(if bare { "./" } else { "" });
            file.push(shell);
            (file, arg0)
        };
        args.extend(operands);
        let last = |name| parsed.options.iter().rposition(|o| o.name == name);
        let mode = if last("pty") > last("no-pty") {
            Session::Pty
        } else if has(parsed, "command") && !has(parsed, "session-command") {
            // Without a controlling terminal the command cannot push input
            // into the caller's session.
            Session::New
        } else {
            Session::Same
        };
        Ok(Start {
            noexec: false,
            open: None,
            shell_scripts: false,
            tape: None,
            ended: None,
            root: None,
            directory: None,
            timeout: None,
            name: self.name,
            account,
            umask,
            limits: &reset(&self.limits),
            rules: Some(&rules),
            ceilings: &[],
            enter_home: request.login,
            env,
            file,
            arg0,
            args,
            greet: None,
        }
        .run(mode))
    }

    fn request<'a>(&self, parsed: &'a Parsed<'a>) -> Result<Request<'a>, u8> {
        let mut operands = &parsed.operands[..];
        let mut login = has(parsed, "login");
        if operands.first().is_some_and(|word| *word == "-") {
            login = true;
            operands = &operands[1..];
        }
        let command = parsed
            .options
            .iter()
            .rev()
            .find(|o| matches!(o.name, "command" | "session-command"))
            .and_then(|o| o.value);
        let mut preserve = has(parsed, "preserve-environment");
        if login && preserve {
            complain(
                self.name,
                &[b"ignoring --preserve-environment, it's mutually exclusive with --login"],
            );
            preserve = false;
        }
        let user = value(parsed, "user");
        let target = if let Some(user) = user {
            if login || command.is_some() || has(parsed, "shell") || has(parsed, "fast") {
                return Err(self.fail(&[
                    b"options --{shell,fast,command,session-command,login} and --user are mutually exclusive",
                ]));
            }
            if operands.is_empty() {
                return Err(self.fail(&[b"no command was specified"]));
            }
            user
        } else {
            let target = operands.first().copied();
            operands = operands.get(1..).unwrap_or_default();
            target.unwrap_or(OsStr::new("root"))
        };
        Ok(Request {
            target,
            login,
            preserve,
            command,
            operands,
            direct: user.is_some(),
        })
    }

    /// Decide whether this caller may become the account, and log the answer.
    fn authorize(&self, request: &Request<'_>, defs: &LoginDefs) -> Result<Status, u8> {
        let caller = session::caller_name(root());
        let tty = session::stdin_terminal().unwrap_or_else(|| "-".into());
        let shown = request.target.to_string_lossy();
        // A name that is not text cannot be an account's.
        let found = request
            .target
            .to_str()
            .ok_or_else(|| "unknown or malformed account".to_string())
            .and_then(|name| session::inspect(root(), name));
        let refuse = |why: &str, delay: bool| {
            let why = why.replace(' ', "-");
            let _ = log(self.name, &caller, &shown, &tty, Some(&why), "");
            // btmp(5) has no name for a try without a terminal.
            let origin = Origin::local(tty.trim_start_matches('-').as_bytes());
            let pid = std::process::id();
            let _ = Store(root()).refused(&origin, pid, request.target.as_bytes());
            // The delay comes after the records, so ending su during the delay
            // does not hide the attempt.
            let _ = bu_sys::SignalSet::default().restore();
            if delay {
                defs.fail_wait();
            }
        };
        if self.uid == 0 {
            let status = match found {
                Ok(status) => status,
                Err(why) => {
                    refuse(&why, false);
                    return Err(self.fail(&[
                        b"user ",
                        request.target.as_bytes(),
                        b" ",
                        UNKNOWN.as_bytes(),
                    ]));
                }
            };
            let why = if status.expired { EXPIRED } else { LAPSED };
            if self.name == "su" && (status.expired || status.age == PasswordAge::Inactive) {
                // The record comes next, whether or not somebody reads this.
                let _ = bu_sys::unbroken(|| bu_sys::eprintln!("{CLOSED}"));
                refuse(why, true);
                return Err(self.fail(&[b"Authentication failure"]));
            }
            if self.name == "su" {
                self.age(&status)?;
            }
            return self.accept(&caller, &tty, request, status);
        }
        // Before the password, and with the same answer whatever state the account is in.
        if !session::may_become(root(), self.uid, &shown) {
            refuse("not in wheel", true);
            return Err(self.fail(&[b"Authentication failure"]));
        }
        let (stdin, stderr) = (std::io::stdin(), std::io::stderr());
        let input = Input::with_output(stdin.as_fd(), stderr.as_fd(), None, &ENDING);
        let error = |e: std::io::Error| self.fail(&[bu_diag::file_error(&e).as_bytes()]);
        let stopped = |stop: Stop| match stop {
            Stop::Signal(sig) => input::die(sig),
            Stop::Failed(why) => self.fail(&[why.as_bytes()]),
            Stop::End | Stop::Timeout => self.fail(&[b"Authentication failure"]),
        };
        let _stop = Held::set(&[SIGTSTP], Sigaction::ignore()).map_err(error)?;
        let _ending = input.catch().map_err(error)?;
        // Without an answer the attempt fails, and is recorded, like any other.
        let secret = match input.secret(b"Password: ") {
            Err(Stop::End) => Secret(Vec::new()),
            typed => typed.map_err(stopped)?,
        };
        // From here to the log record the caller cannot end su and hide
        // a guess.
        let unblock = input::all_signals().block().map_err(error)?;
        let status = match check(found, &secret) {
            Ok(status) => status,
            Err(why) => {
                drop(secret);
                if [EXPIRED, LAPSED].contains(&&*why) {
                    input.print(CLOSED.as_bytes());
                    input.print(b"\n");
                }
                refuse(&why, true);
                let said = unchecked(&why).unwrap_or("Authentication failure");
                return Err(self.fail(&[said.as_bytes()]));
            }
        };
        drop(secret);
        unblock.restore().map_err(error)?;
        self.age(&status)?;
        input::all_signals().block().map_err(error)?;
        let accepted = self.accept(&caller, &tty, request, status);
        unblock.restore().map_err(error)?;
        accepted
    }

    /// Tell of a password that is too old, or soon will be, and ask for a new one.
    fn age(&self, status: &Status) -> Result<(), u8> {
        let Some(notice) = &status.notice else {
            return Ok(());
        };
        let (stdin, stderr) = (std::io::stdin(), std::io::stderr());
        if status.age != PasswordAge::ChangeRequired {
            // Only news, so it goes where the original's does, and nothing depends on it.
            let stdout = std::io::stdout();
            let output = Input::with_output(stdin.as_fd(), stdout.as_fd(), None, &ENDING);
            output.print(notice.as_bytes());
            output.print(b"\n");
            return Ok(());
        }
        let input = Input::with_output(stdin.as_fd(), stderr.as_fd(), None, &ENDING);
        input.print(notice.as_bytes());
        input.print(b"\n");
        let error = |e: std::io::Error| self.fail(&[bu_diag::file_error(&e).as_bytes()]);
        let _stop = Held::set(&[SIGTSTP], Sigaction::ignore()).map_err(error)?;
        let _ending = input.catch().map_err(error)?;
        let renewed = renew(&status.entry.account.name, |prompt| input.secret(prompt));
        renewed.map_err(|stop| match stop {
            Stop::Signal(sig) => input::die(sig),
            Stop::Failed(why) => self.fail(&[why.as_bytes()]),
            Stop::End | Stop::Timeout => self.fail(&[b"Authentication failure"]),
        })
    }

    fn accept(
        &self,
        caller: &str,
        tty: &str,
        request: &Request<'_>,
        status: Status,
    ) -> Result<Status, u8> {
        let account = &status.entry.account;
        let command = match (request.command, request.operands.first()) {
            (Some(command), _) => command.to_string_lossy(),
            (None, Some(command)) if request.direct => command.to_string_lossy(),
            _ => account.shell.as_str().into(),
        };
        // Without a record there is no session.
        let record = Record {
            program: self.name,
            user: caller,
            target: &account.name,
            tty,
            refused: None,
            cmd: &command,
        };
        let missed = log_somewhere(&record).map_err(|why| self.fail(&[why.as_bytes()]))?;
        if let Some(why) = missed {
            self.fail(&[why.as_bytes()]);
        }
        Ok(status)
    }

    fn groups(&self, parsed: &Parsed, account: &mut Account) -> Result<(), u8> {
        let find = |name: &OsStr| {
            launch::group(name)
                .map_err(|e| self.fail(&[b"/etc/group: ", bu_diag::file_error(&e).as_bytes()]))?
                .ok_or_else(|| self.fail(&[b"group ", name.as_bytes(), b" does not exist"]))
        };
        let primary = value(parsed, "group").map(find).transpose()?;
        let mut extra = Vec::new();
        for option in parsed.options.iter().filter(|o| o.name == "supp-group") {
            extra.push(find(option.value.unwrap_or_default())?);
        }
        if primary.is_none() && extra.is_empty() {
            return Ok(());
        }
        account.gid = primary.or(extra.first().copied()).unwrap_or(account.gid);
        // The groups named are all that there are: none of the user's own is left.
        account.groups = extra;
        if !account.groups.contains(&account.gid) {
            account.groups.push(account.gid);
        }
        Ok(())
    }

    fn environment(
        &self,
        request: &Request<'_>,
        account: &Account,
        shell: &OsStr,
        config: &Config,
        parsed: &Parsed,
    ) -> Env {
        if request.login {
            let listed = value(parsed, "whitelist-environment").unwrap_or_default();
            let mut env = launch::login_env(account, config, launch::SU_ROOT_PATH, None, |key| {
                key == "COLORTERM"
                    || key == "NO_COLOR"
                    || listed
                        .as_bytes()
                        .split(|&b| b == b',')
                        .any(|name| name == key.as_bytes())
            });
            env.insert("SHELL".into(), shell.to_owned());
            return env;
        }
        let mut env: Env = std::env::vars_os().collect();
        if request.preserve {
            return env;
        }
        env.insert("HOME".into(), OsString::from(&account.home));
        // runuser -u starts no shell, so SHELL stays the caller's.
        if !request.direct {
            env.insert("SHELL".into(), shell.to_owned());
        }
        // su(1) and runuser(1) leave these two alone when the target is root. On
        // Breenix, su names root too.
        if account.uid != 0 || cfg!(target_os = "breenix") && self.name == "su" {
            for key in ["USER", "LOGNAME"] {
                env.insert(key.into(), OsString::from(&account.name));
            }
        }
        // A root shell does not search directories its caller chose.
        let configured = config
            .path(&launch::path_items(account, launch::SU_ROOT_PATH))
            .filter(|_| config.yes("ALWAYS_SET_PATH", false));
        let fixed =
            (account.uid == 0 && !request.direct).then_some(session::SECURE_PATH.as_bytes());
        if let Some(path) = configured.or(fixed) {
            env.insert("PATH".into(), OsStr::from_bytes(path).to_owned());
        }
        env
    }
}

/// The caller's limits, without those that su(1) and runuser(1) do not pass on: a caller
/// could make the command of another user fail with them, or give it a priority.
fn reset(callers: &Limits) -> Limits {
    let gone = |which| matches!(which, Limit::AddressSpace | Limit::FileSize | Limit::Files);
    let mut limits: Limits = callers.iter().filter(|(which, _)| !gone(*which)).copied().collect();
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    limits.extend([Limit::Nice, Limit::Realtime].map(|which| (which, [Some(0); 2])));
    let own = callers.iter().find(|(which, _)| *which == Limit::Files).map(|(_, values)| *values);
    if let Some([soft, hard]) = own.or_else(|| shell::limit(Limit::Files).ok()) {
        let soft = if hard.is_none_or(|hard| hard >= USUAL_FILES) { Some(USUAL_FILES) } else { soft };
        limits.push((Limit::Files, [soft, hard]));
    }
    limits
}
/// The soft limit for open files that Linux gives its first process, in getrlimit(2).
const USUAL_FILES: u64 = 1024;

/// Why `check` refuses a hash that this system cannot check.
const FOREIGN: &str = "password hash not supported";
/// The same for want of the program that has the method, which the log names.
const LACKING: &str = "missing /usr/libexec/yescrypt-hash";
/// What the user hears of these two, which another password would not change.
pub fn unchecked(why: &str) -> Option<&'static str> {
    match why {
        FOREIGN => Some(bu_crypt::UNCHECKED),
        LACKING => Some(bu_crypt::LACKING),
        _ => None,
    }
}
/// Why it refuses the right password of an account whose dates are past.
pub const EXPIRED: &str = "account expired";
pub const LAPSED: &str = "password expired";
/// What the user hears of both, as in Debian.
pub const CLOSED: &str = "Your account has expired; please contact your system administrator.";

/// The account rules for a caller who typed a password. A refusal takes the
/// time of one check by each of the two that make them, whatever the reason,
/// and so does not tell which names exist.
pub fn check(found: Result<Status, String>, secret: &Secret) -> Result<Status, String> {
    let mut by = None;
    let answer = found.and_then(|status| {
        let checked = status.entry.check(&secret.0);
        by = checked.by;
        judge(status, checked)
    });
    if answer.is_err() {
        decoy(&secret.0, by);
    }
    answer
}

fn judge(status: Status, checked: bu_crypt::Checked) -> Result<Status, String> {
    if checked.by.is_none() {
        let why = match status.entry.foreign_hash() {
            _ if checked.lacks => LACKING,
            true => FOREIGN,
            false => "password",
        };
        return Err(why.into());
    }
    if !checked.matches {
        return Err("password".into());
    }
    current(status)
}
/// The account, if neither it nor its password has expired for good.
pub fn current(status: Status) -> Result<Status, String> {
    if status.expired {
        return Err(EXPIRED.into());
    }
    if status.age == PasswordAge::Inactive {
        return Err(LAPSED.into());
    }
    Ok(status)
}
