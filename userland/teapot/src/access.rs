//! Who may have an answer: the rules of allow and deny, and the passwords of auth_basic.
use crate::conf::{Rule, Whom};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    net::IpAddr,
};

/// An address with nothing behind its first bits.
pub fn network(address: IpAddr, bits: u8) -> IpAddr {
    match address {
        IpAddr::V4(address) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            IpAddr::V4((u32::from(address) & mask).into())
        }
        IpAddr::V6(address) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            IpAddr::V6((u128::from(address) & mask).into())
        }
    }
}

/// The first address of a network, and how many bits its addresses share.
pub type Net = (IpAddr, u8);
/// Read an address, with or without the size of a network behind it. The answer says too whether
/// nothing is behind the bits of the network.
pub fn parse_network(word: &[u8]) -> Option<(Net, bool)> {
    let word = std::str::from_utf8(word).ok()?;
    let (address, bits) = match word.split_once('/') {
        Some((address, bits)) => (address, Some(bits)),
        None => (word, None),
    };
    let address: IpAddr = address.parse().ok()?;
    let most = if address.is_ipv4() { 32 } else { 128 };
    let bits = match bits {
        Some(bits) => crate::units::number(bits.as_bytes()).filter(|bits| *bits <= most)?,
        None => most,
    };
    let net = network(address, bits as u8);
    Some(((net, bits as u8), net == address))
}

/// What the first rule for a client says. One without an address came by a local socket.
pub fn verdict(rules: &[Rule], client: Option<IpAddr>) -> Option<bool> {
    // An IPv4 client of a socket for both kinds of addresses is one of IPv4.
    let client = client.map(|address| address.to_canonical());
    let is_for = |rule: &&Rule| match (&rule.whom, client) {
        (Whom::All, _) => true,
        (Whom::Local, None) => true,
        (Whom::Net(net, bits), Some(address)) => {
            net.is_ipv4() == address.is_ipv4() && network(address, *bits) == *net
        }
        _ => false,
    };
    rules.iter().find(is_for).map(|rule| rule.allows)
}

/// The field that asks for a password.
pub fn challenge(realm: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let value = [b"Basic realm=\"", realm, b"\""].concat();
    (b"WWW-Authenticate".into(), value)
}
/// The user and the password of an Authorization field.
pub fn credentials(field: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (scheme, rest) = field.split_at_checked(6)?;
    if !scheme.eq_ignore_ascii_case(b"basic ") {
        return None;
    }
    let text = bu_http::auth::unbase64(rest.trim_ascii())?;
    // A password without a name is nobody's.
    let colon = text
        .iter()
        .position(|byte| *byte == b':')
        .filter(|colon| *colon > 0)?;
    Some((text[..colon].into(), text[colon + 1..].into()))
}

/// The password field of a user in a file of `name:password` or `name:password:comment`, and
/// whether it is one of theirs. A name that is not there gets the field of somebody who is,
/// always the same one, so that a refusal takes as long as for a user with a wrong password.
/// Which one, nobody can work out who does not know the file.
pub fn stored<'a>(file: &'a [u8], user: &[u8]) -> Option<(&'a [u8], bool)> {
    let lines = file.split(|byte| *byte == b'\n').filter_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut parts = line.split(|byte| *byte == b':');
        let (name, field) = (parts.next()?, parts.next()?);
        (!line.starts_with(b"#") && !name.is_empty()).then_some((name, field))
    });
    let mut hash = DefaultHasher::new();
    (file, user).hash(&mut hash);
    let mut found = None;
    let mut others = Vec::new();
    for (name, field) in lines {
        others.push(field);
        if name == user {
            found = found.or(Some(field));
        }
    }
    let other = hash.finish().checked_rem(others.len() as u64);
    let other = other.map(|number| (others[number as usize], false));
    found.map(|field| (field, true)).or(other)
}

/// Whether a password is the one that is stored, by the forms that the documentation names, or
/// why this system cannot check what is stored.
pub fn is_right(stored: &[u8], password: &[u8]) -> Result<bool, &'static str> {
    let sha1 = |parts: [&[u8]; 2]| {
        let mut digest = bu_hash::new("sha1", None)?;
        parts.iter().for_each(|part| digest.update(part));
        Some(digest.finish())
    };
    // The time does not tell where the two differ.
    let same = |a: &[u8], b: &[u8]| {
        let differ = |all: u8, (a, b): (&u8, &u8)| std::hint::black_box(all | (a ^ b));
        a.len() == b.len() && a.iter().zip(b).fold(0, differ) == 0
    };
    if let Some(plain) = stored.strip_prefix(b"{PLAIN}") {
        return Ok(same(plain, password));
    }
    if let Some(text) = stored.strip_prefix(b"{SSHA}") {
        let Some(bytes) = bu_http::auth::unbase64(text).filter(|bytes| bytes.len() > 20) else {
            return Ok(false);
        };
        let (hash, salt) = bytes.split_at(20);
        return Ok(sha1([password, salt]).is_some_and(|made| same(&made, hash)));
    }
    if let Some(text) = stored.strip_prefix(b"{SHA}") {
        let bytes = bu_http::auth::unbase64(text).unwrap_or_default();
        return Ok(sha1([password, b""]).is_some_and(|made| same(&made, &bytes)));
    }
    if stored.starts_with(b"$apr1$") {
        return Ok(bu_crypt::check_apr1(stored, password));
    }
    let checked = bu_crypt::check(stored, password);
    // One check is all, because the time of a second one would tell that the user exists.
    match checked.by {
        None if stored.starts_with(b"$") => Err(checked.unchecked()),
        _ => Ok(checked.matches),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_of_addresses() {
        let net = |allows, text: &str, bits| Rule {
            allows,
            whom: Whom::Net(network(text.parse().unwrap(), bits), bits),
        };
        let rules = [
            net(false, "192.168.1.1", 32),
            net(true, "192.168.1.0", 24),
            net(true, "2001:db8::", 32),
            net(true, "10.0.0.0", 9),
        ];
        let of = |text: &str| verdict(&rules, Some(text.parse().unwrap()));
        assert_eq!(of("192.168.1.1"), Some(false));
        assert_eq!(of("::ffff:192.168.1.1"), Some(false));
        assert_eq!(of("192.168.1.200"), Some(true));
        assert_eq!(of("192.168.2.1"), None);
        assert_eq!(of("10.127.0.1"), Some(true));
        assert_eq!(of("10.128.0.1"), None);
        assert_eq!(of("2001:db8:1::"), Some(true));
        assert_eq!(of("2001:db9::"), None);
        assert_eq!(verdict(&rules, None), None);
        assert_eq!(
            network("1.2.3.4".parse().unwrap(), 0),
            "0.0.0.0".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn users_of_a_file() {
        let file = b"#a:x\nab:{PLAIN}no\na:{PLAIN}p w:c\r\nb:{SHA}qZk+NkcGgWq6PiVxeFDCbJzQ2J0=\n";
        assert_eq!(stored(file, b"a"), Some((&b"{PLAIN}p w"[..], true)));
        // Nobody of these names is there, and the work is that for somebody who is.
        for name in [&b"#a"[..], b"", b"c"] {
            assert!(stored(file, name)
                .is_some_and(|(field, is_own)| { field.starts_with(b"{") && !is_own }));
        }
        assert_eq!(stored(b"#a:x\n", b"a"), None);
        assert_eq!(
            (is_right(b"{PLAIN}p w", b"p w"), is_right(b"{PLAIN}", b"x")),
            (Ok(true), Ok(false))
        );
        assert_eq!(
            (is_right(b"$none$x", b"x"), is_right(b"none", b"x")),
            (Err(bu_crypt::UNCHECKED), Ok(false))
        );
        // The digest of "abc" in RFC 3174.
        assert_eq!(is_right(stored(file, b"b").unwrap().0, b"abc"), Ok(true));
        assert_eq!(
            is_right(b"{SSHA}qZk+NkcGgWq6PiVxeFDCbJzQ2J0=", b"abc"),
            Ok(false)
        );
        assert_eq!(
            credentials(b"bAsic YTpiOmM="),
            Some((b"a".to_vec(), b"b:c".to_vec()))
        );
        assert_eq!(credentials(b"Basic YQ=="), None);
    }
}
