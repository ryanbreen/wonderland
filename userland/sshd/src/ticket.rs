//! Kerberos: logins with a ticket (RFC 4462), and with a password that a realm knows. The gates are
//! those of each other login: the account and the configuration decide in `login.rs`, and the
//! modules of pam.d(5) after them. What is new is only who vouches for the user, and which names of
//! a realm may be which user, as ~/.k5login and krb5.conf(5) say.
use crate::{
    file::Config,
    forward::{as_user, letters},
    journal::{fault, note},
    login::{Answer, Asker, Ends, Gate},
    password::NOBODYS,
    steps::Method,
};
use bu_accounts::Account;
use bu_krb5::{cache, conf::Conf, Client, Guest, Host, Principal, Ticket};
use bu_login::session::{Secret, Status};
use bu_ssh::{log::debug, serve::Server, ticket::Shown, Error, Line};
use bu_sys::ScratchFile;
use std::{
    cell::OnceCell,
    fs,
    io::{self, Write},
    net::IpAddr,
    path::Path,
    sync::Arc,
};

/// The configuration of Kerberos, and the keys of this host.
pub struct Realm {
    conf: Conf,
    pub host: Arc<Host>,
}
/// It is read when a client asks for it, as root, before anybody is logged in.
pub struct Kerberos {
    strict: bool,
    realm: OnceCell<Option<Realm>>,
}
impl Kerberos {
    pub fn new(config: &Config) -> Self {
        Self {
            strict: config.says_yes("gssapistrictacceptorcheck", None),
            realm: OnceCell::new(),
        }
    }
    pub fn realm(&self) -> Option<&Realm> {
        let read = || {
            let conf = Conf::load()?;
            let own = bu_sys::system_fields()?.map(|own| own.to_string_lossy().into_owned());
            let named = self.strict.then_some(("host", &own[1][..]));
            let host = Arc::new(Host::new(&conf, named)?);
            Ok(Realm { conf, host })
        };
        let read = || {
            let read: Result<_, bu_krb5::Error> = read();
            read.map_err(|why| note!("sshd: no logins with Kerberos: {why}"))
                .ok()
        };
        self.realm.get_or_init(read).as_ref()
    }
}
impl Ends {
    /// The address of a client that came over TCP, as a ticket has it.
    pub fn address(&self) -> Option<IpAddr> {
        let ip = self.peer.ip().to_canonical();
        (!ip.is_unspecified()).then_some(ip)
    }
}

/// Who logged in with Kerberos, and the tickets that the session gets.
pub struct Held {
    pub who: Principal,
    tickets: Vec<Ticket>,
    /// The keyword that says whether they are gone after the session.
    cleanup: &'static str,
}
impl Gate<'_> {
    /// Let the client show a ticket, or take the one of the key exchange.
    pub(crate) fn ticket(
        &mut self,
        line: &mut Server<Line>,
        asker: &Asker,
        request: &[u8],
        method: Method,
    ) -> Result<Answer, Error> {
        let Some(realm) = self.kerberos.realm() else {
            return Ok(Answer::Past("this server has no key for tickets".into()));
        };
        let shown = match method {
            Method::Exchanged => line.exchanged(request)?,
            _ => line.ticket(request, &realm.host, self.ends.address())?,
        };
        let guest = match shown {
            Shown::Guest(guest) => guest,
            Shown::Other => return Ok(Answer::Past("the client has no ticket of Kerberos".into())),
            Shown::Bad(why) => return Ok(Answer::Bad(why)),
            Shown::Left(request) => return Ok(Answer::Left(request)),
        };
        let who = guest.client;
        let decide = || {
            let status = self.candidate(asker)?;
            let account = &status.entry.account;
            self.root(asker, account, method, false)?;
            self.unlocked(&status)?;
            match realm
                .conf
                .lets(&who, &account.name, account.uid, Path::new(&account.home))
            {
                true => Ok(status),
                false => Err(format!("{who} may not log in as this user")),
            }
        };
        Ok(match decide() {
            Ok(status) => {
                let how = format!(": {who}");
                let mut tickets: Vec<_> = guest.gift.into_iter().collect();
                // The step before this one can have brought it.
                if let Some(old) = self
                    .tickets
                    .take()
                    .filter(|old| tickets.is_empty() && old.who == who)
                {
                    tickets = old.tickets;
                }
                self.tickets = Some(Held {
                    who,
                    tickets,
                    cleanup: "gssapicleanupcredentials",
                });
                Answer::Good {
                    status,
                    grant: None,
                    how,
                }
            }
            Err(why) => {
                note!(
                    "Failed {} for {} from {}: {who}",
                    method.name(),
                    asker.shown(),
                    self.from()
                );
                Answer::Bad(why)
            }
        })
    }

    /// A ticket is as good as the password in the realm, so a lock on the one here keeps both out.
    /// With PAM the rules for accounts judge that.
    fn unlocked(&self, status: &Status) -> Result<(), String> {
        match self.pam.is_none() && status.entry.locked() {
            true => Err("the password of the account is locked".into()),
            false => Ok(()),
        }
    }

    /// Have the realm say whether this is the password of the user there. None sends the caller to
    /// the password of this machine. `status` is the account of a user who may log in with a password.
    ///
    /// The realm is asked about anybody, and in the same way, so that how long it takes says nothing
    /// about this machine. Whoever would not get in with the right password is asked about with one
    /// that is nobody's, because a right one takes the realm another question.
    pub(crate) fn sign_in(
        &self,
        asker: &Asker,
        status: Option<&Status>,
        secret: &Secret,
    ) -> Option<Held> {
        if secret.0.is_empty() {
            return None;
        }
        let realm = self.kerberos.realm()?;
        let who = Principal::new(1, realm.conf.home()?.as_bytes(), &[asker.user.as_bytes()]);
        let lets = |status: &Status| {
            let account = &status.entry.account;
            let home = Path::new(&account.home);
            self.unlocked(status).is_ok() && realm.conf.lets(&who, &account.name, account.uid, home)
        };
        let may = status.is_some_and(lets);
        let secret = if may { &secret.0[..] } else { NOBODYS };
        let client = Client::sign_in(&realm.conf, &asker.user, secret, &realm.host);
        let client = client
            .map_err(|why| debug(&format!("Kerberos password: {why}")))
            .ok()?;
        let cache = client.cache().filter(|cache| may && cache.owner == who)?;
        Some(Held {
            who: cache.owner.clone(),
            // The other one was only for the proof.
            tickets: cache.tickets.first().cloned().into_iter().collect(),
            cleanup: "kerberosticketcleanup",
        })
    }
}

/// The file with the tickets of a session.
pub struct Cache {
    path: String,
    who: Principal,
    account: Account,
    /// Whether it follows what the client renews.
    follows: bool,
    /// What removes the file at the end of this process, unless it is to stay.
    guard: Option<ScratchFile>,
}
impl Held {
    /// Write the tickets where the programs of the user find them.
    pub fn keep(self, config: &Config, account: &Account) -> Option<Cache> {
        if self.tickets.is_empty() {
            return None;
        }
        let make = || {
            let path = format!("/tmp/krb5cc_{}_{}", account.uid, letters::<10>()?);
            let create = match config.says_yes(self.cleanup, None) {
                true => ScratchFile::to_the_end,
                false => ScratchFile::create,
            };
            let guard = as_user(account, || {
                write(create(path.clone().into())?, &self.who, &self.tickets)
            })?;
            let guard = match config.says_yes(self.cleanup, None) {
                true => Some(guard),
                false => guard.keep().map(|()| None)?,
            };
            Ok(Cache {
                path,
                who: self.who.clone(),
                account: account.clone(),
                follows: config.says_yes("gssapistorecredentialsonrekey", None),
                guard,
            })
        };
        let made: io::Result<_> = make();
        let said = |why| {
            fault!(
                "sshd: no file for the tickets of '{}': {}",
                account.name,
                bu_diag::file_error(&why)
            )
        };
        made.map_err(said).ok()
    }
}
/// Write a new file. Half of one goes again.
fn write(
    (guard, mut file): (ScratchFile, fs::File),
    who: &Principal,
    tickets: &[Ticket],
) -> io::Result<ScratchFile> {
    let mut bytes = cache::write(who, tickets);
    let done = file.write_all(&bytes);
    bu_sys::wipe(&mut bytes);
    done.map(|()| guard)
}
impl Cache {
    /// The name as KRB5CCNAME has it.
    pub fn name(&self) -> String {
        format!("FILE:{}", self.path)
    }
    /// The client came with a new ticket. A program reads the old file or the new one.
    pub fn renew(&self, guest: Guest) {
        let Some(ticket) = guest
            .gift
            .filter(|_| self.follows && guest.client == self.who)
        else {
            return;
        };
        let replace = || {
            let beside = format!("{}_{}", self.path, letters::<6>()?);
            let beside = write(ScratchFile::create(beside.into())?, &self.who, &[ticket])?;
            if let Some(guard) = &self.guard {
                return guard.replace_with(beside);
            }
            fs::rename(beside.path(), &self.path)?;
            // Nothing is at that name now.
            beside.keep()
        };
        match as_user(&self.account, replace) {
            Ok(()) => debug("Rekeyed credentials stored successfully"),
            Err(why) => fault!("sshd: {}: {}", self.path, bu_diag::file_error(&why)),
        }
    }
}
