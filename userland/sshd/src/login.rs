//! Logins (RFC 4252): what a client shows is held against the account, one step after the other,
//! until a list of AuthenticationMethods is done. Keys are held against the files of the account
//! here, and passwords against its entry in shadow(5) in `password.rs`.
use crate::{
    access::{self, Judge, Offered, Owner},
    command,
    file::{address, group_names, Config, Connection},
    grant::Grant,
    journal::{self, fault, note},
    keys::{encode, fingerprint, kind},
    pam::{self, Pam},
    server,
    steps::{Method, Steps},
    ticket::{Held, Kerberos},
};
use bu_accounts::{parse::PasswordAge, Account, Database};
use bu_login::{
    session::{self, LoginDefs, Status, NOLOGIN},
    su,
};
use bu_ssh::{
    bound::METHOD,
    certificate::{plain, Certificate},
    config::shown,
    log::debug,
    number::{DISCONNECT, SERVICE_ACCEPT, SERVICE_REQUEST},
    serve::{self, Server},
    wire::{Fields, Put},
    Error, Line,
};
use std::{
    cell::OnceCell,
    fs,
    net::{IpAddr, SocketAddr},
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

const REQUEST: u8 = 50;
const FAILURE: u8 = 51;
const SUCCESS: u8 = 52;
pub(crate) const BANNER: u8 = 53;
const KEY_FITS: u8 = 60;
/// The requests that one connection can make, whatever they ask.
const REQUESTS: usize = 100;
/// The shortest wait after a wrong password, also with FAIL_DELAY 0 in login.defs(5).
const LEAST: Duration = Duration::from_millis(500);

/// The accounts. A server that is not root's knows no passwords, and lets in only the account that
/// runs it.
pub fn accounts() -> Result<Database, String> {
    let root = Path::new("/");
    match Database::read_for_login(root) {
        Err(_) if bu_sys::user_ids().1 != 0 => Database::read_public(root),
        read => read,
    }
}
/// What they say about one.
pub fn inspect(name: &str) -> Result<Status, String> {
    session::inspect_in(&accounts()?, Path::new("/"), name)
}

/// Whether nologin(5) keeps a user out. A name without an account gets the same answer as one with it.
pub(crate) fn closed(name: &str) -> bool {
    let account = || accounts().ok()?.account(name);
    Path::new(NOLOGIN).exists()
        && !account().is_some_and(|account| session::passes_nologin(&account))
}

/// The two ends of a connection.
#[derive(Clone, Copy)]
pub struct Ends {
    pub peer: SocketAddr,
    pub local: SocketAddr,
}

impl Ends {
    /// Those of a connection that is not over TCP, with the port that the original has for it.
    pub const UNKNOWN: Self = {
        let none = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 65535);
        Self {
            peer: none,
            local: none,
        }
    };
    /// The connection as the Match lines see it, once it has a user.
    fn of(self, user: &str, asks: bool) -> Connection {
        let known = |ip: IpAddr| (!ip.is_unspecified()).then_some(ip);
        let name = OnceCell::new();
        if known(self.peer.ip()).is_none() {
            let _ = name.set(address(self.peer.ip()).into_bytes());
        }
        let account = accounts().ok();
        let account = account.and_then(|all| all.account(user));
        Connection {
            user: Some(user.into()),
            invalid: account.is_none(),
            groups: account.map_or_else(Vec::new, |a| group_names(&a.groups)),
            name,
            asks: Some(asks),
            address: known(self.peer.ip()),
            local: known(self.local.ip()),
            port: Some(self.local.port()),
        }
    }
}

/// A user who has logged in.
pub struct Login {
    pub account: Account,
    pub to: Connection,
    pub grant: Grant,
    /// The password is too old, and a session is there to change it and for nothing else.
    pub stale: bool,
    /// Each step of the login, in the lines that ExposeAuthInfo has for a session.
    pub steps: Vec<u8>,
    /// The modules, which have yet to open the session.
    pub pam: Option<Pam>,
    /// What the user has from a login with Kerberos.
    pub tickets: Option<Held>,
}
/// Why no one has.
pub enum Failed {
    Line(Error),
    /// RefuseConnection keeps the user out.
    Refused,
    /// The account is closed, or nobody may log in now.
    Closed,
    /// The client had its tries.
    Many,
}
impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self::Line(error)
    }
}

/// What decides about a login, and how the client has done until now.
pub struct Gate<'a> {
    pub config: &'a Config,
    pub ends: Ends,
    /// When the time for the login is over.
    end: Option<Instant>,
    /// Who asks to log in, once that is known.
    pub name: Option<String>,
    /// The last user who was refused, for btmp(5), if that does not have it yet.
    pub user: Option<String>,
    failures: u32,
    /// When the last try with a password began.
    pub(crate) began: Option<Instant>,
    /// The keys that were a step of this login. One cannot be another step.
    used: Vec<Vec<u8>>,
    /// The last of them as the client showed it, and a line for each step.
    shown: Vec<u8>,
    done: Vec<u8>,
    /// The modules that decide, with UsePAM.
    pub(crate) pam: Option<Pam>,
    pub(crate) kerberos: &'a Kerberos,
    /// What a step with a ticket or with a password that a realm knows came to.
    pub(crate) tickets: Option<Held>,
}

/// Who asks to log in, and what the configuration says about that.
pub(crate) struct Asker {
    pub user: String,
    pub to: Connection,
    /// Why the user cannot log in, whatever comes, as the log says it once.
    known: Option<String>,
}
impl Asker {
    /// The name for a line of the log. One that cannot log in is marked, as in the original.
    pub(crate) fn shown(&self) -> String {
        let mark = if self.known.is_some() {
            "invalid user "
        } else {
            ""
        };
        format!("{mark}{}", shown(self.user.as_bytes()))
    }
}
/// What became of a request to log in.
pub(crate) enum Answer {
    /// The key would do, and this says so.
    Fits(Vec<u8>),
    /// A step is done, with this for the log.
    Good {
        status: Status,
        grant: Option<Grant>,
        how: String,
    },
    /// It is not, for this reason.
    Bad(String),
    /// The client showed nothing that could be wrong.
    Past(String),
    /// Another request came in the place of an answer.
    Left(Vec<u8>),
}

pub(crate) fn message(number: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![number];
    parts.iter().for_each(|part| out.string(part));
    out
}
/// The end of a connection, with the reason for it (RFC 4253 section 11.1).
pub fn leave(line: &mut Server<Line>, reason: u32, why: &str) {
    let mut out = vec![DISCONNECT];
    out.number(reason);
    out.string(why.as_bytes());
    out.string(b"");
    let _ = line.say(&out).and_then(|()| line.flush());
}

impl<'a> Gate<'a> {
    pub fn new(
        config: &'a Config,
        ends: Ends,
        end: Option<Instant>,
        kerberos: &'a Kerberos,
    ) -> Self {
        Self {
            config,
            ends,
            end,
            name: None,
            user: None,
            failures: 0,
            began: None,
            used: Vec::new(),
            shown: Vec::new(),
            done: Vec::new(),
            pam: None,
            kerberos,
            tickets: None,
        }
    }

    /// Whether the client tried anything that did not let it in.
    pub fn tried(&self) -> bool {
        self.failures > 0
    }

    /// Where the client is, as the lines of the original have it, which other programs read.
    pub(crate) fn from(&self) -> String {
        let peer = self.ends.peer;
        format!("{} port {} ssh2", address(peer.ip()), peer.port())
    }

    /// The account, if it and the configuration let this user log in at all.
    pub(crate) fn candidate(&self, asker: &Asker) -> Result<Status, String> {
        let mut status = inspect(&asker.user)?;
        if self.pam.is_some() {
            // The modules judge its dates.
            (status.expired, status.age, status.notice) = (false, PasswordAge::Current, None);
        }
        let own = bu_sys::user_ids().1;
        if own != 0 && own != status.entry.account.uid {
            let why = "this server is not root's, and lets in only the account that runs it";
            return Err(why.into());
        }
        // With ChrootDirectory the shell is in there.
        if self
            .config
            .given("chrootdirectory", Some(&asker.to))
            .is_none()
        {
            let shell = &status.entry.account.shell;
            let wrong = match fs::metadata(shell) {
                Err(_) => Some("does not exist"),
                Ok(file) if !file.is_file() || file.mode() & 0o111 == 0 => {
                    Some("is not executable")
                }
                Ok(_) => None,
            };
            if let Some(why) = wrong {
                let user = &asker.user;
                return Err(format!(
                    "User {user} not allowed because shell {shell} {why}"
                ));
            }
        }
        match access::refusal(self.config, &asker.to) {
            Some(why) => Err(why),
            None => Ok(status),
        }
    }
    /// Whether PermitRootLogin lets the account in by this method, with a key that has a command
    /// of its own or without one. It is about root alone.
    pub(crate) fn root(
        &self,
        asker: &Asker,
        account: &Account,
        method: Method,
        forced: bool,
    ) -> Result<(), String> {
        let may = account.uid != 0
            || match self.config.word("permitrootlogin", Some(&asker.to)) {
                b"yes" => true,
                b"without-password" => method == Method::Key || method.has_ticket(),
                b"forced-commands-only" => method == Method::Key && forced,
                _ => false,
            };
        may.then_some(())
            .ok_or_else(|| "PermitRootLogin keeps root out".into())
    }

    /// Whether the user may log in with the key, and what the key is good for.
    fn decide(
        &self,
        asker: &Asker,
        algorithm: &[u8],
        key: &[u8],
    ) -> Result<(Status, Grant), String> {
        let status = self.candidate(asker)?;
        let account = &status.entry.account;
        if !serve::known(algorithm) {
            return Err(format!("no signatures of the kind {}", shown(algorithm)));
        }
        let offered = Offered::read(algorithm, key)?;
        if self.used.contains(&offered.key) {
            return Err("the key was a step of this login already".into());
        }
        if let Some(why) = access::unwanted(self.config, &asker.to, &offered) {
            return Err(why);
        }
        let owner = Owner {
            name: &account.name,
            uid: account.uid,
            home: &account.home,
        };
        let judge = Judge {
            config: self.config,
            to: &asker.to,
            owner,
            offered,
            ends: [self.ends.local, self.ends.peer],
            until: self.end,
            run: &command::run,
        };
        let mut faults = Vec::new();
        if let Some(grant) = judge.grant(&mut faults) {
            self.root(asker, account, Method::Key, grant.command.is_some())?;
            return Ok((status, grant));
        }
        faults.push("no such authorized key".into());
        Err(faults.join("; "))
    }

    /// Take requests until the steps of one of them log the user in.
    pub fn run(&mut self, line: &mut Server<Line>) -> Result<Login, Failed> {
        let wrong = |what| Failed::Line(Error::Wrong(what));
        let first = line.recv()?;
        if first[0] != SERVICE_REQUEST || Fields(&first[1..]).string()? != b"ssh-userauth" {
            leave(line, 7, "service not available");
            return Err(wrong("a request for another service than the login"));
        }
        line.say(&message(SERVICE_ACCEPT, &[b"ssh-userauth"]))?;
        let mut begun: Option<(Vec<u8>, Asker, Steps)> = None;
        let mut granted: Option<Grant> = None;
        let mut next = None;
        for tried in 0..REQUESTS {
            let mut request = match next.take() {
                Some(request) => request,
                None => line.recv()?,
            };
            if request[0] != REQUEST {
                return Err(wrong("something else than a request to log in"));
            }
            let mut fields = Fields(&request[1..]);
            let (user, service, name) = (fields.string()?, fields.string()?, fields.string()?);
            let same = begun.as_ref().is_none_or(|(old, ..)| old == user);
            if service != b"ssh-connection" || !same {
                leave(line, 2, "Change of username or service not allowed");
                return Err(wrong("another user than before"));
            }
            if begun.is_none() {
                let asker = self.begin(line, user)?;
                let steps = Steps::new(self.config, &asker.to);
                begun = Some((user.to_vec(), asker, steps));
            }
            let Some((_, asker, steps)) = &mut begun else {
                return Err(wrong("nothing"));
            };
            let method = match name == METHOD.as_bytes() {
                // The same, but the client signs the key of this server too.
                true => Some(Method::Key),
                false => Method::named(name),
            };
            debug(&format!(
                "userauth-request for user {} service ssh-connection method {}",
                shown(user),
                shown(name)
            ));
            debug(&format!("attempt {tried} failures {}", self.failures));
            let answer = match method.filter(|method| steps.takes(*method)) {
                Some(method) if !steps.has(method) => {
                    // A client tries this by itself, so it is no news for the log.
                    debug("nothing here asks the questions of this step");
                    Ok(Answer::Bad(String::new()))
                }
                Some(Method::Nothing) => Ok(self.nothing(asker)),
                Some(Method::Key) => {
                    let host = (name == METHOD.as_bytes()).then(|| line.host());
                    self.key(line.session(), host, asker, &request, fields)
                }
                Some(method @ (Method::Exchanged | Method::Ticket)) => {
                    self.ticket(line, asker, &request, method)
                }
                Some(Method::Password) => self.password(asker, fields),
                Some(Method::Interactive) => self.interactive(line, asker),
                None => Ok(Answer::Bad(format!("refused method '{}'", shown(name)))),
            };
            let secret = matches!(method, Some(Method::Password | Method::Interactive));
            if secret {
                bu_sys::wipe(&mut request);
            }
            let asked = method.is_some_and(|method| steps.has(method));
            let answer = match answer? {
                Answer::Fits(reply) => {
                    line.say(&reply)?;
                    continue;
                }
                Answer::Past(why) => {
                    debug(&why);
                    line.say(&failure(steps, false))?;
                    continue;
                }
                Answer::Left(request) => {
                    next = Some(request);
                    continue;
                }
                Answer::Good { status, grant, how } => {
                    // The limits of the steps until now hold on, also when this one fails.
                    let both = match (granted.clone(), grant) {
                        (Some(old), Some(new)) => old.along(new).map(Some),
                        (old, new) => Ok(old.or(new)),
                    };
                    let status = su::current(status);
                    both.and_then(|both| {
                        let status = status?;
                        granted = both;
                        Ok((status, how))
                    })
                }
                Answer::Bad(why) => Err(why),
            };
            // A client asks with this what there is.
            if method == Some(Method::Nothing) && answer.is_err() {
                line.say(&failure(steps, false))?;
                continue;
            }
            // The file says why nobody may log in now, such as before the system goes down. One that the
            // server cannot read keeps them out all the same.
            let reason = || fs::read(NOLOGIN).unwrap_or_default();
            let shut = match &answer {
                // A password was not looked at, and whatever it was, it is a try that failed.
                Err(why) if secret && asked && closed(&asker.user) => {
                    self.refuse(asker, why, true, method);
                    Some((reason(), None))
                }
                Ok(_) if closed(&asker.user) => Some((reason(), Some(format!("{NOLOGIN} exists")))),
                _ if self.pam.is_some() => None,
                Err(why) if [su::EXPIRED, su::LAPSED].contains(&&**why) => {
                    Some((format!("{}\n", su::CLOSED).into_bytes(), Some(why.clone())))
                }
                Ok((status, _)) if bu_sys::user_ids().1 == 0 => {
                    let from = self.ends.peer.ip().to_canonical().to_string();
                    let why = session::barred(&status.entry.account, None, Some(&from));
                    why.map(|why| (Vec::new(), Some(why)))
                }
                _ => None,
            };
            if let Some((text, why)) = shut {
                if let Some(why) = why {
                    note!(
                        "sshd: login of {:?} from {} refused: {why}",
                        asker.user,
                        self.ends.peer
                    );
                    self.user = Some(asker.user.clone());
                }
                line.say(&message(BANNER, &[&text, b""]))?;
                leave(line, 14, "No login to this account now");
                return Err(Failed::Closed);
            }
            let why = match (answer, method) {
                (Ok((mut status, how)), Some(method)) => {
                    let what = match method {
                        Method::Interactive => "keyboard-interactive/pam",
                        _ => method.name(),
                    };
                    self.done.extend(what.as_bytes());
                    if method == Method::Key {
                        for part in [Fields(&self.shown).string()?, &encode(&self.shown)] {
                            self.done.push(b' ');
                            self.done.extend(part);
                        }
                    }
                    if let Some(held) = self.tickets.as_ref().filter(|_| method.has_ticket()) {
                        self.done.extend(format!(" {}", held.who).as_bytes());
                    }
                    self.done.push(b'\n');
                    let what = format!("{what} for {} from {}{how}", asker.shown(), self.from());
                    let is_last = steps.done(method);
                    if is_last {
                        self.admit(line, asker, &mut status, method)?;
                    }
                    if let Some(pam) = &mut self.pam {
                        pam.learn(&self.done);
                    }
                    if is_last {
                        note!("Accepted {what}");
                        let (_, asker, _) = begun.take().ok_or(wrong("nothing"))?;
                        return self.enter(line, asker, status, granted.unwrap_or_default());
                    }
                    note!("Partial {what}");
                    line.say(&failure(steps, true))?;
                    continue;
                }
                (Ok(_), None) => String::new(),
                (Err(why), _) => why,
            };
            self.failures += 1;
            self.refuse(asker, &why, secret && asked, method);
            if self.pam.as_ref().is_some_and(|pam| pam.spent) {
                steps.end_passwords();
            }
            if self.failures >= self.config.number("maxauthtries", Some(&asker.to)) {
                let user = &asker.user;
                fault!(
                    "sshd: too many authentication failures for {user:?} from {}",
                    self.ends.peer
                );
                leave(line, 2, "Too many authentication failures");
                return Err(Failed::Many);
            }
            line.say(&failure(steps, false))?;
        }
        Err(wrong("too many requests to log in"))
    }

    /// The first request, which says who the user is.
    fn begin(&mut self, line: &mut Server<Line>, user: &[u8]) -> Result<Asker, Failed> {
        let user = String::from_utf8_lossy(user).into_owned();
        self.name = Some(user.clone());
        let to = self.ends.of(&user, self.config.says_yes("usedns", None));
        journal::level(self.config, Some(&to));
        let mut asker = Asker {
            user,
            to,
            known: None,
        };
        let peer = self.ends.peer;
        if self.config.says_yes("refuseconnection", Some(&asker.to)) {
            note!(
                "sshd: administratively prohibited connection for {:?} from {peer}",
                asker.user
            );
            self.user = Some(asker.user);
            return Err(Failed::Refused);
        }
        let from = format!("{} port {}", address(peer.ip()), peer.port());
        if asker.to.invalid {
            note!("Invalid user {} from {from}", shown(asker.user.as_bytes()));
        }
        if self.config.uses_pam() {
            self.pam = match Pam::start(self.config, &asker, self) {
                Ok(pam) => {
                    pam::watch(self.end);
                    Some(pam)
                }
                Err(code) => {
                    fault!(
                        "sshd: login of {:?} from {peer} refused: the rules of pam.d(5): {}",
                        asker.user,
                        code.text()
                    );
                    leave(line, 14, "No login now");
                    return Err(Failed::Closed);
                }
            };
        }
        asker.known = self.candidate(&asker).err();
        if let Some(why) = asker.known.as_ref().filter(|_| !asker.to.invalid) {
            note!("{why}");
        }
        let kinds = self
            .config
            .word("pubkeyacceptedalgorithms", Some(&asker.to));
        line.takes(server::signatures(kinds).as_bytes())?;
        self.greet(line, &asker.to)?;
        Ok(asker)
    }

    /// The last step is done.
    fn enter(
        &mut self,
        line: &mut Server<Line>,
        asker: Asker,
        status: Status,
        mut grant: Grant,
    ) -> Result<Login, Failed> {
        let stale = status.age == PasswordAge::ChangeRequired;
        let account = status.entry.account;
        if let Some(notice) = &status.notice {
            let text = format!("{notice}\n");
            line.say(&message(BANNER, &[text.as_bytes(), b""]))?;
        }
        if stale {
            grant.close();
        }
        line.say(&[SUCCESS])?;
        line.enter();
        self.user = None;
        Ok(Login {
            account,
            to: asker.to,
            grant,
            stale,
            steps: std::mem::take(&mut self.done),
            pam: self.pam.take(),
            tickets: self.tickets.take(),
        })
    }

    /// Record a try that failed. After a wrong password the client waits, and as long for a name
    /// that is no account's. A check that takes longer than that, such as one by a slow realm, ends
    /// at the next full number of waits.
    fn refuse(&mut self, asker: &Asker, why: &str, secret: bool, method: Option<Method>) {
        let (user, peer) = (&asker.user, self.ends.peer);
        if asker.known.as_deref() != Some(why) && !["", "password"].contains(&why) {
            note!("sshd: login of {user:?} from {peer} refused: {why}");
        }
        self.user = Some(user.clone());
        if !secret {
            return;
        }
        let what = match method {
            Some(Method::Interactive) => "keyboard-interactive/pam",
            _ => "password",
        };
        note!("Failed {what} for {} from {}", asker.shown(), self.from());
        server::record_refusal(peer, user, Some(why));
        // It has its record.
        self.user = None;
        // The check is a part of the wait, so that how long it took does not show whether there
        // is such an account, and how its password is kept.
        let wait = Duration::from_secs(LoginDefs::read(Path::new("/")).fail_delay.into());
        let since = self.began.map_or(Duration::ZERO, |began| began.elapsed());
        // The modules can want a longer one.
        let wait = self
            .pam
            .as_mut()
            .map_or(wait, |pam| wait.max(std::mem::take(&mut pam.owed)));
        let wait = wait.max(LEAST);
        let waits = since.as_nanos() / wait.as_nanos() + 1;
        std::thread::sleep(
            wait.saturating_mul(waits.try_into().unwrap_or(u32::MAX))
                .saturating_sub(since),
        );
    }

    /// The text of Banner, before anything else about the login.
    fn greet(&self, line: &mut Server<Line>, to: &Connection) -> Result<(), Error> {
        let Some(file) = self.config.given("banner", Some(to)) else {
            return Ok(());
        };
        match fs::read(bu_sys::os_str(file)) {
            Ok(text) => line.say(&message(BANNER, &[&text, b""])),
            Err(e) => {
                fault!("sshd: {}: {}", shown(file), bu_diag::file_error(&e));
                Ok(())
            }
        }
    }

    /// A key (section 7), which comes with a signature or to find out whether one would help. The
    /// client can name the key of the server, which has to be `host` then.
    fn key(
        &mut self,
        session: &[u8],
        host: Option<&[u8]>,
        asker: &Asker,
        request: &[u8],
        mut fields: Fields,
    ) -> Result<Answer, Error> {
        let signed = fields.flag()?;
        let (algorithm, key) = (fields.string()?, fields.string()?);
        if let Some(host) = host {
            if fields.string()? != host {
                return Ok(Answer::Bad("a login that is for another server".into()));
            }
        }
        let (status, grant) = match self.decide(asker, algorithm, key) {
            Ok(found) => found,
            Err(why) => return Ok(Answer::Bad(why)),
        };
        if !signed {
            return Ok(Answer::Fits(message(KEY_FITS, &[algorithm, key])));
        }
        // The signature covers the session, and the request up to itself.
        let covered = &request[..request.len() - fields.0.len()];
        let signature = fields.string()?;
        let mut told = Vec::new();
        told.string(session);
        told.extend(covered);
        // The key signs under its own name, also when a certificate comes with it.
        let certificate = Certificate::read(key).ok();
        let own = certificate.as_ref().map_or(key, |c| &c.key);
        let Ok(proof) = serve::signed(own, plain(algorithm), &told, signature) else {
            return Ok(Answer::Bad("a wrong signature".into()));
        };
        let wanted = self.config.values("pubkeyauthoptions", Some(&asker.to));
        if let Some(why) = grant.unproven(proof, wanted.map_or(&[], Vec::as_slice)) {
            return Ok(Answer::Bad(why));
        }
        self.used.push(own.to_vec());
        self.shown = key.to_vec();
        let how = match &certificate {
            Some(all) => format!(
                ": {}-CERT {} ID {} (serial {}) CA {} {}",
                kind(own),
                fingerprint(own),
                shown(all.id),
                all.serial,
                kind(all.authority),
                fingerprint(all.authority)
            ),
            None => format!(": {} {}", kind(own), fingerprint(own)),
        };
        Ok(Answer::Good {
            status,
            grant: Some(grant),
            how,
        })
    }
}

/// What is left to do, and whether the last request was a step on the way.
fn failure(steps: &Steps, partial: bool) -> Vec<u8> {
    let mut reply = message(FAILURE, &[steps.offers().as_bytes()]);
    reply.push(partial.into());
    reply
}
