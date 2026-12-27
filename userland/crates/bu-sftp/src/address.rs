//! Where a copy comes from and goes to.
use bu_ssh::config::{decoded, port_number};

/// A path on another computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub user: Option<Vec<u8>>,
    pub host: Vec<u8>,
    pub port: Option<u16>,
    /// Nothing without a colon or a slash behind the host.
    pub path: Option<Vec<u8>>,
}
impl Address {
    /// SCHEME://[USER@]HOST[:PORT][/PATH], in which % and two digits stand for a byte. None for
    /// another text, and Some(None) for one that is wrong.
    pub fn url(text: &[u8], scheme: &str) -> Option<Option<Self>> {
        let text = text.strip_prefix(scheme.as_bytes())?.strip_prefix(b"://")?;
        let read = || {
            let end = text.iter().position(|b| *b == b'/').unwrap_or(text.len());
            let (place, path) = text.split_at(end);
            let (user, place) = user(place);
            let (host, port) = match place.strip_prefix(b"[") {
                Some(rest) => {
                    let end = rest.iter().position(|b| *b == b']')?;
                    (&rest[..end], &rest[end + 1..])
                }
                None => {
                    let colon = place.iter().position(|b| *b == b':');
                    place.split_at(colon.unwrap_or(place.len()))
                }
            };
            let port = match port {
                [] => None,
                [b':', port @ ..] => Some(port_number(port)?),
                _ => return None,
            };
            Some(Self {
                user: match user {
                    Some(user) => Some(decoded(user)?),
                    None => None,
                },
                host: Some(host).filter(|host| !host.is_empty())?.to_vec(),
                port,
                path: match path {
                    [] | b"/" => None,
                    path => Some(decoded(&path[1..])?),
                },
            })
        };
        Some(read())
    }
    /// [USER@]HOST:[PATH]. None for a path on this computer.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut held = false;
        let colon = text.iter().enumerate().position(|(at, b)| {
            match b {
                b'[' if at == 0 || text[at - 1] == b'@' => held = true,
                b']' => held = false,
                _ => {}
            }
            *b == b':' && !held
        });
        let colon = colon.filter(|at| *at > 0 && !text[..*at].contains(&b'/'))?;
        let mut this = Self::host(&text[..colon]);
        this.path = Some(text[colon + 1..].to_vec());
        Some(this).filter(|this| !this.host.is_empty())
    }
    /// [USER@]HOST.
    pub fn host(text: &[u8]) -> Self {
        let (user, host) = user(text);
        let bare = host.strip_prefix(b"[").and_then(|h| h.strip_suffix(b"]"));
        Self {
            user: user.map(<[u8]>::to_vec),
            host: bare.unwrap_or(host).to_vec(),
            ..Self::default()
        }
    }
}
/// A user can have an @ in the name.
fn user(text: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match text.iter().rposition(|b| *b == b'@') {
        Some(at) => (Some(&text[..at]), &text[at + 1..]),
        None => (None, text),
    }
}

#[test]
fn a_colon_makes_an_address_unless_a_slash_is_before_it() {
    let read = |text: &str| Address::read(text.as_bytes());
    let made = |user: Option<&str>, host: &str, port, path: Option<&str>| Address {
        user: user.map(|user| user.as_bytes().to_vec()),
        host: host.as_bytes().to_vec(),
        port,
        path: path.map(|path| path.as_bytes().to_vec()),
    };
    assert_eq!(read("h:a:b"), Some(made(None, "h", None, Some("a:b"))));
    assert_eq!(read("a@b@h:"), Some(made(Some("a@b"), "h", None, Some(""))));
    assert_eq!(
        read("u@[::1]:x"),
        Some(made(Some("u"), "::1", None, Some("x")))
    );
    for local in ["./h:a", "/h:a", ":x", "x", "[::1]", "u@:x"] {
        assert_eq!(read(local), None, "{local}");
    }
    let url = |text: &str| Address::url(text.as_bytes(), "sftp");
    assert_eq!(url("h:x"), None);
    assert_eq!(
        url("sftp://u%40v@[::1]:22//a%20b"),
        Some(Some(made(Some("u@v"), "::1", Some(22), Some("/a b"))))
    );
    assert_eq!(url("sftp://h/"), Some(Some(made(None, "h", None, None))));
    for wrong in ["sftp://", "sftp://h:0/", "sftp://h/%00", "sftp://u@/x"] {
        assert_eq!(url(wrong), Some(None), "{wrong}");
    }
}
