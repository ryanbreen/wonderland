//! The places of -L, -R, -D, -W, and of the keywords for them: where one side listens, and what
//! the other side goes to.
use crate::keywords::port;

/// A port of a host, or the path of a local socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Without a host, the usual one.
    Port(Option<Vec<u8>>, u16),
    Path(Vec<u8>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Local,
    Remote,
    Dynamic,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forward {
    pub way: Way,
    pub from: Place,
    /// Nothing for one whose connections say themselves where they go to, as SOCKS.
    pub to: Option<Place>,
}
impl Place {
    /// As -G shows it.
    pub fn shown(&self, target: bool) -> Vec<u8> {
        match self {
            Self::Path(path) => path.clone(),
            Self::Port(None, port) if !target => port.to_string().into_bytes(),
            Self::Port(host, port) => {
                let host = host.as_deref().unwrap_or_default();
                [b"[", host, format!("]:{port}").as_bytes()].concat()
            }
        }
    }
}
impl Forward {
    /// Read what one word says, with colons between its parts.
    pub fn read(way: Way, text: &[u8]) -> Option<Self> {
        let parts = parts(text)?;
        let is_path = |part: &Part| !part.held && is_path(&part.text);
        let path = |part: &Part| Place::Path(part.text.clone());
        let number = |part: &Part| (!part.held).then(|| listen(way, &part.text)).flatten();
        let host = |part: &Part| Some(part.text.clone());
        let to = |host: &Part, to: &Part| {
            let port = (!to.held).then(|| port(&to.text)).flatten()?;
            let fine = !host.text.is_empty() && (host.held || !self::is_path(&host.text));
            fine.then(|| Place::Port(Some(host.text.clone()), port))
        };
        let (from, to) = match (way, &parts[..]) {
            (Way::Remote | Way::Dynamic, [one]) if is_path(one) => (path(one), None),
            (Way::Remote | Way::Dynamic, [one]) => (Place::Port(None, number(one)?), None),
            (Way::Local | Way::Remote, [from, to]) if is_path(from) && is_path(to) => {
                (path(from), Some(path(to)))
            }
            (Way::Local | Way::Remote, [from, to]) if is_path(to) => {
                (Place::Port(None, number(from)?), Some(path(to)))
            }
            (Way::Remote | Way::Dynamic, [bind, from]) if !is_path(bind) => {
                (Place::Port(host(bind), number(from)?), None)
            }
            (Way::Local | Way::Remote, [from, name, port]) if is_path(from) => {
                (path(from), Some(to(name, port)?))
            }
            (Way::Local | Way::Remote, [bind, from, to]) if is_path(to) => {
                (Place::Port(host(bind), number(from)?), Some(path(to)))
            }
            (Way::Local | Way::Remote, [from, name, port]) => {
                (Place::Port(None, number(from)?), Some(to(name, port)?))
            }
            (Way::Local | Way::Remote, [bind, from, name, port]) => (
                Place::Port(host(bind), number(from)?),
                Some(to(name, port)?),
            ),
            _ => return None,
        };
        Some(Self { way, from, to })
    }
    /// The keyword for it, and its value as -G shows it.
    pub fn shown(&self) -> (&'static str, Vec<u8>) {
        let name = match self.way {
            Way::Local => "localforward",
            Way::Remote => "remoteforward",
            Way::Dynamic => "dynamicforward",
        };
        let from = self.from.shown(false);
        let to = match (&self.to, self.way) {
            (Some(to), _) => to.shown(true),
            (None, Way::Remote) => b"[socks]:0".to_vec(),
            (None, _) => return (name, from),
        };
        (name, [&from[..], b" ", &to].concat())
    }
}
/// A path has a slash, or a variable that can have one.
fn is_path(text: &[u8]) -> bool {
    text.contains(&b'/') || text.starts_with(b"${")
}
/// A port to listen on. Only the other side can choose one.
fn listen(way: Way, text: &[u8]) -> Option<u16> {
    match (way, text) {
        (Way::Remote, b"0") => Some(0),
        _ => port(text),
    }
}

struct Part {
    text: Vec<u8>,
    /// It was in brackets, so it is a host.
    held: bool,
}
/// The parts between the colons. Brackets keep those of an address.
fn parts(text: &[u8]) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        let (part, next) = match rest.strip_prefix(b"[") {
            Some(inside) => {
                let end = inside.iter().position(|b| *b == b']')?;
                (&inside[..end], &inside[end + 1..])
            }
            None => rest.split_at(rest.iter().position(|b| *b == b':').unwrap_or(rest.len())),
        };
        parts.push(Part {
            text: part.to_vec(),
            held: rest.starts_with(b"["),
        });
        match next {
            [] => return Some(parts),
            [b':', more @ ..] => rest = more,
            _ => return None,
        }
    }
}
/// HOST:PORT, where brackets can surround the host.
pub fn target(text: &[u8]) -> Option<(Vec<u8>, u16)> {
    match &parts(text)?[..] {
        [host, to] if !host.text.is_empty() && !to.held => {
            Some((host.text.clone(), port(&to.text)?))
        }
        _ => None,
    }
}

/// [USER@]HOST[:PORT], or ssh://[USER@]HOST[:PORT], where a user can have an @ and a %40.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub user: Option<Vec<u8>>,
    pub host: Vec<u8>,
    pub port: Option<u16>,
}
impl Target {
    /// Read a target. One that is no address of a URL has no port unless `ported` says so.
    pub fn read(text: &[u8], ported: bool) -> Option<Self> {
        let url = text.strip_prefix(b"ssh://");
        let text = url.unwrap_or(text);
        let text = match url {
            Some(text) => text.strip_suffix(b"/").unwrap_or(text),
            None => text,
        };
        let (user, place) = match text.iter().rposition(|b| *b == b'@') {
            Some(at) => (Some(text[..at].to_vec()), &text[at + 1..]),
            None => (None, text),
        };
        let user = match (user, url) {
            (Some(user), Some(_)) => Some(decoded(&user)?),
            (user, _) => user,
        };
        if user.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        if url.is_none() && !ported {
            return Some(Self {
                user,
                host: place.to_vec(),
                port: None,
            });
        }
        let (host, port) = match &parts(place)?[..] {
            [host] => (host.text.clone(), None),
            [host, to] if !to.held => (host.text.clone(), Some(port(&to.text)?)),
            _ => return None,
        };
        if host.is_empty() || host.contains(&b'/') {
            return None;
        }
        Some(Self { user, host, port })
    }
}
/// Text of a URL, in which % and two digits stand for a byte (RFC 3986 section 2.1).
fn decoded(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bytes = text.iter();
    while let Some(byte) = bytes.next() {
        out.push(match byte {
            b'%' => {
                let digits = [*bytes.next()?, *bytes.next()?];
                let digits = std::str::from_utf8(&digits).ok()?;
                let byte = u8::from_str_radix(digits, 16).ok()?;
                (byte != 0).then_some(byte)?
            }
            byte => *byte,
        });
    }
    Some(out)
}

#[test]
fn a_forward_has_two_to_four_parts() {
    let shown = |way, text: &str| {
        let forward = Forward::read(way, text.as_bytes())?;
        let (name, value) = forward.shown();
        Some(format!("{name} {}", String::from_utf8(value).unwrap()))
    };
    for (way, text, want) in [
        (Way::Local, "8080:web:80", "localforward 8080 [web]:80"),
        (
            Way::Local,
            "[::1]:81:[fe80::1]:82",
            "localforward [::1]:81 [fe80::1]:82",
        ),
        (Way::Local, "*:81:/run/x", "localforward [*]:81 /run/x"),
        (Way::Local, "/tmp/s:web:80", "localforward /tmp/s [web]:80"),
        (Way::Local, "/tmp/s:/run/x", "localforward /tmp/s /run/x"),
        (Way::Local, "81:/run/x", "localforward 81 /run/x"),
        (Way::Local, ":81:web:80", "localforward []:81 [web]:80"),
        (Way::Remote, "0:web:80", "remoteforward 0 [web]:80"),
        (Way::Remote, "9001", "remoteforward 9001 [socks]:0"),
        (Way::Remote, "h:9001", "remoteforward [h]:9001 [socks]:0"),
        (Way::Dynamic, "[::1]:1080", "dynamicforward [::1]:1080"),
    ] {
        assert_eq!(shown(way, text).as_deref(), Some(want), "{text}");
    }
    for (way, text) in [
        (Way::Local, "8080"),
        (Way::Local, "0:web:80"),
        (Way::Local, "8080:web:0"),
        (Way::Local, "8080::80"),
        (Way::Local, "a:b:c:d:e"),
        (Way::Local, "[::1:81:a:82"),
        (Way::Dynamic, "0"),
        (Way::Dynamic, "1:2:3"),
        (Way::Remote, "x"),
    ] {
        assert_eq!(shown(way, text), None, "{text}");
    }
}
