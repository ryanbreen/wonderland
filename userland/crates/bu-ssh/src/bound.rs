//! The hosts that a key in an agent can be used for. A key comes with routes, each from one host
//! to the next one (`Route`). A client tells the agent which server it is connected to, and the
//! server's own signature proves that (`Path`). A key is then of use only where each step of the
//! way is on one of its routes. The forms come from what OpenSSH's programs send.
use super::{
    certificate::Certificate,
    host::is_signed,
    known::{Line, Mark},
    login::REQUEST,
    patterns::matches,
    wire::{Fields, Put},
    Error, Result,
};
use std::time::{SystemTime, UNIX_EPOCH};

/// The name of the limit at the end of a request that adds a key.
pub const LIMIT: &[u8] = b"restrict-destination-v00@openssh.com";
/// The name of the message that says which server a connection leads to.
pub const BIND: &[u8] = b"session-bind@openssh.com";
/// The login with a key whose signature has the key of the server in it, too.
pub const METHOD: &str = "publickey-hostbound-v00@openssh.com";
/// A server says with this name that it takes such a login.
pub const OFFER: &[u8] = b"publickey-hostbound@openssh.com";
/// The most steps of one way.
const MOST: usize = 16;
const WRONG: Error = Error::Wrong("limits of hosts that cannot be read");

/// A host, by the keys that it has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Hop {
    /// A pattern of the user's name. Any will do when it is empty.
    user: Vec<u8>,
    name: Vec<u8>,
    /// Each with whether it signs the certificates of the host.
    keys: Vec<(Vec<u8>, bool)>,
}
impl Hop {
    fn read(bytes: &[u8]) -> Result<Self> {
        let mut fields = Fields(bytes);
        let user = fields.string()?.to_vec();
        let name = fields.string()?.to_vec();
        // Reserved. What it can come to mean is not known here.
        if !fields.string()?.is_empty() {
            return Err(WRONG);
        }
        let mut keys = Vec::new();
        while !fields.0.is_empty() {
            keys.push((fields.string()?.to_vec(), fields.flag()?));
        }
        Ok(Self { user, name, keys })
    }
    fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.string(&self.user);
        out.string(&self.name);
        out.string(b"");
        for (key, signs) in &self.keys {
            out.string(key);
            out.push(u8::from(*signs));
        }
        out
    }
    /// Whether the host with this key is the one that is meant.
    fn is(&self, host: &[u8]) -> bool {
        let certificate = Certificate::read(host).ok();
        self.keys.iter().any(|(key, signs)| match &certificate {
            Some(own) if *signs => own.authority == key && fits(own, &self.name),
            None if !*signs => key == host,
            _ => false,
        })
    }
}
/// Whether a certificate is good for the host with this name.
fn fits(own: &Certificate, name: &[u8]) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    own.host
        && (own.after..own.before).contains(&now)
        && own.limits.is_empty()
        && own.names(&bare(name).to_ascii_lowercase())
        && own.algorithm().is_some_and(|name| name != b"ssh-rsa")
}

/// The name of `[NAME]:PORT`.
fn bare(name: &[u8]) -> &[u8] {
    let inside = name.strip_prefix(b"[").and_then(|name| {
        let end = name.iter().rposition(|b| *b == b']')?;
        Some(&name[..end])
    });
    inside.unwrap_or(name)
}

/// One step that a key can be used for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Without one, the step begins at the host of the agent.
    from: Option<Hop>,
    to: Hop,
}
impl Route {
    /// The route of `[HOST>][USER@]HOST`, with the keys that the known hosts have for it.
    pub fn named(text: &str, known: &[Line]) -> std::result::Result<Self, String> {
        let hop = |text: &str| -> std::result::Result<Hop, String> {
            let (user, name) = match text.rsplit_once('@') {
                Some((user, name)) => (user, name),
                None => ("", text),
            };
            if name.is_empty() {
                let why = "does not specify user or host";
                return Err(format!(
                    "Invalid key destination constraint \"{text}\": {why}"
                ));
            }
            // A key that is revoked for the host is none of its keys, wherever it stands.
            let lines = known.iter().filter(|line| line.names(name));
            let (revoked, good): (Vec<_>, Vec<_>) =
                lines.partition(|line| line.mark == Mark::Revoked);
            let mut keys: Vec<(Vec<u8>, bool)> = Vec::new();
            for line in good {
                let own = (line.key.clone(), line.mark == Mark::Authority);
                if !keys.contains(&own) && !revoked.iter().any(|other| other.key == own.0) {
                    keys.push(own);
                }
            }
            if keys.is_empty() {
                return Err(format!("No host keys found for destination \"{name}\""));
            }
            Ok(Hop {
                user: user.into(),
                name: name.into(),
                keys,
            })
        };
        let Some((from, to)) = text.split_once('>') else {
            let to = hop(text)?;
            return Ok(Self { from: None, to });
        };
        if from.contains('@') {
            return Err(format!(
                "Invalid key constraint {from}: cannot specify user on 'from' host"
            ));
        }
        Ok(Self {
            from: Some(hop(from)?),
            to: hop(to)?,
        })
    }
    /// The routes in the data of the limit. There is at least one, because a key without one could
    /// be of use everywhere or nowhere.
    pub fn read(bytes: &[u8]) -> Result<Vec<Self>> {
        let mut all = Fields(bytes);
        let mut found = Vec::new();
        while !all.0.is_empty() {
            let mut fields = Fields(all.string()?);
            let (from, to) = (Hop::read(fields.string()?)?, Hop::read(fields.string()?)?);
            // Reserved.
            if !fields.string()?.is_empty() || !fields.0.is_empty() {
                return Err(WRONG);
            }
            let here = from.name.is_empty();
            if here != from.keys.is_empty() || !from.user.is_empty() {
                return Err(WRONG);
            }
            if to.name.is_empty() || to.keys.is_empty() {
                return Err(WRONG);
            }
            found.push(Self {
                from: Some(from).filter(|_| !here),
                to,
            });
        }
        match found.is_empty() {
            true => Err(WRONG),
            false => Ok(found),
        }
    }
    pub fn write(all: &[Self]) -> Vec<u8> {
        let mut out = Vec::new();
        for route in all {
            let mut own = Vec::new();
            own.string(&route.from.clone().unwrap_or_default().write());
            own.string(&route.to.write());
            own.string(b"");
            out.string(&own);
        }
        out
    }
    /// Whether this begins at a host, or at the one of the agent.
    fn begins(&self, from: Option<&[u8]>) -> bool {
        match (&self.from, from) {
            (None, None) => true,
            (Some(own), Some(host)) => own.is(host),
            _ => false,
        }
    }
    /// Whether this leads from one host to another one, and to this user there, if that is known.
    fn leads(&self, from: Option<&[u8]>, to: &[u8], user: Option<&[u8]>) -> bool {
        let user = user.is_none_or(|user| self.to.user.is_empty() || matches(&self.to.user, user));
        user && self.begins(from) && self.to.is(to)
    }
}

/// A server that a connection leads to.
struct Step {
    host: Vec<u8>,
    session: Vec<u8>,
    /// The server gets the connection to use it for others.
    forwards: bool,
}
/// The way from the agent to whoever asks it, as the clients on that way told it.
#[derive(Default)]
pub struct Path {
    steps: Vec<Step>,
    /// Something was told that is wrong, so nobody knows where this leads.
    lost: bool,
}
impl Path {
    /// Take what a client says about a connection: the key of the server, the session, the
    /// signature of the server for that, and whether the server gets to use the agent.
    pub fn bind(&mut self, fields: &mut Fields) -> Result<()> {
        let mut take = || -> Result<Step> {
            let (host, session) = (fields.string()?, fields.string()?);
            let signature = fields.string()?;
            let forwards = fields.flag()?;
            if !fields.0.is_empty() {
                return Err(Error::Wrong("more than a session"));
            }
            let own = Certificate::read(host).map_or_else(|_| host.to_vec(), |own| own.key);
            if !is_signed(&own, session, signature) {
                return Err(Error::Wrong("a session that its server did not sign"));
            }
            let (host, session) = (host.to_vec(), session.to_vec());
            Ok(Step {
                host,
                session,
                forwards,
            })
        };
        let step = take().inspect_err(|_| self.lost = true)?;
        // Nobody can go on from a server that does not get the connection.
        if self.steps.last().is_some_and(|last| !last.forwards) {
            return Err(Error::Refused("a session behind one that ends here"));
        }
        if let Some(same) = self.steps.iter().find(|old| old.session == step.session) {
            // This is on the way already.
            return match same.host == step.host {
                true => Ok(()),
                false => Err(Error::Refused("a session of another server")),
            };
        }
        if self.steps.len() == MOST {
            return Err(Error::Refused("so many servers in a row"));
        }
        self.steps.push(step);
        Ok(())
    }
    /// Whether another host is on the way.
    pub fn is_far(&self) -> bool {
        self.lost || self.steps.iter().any(|step| step.forwards)
    }
    /// Whether each step is on one of the routes, and the last one with this user.
    fn is_on(&self, routes: &[Route], user: Option<&[u8]>) -> bool {
        let mut from = None;
        self.steps.iter().enumerate().all(|(at, step)| {
            let user = user.filter(|_| at + 1 == self.steps.len());
            let good = routes.iter().any(|own| own.leads(from, &step.host, user));
            from = Some(&step.host[..]);
            good
        })
    }
    /// Whether whoever is there can see a key with these routes.
    pub fn sees(&self, routes: &[Route]) -> bool {
        let Some(last) = self.steps.last() else {
            return routes.is_empty() || !self.lost;
        };
        let on = || routes.iter().any(|own| own.begins(Some(&last.host)));
        routes.is_empty() || self.is_on(routes, None) && (!last.forwards || on())
    }
    /// Whether a key with these routes can sign this. It has to be a login of the last session.
    pub fn signs(&self, routes: &[Route], key: &[u8], message: &[u8]) -> bool {
        if routes.is_empty() {
            return true;
        }
        let (Some(last), Some(login)) = (self.steps.last(), Request::read(message)) else {
            return false;
        };
        // Only a login that names its server cannot be of use at another one behind this.
        let host = login
            .host
            .map_or(self.steps.len() == 1, |own| own == last.host);
        !last.forwards
            && login.session == last.session
            && login.key == key
            && host
            && self.is_on(routes, Some(login.user))
    }
}

/// What a client signs to log in with a key (RFC 4252 section 7).
struct Request<'a> {
    session: &'a [u8],
    user: &'a [u8],
    key: &'a [u8],
    host: Option<&'a [u8]>,
}
impl<'a> Request<'a> {
    fn read(message: &'a [u8]) -> Option<Self> {
        let mut fields = Fields(message);
        let session = fields.string().ok()?;
        let number = fields.byte().ok()?;
        let (user, service) = (fields.string().ok()?, fields.string().ok()?);
        let method = fields.string().ok()?;
        let signed = fields.byte().ok()?;
        let (algorithm, key) = (fields.string().ok()?, fields.string().ok()?);
        let host = match method {
            b"publickey" => None,
            own if own == METHOD.as_bytes() => Some(fields.string().ok()?),
            _ => return None,
        };
        let whole = fields.0.is_empty() && number == REQUEST && signed == 1;
        let fits = super::certificate::signs(key, algorithm);
        (whole && service == b"ssh-connection" && fits).then_some(Self {
            session,
            user,
            key,
            host,
        })
    }
}
/// Whether this is what ssh or `ssh-keygen -Y sign` signs, and no website would.
pub fn is_ours(message: &[u8]) -> bool {
    message.starts_with(b"SSHSIG") || Request::read(message).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Key, Kind};

    /// What a client signs to log in.
    fn login(session: &[u8], user: &str, key: &Key, host: Option<&Key>) -> Vec<u8> {
        let mut out = Vec::new();
        out.string(session);
        out.push(REQUEST);
        out.string(user.as_bytes());
        out.string(b"ssh-connection");
        out.string(host.map_or("publickey", |_| METHOD).as_bytes());
        out.push(1);
        out.string(b"ssh-ed25519");
        out.string(key.public());
        if let Some(host) = host {
            out.string(host.public());
        }
        out
    }
    fn told(host: &Key, session: &[u8], forwards: bool) -> Vec<u8> {
        let mut out = Vec::new();
        out.string(host.public());
        out.string(session);
        out.string(&host.sign("ssh-ed25519", session).unwrap());
        out.push(u8::from(forwards));
        out
    }
    fn path(steps: &[(&Key, &[u8], bool)]) -> Path {
        let mut path = Path::default();
        for (host, session, forwards) in steps {
            let told = told(host, session, *forwards);
            path.bind(&mut Fields(&told)).unwrap();
        }
        path
    }
    struct Hosts([Key; 4], Vec<Line>);
    fn hosts() -> Hosts {
        let keys = [(); 4].map(|()| Key::make(Kind::Ed25519, 0).unwrap());
        let mut lines = Vec::new();
        for (name, key) in ["one", "two", "three"].iter().zip(&keys) {
            let key = crate::key::encode(key.public());
            let text = [name.as_bytes(), b" ssh-ed25519 ", &key].concat();
            lines.extend(Line::read(&text));
        }
        Hosts(keys, lines)
    }
    fn routes(hosts: &Hosts, all: &[&str]) -> Vec<Route> {
        let all = all.iter().map(|text| Route::named(text, &hosts.1).unwrap());
        let all: Vec<_> = all.collect();
        assert_eq!(Route::read(&Route::write(&all)).unwrap(), all);
        all
    }

    /// Each answer here is one that Debian's ssh-agent gives, too.
    #[test]
    fn a_key_is_of_use_on_its_routes_alone() {
        let hosts = hosts();
        let [one, two, three, own] = &hosts.0;
        let (a, b, c) = (&[1; 32][..], &[2; 32][..], &[3; 32][..]);
        let signs = |path: &Path, routes: &[Route], message: &[u8]| {
            path.signs(routes, own.public(), message)
        };
        let near = routes(&hosts, &["one"]);
        let here = Path::default();
        assert!(here.sees(&near) && here.signs(&[], own.public(), b"text"));
        assert!(!signs(&here, &near, &login(a, "root", own, None)));
        let at = path(&[(one, a, false)]);
        assert!(at.sees(&near));
        assert!(signs(&at, &near, &login(a, "root", own, Some(one))));
        assert!(signs(&at, &near, &login(a, "root", own, None)));
        assert!(!signs(&at, &near, b"text"));
        assert!(!signs(&at, &near, &login(b, "root", own, Some(one))));
        assert!(!signs(&at, &near, &login(a, "root", own, Some(two))));
        assert!(!signs(&at, &near, &login(a, "root", two, Some(one))));
        let more = [&login(a, "root", own, Some(one))[..], b"x"].concat();
        assert!(!signs(&at, &near, &more));
        // Another host, and one that gets the agent, are not on the route.
        assert!(!path(&[(two, a, false)]).sees(&near));
        assert!(!path(&[(one, a, true)]).sees(&near));

        let far = routes(&hosts, &["one", "one>me@two", "two>three"]);
        let at = path(&[(one, a, true)]);
        assert!(at.sees(&far) && !signs(&at, &far, &login(a, "me", own, Some(one))));
        let at = path(&[(one, a, true), (two, b, false)]);
        assert!(at.sees(&far));
        assert!(signs(&at, &far, &login(b, "me", own, Some(two))));
        assert!(!signs(&at, &far, &login(b, "you", own, Some(two))));
        assert!(!signs(&at, &far, &login(b, "me", own, None)));
        let at = path(&[(one, a, true), (two, b, true), (three, c, false)]);
        assert!(signs(&at, &far, &login(c, "root", own, Some(three))));
        assert!(!path(&[(one, a, true), (three, c, false)]).sees(&far));
        assert!(!path(&[(two, a, true), (three, c, false)]).sees(&far));
        assert!(!path(&[(two, a, false)]).sees(&far));
    }

    #[test]
    fn a_session_has_to_be_true() {
        let hosts = hosts();
        let [one, two, ..] = &hosts.0;
        let near = routes(&hosts, &["one"]);
        let mut path = Path::default();
        let mut other = told(one, b"session", false);
        let at = other.len() - 2;
        other[at] ^= 1;
        assert!(path.bind(&mut Fields(&other)).is_err());
        // Nobody knows where this leads, until something true comes.
        assert!(!path.sees(&near) && path.is_far() && path.sees(&[]));
        path.bind(&mut Fields(&told(one, b"a", false))).unwrap();
        assert!(path.sees(&near));
        assert!(path.bind(&mut Fields(&told(two, b"b", false))).is_err());

        let mut path = Path::default();
        path.bind(&mut Fields(&told(one, b"a", true))).unwrap();
        assert!(path.bind(&mut Fields(&told(two, b"a", false))).is_err());
        for at in 1..MOST as u8 {
            path.bind(&mut Fields(&told(one, &[at], true))).unwrap();
        }
        path.bind(&mut Fields(&told(one, b"a", true))).unwrap();
        assert!(path.bind(&mut Fields(&told(one, b"b", true))).is_err());
    }

    #[test]
    fn routes_that_say_too_little_are_refused() {
        let hosts = hosts();
        let named = |text: &str| Route::named(text, &hosts.1);
        for text in [
            "",
            ">one",
            "one>",
            "me@one>two",
            "four",
            "one>two>three",
            "me@",
        ] {
            assert!(named(text).is_err(), "{text}");
        }
        let good = Route::write(&[named("one>two").unwrap()]);
        assert!(Route::read(b"").is_err());
        for size in 0..good.len() {
            assert!(Route::read(&good[..size]).is_err());
        }
        bu_damage::run("limits of hosts", 20_000, 1 << 16, &[good], |bytes| {
            if let Ok(all) = Route::read(bytes) {
                assert!(all.iter().all(|own| !own.to.keys.is_empty()));
            }
            let _ = Path::default().bind(&mut Fields(bytes));
            is_ours(bytes);
        });
    }
}
