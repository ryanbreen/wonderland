//! The patterns of ssh_config(5) and sshd_config(5): lists of names with `*` and `?`, and
//! networks as ADDRESS/BITS. `!` in front of one turns it around: a list that
//! holds a match so marked does not match, whatever else is in it.
use std::{
    fs,
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Whether TEXT matches PATTERN, where `*` is any text and `?` any one byte.
pub fn matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // After the last star, and the text where that star ends for now.
    let mut star = None;
    loop {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p + 1, t));
                p += 1;
                continue;
            }
            Some(byte) if text.get(t).is_some_and(|b| *byte == b'?' || byte == b) => {
                (p, t) = (p + 1, t + 1);
                continue;
            }
            None if t == text.len() => return true,
            _ => {}
        }
        let Some((next, from)) = star.filter(|(_, from)| *from < text.len()) else {
            return false;
        };
        star = Some((next, from + 1));
        (p, t) = (next, from + 1);
    }
}

/// Whether one entry of the comma-separated LIST is there for this text, as
/// `one` decides, and none that is turned around.
fn listed(list: &[u8], one: impl Fn(&[u8]) -> bool) -> bool {
    let mut found = false;
    for entry in list.split(|b| *b == b',') {
        match entry.strip_prefix(b"!") {
            Some(entry) if one(entry) => return false,
            Some(_) => {}
            None => found |= one(entry),
        }
    }
    found
}

/// Whether the list is there for one of these texts, and turned around for
/// none of them.
pub fn any(list: &[u8], texts: &[Vec<u8>]) -> bool {
    listed(list, |entry| texts.iter().any(|text| matches(entry, text)))
}

pub fn list(list: &[u8], text: &[u8]) -> bool {
    listed(list, |entry| matches(entry, text))
}

/// A host by its name, in any case. Clients have only addresses for names.
pub fn host(list: &[u8], name: &[u8]) -> bool {
    self::list(&list.to_ascii_lowercase(), &name.to_ascii_lowercase())
}

/// The address that this text is, in any of its forms: 2001:0DB8::0001 is 2001:db8::1.
fn single(text: &[u8]) -> Option<IpAddr> {
    let four = || bu_inet::inet_aton(text).map(IpAddr::V4);
    bu_inet::parse_ip(text).or_else(four)
}

/// An address by a network, by itself, or by its text and the wildcards.
pub fn address(list: &[u8], address: IpAddr) -> bool {
    let text = address.to_string();
    listed(list, |entry| match network(entry) {
        Some(Ok((base, bits))) => within(address, base, bits),
        _ => match single(entry) {
            Some(base) => base == address,
            None => matches(&entry.to_ascii_lowercase(), text.as_bytes()),
        },
    })
}

/// A client by its address or by its name. An entry that is turned around keeps out what either of
/// the two matches.
pub fn client(list: &[u8], name: Option<&[u8]>, ip: Option<IpAddr>) -> bool {
    let named = |entry: &[u8]| name.is_some_and(|name| host(entry, name));
    let one = |entry: &[u8]| ip.is_some_and(|ip| address(entry, ip)) || named(entry);
    listed(list, one)
}

/// An address by the networks of a certificate, which are all it can have.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn networks(list: &[u8], address: IpAddr) -> bool {
    let entries = list
        .split(|b| *b == b',')
        .map(|entry| match network(entry) {
            Some(found) => found,
            None => single(entry).map(|base| (base, 128)).ok_or(()),
        });
    // With one that is wrong, what the others were meant to say is not known.
    let entries: Result<Vec<_>, ()> = entries.collect();
    entries.is_ok_and(|all| {
        all.into_iter()
            .any(|(base, bits)| within(address, base, bits))
    })
}

/// Whether each entry is a network or an address.
pub fn are_networks(list: &[u8]) -> bool {
    list.split(|b| *b == b',')
        .all(|entry| match network(entry) {
            Some(found) => found.is_ok(),
            None => single(entry).is_some(),
        })
}

/// ADDRESS/BITS, or an error when the bits do not fit the address or leave a
/// part of it over. None for an entry without a slash.
fn network(entry: &[u8]) -> Option<Result<(IpAddr, u32), ()>> {
    let slash = entry.iter().position(|b| *b == b'/')?;
    let base = single(&entry[..slash]);
    let bits = std::str::from_utf8(&entry[slash + 1..])
        .ok()
        .filter(|t| t.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|t| t.parse::<u32>().ok());
    let (Some(base), Some(bits)) = (base, bits) else {
        return Some(Err(()));
    };
    let (value, width) = number(base);
    let fits = bits <= width && masked(value, width, bits) == value;
    Some(if fits { Ok((base, bits)) } else { Err(()) })
}
/// An address as a number, and its width in bits.
fn number(address: IpAddr) -> (u128, u32) {
    match address {
        IpAddr::V4(a) => (u32::from(a).into(), 32),
        IpAddr::V6(a) => (a.into(), 128),
    }
}
/// The first BITS of a number that is WIDTH bits wide.
fn masked(value: u128, width: u32, bits: u32) -> u128 {
    let rest = width - bits.min(width);
    value
        .checked_shr(rest)
        .unwrap_or(0)
        .checked_shl(rest)
        .unwrap_or(0)
}
/// The network of BITS bits that has this address.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn network_of(address: IpAddr, bits: u32) -> IpAddr {
    let (value, width) = number(address);
    let value = masked(value, width, bits);
    match address {
        IpAddr::V4(_) => IpAddr::V4((value as u32).into()),
        IpAddr::V6(_) => IpAddr::V6(value.into()),
    }
}
pub fn within(address: IpAddr, base: IpAddr, bits: u32) -> bool {
    let ((a, width), (b, other)) = (number(address), number(base));
    width == other && masked(a, width, bits) == masked(b, width, bits)
}

/// Whether each network in LIST is one.
pub fn networks_hold(list: &[u8]) -> bool {
    list.split(|b| *b == b',')
        .map(|entry| entry.strip_prefix(b"!").unwrap_or(entry))
        .all(|entry| !matches!(network(entry), Some(Err(()))))
}

/// USER@HOST, or USER for any host.
pub fn split(entry: &[u8]) -> (&[u8], Option<&[u8]>) {
    match entry.iter().rposition(|b| *b == b'@') {
        Some(at) => (&entry[..at], Some(&entry[at + 1..])),
        None => (entry, None),
    }
}

/// The files that a glob(7) pattern names, in order: none when nothing does.
/// A name that starts with a dot needs a pattern that does.
pub fn files(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().as_bytes();
        if !name.iter().any(|b| b"*?[".contains(b)) {
            for path in &mut found {
                path.push(part);
            }
            continue;
        }
        let mut deeper = Vec::new();
        for path in found {
            let names = fs::read_dir(&path).into_iter().flatten().flatten();
            deeper.extend(names.map(|entry| entry.file_name()).filter_map(|file| {
                let hidden = file.as_bytes().starts_with(b".") && !name.starts_with(b".");
                (!hidden && bu_netcfg::glob(name, file.as_bytes())).then(|| path.join(file))
            }));
        }
        found = deeper;
    }
    found.retain(|path| path.symlink_metadata().is_ok());
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each answer is the original's, from its -T -C and from logins to it.
    #[test]
    fn lists_match_as_in_the_original() {
        for (entries, text, found) in [
            ("bob", "bob", true),
            ("bob", "BOB", false),
            ("b?b", "bob", true),
            ("al,b*", "bob", true),
            ("bob,", "bob", true),
            ("!al", "bob", false),
            ("*,!bob", "bob", false),
            ("!bob,*", "bob", false),
            ("!bob,*", "al", true),
            ("*a*b*c", "xxaxxbxxbxxc", true),
            ("*a*b*c", "xxaxxbxxbxxcd", false),
        ] {
            assert_eq!(
                list(entries.as_bytes(), text.as_bytes()),
                found,
                "{entries} {text}"
            );
        }
        for (entries, text, found) in [
            ("10.0.0.0/8,192.168.0.0/16", "10.1.1.1", true),
            ("192.168.0.0/16,!192.168.1.1", "192.168.1.1", false),
            ("!10.0.0.0/8", "127.0.0.1", false),
            ("10.0.0.*", "10.0.0.1", true),
            ("10.1.1.1", "::ffff:10.1.1.1", false),
            ("::1/128", "::1", true),
            ("0.0.0.0/0", "9.9.9.9", true),
            ("0.0.0.0/0", "::1", false),
            (
                "2001:0db8:0000:0000:0000:0000:0000:0001",
                "2001:db8::1",
                true,
            ),
            ("2001:0DB8::1", "2001:db8::1", true),
            ("*,!2001:0db8::0001", "2001:db8::1", false),
            ("::ffff:a01:101", "::ffff:10.1.1.1", true),
            ("::ffff:10.1.1.1", "10.1.1.1", false),
            ("10.1.257", "10.1.1.1", true),
            ("010.1.1.1", "10.1.1.1", false),
        ] {
            let client = text.parse().unwrap();
            assert_eq!(
                address(entries.as_bytes(), client),
                found,
                "{entries} {text}"
            );
        }
        for wrong in [
            "10.0.0.0/33",
            "10.0.0.1/8",
            "::1/64",
            "x/8",
            "10.0.0.0/",
            "10.0.0.0/+8",
        ] {
            assert!(!networks_hold(wrong.as_bytes()), "{wrong}");
        }
        assert!(networks_hold(b"10.0.0.0/8,!1.2.3.4,x"));
        assert!(host(b"*.Example", b"h.example"));
        for (entries, found) in [
            ("NAMEB.example", true),
            ("10.0.0.0/8", true),
            ("!nameb.example,10.*", false),
            ("!10.0.0.2,nameb*", false),
            ("other.example", false),
        ] {
            let ip = "10.0.0.2".parse().ok();
            assert_eq!(
                client(entries.as_bytes(), Some(b"nameb.example"), ip),
                found,
                "{entries}"
            );
        }
    }

    #[test]
    fn globs_name_files_in_order() {
        let dir = std::env::temp_dir().join(format!("bu-ssh-globs-{}", std::process::id()));
        fs::create_dir_all(dir.join("a")).unwrap();
        for name in ["20.conf", "10.conf", ".x.conf", "a/30.conf"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let names = |pattern: &str| -> Vec<String> {
            let found = files(&dir.join(pattern));
            let short = found.iter().map(|f| f.strip_prefix(&dir).unwrap());
            short.map(|f| f.display().to_string()).collect()
        };
        assert_eq!(names("*.conf"), ["10.conf", "20.conf"]);
        assert_eq!(names("[2-9]0.conf"), ["20.conf"]);
        assert_eq!(names("*/*.conf"), ["a/30.conf"]);
        assert_eq!(names(".*.conf"), [".x.conf"]);
        assert_eq!(names("20.conf"), ["20.conf"]);
        assert!(names("none.conf").is_empty() && names("none/*").is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
