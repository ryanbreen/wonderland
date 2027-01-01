//! Kerberos: the tickets of the user, for the login and for the exchange of keys.
use crate::{options::Plan, reach::Peer};
use bu_krb5::{Ask, Client, Error, Give, Name};
use bu_ssh::{
    config::shown,
    log,
    ticket::{Begun, Context},
};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

/// What a ticket is to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    /// Stand for the key of the server, which is looked up nowhere then.
    Exchange,
    /// Log the user in. The server is proven, by its key or by a ticket before, or it is not.
    Login { proven: bool },
}
/// The host of a connection, as its realm may call it.
#[derive(Clone)]
struct Host {
    /// The one of the settings.
    name: Name,
    /// GSSAPIServerIdentity.
    own: Option<Name>,
    /// HostKeyAlias.
    alias: Option<Vec<u8>>,
    /// Whether the user lets DNS say what the host at the address is called.
    trusts: bool,
    address: Option<IpAddr>,
    /// Whether the user wants to hand on the tickets.
    gives: bool,
}
impl Host {
    /// The names to ask for, in the order to try them, and whether the tickets are handed on. This is
    /// the one place that decides it. Whoever answers for DNS can choose a name from the network, so
    /// such a one never says who the server is: it is only for a login at a server that is proven.
    /// `whole` gives a short name its domain, `called` knows what an address is called, which krb5.conf
    /// lets it say with `rdns`, and `leads` knows what a name that is an alias leads to.
    fn names(
        &self,
        what: Use,
        rdns: bool,
        whole: impl Fn(&Name) -> Name,
        called: impl Fn(IpAddr) -> Option<Vec<u8>>,
        leads: impl Fn(&Name) -> Option<Vec<u8>>,
    ) -> (Vec<Name>, bool) {
        let name = whole(self.own.as_ref().unwrap_or(&self.name));
        if what != (Use::Login { proven: true }) {
            let names = Some(name).filter(Name::is_given).into_iter().collect();
            return (names, self.gives && what == Use::Exchange);
        }
        let found = |name: Vec<u8>| whole(&Name::found(name));
        let called = |ip: IpAddr| called(ip).map(found);
        let names = if self.own.is_some() {
            vec![name]
        } else if let Some(name) = self.address.filter(|_| self.trusts).and_then(called) {
            vec![name]
        } else if let Some(ip) = name.address() {
            // The alias is what the files of keys call the host, which can be no more than a label. So it
            // is not one that was given for this.
            let alias = self
                .alias
                .clone()
                .map(found)
                .filter(|alias| alias.address().is_none());
            let own = Some(ip.to_canonical()).filter(|_| rdns).and_then(called);
            alias.into_iter().chain(own).chain([name]).collect()
        } else {
            let end = leads(&name)
                .map(found)
                .filter(|end| end.text() != name.text());
            [name].into_iter().chain(end).collect()
        };
        (names, self.gives)
    }
}
/// Which host the tickets are for, and whose they are.
#[derive(Clone)]
pub struct Tickets {
    host: Host,
    who: Option<Vec<u8>>,
}
impl Tickets {
    pub fn of(plan: &Plan, peer: &Peer) -> Self {
        let settings = &plan.settings;
        let host = Host {
            name: settings.server(&plan.facts),
            own: settings
                .some("gssapiserveridentity")
                .map(|own| Name::given(own).normal()),
            alias: settings.some("hostkeyalias").map(<[u8]>::to_vec),
            trusts: settings.yes("gssapitrustdns"),
            address: peer.address.map(|address| address.ip().to_canonical()),
            gives: settings.yes("gssapidelegatecredentials"),
        };
        let who = settings.some("gssapiclientidentity").map(<[u8]>::to_vec);
        Self { host, who }
    }
    fn client(&self) -> Result<Client, Error> {
        Client::of_user(self.who.as_deref())
    }
    /// Begin a login with a ticket for the host, or say why there is none.
    pub fn login(&self, proven: bool) -> Begun {
        self.begin(Use::Login { proven })
    }
    /// The same for an exchange of keys. There the ticket stands for the key of the server. So it has to
    /// be for the name that was given, and not for another one that the realm has for it.
    pub fn exchange(&self) -> Begun {
        let begun = self
            .begin(Use::Exchange)
            .filter(|(context, _)| context.is_exact());
        if begun.is_none() {
            log::debug("No ticket stands for the host key");
        }
        begun
    }
    fn begin(&self, what: Use) -> Begun {
        let begun = self.token(what);
        begun
            .map_err(|why| log::info(&shown(why.to_string().as_bytes())))
            .ok()
            .flatten()
    }
    fn token(&self, what: Use) -> Result<Option<(Context, Vec<u8>)>, Error> {
        const PATIENCE: Duration = Duration::from_secs(5);
        let mut client = self.client()?;
        let whole = |name: &Name| client.whole(name);
        let called = |ip| bu_dns::name_of(ip, PATIENCE);
        let leads = |name: &Name| client.alias(name, Instant::now() + PATIENCE);
        let rdns = client.names_addresses();
        let (names, gives) = self.host.names(what, rdns, whole, called, leads);
        if names.is_empty() {
            let why = "The whole name of the host is from the network, so no ticket is asked for";
            match what {
                Use::Exchange => log::debug(why),
                Use::Login { .. } => log::info(why),
            }
            return Ok(None);
        }
        if gives {
            log::debug("Delegating credentials");
        }
        let ask = Ask {
            service: "host",
            names: &names,
            give: if gives { Give::Always } else { Give::Never },
            binding: b"",
            mutual: true,
            until: None,
        };
        client.begin(&ask).map(Some)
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

/// Each way to name a host, and what an exchange, a login at a server that is proven, and one at another
/// server ask for. A name server that is asked says `Dns.example.` for each address, and that the names
/// with `alias` lead to `End.example.`, or to a short name. The search domain is `net.example`.
#[test]
fn a_name_from_the_network_never_says_who_the_server_is() {
    let whole = |name: &Name| {
        let text = name
            .text()
            .strip_suffix(b".")
            .unwrap_or(name.text())
            .to_ascii_lowercase();
        match name.is_given() {
            _ if !text.contains(&b'.') => Name::found([&text, &b".net.example"[..]].concat()),
            true => Name::given(text),
            false => Name::found(text),
        }
    };
    let leads = |name: &Name| {
        let end = match name.text() {
            b"alias.example" | b"alias.net.example" => "End.example.",
            b"alias.short.example" => "End",
            // A name that is no alias leads to itself.
            own => return Some(own.to_ascii_uppercase()),
        };
        Some(end.into())
    };
    let ip = "192.0.2.1";
    let base = Host {
        name: Name::given("web.example"),
        own: None,
        alias: None,
        trusts: false,
        address: Some(ip.parse().unwrap()),
        gives: true,
    };
    let of = |name: Name| Host {
        name,
        ..base.clone()
    };
    let given = |name: &str| of(Name::given(name));
    let alias = |name: &str, alias: &str| Host {
        alias: Some(alias.into()),
        ..given(name)
    };
    let own = |name: &str| Host {
        own: Some(Name::given(name)),
        trusts: true,
        ..alias(ip, "a.example")
    };
    let trusts = |host: Host| Host {
        trusts: true,
        ..host
    };
    // The names of an exchange and of a login at a server that is not proven, and then those of a login at
    // one that is.
    for (what, host, unproven, proven) in [
        (
            "a typed name, HostName, or CanonicalDomains",
            given("web.example"),
            "web.example",
            "web.example",
        ),
        (
            "an alias",
            given("alias.example"),
            "alias.example",
            "alias.example end.example",
        ),
        (
            "an alias of a short name",
            given("alias.short.example"),
            "alias.short.example",
            "alias.short.example end.net.example",
        ),
        (
            "a short name that is an alias",
            given("alias"),
            "",
            "alias.net.example end.example",
        ),
        (
            "an alias with HostKeyAlias",
            alias("alias.example", "a.example"),
            "alias.example",
            "alias.example end.example",
        ),
        (
            "an alias and GSSAPITrustDns",
            trusts(given("alias.example")),
            "alias.example",
            "dns.example",
        ),
        (
            "an alias as GSSAPIServerIdentity",
            own("alias.example"),
            "alias.example",
            "alias.example",
        ),
        (
            "a permitted CNAME",
            of(Name::found("cname.example")),
            "",
            "cname.example",
        ),
        (
            "a short name with a search domain",
            given("web"),
            "",
            "web.net.example",
        ),
        ("an address", given(ip), ip, "dns.example 192.0.2.1"),
        (
            "an address with HostKeyAlias",
            alias(ip, "a.example"),
            ip,
            "a.example dns.example 192.0.2.1",
        ),
        (
            "a short HostKeyAlias",
            alias(ip, "a"),
            ip,
            "a.net.example dns.example 192.0.2.1",
        ),
        (
            "an address as HostKeyAlias",
            alias(ip, "192.0.2.9"),
            ip,
            "dns.example 192.0.2.1",
        ),
        (
            "a name with HostKeyAlias",
            alias("web.example", "a.example"),
            "web.example",
            "web.example",
        ),
        (
            "GSSAPITrustDns",
            trusts(given("web.example")),
            "web.example",
            "dns.example",
        ),
        (
            "GSSAPITrustDns and a CNAME",
            trusts(of(Name::found("cname.example"))),
            "",
            "dns.example",
        ),
        (
            "GSSAPITrustDns and a short name",
            trusts(given("web")),
            "",
            "dns.example",
        ),
        (
            "GSSAPITrustDns and HostKeyAlias",
            trusts(alias(ip, "a.example")),
            ip,
            "dns.example",
        ),
        (
            "GSSAPIServerIdentity",
            own("own.example"),
            "own.example",
            "own.example",
        ),
        (
            "a short GSSAPIServerIdentity",
            own("own"),
            "",
            "own.net.example",
        ),
    ] {
        let names = |host: &Host, what| {
            let called = |_| Some(b"Dns.example.".to_vec());
            let (names, gives) = host.names(what, true, whole, called, leads);
            // Nothing from the network is asked for before the server is proven.
            let proven = what == Use::Login { proven: true };
            assert!(proven || names.iter().all(Name::is_given), "{names:?}");
            // What DNS says stays a found name.
            let dns =
                |name: &&Name| name.text().starts_with(b"dns") || name.text().starts_with(b"end");
            assert!(!names.iter().filter(dns).any(Name::is_given), "{names:?}");
            let names: Vec<_> = names.iter().map(|name| shown(name.text())).collect();
            (names.join(" "), gives)
        };
        let (login, other) = (Use::Login { proven: true }, Use::Login { proven: false });
        assert_eq!(
            names(&host, Use::Exchange),
            (unproven.into(), true),
            "{what}"
        );
        assert_eq!(names(&host, login), (proven.into(), true), "{what}");
        // The tickets stay here.
        assert_eq!(names(&host, other), (unproven.into(), false), "{what}");
        let keeps = Host {
            gives: false,
            ..host
        };
        assert!(![Use::Exchange, login, other]
            .map(|what| names(&keeps, what).1)
            .contains(&true));
    }
    // An address without a name, one whose name krb5.conf does not want, an alias that it does not want to
    // be followed, one with GSSAPITrustDns whose address has no name, an address with a short name, and a
    // way to the host that shows no address.
    let login = Use::Login { proven: true };
    let nameless = |host: Host| host.names(login, true, whole, |_| None, leads).0;
    assert_eq!(
        nameless(trusts(given("web.example"))),
        [Name::given("web.example")]
    );
    assert_eq!(nameless(given(ip)), [Name::given(ip)]);
    let both = [Name::given("alias.example"), Name::found("end.example")];
    assert_eq!(nameless(trusts(given("alias.example"))), both);
    let still = given("alias.example")
        .names(login, true, whole, |_| None, |_| None)
        .0;
    assert_eq!(still, both[..1]);
    let short = |host: Host| {
        host.names(login, true, whole, |_| Some(b"Box".to_vec()), leads)
            .0
    };
    assert_eq!(
        short(trusts(given("web.example"))),
        [Name::found("box.net.example")]
    );
    assert_eq!(
        short(given(ip)),
        [Name::found("box.net.example"), Name::given(ip)]
    );
    let named = |host: Host| {
        host.names(
            login,
            false,
            whole,
            |_| Some(b"dns.example".to_vec()),
            leads,
        )
        .0
    };
    assert_eq!(named(given(ip)), [Name::given(ip)]);
    assert_eq!(named(trusts(given(ip))), [Name::found("dns.example")]);
    let far = Host {
        address: None,
        ..trusts(given("web.example"))
    };
    assert_eq!(named(far), [Name::given("web.example")]);
}
