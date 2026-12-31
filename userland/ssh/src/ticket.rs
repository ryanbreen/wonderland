//! Kerberos: the tickets of the user, for the login and for the exchange of keys.
use crate::{options::Plan, reach::Peer};
use bu_krb5::{Ask, Client, Give};
use bu_ssh::{config::shown, log, ticket::Begun};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

/// Which host the tickets are for, and whose they are.
#[derive(Clone)]
pub struct Tickets {
    host: String,
    /// Whether DNS says what the host is called, and its address.
    trusts: bool,
    address: Option<IpAddr>,
    who: Option<String>,
    gives: bool,
}
impl Tickets {
    pub fn of(plan: &Plan, peer: &Peer) -> Self {
        let settings = &plan.settings;
        let own = settings.some("gssapiserveridentity");
        Self {
            host: shown(own.unwrap_or(settings.word("hostname"))),
            trusts: own.is_none() && settings.yes("gssapitrustdns"),
            address: peer.address.map(|address| address.ip().to_canonical()),
            who: settings.some("gssapiclientidentity").map(shown),
            gives: settings.yes("gssapidelegatecredentials"),
        }
    }
    fn client(&self) -> Result<Client, bu_krb5::Error> {
        Client::of_user(self.who.as_deref())
    }
    /// Begin with a ticket for the host, or say why there is none.
    pub fn begin(&self) -> Begun {
        const PATIENCE: Duration = Duration::from_secs(5);
        let mut host = self.host.clone();
        if let Some(address) = self.address.filter(|_| self.trusts) {
            let name = bu_dns::name_of(address, PATIENCE);
            host = name.map_or(host, |name| shown(&name));
        }
        if self.gives {
            log::debug("Delegating credentials");
        }
        let ask = Ask {
            service: "host",
            host: &host,
            give: if self.gives { Give::Always } else { Give::Never },
            binding: b"",
            mutual: true,
            until: None,
        };
        let begun = self.client().and_then(|mut client| client.begin(&ask));
        begun.map_err(|why| log::info(&shown(why.to_string().as_bytes()))).ok()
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
