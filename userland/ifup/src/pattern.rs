//! The patterns for the names of devices: those of fnmatch(3) with the groups
//! of the Korn shell, as in `/!(lo|wl*)`. The other patterns of interfaces(5)
//! have no groups.

/// Whether the whole text fits.
pub fn fits(pattern: &[u8], text: &[u8]) -> bool {
    if let [kind @ (b'?' | b'*' | b'+' | b'@' | b'!'), b'(', rest @ ..] = pattern {
        if let Some((list, after)) = group(rest) {
            return some(*kind, &list, after, pattern, text);
        }
    }
    match (pattern, text) {
        ([], _) => text.is_empty(),
        ([b'*', rest @ ..], _) => (0..=text.len()).any(|n| fits(rest, &text[n..])),
        ([b'?', rest @ ..], [_, more @ ..]) => fits(rest, more),
        ([b'[', rest @ ..], [c, more @ ..]) => match set(rest, *c) {
            Some((good, rest)) => good && fits(rest, more),
            None => *c == b'[' && fits(rest, more),
        },
        ([b'\\', own, rest @ ..] | [own, rest @ ..], [c, more @ ..]) => {
            own == c && fits(rest, more)
        }
        _ => false,
    }
}
/// Whether a text starts with as many of a group's patterns as its kind allows,
/// and goes on as the rest of the pattern says.
fn some(kind: u8, list: &[&[u8]], after: &[u8], whole: &[u8], text: &[u8]) -> bool {
    let one = |part: &[u8]| list.iter().any(|p| fits(p, part));
    if matches!(kind, b'?' | b'*') && fits(after, text) {
        return true;
    }
    (0..=text.len()).any(|n| {
        let (part, rest) = text.split_at(n);
        match kind {
            b'!' => !one(part) && fits(after, rest),
            b'?' | b'@' => one(part) && fits(after, rest),
            _ => one(part) && (fits(after, rest) || n > 0 && fits(whole, rest)),
        }
    })
}
/// The patterns of a group whose parenthesis is open, and what follows it.
fn group(rest: &[u8]) -> Option<(Vec<&[u8]>, &[u8])> {
    let (mut list, mut start, mut depth, mut at) = (Vec::new(), 0, 0, 0);
    loop {
        match rest.get(at)? {
            b'\\' => at += 1,
            b'[' => {
                at = set(&rest[at + 1..], 0).map_or(at, |(_, more)| rest.len() - more.len() - 1)
            }
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b'|' if depth == 0 => {
                list.push(&rest[start..at]);
                start = at + 1;
            }
            b')' => {
                list.push(&rest[start..at]);
                return Some((list, &rest[at + 1..]));
            }
            _ => {}
        }
        at += 1;
    }
}
/// Whether a byte is in a set whose bracket is open, and what follows the set.
fn set(rest: &[u8], c: u8) -> Option<(bool, &[u8])> {
    let not = matches!(rest.first(), Some(b'!' | b'^'));
    let (mut at, mut found) = (usize::from(not), false);
    let first = at;
    loop {
        let own = match &rest[at.min(rest.len())..] {
            [] => return None,
            [b']', ..] if at > first => return Some((found != not, &rest[at + 1..])),
            [b'[', b':', more @ ..] => {
                let end = more.windows(2).position(|w| w == b":]")?;
                found |= class(&more[..end], c);
                at += end + 4;
                continue;
            }
            [b'\\', own, ..] => {
                at += 1;
                *own
            }
            [own, ..] => *own,
        };
        at += 1;
        let last = match rest[at..] {
            [b'-', last, ..] if last != b']' => {
                at += 2;
                last
            }
            _ => own,
        };
        found |= (own..=last).contains(&c);
    }
}
fn class(name: &[u8], c: u8) -> bool {
    match name {
        b"alnum" => c.is_ascii_alphanumeric(),
        b"alpha" => c.is_ascii_alphabetic(),
        b"digit" => c.is_ascii_digit(),
        b"lower" => c.is_ascii_lowercase(),
        b"upper" => c.is_ascii_uppercase(),
        b"punct" => c.is_ascii_punctuation(),
        b"xdigit" => c.is_ascii_hexdigit(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_and_groups_choose_devices() {
        for (pattern, good, bad) in [
            ("en*", "enp1s0", "eth0"),
            ("eth[0-3]", "eth2", "eth4"),
            ("eth[!0]", "eth1", "eth0"),
            ("eth[[:digit:]x]", "ethx", "etha"),
            ("!(lo|wl*)", "eth0", "wlan0"),
            ("@(eth|en)*", "enp1s0", "wlan0"),
            ("+(e|t|h)[01]", "eth1", "0"),
            ("eth?(1)0", "eth0", "eth20"),
            ("*(e|t|h|0)", "eth0", "eth1"),
            ("@(e@(th|n)0|x)", "en0", "e0"),
            ("\\e*0", "eth0", "\\e0"),
            ("@(eth", "@(eth", "eth"),
            ("a[b", "a[b", "ab"),
        ] {
            assert!(
                fits(pattern.as_bytes(), good.as_bytes()),
                "{pattern} {good}"
            );
            assert!(!fits(pattern.as_bytes(), bad.as_bytes()), "{pattern} {bad}");
        }
    }
}
