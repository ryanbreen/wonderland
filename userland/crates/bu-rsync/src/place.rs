//! How an argument names something on another computer.

/// An argument that names something on another computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The user with an `@`, and the host.
    pub host: Vec<u8>,
    pub path: Vec<u8>,
    /// `HOST::MODULE` or `rsync://`.
    pub daemon: bool,
    /// The port that a URL has, or 0. None: something else is there, which may be a password.
    pub port: Option<u16>,
}
/// Read HOST:PATH, or a URL. A slash ahead of the colon makes it the name of a file here.
pub fn host(arg: &[u8]) -> Option<Place> {
    if let Some((_, rest)) = arg.split_at_checked(8).filter(|(scheme, _)| scheme.eq_ignore_ascii_case(b"rsync://")) {
        let (place, path) = rest.split_at(rest.iter().position(|b| *b == b'/').unwrap_or(rest.len()));
        let user = place.iter().rposition(|b| *b == b'@').map_or(0, |at| at + 1);
        let close = if place.get(user) == Some(&b'[') { place.iter().rposition(|b| *b == b']').unwrap_or(user) } else { user };
        let end = place[close..].iter().position(|b| *b == b':').map_or(place.len(), |at| close + at);
        let port = match place.get(end + 1..).unwrap_or_default() {
            b"" => Some(0),
            port => std::str::from_utf8(port).ok().and_then(|port| port.parse().ok()),
        };
        // `USER:PASSWORD@` is no user.
        let port = port.filter(|_| !place[..user].contains(&b':') && end > user);
        let host = place[..end].iter().filter(|b| !matches!(b, b'[' | b']')).copied().collect();
        return Some(Place { host, path: path.get(1..).unwrap_or_default().to_vec(), daemon: true, port });
    }
    // An `@` behind the host is one of the path.
    let user = arg.iter().position(|b| b"@:/".contains(b)).filter(|at| arg[*at] == b'@').map_or(0, |at| at + 1);
    let end = match arg.get(user) {
        // The address of a host can have colons of its own.
        Some(b'[') => user + arg[user..].iter().position(|b| *b == b']')? + 1,
        _ => arg.iter().position(|b| *b == b':')?,
    };
    if arg.get(end) != Some(&b':') || arg[..end].contains(&b'/') {
        return None;
    }
    let name: Vec<u8> = arg[..end].iter().filter(|b| !matches!(b, b'[' | b']')).copied().collect();
    let path = &arg[end + 1..];
    let daemon = path.starts_with(b":");
    Some(Place { host: name, path: path.strip_prefix(b":").unwrap_or(path).to_vec(), daemon, port: Some(0) })
}
