//! The header that a load balancer puts ahead of a connection, to say whose it is: the PROXY
//! protocol, versions 1 and 2, as HAProxy's specification has it.
use std::net::IpAddr;

/// The two ends of the connection that another one stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub client: End,
    pub server: End,
    /// What else version 2 has to say, as it came.
    facts: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct End {
    pub address: IpAddr,
    /// The address in the words of the header.
    pub text: String,
    pub port: u16,
}

/// How a connection begins.
#[derive(Debug, PartialEq)]
pub enum Start {
    /// The rest of the header is not here yet.
    Part,
    /// So many bytes were the header. Nothing behind it means that the sender speaks for itself,
    /// or does not know for whom it speaks.
    Whole(usize, Option<Origin>),
    /// It is something else.
    Broken(String),
}

const SIGNATURE: &[u8] = b"\r\n\r\n\0\r\nQUIT\n";
/// The longest line of version 1.
const LINE: usize = 107;

pub fn read(bytes: &[u8]) -> Start {
    let size = bytes.len().min(SIGNATURE.len());
    if bytes[..size] == SIGNATURE[..size] {
        return packed(bytes);
    }
    let line = &bytes[..bytes.len().min(LINE)];
    let end = line.iter().position(|byte| b"\r\n".contains(byte));
    let broken = || {
        let line = String::from_utf8_lossy(&line[..end.unwrap_or(line.len())]);
        Start::Broken(format!("broken header: \"{line}\""))
    };
    let known = b"PROXY ";
    let size = bytes.len().min(known.len());
    if bytes[..size] != known[..size] {
        return broken();
    }
    match (end, line.get(end.unwrap_or(0) + 1)) {
        (Some(end), Some(b'\n')) if line[end] == b'\r' => {
            let words = &line[known.len()..end];
            match words.starts_with(b"UNKNOWN") {
                true => Start::Whole(end + 2, None),
                false => match ends(words) {
                    Some(origin) => Start::Whole(end + 2, Some(origin)),
                    None => broken(),
                },
            }
        }
        (Some(end), None) if line[end] == b'\r' && line.len() < LINE => Start::Part,
        (None, _) if line.len() < LINE => Start::Part,
        _ => broken(),
    }
}
/// What stands between the name and the end of the line in version 1.
fn ends(words: &[u8]) -> Option<Origin> {
    let words = std::str::from_utf8(words).ok()?;
    let mut words = words.split(' ');
    words
        .next()
        .filter(|kind| ["TCP4", "TCP6"].contains(kind))?;
    let mut address = || {
        let text = words.next()?;
        Some((text.parse::<IpAddr>().ok()?, text.to_owned()))
    };
    let (client, server) = (address()?, address()?);
    let mut port = || {
        let digits = words.next()?;
        let is_number = digits.bytes().all(|byte| byte.is_ascii_digit());
        digits.parse::<u16>().ok().filter(|_| is_number)
    };
    let ports = [port()?, port()?];
    let end = |(address, text), port| End {
        address,
        text,
        port,
    };
    words.next().is_none().then(|| Origin {
        client: end(client, ports[0]),
        server: end(server, ports[1]),
        facts: Vec::new(),
    })
}
/// Version 2. The address of anything but TCP says nothing here.
fn packed(bytes: &[u8]) -> Start {
    let Some(&[command, kind, high, low]) = bytes.get(12..16) else {
        return Start::Part;
    };
    if command >> 4 != 2 {
        let version = command >> 4;
        return Start::Broken(format!("unknown PROXY protocol version: {version}"));
    }
    let size = 16 + usize::from(u16::from_be_bytes([high, low]));
    let Some(body) = bytes.get(16..size) else {
        return Start::Part;
    };
    let width = match (command & 15, kind) {
        (1, 0x11) => 4,
        (1, 0x21) => 16,
        _ => return Start::Whole(size, None),
    };
    let Some((ends, facts)) = body.split_at_checked(2 * width + 4) else {
        return Start::Broken("the PROXY protocol header is too short for its addresses".into());
    };
    let end = |number: usize| {
        let address = &ends[number * width..][..width];
        let address: IpAddr = match <[u8; 4]>::try_from(address) {
            Ok(address) => address.into(),
            Err(_) => <[u8; 16]>::try_from(address).unwrap_or_default().into(),
        };
        let port = &ends[2 * (width + number)..];
        End {
            address,
            text: address.to_string(),
            port: u16::from_be_bytes([port[0], port[1]]),
        }
    };
    let origin = Origin {
        client: end(0),
        server: end(1),
        facts: facts.into(),
    };
    Start::Whole(size, Some(origin))
}

/// What a variable asks of version 2.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fact {
    /// The first value of a type.
    Kind(u8),
    /// The same, of those about TLS.
    Tls(u8),
    /// The number that says whether the certificate of the client holds.
    Verified,
}
/// The type whose value holds those about TLS.
const TLS: u8 = 0x20;

impl Fact {
    /// The fact that a name stands for. The error says what is wrong with the name.
    pub fn named(name: &str) -> Result<Self, &'static str> {
        let number = |name: &str| {
            let digits = name.strip_prefix("0x")?;
            let is_number = digits.bytes().all(|byte| byte.is_ascii_hexdigit());
            let number = u8::from_str_radix(digits, 16).ok();
            Some(number.filter(|_| is_number).ok_or("invalid"))
        };
        if let Some(name) = name.strip_prefix("ssl_") {
            return Ok(Self::Tls(match name {
                "verify" => return Ok(Self::Verified),
                "version" => 0x21,
                "cn" => 0x22,
                "cipher" => 0x23,
                "sig_alg" => 0x24,
                "key_alg" => 0x25,
                name => number(name).unwrap_or(Err("unknown"))?,
            }));
        }
        Ok(Self::Kind(match name {
            "alpn" => 1,
            "authority" => 2,
            "unique_id" => 5,
            "ssl" => TLS,
            "netns" => 0x30,
            name => number(name).unwrap_or(Err("unknown"))?,
        }))
    }
}
impl Origin {
    /// The value of a fact, or nothing where the sender does not say it. An error means that the
    /// values do not hold together.
    pub fn fact(&self, fact: Fact) -> Result<Option<Vec<u8>>, ()> {
        let kind = match fact {
            Fact::Kind(kind) => return Ok(find(&self.facts, kind)?.map(<[u8]>::to_vec)),
            Fact::Tls(kind) => Some(kind),
            Fact::Verified => None,
        };
        let own = find(&self.facts, TLS)?;
        let Some((own, rest)) = own.and_then(|own| own.split_at_checked(5)) else {
            return Ok(None);
        };
        Ok(match kind {
            Some(kind) => find(rest, kind)?.map(<[u8]>::to_vec),
            None => {
                let number = own[1..]
                    .iter()
                    .fold(0, |sum, byte| sum << 8 | u32::from(*byte));
                Some(number.to_string().into())
            }
        })
    }
}
/// The first value of a type in a row of them: a byte with the type, two with the size, and the
/// value.
fn find(mut row: &[u8], kind: u8) -> Result<Option<&[u8]>, ()> {
    while !row.is_empty() {
        let (head, rest) = row.split_at_checked(3).ok_or(())?;
        let size = usize::from(u16::from_be_bytes([head[1], head[2]]));
        let (value, rest) = rest.split_at_checked(size).ok_or(())?;
        if head[0] == kind {
            return Ok(Some(value));
        }
        row = rest;
    }
    Ok(None)
}

#[test]
fn headers_that_come_in_parts_or_are_wrong() {
    let whole = b"PROXY TCP4 1.2.3.4 5.6.7.8 1111 443\r\n";
    let mut six = SIGNATURE.to_vec();
    six.extend(b"\x21\x21\0\x28");
    six.extend([0xfe, 0x80].iter().chain(&[0; 30]).chain(b"\x01\x02\0\x50"));
    six.extend(b"\x01\0\x01x");
    for whole in [&whole[..], &six] {
        for size in 0..whole.len() {
            assert_eq!(read(&whole[..size]), Start::Part, "{size}");
        }
        let Start::Whole(size, Some(_)) = read(&[whole, b"GET"].concat()) else {
            panic!();
        };
        assert_eq!(size, whole.len());
    }
    let Start::Whole(_, Some(origin)) = read(&six) else {
        panic!();
    };
    assert_eq!(
        (origin.client.text.as_str(), origin.client.port),
        ("fe80::", 258)
    );
    assert_eq!(origin.server.port, 80);
    assert_eq!(origin.fact(Fact::Kind(1)), Ok(Some(b"x".to_vec())));
    assert_eq!(origin.fact(Fact::Verified), Ok(None));

    let longest = |size: usize| [b"PROXY UNKNOWN", &vec![b'x'; size - 15][..], b"\r\n"].concat();
    assert_eq!(read(&longest(107)), Start::Whole(107, None));
    for wrong in [
        &b"GET"[..],
        b"PROXY TCP4 1.2.3.4 5.6.7.8 1111 443\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 1111 443\rG",
        b"PROXY TCP4 1.2.3 5.6.7.8 1111 443\r\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 +1 443\r\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 1111 443 \r\n",
        &longest(108),
        b"\r\n\r\n\0\r\nQUIT\n\x31\x11\0\0",
        b"\r\n\r\n\0\r\nQUIT\n\x21\x11\0\x04abcd",
    ] {
        assert!(matches!(read(wrong), Start::Broken(_)), "{wrong:?}");
    }
}
