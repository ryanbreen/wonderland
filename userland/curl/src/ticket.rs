//! Logins with a Kerberos ticket that the user already has: one sign-in at a server or at
//! a proxy. All the transfers of a run share the tickets.
use super::{
    connect::HALT,
    message,
    options::Options,
    trace,
    transfer::{held, TIME},
    Result,
};
use bu_krb5::{gss::Context, Ask, Client, Error, Give, Name};
use std::{sync::Mutex, time::Instant};

/// The tickets, once a transfer needed them.
static TICKETS: Mutex<Option<Client>> = Mutex::new(None);

/// Whom a sign-in is for, and how far it is.
pub(crate) struct Entry {
    /// The first part of the server's name in its realm.
    service: Vec<u8>,
    /// Whether DNS may say what the server is called.
    dns: bool,
    give: Give,
    /// Whether the server has to answer the token with a proof.
    pub(crate) mutual: bool,
    pub(crate) until: Option<Instant>,
    context: Option<Context>,
    /// Why there was no token.
    trouble: Option<String>,
}
impl Entry {
    /// `name` is the option with the name of the service, and `unchecked` the one with which the
    /// certificate of the other side is not checked.
    pub(crate) fn new(opts: &Options, name: &str, usual: &str, unchecked: &str) -> Self {
        let give = match opts.get("delegation") {
            Some(b"always") => Give::Always,
            Some(b"policy") => Give::Policy,
            _ => Give::Never,
        };
        // Nothing but the ticket says who the server is when its certificate is not checked, and one who
        // gets the user's own ticket can do all that the user can. There no answer from DNS says for
        // which host the ticket is.
        Self {
            service: opts.get(name).unwrap_or(usual.as_bytes()).to_vec(),
            dns: !opts.has(unchecked) && give == Give::Never,
            give,
            mutual: true,
            until: None,
            context: None,
            trouble: None,
        }
    }
    /// The first token for a host, or None if the user has no ticket for it. A cache that
    /// is not supported ends the transfer, as the user would look for the reason elsewhere.
    pub(crate) fn token(&mut self, host: &[u8], binding: &[u8]) -> Result<Option<Vec<u8>>> {
        let (service, give, until) = (self.service.clone(), self.give, self.until);
        let (dns, mutual) = (self.dns, self.mutual);
        let (host, binding) = (Name::given(host), binding.to_vec());
        // The system looks up names for as long as it likes.
        let begun = HALT.within(until, move || {
            // The search has its own copy. It can go on after its time is up, and the other
            // transfers need not wait for it.
            let known = held(&TICKETS).clone();
            let mut client = known.map_or_else(Client::new, Ok)?;
            let names = match dns {
                true => client.canonical(&host, until),
                false => vec![client.whole(&host)],
            };
            let bad = |_| Error::Failed("the name of the service is not valid UTF-8".into());
            let ask = Ask {
                service: std::str::from_utf8(&service).map_err(bad)?,
                names: &names,
                give,
                binding: &binding,
                mutual,
                until,
            };
            let begun = client.begin(&ask);
            match &mut *held(&TICKETS) {
                Some(kept) => kept.learn(client),
                none => *none = Some(client),
            }
            begun
        });
        (self.context, self.trouble) = (None, None);
        match begun.ok_or(TIME)? {
            Ok((context, token)) => {
                self.context = Some(context);
                Ok(Some(token))
            }
            Err(Error::Refused(text)) => Err(message(94, text)),
            Err(_) if self.until.is_some_and(|until| until <= Instant::now()) => Err(TIME),
            Err(error) => {
                self.trouble = Some(error.to_string());
                self.tell();
                Ok(None)
            }
        }
    }
    /// The text that the server put in a token. What is wrong with one is told.
    pub(crate) fn unwrap(&mut self, token: &[u8]) -> Option<Vec<u8>> {
        match self.context.as_mut()?.unwrap(token) {
            Ok((text, _)) => Some(text),
            Err(error) => {
                trace::info(&format!("gss_unwrap() failed: {error}. "));
                None
            }
        }
    }
    /// Put a text in a token that everyone can read, and no one can change.
    pub(crate) fn wrap(&mut self, text: &[u8]) -> Option<Vec<u8>> {
        self.context.as_mut()?.wrap(text, false).ok()
    }
    /// Say why there is no token, or what is wrong with that of the server.
    pub(crate) fn tell(&self) {
        if let Some(text) = &self.trouble {
            trace::info(&format!("gss_init_sec_context() failed: {text}. "));
        }
    }
    /// Take the answer of the server, if there is one. The reason of an error stays for
    /// `tell`.
    pub(crate) fn check(&mut self, answer: &[u8]) -> bool {
        let Some(context) = self.context.as_mut().filter(|_| !answer.is_empty()) else {
            return true;
        };
        let answer = bu_http::auth::unbase64(answer);
        let done = bu_krb5::spnego::finish(context, &answer.unwrap_or_default());
        self.trouble = done.err().map(|error| error.to_string());
        self.trouble.is_none()
    }
}

#[test]
fn a_server_and_a_proxy_each_go_by_their_own_setting() {
    for (more, server, proxy) in [
        (&[][..], true, true),
        (&["--insecure"], false, true),
        (&["--proxy-insecure"], true, false),
        (&["--insecure", "--proxy-insecure"], false, false),
        (&["--delegation", "none"], true, true),
        (&["--delegation", "policy"], false, false),
    ] {
        let opts = super::options::sample(more);
        let dns = |name, unchecked| Entry::new(&opts, name, "HTTP", unchecked).dns;
        assert_eq!(dns("service-name", "insecure"), server, "{more:?}");
        assert_eq!(dns("proxy-service-name", "proxy-insecure"), proxy, "{more:?}");
    }
}
