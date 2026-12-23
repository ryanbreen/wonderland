//! Ask a SOCKS proxy for a connection: version 4 and its extension for host
//! names, 4A, and version 5 (RFC 1928 and RFC 1929).
use std::{
    fmt,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr},
};

/// A server as the proxy hears of it.
#[derive(Clone, Copy, Debug)]
pub enum Place<'a> {
    Address(SocketAddr),
    /// The proxy looks up this name.
    Name(&'a [u8], u16),
}

/// A name and a password.
pub type Login<'a> = (&'a [u8], &'a [u8]);

/// The proxy answered, but not with a connection.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The status code that it gave for the connection.
    Status(u8),
    /// It wants another kind of login, or refused this one.
    Login,
    /// The version of the protocol cannot express the place or the login.
    Unfit,
    /// The reply does not follow the protocol.
    Reply,
}
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(code) => write!(f, "the SOCKS proxy refused the connection ({code})"),
            Self::Login => f.write_str("the SOCKS proxy refused the login"),
            Self::Unfit => f.write_str("the SOCKS version cannot carry this name or address"),
            Self::Reply => f.write_str("malformed reply of the SOCKS proxy"),
        }
    }
}
impl std::error::Error for Refusal {}
impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        Self::other(refusal)
    }
}

fn octets(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    }
}
/// A length byte and the text.
fn short(out: &mut Vec<u8>, text: &[u8]) -> Result<(), Refusal> {
    let size = u8::try_from(text.len()).map_err(|_| Refusal::Unfit)?;
    out.push(size);
    out.extend(text);
    Ok(())
}

/// Version 4, or 4A for a name. The user name is all that it has for a login.
pub fn four(stream: &mut (impl Read + Write), to: Place, user: &[u8]) -> io::Result<()> {
    let (address, port, name) = match to {
        Place::Address(SocketAddr::V4(to)) => (to.ip().octets(), to.port(), None),
        Place::Address(_) => return Err(Refusal::Unfit.into()),
        Place::Name(name, port) => ([0, 0, 0, 1], port, Some(name)),
    };
    // A zero byte ends each text, and the sizes are those of version 5.
    let texts = [Some(user), name];
    if texts
        .iter()
        .flatten()
        .any(|t| t.contains(&0) || t.len() > 255)
    {
        return Err(Refusal::Unfit.into());
    }
    let mut ask = vec![4, 1];
    ask.extend(port.to_be_bytes());
    ask.extend(address);
    for text in texts.into_iter().flatten() {
        ask.extend(text);
        ask.push(0);
    }
    stream.write_all(&ask)?;
    stream.flush()?;
    let mut reply = [0; 8];
    stream.read_exact(&mut reply)?;
    match reply[..2] {
        [0, 90] => Ok(()),
        [0, code] => Err(Refusal::Status(code).into()),
        _ => Err(Refusal::Reply.into()),
    }
}

/// Version 5, with the login of RFC 1929. The proxy hears the login only if
/// it asks for one, and with `insist` it has to.
pub fn five(
    stream: &mut (impl Read + Write),
    to: Place,
    login: Option<Login>,
    insist: bool,
) -> io::Result<()> {
    let methods: &[u8] = match (login, insist) {
        (Some(_), true) => &[2],
        (Some(_), false) => &[0, 2],
        (None, true) => return Err(Refusal::Login.into()),
        (None, false) => &[0],
    };
    let mut hello = vec![5];
    short(&mut hello, methods)?;
    stream.write_all(&hello)?;
    stream.flush()?;
    let mut choice = [0; 2];
    stream.read_exact(&mut choice)?;
    match (choice, login) {
        ([5, method], _) if !methods.contains(&method) => return Err(Refusal::Login.into()),
        ([5, 2], Some((user, password))) => {
            let mut ask = vec![1];
            short(&mut ask, user)?;
            short(&mut ask, password)?;
            stream.write_all(&ask)?;
            stream.flush()?;
            let mut reply = [0; 2];
            stream.read_exact(&mut reply)?;
            if reply[1] != 0 {
                return Err(Refusal::Login.into());
            }
        }
        ([5, _], _) => {}
        _ => return Err(Refusal::Reply.into()),
    }
    let mut ask = vec![5, 1, 0];
    let port = match to {
        Place::Address(to) => {
            ask.push(if to.is_ipv4() { 1 } else { 4 });
            ask.extend(octets(to.ip()));
            to.port()
        }
        Place::Name(name, port) => {
            ask.push(3);
            short(&mut ask, name)?;
            port
        }
    };
    ask.extend(port.to_be_bytes());
    stream.write_all(&ask)?;
    stream.flush()?;
    let mut reply = [0; 4];
    stream.read_exact(&mut reply)?;
    if reply[0] != 5 {
        return Err(Refusal::Reply.into());
    }
    if reply[1] != 0 {
        return Err(Refusal::Status(reply[1]).into());
    }
    // The address that the proxy uses, which no one here needs.
    let size = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut size = [0];
            stream.read_exact(&mut size)?;
            usize::from(size[0])
        }
        _ => return Err(Refusal::Reply.into()),
    };
    stream.read_exact(&mut [0; 257][..size + 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proxy that has its replies ready.
    struct Script(io::Cursor<Vec<u8>>, Vec<u8>);
    impl Read for Script {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.0.read(out)
        }
    }
    impl Write for Script {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.1.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn run(
        reply: &[u8],
        talk: impl FnOnce(&mut Script) -> io::Result<()>,
    ) -> Result<Vec<u8>, Option<Refusal>> {
        let mut script = Script(io::Cursor::new([reply, b"next"].concat()), Vec::new());
        talk(&mut script).map_err(|e| e.into_inner()?.downcast().ok().map(|r| *r))?;
        // The bytes after the reply belong to the server.
        assert_eq!(script.0.position() as usize, reply.len());
        Ok(script.1)
    }

    #[test]
    fn exchanges() {
        let four_address = Place::Address(([192, 0, 2, 1], 80).into());
        let name = Place::Name(b"host", 443);
        let granted = [0, 90, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            run(&granted, |s| four(s, four_address, b"me")).unwrap(),
            b"\x04\x01\0\x50\xc0\0\x02\x01me\0"
        );
        assert_eq!(
            run(&granted, |s| four(s, name, b"")).unwrap(),
            b"\x04\x01\x01\xbb\0\0\0\x01\0host\0"
        );
        let refused = [0, 91, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            run(&refused, |s| four(s, name, b"")),
            Err(Some(Refusal::Status(91)))
        );
        assert_eq!(
            run(b"", |s| four(s, name, b"a\0b")),
            Err(Some(Refusal::Unfit))
        );
        let done = b"\x05\0\0\x01\x7f\0\0\x01\0\x50";
        assert_eq!(
            run(&[b"\x05\0", &done[..]].concat(), |s| {
                five(s, four_address, None, false)
            })
            .unwrap(),
            b"\x05\x01\0\x05\x01\0\x01\xc0\0\x02\x01\0\x50"
        );
        let login = Some((&b"me"[..], &b"pw"[..]));
        let named = b"\x05\0\0\x03\x02ab\0\x50";
        assert_eq!(
            run(&[b"\x05\x02\x01\0", &named[..]].concat(), |s| {
                five(s, name, login, false)
            })
            .unwrap(),
            b"\x05\x02\0\x02\x01\x02me\x02pw\x05\x01\0\x03\x04host\x01\xbb"
        );
        // A method that was not offered, a wrong password, and a refusal.
        for (reply, login, why) in [
            (&b"\x05\x02"[..], None, Refusal::Login),
            (b"\x05\xff", login, Refusal::Login),
            (b"\x05\x02\x01\x01", login, Refusal::Login),
            (b"\x05\0\x05\x05\0\x01", login, Refusal::Status(5)),
            (b"\x04\0", None, Refusal::Reply),
        ] {
            assert_eq!(run(reply, |s| five(s, name, login, false)), Err(Some(why)));
        }
        let long = [b'a'; 256];
        assert_eq!(
            run(b"\x05\0", |s| five(s, Place::Name(&long, 1), None, false)),
            Err(Some(Refusal::Unfit))
        );
    }
}
