//! login: authenticate an account on a terminal and start its shell. Refusals
//! wait the same time and print the same line. The authentication log and btmp
//! record the reason.
use super::{
    complain,
    config::Config,
    has,
    input::{self, Held, Input, Stop},
    issue::{self, files},
    launch::{self, Session, Start},
    limits::Rules,
    log,
    pam::{self, Kept, Opened, Refused as NotOpened, Speaker, Way},
    parse, renew, root,
    runtime::{self, Runtime},
    session::{self, LoginDefs, Status},
    su, value,
};
use bu_accounts::{parse::PasswordAge, Account};
use bu_opt::{Arg, Spec};
use bu_pam::{Code, Flags, Handle, Item};
use bu_sys::signal::{Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};
use bu_utmp::{
    session::{Origin, Store},
    LastLogin,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    net::IpAddr,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

const HELP: &str = "\
Usage: login [-p] [-s SHELL] [-h HOST] [-H] [[-f] USER]
Start a session on this terminal. Only root may run login.

  -p                   keep the environment
  -f                   do not ask for a password
  -h HOST              record HOST as where the user comes from
  -H                   leave the host name out of the login prompt
  -s, --shell=SHELL    run SHELL instead of the one in the account
      --help           show this help and exit
  -V, --version        show version information and exit

USER is a login name or a user ID. The items login reads from
/etc/login.defs are in login(1).
";
const SPECS: &[Spec] = &[
    Spec::short_only("preserve", 'p'),
    Spec::short_only("force", 'f'),
    Spec::new("", Some('h'), Arg::Required),
    Spec::short_only("no-host", 'H'),
    Spec::new("shell", Some('s'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const NAME: &str = "login";
/// The longest name login asks for. An account's is at most 32 bytes.
const NAME_LIMIT: usize = 256;

pub fn main(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match parse(NAME, version, HELP, SPECS, &args) {
        Ok(parsed) => parsed,
        Err(status) => return status,
    };
    let fail = |why: &str| {
        complain(NAME, &[why.as_bytes()]);
        ExitCode::FAILURE
    };
    if cfg!(target_os = "macos") {
        return fail(super::UNSUPPORTED);
    }
    if (session::real_uid(), bu_sys::user_ids().1) != (0, 0) {
        return fail("only root may run login");
    }
    let Some(tty) = session::stdin_terminal() else {
        return fail("standard input is not a terminal");
    };
    let host = value(&parsed, "").unwrap_or_default();
    let login = Login {
        console: tty == "console" || tty.starts_with("tty"),
        origin: Origin {
            line: tty.as_bytes(),
            host: host.as_bytes(),
            address: address(host),
        },
        tty: &tty,
        defs: LoginDefs::read(root()),
        config: Config::load(&["etc/login.defs"]),
        preserve: has(&parsed, "preserve"),
        shell: value(&parsed, "shell"),
        plain: has(&parsed, "no-host"),
        apart: value(&parsed, "").is_some() && !root().join("etc/pam.d/remote").exists(),
    };
    let name = parsed.operands.first().map(|name| name.as_bytes().to_vec());
    match login.run(name, has(&parsed, "force")) {
        Ok(status) => status.into(),
        Err(why) => fail(&why),
    }
}

fn address(host: &OsStr) -> [u8; 16] {
    let mut bytes = [0; 16];
    match host.to_str().and_then(|host| host.parse().ok()) {
        Some(IpAddr::V4(ip)) => bytes[..4].copy_from_slice(&ip.octets()),
        Some(IpAddr::V6(ip)) => bytes = ip.octets(),
        None => {}
    }
    bytes
}

struct Login<'a> {
    tty: &'a str,
    /// The console or a virtual terminal, where the kernel reports which
    /// input was accepted.
    console: bool,
    origin: Origin<'a>,
    defs: LoginDefs,
    config: Config,
    preserve: bool,
    shell: Option<&'a OsStr>,
    plain: bool,
    /// The user comes from another host, and no file says that such a login gets the locale,
    /// the environment, and the message of the day of one here.
    apart: bool,
}

/// The answer to an attempt that starts no session.
enum Refused {
    /// Whether the name exists is for this program only: the user sees the same
    /// answer either way.
    Incorrect { known: bool },
    /// Another attempt would not help.
    Closed,
}

impl Login<'_> {
    fn run(&self, mut name: Option<Vec<u8>>, force: bool) -> Result<u8, String> {
        let text = |e: io::Error| bu_diag::file_error(&e);
        let limit = Duration::from_secs(self.config.number("LOGIN_TIMEOUT", 60).min(86400));
        let stdin = io::stdin();
        let signals = [SIGHUP, SIGTERM];
        // One deadline covers the attempts together.
        let deadline = (!limit.is_zero()).then(|| Instant::now() + limit);
        let input = Input::new(stdin.as_fd(), deadline, &signals);
        let ignored = Held::set(&[SIGINT, SIGQUIT, SIGTSTP], Sigaction::ignore()).map_err(text)?;
        let ending = input.catch().map_err(text)?;
        let stopped = |stop: Stop| match stop {
            Stop::Signal(sig) => input::die(sig),
            Stop::Failed(why) => Err(why),
            Stop::End => Ok(0),
            Stop::Timeout => {
                input.print(
                    format!("\nLogin timed out after {} seconds\n", limit.as_secs()).as_bytes(),
                );
                Ok(0)
            }
        };
        let retries = self.config.number("LOGIN_RETRIES", 3).max(1);
        if pam::governs() {
            return self.govern(name, force, &input, retries, (ignored, ending)).unwrap_or_else(stopped);
        }
        for attempt in 1.. {
            let asked = match name.take() {
                Some(name) => name,
                None => match self.ask(&input) {
                    Ok(name) => name,
                    Err(stop) => return stopped(stop),
                },
            };
            let (account, shown) = find(&asked);
            let answer = match self.attempt(&input, account, &shown, force) {
                Ok(answer) => answer,
                Err(stop) => return stopped(stop),
            };
            match answer {
                Ok(status) => {
                    drop((ignored, ending));
                    return Ok(self.start(&status.entry.account, None, None));
                }
                Err(Refused::Closed) => {
                    input.print(b"\nAuthentication failure\n");
                    return Ok(1);
                }
                Err(Refused::Incorrect { known }) => {
                    let last = attempt >= retries;
                    if last {
                        input.print(b"\n");
                    }
                    input.print(b"Login incorrect\n");
                    // For any name, so that this does not tell which ones exist.
                    if session::unknown_methods(root()) {
                        input.print(b"Some passwords here have a hash that this login cannot check, see login(1).\n");
                    }
                    if last {
                        return Ok(0);
                    }
                    input.print(b"\n");
                    if known && self.config.yes("LOGIN_KEEP_USERNAME", false) {
                        name = Some(asked);
                    }
                }
            }
        }
        Ok(0)
    }

    fn ask(&self, input: &Input<'_>) -> Result<Vec<u8>, Stop> {
        let plain = self.plain || self.config.yes("LOGIN_PLAIN_PROMPT", false);
        loop {
            input.print(&issue::prompt(!plain, false));
            let name = input.line(NAME_LIMIT)?;
            let name = name.trim_ascii();
            if !name.is_empty() {
                return Ok(name.to_vec());
            }
        }
    }

    /// One authentication.
    fn attempt(
        &self,
        input: &Input<'_>,
        found: Result<Status, String>,
        shown: &str,
        force: bool,
    ) -> Result<Result<Status, Refused>, Stop> {
        let failed = |why: String| Stop::Failed(why);
        let known = found.is_ok();
        let mut secret = None;
        // As in Debian, the text goes to everyone who is asked for a password, and only root is
        // asked at all. So the answer is the same for a name that does not exist.
        let notice = root().join(session::NOLOGIN.trim_start_matches('/'));
        let closed = !force && notice.exists();
        if closed {
            let mut text = files(&notice, "");
            if !text.is_empty() {
                text.push(b'\n');
            }
            input.print(&text);
        }
        let of_root = |status: &Status| status.entry.account.uid == 0;
        let checked = if force {
            found.and_then(su::current)
        } else if closed && !found.as_ref().is_ok_and(|status| session::passes_nologin(&status.entry.account)) {
            Err("nologin".into())
        } else {
            let typed = input.secret(b"Password: ")?;
            let checked = su::check(found, &typed);
            secret = Some(typed);
            checked
        };
        let checked = checked.and_then(|status| {
            if of_root(&status) && !session::root_may_log_in(&self.defs, self.tty) {
                return Err("root-login".into());
            }
            let address = std::str::from_utf8(self.origin.host).ok().filter(|host| !host.is_empty());
            match session::barred(&status.entry.account, Some(self.tty), address).filter(|_| !force) {
                Some(why) => Err(why),
                None => Ok(status),
            }
        });
        let status = match checked {
            Ok(status) => status,
            Err(why) => {
                drop(secret);
                let past = [su::EXPIRED, su::LAPSED].contains(&&*why);
                if past {
                    input.print(su::CLOSED.as_bytes());
                    input.print(b"\n");
                }
                self.refuse(shown, known, &why.replace(' ', "-"));
                self.proof(1).map_err(failed)?;
                self.defs.fail_wait();
                return Ok(Err(match past || force {
                    true => Refused::Closed,
                    false => Refused::Incorrect { known },
                }));
            }
        };
        drop(secret);
        if let Some(notice) = &status.notice {
            input.print(notice.as_bytes());
            input.print(b"\n");
        }
        if status.age == PasswordAge::ChangeRequired {
            renew(&status.entry.account.name, |prompt| input.secret(prompt))?;
        }
        Ok(Ok(status))
    }

    /// The same attempts where modules say who gets in, and then the session.
    fn govern(
        &self,
        name: Option<Vec<u8>>,
        force: bool,
        input: &Input<'_>,
        retries: u64,
        held: (Held, Held),
    ) -> Result<Result<u8, String>, Stop> {
        // As in the original, a user from another host has a service of their own.
        let service = if self.origin.host.is_empty() { NAME } else { "remote" };
        let mut handle = match Handle::start(NAME, service, None) {
            Ok(handle) => handle,
            Err(code) => return Ok(Err(format!("PAM failure, aborting: {}", code.text()))),
        };
        let plain = self.plain || self.config.yes("LOGIN_PLAIN_PROMPT", false);
        handle.set(Item::UserPrompt, Some(&issue::prompt(!plain, false)));
        handle.set(Item::Terminal, Some(format!("/dev/{}", self.tty).as_bytes()));
        handle.set(Item::RemoteHost, Some(self.origin.host).filter(|host| !host.is_empty()));
        let mut talk = Speaker::new(|hidden, prompt| pam::typed(&input, hidden, prompt));
        let flags = Flags::default();
        let mut next = name;
        let mut attempt = 0;
        let (asked, shown) = loop {
            attempt += 1;
            let asked = match next.take() {
                Some(name) => name,
                None => self.ask(input)?,
            };
            // A user ID stands for the name of its account.
            let (found, shown) = find(&asked);
            let known = found.is_ok();
            handle.set(Item::User, Some(if known { shown.as_bytes() } else { &asked }));
            let code = if force { Code::Success } else { handle.authenticate(&mut talk, flags) };
            if code.is_success() {
                break (asked, shown);
            }
            self.refuse(&shown, known, code.word());
            self.proof(1).map_err(Stop::Failed)?;
            talk.wait_out();
            // Without an answer there is nobody to try again.
            if let Some(stop) = talk.stopped() {
                return Err(stop);
            }
            let again = matches!(
                code,
                Code::AuthErr | Code::UserUnknown | Code::CredInsufficient | Code::AuthinfoUnavail
            );
            if !again || attempt >= retries {
                input.print(b"\nLogin incorrect\n");
                return Ok(Ok(0));
            }
            input.print(b"Login incorrect\n\n");
            if known && self.config.yes("LOGIN_KEEP_USERNAME", false) {
                next = Some(asked);
            }
        };
        let end = |talk: &mut Speaker<'_>, code: Code| {
            self.refuse(&shown, true, code.word());
            talk.wait_out();
            if let Some(stop) = talk.stopped() {
                return Err(stop);
            }
            input.print(format!("\n{}\n", code.text()).as_bytes());
            Ok(Ok(1))
        };
        let mut code = handle.account(&mut talk, flags);
        if code == Code::NewAuthtokReqd {
            code = handle.password(&mut talk, Flags { expired_only: true, ..flags });
        }
        if !code.is_success() {
            return end(&mut talk, code);
        }
        let account = std::str::from_utf8(if shown.is_empty() { &asked } else { shown.as_bytes() });
        let account = account.ok().and_then(|name| session::known(root(), name));
        let Some((mut account, _)) = account else {
            // The rules let in somebody who is nobody here.
            self.refuse(&shown, false, "unknown-or-malformed-account");
            talk.release();
            input.print(b"login: \nSession setup problem, abort.\n");
            return Ok(Ok(1));
        };
        // From here on every signal waits, so that none ends login in an open session.
        let mut umask = bu_sys::replace_umask(0o077);
        let mut limits = launch::Limits::new();
        drop(held);
        // A module can give this process mounts of its own, and all sessions share the folder.
        let folder = self.folder(&account);
        match Opened::begin(handle, talk, Way::Login, &mut account, &mut umask, &mut limits) {
            Ok(opened) => Ok(Ok(self.start(&account, Some((&opened, umask, &limits)), folder))),
            Err(NotOpened::Credentials(code) | NotOpened::Session(code)) => {
                self.refuse(&shown, true, code.word());
                input.print(format!("\n{}\n", code.text()).as_bytes());
                Ok(Ok(1))
            }
        }
    }

    /// Records go out before the delay, so hanging up does not hide a guess.
    fn refuse(&self, name: &str, known: bool, why: &str) {
        if let Err(missed) = log(NAME, name, name, self.tty, Some(why), "") {
            complain(NAME, &[b"auth log: ", missed.why.as_bytes()]);
        }
        // login.defs(5): an unknown name may be a password typed too early.
        let shown = if known || self.config.yes("LOG_UNKFAIL_ENAB", false) {
            name
        } else {
            "UNKNOWN"
        };
        self.warn(
            "btmp",
            Store(root()).refused(&self.origin, std::process::id(), shown.as_bytes()),
        );
    }
    /// A record that cannot be written does not lock anyone out.
    fn warn<T>(&self, file: &str, result: io::Result<T>) -> Option<T> {
        result
            .map_err(|e| {
                let reason = bu_diag::file_error(&e);
                complain(NAME, &[file.as_bytes(), b": ", reason.as_bytes()]);
            })
            .ok()
    }
    fn proof(&self, action: i32) -> Result<(), String> {
        if self.console {
            bu_sys::accounts::session::console_input_proof(io::stdin().as_fd(), action)
                .map_err(|e| bu_diag::file_error(&e))?;
        }
        Ok(())
    }

    fn folder(&self, account: &Account) -> Option<Runtime> {
        self.warn("XDG_RUNTIME_DIR", Runtime::begin(account)).flatten()
    }

    /// Start the shell, in the session that the modules have opened, if they have, with its
    /// umask and the limits that it has in place of those of this process, and with the folder that
    /// was made before.
    fn start(&self, account: &Account, opened: Option<(&Opened<'_>, u32, &launch::Limits)>, folder: Option<Runtime>) -> u8 {
        let fail = |why: String| {
            complain(NAME, &[why.as_bytes()]);
            1
        };
        let rules = opened.is_none().then(|| Rules::read(NAME, account));
        if let Some(rules) = &rules {
            let begun = launch::admit(NAME, rules).map_err(|status| (status, "too-many-logins"));
            let begun = begun.and_then(|()| {
                launch::rehearse(NAME, rules).map_err(|status| (status, "no-session"))
            });
            if let Err((status, why)) = begun {
                let _ = log(NAME, &account.name, &account.name, self.tty, Some(why), "");
                self.defs.fail_wait();
                return status;
            }
        }
        // The console report, the records, and the terminal are root's.
        if let Err(why) = self.proof(2) {
            return fail(why);
        }
        if let Err(missed) = log(NAME, &account.name, &account.name, self.tty, None, "") {
            complain(NAME, &[b"auth log: ", missed.why.as_bytes()]);
        }
        let store = Store(root());
        let name = account.name.as_bytes();
        let last = (u64::from(account.uid) <= self.config.number("LASTLOG_UID_MAX", u64::MAX))
            .then(|| self.warn("lastlog", store.last_login(&self.origin, account.uid, name)))
            .flatten();
        // In a shell of root the line is that shell's again afterwards. FreeBSD keeps the records itself.
        let stdin = io::stdin();
        let is_guest = !cfg!(target_os = "freebsd") && launch::leads_session().is_ok_and(|leads| !leads);
        let above = is_guest.then(|| (store.rows(&self.origin), session::terminal_rights(stdin.as_fd())));
        let started = store.started(&self.origin, std::process::id(), name);
        self.warn("login records", started);
        let (group, mode) = self.terminal();
        let give = || session::grant_terminal_as(io::stdin().as_fd(), account, group, mode);
        let safe = self.config.value("LOGIN_ENV_SAFELIST").unwrap_or_default();
        let term = if cfg!(target_os = "breenix") {
            "breenix"
        } else {
            "dumb"
        };
        let paths = launch::LOGIN_ROOT_PATH;
        let mut env = launch::login_env(account, &self.config, paths, Some(term), |key| {
            self.preserve
                || key == "COLORTERM"
                || key == "NO_COLOR"
                || safe
                    .split(|&b| b == b',')
                    .any(|name| name == key.as_bytes())
        });
        // Of what the caller has, -p keeps HOME too, and the shell starts there.
        if let Some(home) = std::env::var_os("HOME").filter(|_| self.preserve) {
            env.insert("HOME".into(), home);
        }
        // The one of the caller is not for this user.
        env.remove(OsStr::new(runtime::VARIABLE));
        if let Some((opened, ..)) = opened {
            opened.add_variables(&mut env, Some(account.uid), |_, _, _| true);
        } else if self.apart {
            let own = session::own_variables(&account.name).into_iter();
            env.extend(own.map(|(name, value)| (name.into(), value.into())));
        } else {
            launch::add_system_variables(&mut env, account);
        }
        let umask = opened.map_or_else(
            || {
                let before = bu_sys::replace_umask(0o077);
                bu_sys::replace_umask(before);
                self.defs.session_umask(root(), account, before)
            },
            |(_, umask, _)| umask,
        );
        let folder = if opened.is_none() { self.folder(account) } else { folder };
        if let Some(folder) = &folder {
            // A module can name another one.
            env.entry(runtime::VARIABLE.into()).or_insert_with(|| folder.path().into());
        }
        let kept = match Kept::new(opened.map(|(opened, ..)| opened as _), folder, is_guest) {
            Ok(kept) => kept,
            Err(error) => return fail(bu_diag::file_error(&error)),
        };
        let file = self
            .shell
            .map_or_else(|| account.shell.clone().into(), OsStr::to_owned);
        let greet = || self.greet(account, last.as_ref());
        let status = Start {
            noexec: false,
            open: None,
            shell_scripts: false,
            tape: None,
            ended: None,
            root: None,
            directory: None,
            timeout: None,
            name: NAME,
            account,
            umask,
            limits: opened.map_or(&[], |(_, _, limits)| limits),
            rules: rules.as_ref(),
            opened: kept.as_ref().map(|kept| kept as _),
            ceilings: &[],
            enter_home: true,
            env,
            arg0: launch::arg0(&file, true),
            file,
            args: Vec::new(),
            // The modules have done it, if they are to.
            greet: if opened.is_some() { None } else { Some(&greet) },
        }
        .run(Session::Login(&give));
        if kept.is_some() {
            // getty(8) or init(8) does it where login has not stayed.
            self.warn("login records", store.ended(&self.origin));
            if let Some((rows, rights)) = above {
                self.warn("login records", store.put_back(&rows));
                if let Some(Err(why)) = rights.map(|rights| session::put_back(stdin.as_fd(), &rights)) {
                    complain(NAME, &[why.as_bytes()]);
                }
            }
        }
        status
    }

    /// The group and the mode of the session's terminal: TTYGROUP, a name or a
    /// number, and TTYPERM, an octal number.
    fn terminal(&self) -> (u32, u32) {
        let text = |key| std::str::from_utf8(self.config.value(key)?).ok();
        let group = text("TTYGROUP").and_then(|name| {
            let named = launch::group(OsStr::new(name)).ok().flatten();
            named.or_else(|| name.parse().ok())
        });
        let mode = text("TTYPERM").and_then(|mode| u32::from_str_radix(mode, 8).ok());
        (
            group.unwrap_or(session::TTY_GROUP),
            mode.filter(|mode| *mode <= 0o777).unwrap_or(session::TTY_MODE),
        )
    }

    /// The last login and the message of the day, read with the account's
    /// rights.
    fn greet(&self, account: &Account, last: Option<&LastLogin>) {
        if self.hushed(account) {
            return;
        }
        let mut out = Vec::new();
        if let Some(last) = last.filter(|last| last.seconds != 0) {
            let when = bu_utmp::date(&bu_utmp::zone(), last.seconds, "%a %b %e %H:%M:%S");
            out.extend_from_slice(format!("Last login: {when}").as_bytes());
            for (word, field) in [(&b" from "[..], &last.host), (b" on ", &last.line)] {
                if !field.is_empty() {
                    out.extend_from_slice(word);
                    out.extend(field.iter().filter(|b| !b.is_ascii_control()));
                    break;
                }
            }
            out.push(b'\n');
        }
        let list = self
            .config
            .value("MOTD_FILE")
            .unwrap_or(b"/usr/share/misc/motd:/run/motd:/etc/motd");
        let list = if self.apart { b"" } else { list };
        for path in list.split(|&b| b == b':').filter(|path| !path.is_empty()) {
            let path = root().join(OsStr::from_bytes(path));
            out.extend(files(&path, ".motd"));
            if path.exists() && self.config.yes("MOTD_FIRSTONLY", false) {
                break;
            }
        }
        let _ = bu_sys::stdout().write_all(&out);
    }
    fn hushed(&self, account: &Account) -> bool {
        // An absolute file names the quiet accounts or shells. An empty file
        // makes each login quiet.
        let listed = |path: &Path| {
            let Ok(text) = std::fs::read(path) else {
                return false;
            };
            text.is_empty()
                || text
                    .split(|&b| b == b'\n')
                    .any(|line| line == account.name.as_bytes() || line == account.shell.as_bytes())
        };
        let home = |file: &Path| Path::new(&account.home).join(file).exists();
        match self.config.value("HUSHLOGIN_FILE") {
            Some(b"") => false,
            Some(file) => {
                let file = Path::new(OsStr::from_bytes(file));
                if file.is_absolute() {
                    listed(file)
                } else {
                    home(file)
                }
            }
            None => {
                let global = Path::new("/etc/hushlogins");
                if global.exists() {
                    listed(global)
                } else {
                    home(Path::new(".hushlogin"))
                }
            }
        }
    }
}

/// An account by login name or by user ID, and the name to log.
fn find(asked: &[u8]) -> (Result<Status, String>, String) {
    let Ok(name) = std::str::from_utf8(asked) else {
        let shown = String::from_utf8_lossy(asked).into_owned();
        return (Err("unknown or malformed account".into()), shown);
    };
    let found = session::inspect(root(), name);
    if found.is_err() {
        let by_id = super::decimal(OsStr::new(name))
            .and_then(|id| u32::try_from(id).ok())
            .and_then(|id| session::account_by_uid(root(), id));
        if let Some(account) = by_id {
            return (session::inspect(root(), &account.name), account.name);
        }
    }
    (found, name.to_owned())
}
