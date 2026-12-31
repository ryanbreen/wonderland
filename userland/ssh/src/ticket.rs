//! Kerberos: the tickets of the user, for the login and for the exchange of keys.
use crate::{options::Plan, reach::Peer};
use bu_krb5::{Ask, Client, Error, Give, Named};
use bu_ssh::{
    config::shown,
    log,
    ticket::{Begun, Context},
};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

/// Which host the tickets are for, and whose they are.
#[derive(Clone)]
pub struct Tickets {
    /// The name as the settings have it.
    host: Vec<u8>,
    /// Whether the user lets DNS say what the host at the address is called.
    trusts: bool,
    address: Option<IpAddr>,
    who: Option<Vec<u8>>,
    gives: bool,
}
impl Tickets {
    pub fn of(plan: &Plan, peer: &Peer) -> Self {
        let settings = &plan.settings;
        let own = settings.some("gssapiserveridentity");
        Self {
            host: own.unwrap_or(settings.word("hostname")).to_vec(),
            trusts: own.is_none() && settings.yes("gssapitrustdns"),
            address: peer.address.map(|address| address.ip().to_canonical()),
            who: settings.some("gssapiclientidentity").map(<[u8]>::to_vec),
            gives: settings.yes("gssapidelegatecredentials"),
        }
    }
    fn client(&self) -> Result<Client, Error> {
        Client::of_user(self.who.as_deref())
    }
    /// Begin a login with a ticket for the host, or say why there is none. The server has shown its
    /// key before.
    pub fn begin(&self) -> Begun {
        let begun = self.token();
        begun.map_err(|why| log::info(&shown(why.to_string().as_bytes()))).ok()
    }
    /// The same for an exchange of keys. There the ticket stands for the key of the server, which is
    /// looked up nowhere then. So it has to be for the name that was asked for, and not for another one
    /// that the realm has for it.
    pub fn exchange(&self) -> Begun {
        let begun = self.begin().filter(|(context, _)| context.is_exact());
        if begun.is_none() {
            log::debug("No ticket stands for the host key");
        }
        begun
    }
    fn token(&self) -> Result<(Context, Vec<u8>), Error> {
        const PATIENCE: Duration = Duration::from_secs(5);
        let address = self.address.filter(|_| self.trusts);
        let name = address.and_then(|address| bu_dns::name_of(address, PATIENCE));
        let host = String::from_utf8(name.unwrap_or_else(|| self.host.clone()));
        let host = host.map_err(|_| Error::Failed("the name of the host is not valid UTF-8".into()))?;
        if self.gives {
            log::debug("Delegating credentials");
        }
        let ask = Ask {
            service: "host",
            host: &host,
            // A name from DNS would let whoever answers there choose the server that gets in.
            named: Named::Here,
            give: if self.gives { Give::Always } else { Give::Never },
            binding: b"",
            mutual: true,
            until: None,
        };
        self.client()?.begin(&ask)
    }
}

/// Looks now and then whether the user has renewed the tickets.
pub struct Watch {
    tickets: Tickets,
    /// When the ones that the server knows end.
    end: i64,
    looked: Instant,
}
impl Watch {
    pub fn new(tickets: Tickets) -> Self {
        let end = tickets.client().map_or(0, |client| client.end());
        Self {
            tickets,
            end,
            looked: Instant::now(),
        }
    }
    pub fn renewed(&mut self, now: Instant) -> bool {
        const PAUSE: Duration = Duration::from_secs(3);
        if now.duration_since(self.looked) < PAUSE {
            return false;
        }
        self.looked = now;
        let end = self.tickets.client().map_or(0, |client| client.end());
        let is_new = end > self.end;
        if is_new {
            self.end = end;
            log::debug("credentials updated - forcing rekey");
        }
        is_new
    }
}
