//! Logins with public keys (RFC 4252): each key that a client offers is held against the files
//! of the account, and the one that is good signs the session.
use crate::{
    access::{self, Judge, Offered, Owner},
    command,
    config::shown,
    file::{group_names, Config, Connection},
    grant::Grant,
    keys::{fingerprint, kind},
    line::Line,
    note, server,
};
use bu_accounts::{Account, Database};
use bu_login::session;
use bu_ssh::{
    certificate::{plain, Certificate},
    serve::{
        self,
        number::{DISCONNECT, SERVICE_ACCEPT, SERVICE_REQUEST},
        Server,
    },
    wire::{Fields, Put},
    Error,
};
use std::{fs, net::SocketAddr, path::Path, time::Instant};

const REQUEST: u8 = 50;
const FAILURE: u8 = 51;
const SUCCESS: u8 = 52;
const BANNER: u8 = 53;
const KEY_FITS: u8 = 60;
/// The only method that can succeed here.
const METHOD: &[u8] = b"publickey";
/// The requests that one connection can make, whatever they ask.
const REQUESTS: usize = 100;

/// The two ends of a connection.
#[derive(Clone, Copy)]
pub struct Ends {
    pub peer: SocketAddr,
    pub local: SocketAddr,
}
impl Ends {
    /// The connection as the Match lines see it, once it has a user.
    fn of(self, user: &str) -> Connection {
        let account = Database::read_for_login(Path::new("/")).ok();
        let account = account.and_then(|all| all.account(user));
        Connection {
            user: Some(user.into()),
            invalid: account.is_none(),
            groups: account.map_or_else(Vec::new, |a| group_names(&a.groups)),
            host: Some(self.peer.ip().to_string().into_bytes()),
            address: Some(self.peer.ip()),
            local: Some(self.local.ip()),
            port: Some(self.local.port()),
        }
    }
}

/// A user who has logged in.
pub struct Login {
    pub account: Account,
    pub to: Connection,
    pub grant: Grant,
}
/// Why no one has.
pub enum Failed {
    Line(Error),
    /// RefuseConnection keeps the user out.
    Refused,
    /// Nobody may log in now.
    Closed,
    /// The client had its tries.
    Many,
}
impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self::Line(error)
    }
}

/// What decides about the keys, and how the client has done until now.
pub struct Gate<'a> {
    pub config: &'a Config,
    pub ends: Ends,
    /// When the time for the login is over.
    end: Option<Instant>,
    /// The last user who was refused.
    pub user: Option<String>,
    failures: u32,
}

fn message(number: u8, parts: &[&[u8]]) -> Vec<u8> {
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
    pub fn new(config: &'a Config, ends: Ends, end: Option<Instant>) -> Self {
        Self {
            config,
            ends,
            end,
            user: None,
            failures: 0,
        }
    }

    /// Whether the client tried anything that did not let it in.
    pub fn tried(&self) -> bool {
        self.failures > 0
    }

    /// Whether the user may log in with the key, and what the key is good for.
    fn decide(
        &self,
        to: &Connection,
        user: &str,
        algorithm: &[u8],
        key: &[u8],
    ) -> Result<(Account, Grant), String> {
        let account = session::validate(Path::new("/"), user)?.account;
        may_log_in(&account)?;
        if let Some(why) = access::refusal(self.config, to) {
            return Err(why);
        }
        if !serve::known(algorithm) {
            return Err(format!("no signatures of the kind {}", shown(algorithm)));
        }
        let offered = Offered::read(algorithm, key)?;
        if let Some(why) = access::unwanted(self.config, to, &offered) {
            return Err(why);
        }
        let owner = Owner {
            name: &account.name,
            uid: account.uid,
            home: &account.home,
        };
        let judge = Judge {
            config: self.config,
            to,
            owner,
            offered,
            ends: [self.ends.local, self.ends.peer],
            until: self.end,
            run: &command::run,
        };
        let mut faults = Vec::new();
        if let Some(grant) = judge.grant(&mut faults) {
            return Ok((account, grant));
        }
        faults.push("no such authorized key".into());
        Err(faults.join("; "))
    }

    /// Take requests until one of them logs the user in.
    pub fn run(&mut self, line: &mut Server<Line>) -> Result<Login, Failed> {
        let wrong = |what| Failed::Line(Error::Wrong(what));
        let first = line.recv()?;
        if first[0] != SERVICE_REQUEST || Fields(&first[1..]).string()? != b"ssh-userauth" {
            leave(line, 7, "service not available");
            return Err(wrong("a request for another service than the login"));
        }
        line.say(&message(SERVICE_ACCEPT, &[b"ssh-userauth"]))?;
        let mut name: Option<Vec<u8>> = None;
        for nth in 0..REQUESTS {
            let request = line.recv()?;
            if request[0] != REQUEST {
                return Err(wrong("something else than a request to log in"));
            }
            let mut fields = Fields(&request[1..]);
            let (user, service, method) = (fields.string()?, fields.string()?, fields.string()?);
            if service != b"ssh-connection" || name.as_ref().is_some_and(|name| name != user) {
                leave(line, 2, "Change of username or service not allowed");
                return Err(wrong("another user than before"));
            }
            name.get_or_insert_with(|| user.to_vec());
            let user = String::from_utf8_lossy(user).into_owned();
            let to = self.ends.of(&user);
            let peer = self.ends.peer;
            if nth == 0 {
                if self.config.says_yes("refuseconnection", Some(&to)) {
                    bu_sys::eprintln!(
                        "sshd: administratively prohibited connection for {user:?} from {peer}"
                    );
                    self.user = Some(user);
                    return Err(Failed::Refused);
                }
                let kinds = self.config.word("pubkeyacceptedalgorithms", Some(&to));
                line.takes(server::signatures(kinds).as_bytes())?;
                self.greet(line, &to)?;
            }
            // The client asks with this what there is.
            if method == b"none" {
                line.say(&failure())?;
                continue;
            }
            let answer = if method == METHOD {
                self.key(line.session(), &user, &to, &request, fields)?
            } else {
                let method = String::from_utf8_lossy(method);
                note!(
                    "sshd: refused method '{}' for '{}'",
                    method.escape_debug(),
                    user.escape_debug()
                );
                None
            };
            match answer {
                Some(Answer::Fits(reply)) => {
                    line.say(&reply)?;
                    continue;
                }
                Some(Answer::In(account, grant)) => {
                    // The file says why nobody may log in now, such as before the system goes
                    // down. One that the server cannot read keeps them out all the same.
                    let closed = Path::new("/etc/nologin");
                    if account.uid != 0 && closed.exists() {
                        bu_sys::eprintln!("sshd: login of {user:?} refused: /etc/nologin exists");
                        let text = fs::read(closed).unwrap_or_default();
                        line.say(&message(BANNER, &[&text, b""]))?;
                        leave(line, 14, "Logins are not allowed now");
                        self.user = Some(user);
                        return Err(Failed::Closed);
                    }
                    line.say(&[SUCCESS])?;
                    line.enter();
                    self.user = None;
                    return Ok(Login { account, to, grant });
                }
                None => {}
            }
            self.failures += 1;
            let many = self.failures >= self.config.number("maxauthtries", Some(&to));
            if many {
                bu_sys::eprintln!(
                    "sshd: too many authentication failures for {user:?} from {peer}"
                );
                leave(line, 2, "Too many authentication failures");
            }
            self.user = Some(user);
            if many {
                return Err(Failed::Many);
            }
            line.say(&failure())?;
        }
        Err(wrong("too many requests to log in"))
    }

    /// The text of Banner, before anything else about the login.
    fn greet(&self, line: &mut Server<Line>, to: &Connection) -> Result<(), Error> {
        let Some(file) = self.config.given("banner", Some(to)) else {
            return Ok(());
        };
        if file == b"none" {
            return Ok(());
        }
        match fs::read(bu_sys::os_str(file)) {
            Ok(text) => line.say(&message(BANNER, &[&text, b""])),
            Err(e) => {
                bu_sys::eprintln!("sshd: {}: {}", shown(file), bu_diag::file_error(&e));
                Ok(())
            }
        }
    }

    /// A key (section 7), which comes with a signature or to find out whether one would help.
    fn key(
        &self,
        session: &[u8],
        user: &str,
        to: &Connection,
        request: &[u8],
        mut fields: Fields,
    ) -> Result<Option<Answer>, Error> {
        let signed = fields.flag()?;
        let (algorithm, key) = (fields.string()?, fields.string()?);
        let peer = self.ends.peer;
        let (account, grant) = match self.decide(to, user, algorithm, key) {
            Ok(found) => found,
            Err(why) => {
                note!("sshd: login of {user:?} from {peer} refused: {why}");
                return Ok(None);
            }
        };
        if !signed {
            let reply = message(KEY_FITS, &[algorithm, key]);
            return Ok(Some(Answer::Fits(reply)));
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
        if !serve::signed(own, plain(algorithm), &told, signature) {
            note!("sshd: login of {user:?} from {peer} refused: a wrong signature");
            return Ok(None);
        }
        let mut how = format!("{} {}", kind(own), fingerprint(own));
        if let Some(own) = &certificate {
            how += &format!(
                ", certificate \"{}\" (serial {}) of the authority {}",
                shown(own.id),
                own.serial,
                fingerprint(own.authority)
            );
        }
        note!("sshd: accepted publickey for {user} from {peer}: {how}");
        Ok(Some(Answer::In(account, grant)))
    }
}
enum Answer {
    Fits(Vec<u8>),
    In(Account, Grant),
}
fn failure() -> Vec<u8> {
    let mut reply = message(FAILURE, &[METHOD]);
    reply.push(0);
    reply
}

/// Root never logs in, and a server that is not root's has only its own account.
fn may_log_in(account: &Account) -> Result<(), String> {
    let own = bu_sys::user_ids().1;
    if account.uid == 0 {
        return Err(format!(
            "{:?} has uid 0, and root does not log in over SSH",
            account.name
        ));
    }
    if own != 0 && own != account.uid {
        return Err("this server is not root's, and lets in only the account that runs it".into());
    }
    Ok(())
}
