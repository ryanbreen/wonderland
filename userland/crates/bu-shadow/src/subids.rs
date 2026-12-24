//! Changes to the subordinate IDs of a user in subuid(5) and subgid(5). A line
//! that does not change keeps its bytes, whatever it holds.
use super::*;

/// The files, with the options of usermod(8) that change them.
pub const FILES: [(&str, &str, &str); 2] = [
    ("subuid", "add-subuids", "del-subuids"),
    ("subgid", "add-subgids", "del-subgids"),
];

/// The owner, the first ID, and the number of IDs of a line.
fn range(line: &[u8]) -> Option<(&[u8], u64, u64)> {
    let fields: Vec<_> = line.split(|b| *b == b':').collect();
    let [owner, first, count] = fields[..] else {
        return None;
    };
    let count = parse::id(count).filter(|n| *n > 0)?;
    Some((owner, parse::id(first)?.into(), count.into()))
}
fn ranges(text: &[u8]) -> impl Iterator<Item = (&[u8], u64, u64)> {
    text.split(|b| *b == b'\n').filter_map(range)
}

/// Whether a user has any IDs.
pub fn has(text: &[u8], user: &[u8]) -> bool {
    ranges(text).any(|(owner, ..)| owner == user)
}

/// The first ID of the first free range of `count` IDs.
pub fn free(text: &[u8], (min, max): (u32, u32), count: u32) -> Option<u64> {
    let mut held: Vec<_> = ranges(text).map(|(_, first, n)| (first, n)).collect();
    held.sort_unstable();
    let mut at = u64::from(min);
    for (first, n) in held {
        if at + u64::from(count) <= first {
            break;
        }
        at = at.max(first + n);
    }
    (at + u64::from(count) <= u64::from(max) + 1).then_some(at)
}

/// Give a user the IDs from `first` to `last`, unless the user has all of them.
pub fn give(text: &mut Vec<u8>, user: &[u8], (first, last): (u64, u64)) {
    let own = ranges(text).filter(|(owner, ..)| *owner == user);
    let mut held: Vec<_> = own.map(|(_, first, n)| (first, n)).collect();
    held.sort_unstable();
    let mut at = first;
    for (start, n) in held {
        if start <= at {
            at = at.max(start + n);
        }
    }
    if at > last {
        return;
    }
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend(line(user, first, last - first + 1));
}
fn line(user: &[u8], first: u64, count: u64) -> Vec<u8> {
    [user, format!(":{first}:{count}\n").as_bytes()].concat()
}

/// Take the IDs from `first` to `last` from a user, who keeps the others. What
/// is left behind them of a range that they split goes to the end, as in the
/// original.
pub fn take(text: &mut Vec<u8>, user: &[u8], (first, last): (u64, u64)) {
    let mut out = Vec::new();
    let mut behind = Vec::new();
    for whole in text.split_inclusive(|b| *b == b'\n') {
        match range(whole.strip_suffix(b"\n").unwrap_or(whole)) {
            Some((owner, start, n)) if owner == user && start <= last && first < start + n => {
                if start < first {
                    out.extend(line(user, start, first - start));
                }
                if last + 1 < start + n {
                    behind.extend(line(user, last + 1, start + n - last - 1));
                }
            }
            _ => out.extend(whole),
        }
    }
    if !behind.is_empty() && !out.is_empty() && !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    out.extend(behind);
    *text = out;
}

/// Take every range from a user.
pub fn clear(text: &mut Vec<u8>, user: &[u8]) {
    take(text, user, (0, u64::MAX - 1));
}

/// The IDs that `FIRST-LAST` names.
pub fn parse(value: &[u8]) -> Option<(u64, u64)> {
    let dash = value.iter().position(|b| *b == b'-')?;
    let ends = (parse::id(&value[..dash])?, parse::id(&value[dash + 1..])?);
    (ends.0 <= ends.1).then_some((ends.0.into(), ends.1.into()))
}

#[test]
fn ranges_are_given_and_taken() {
    let mut text = b"# kept\nb:100000:65536\na:300000:10\n\xff:1\na:400000:5".to_vec();
    assert_eq!(free(&text, (100_000, 600_100_000), 65536), Some(165_536));
    assert_eq!(free(&text, (100_000, 170_000), 65536), None);
    give(&mut text, b"a", (300_002, 300_005));
    assert!(text.ends_with(b"\na:400000:5"), "the user has those");
    give(&mut text, b"a", (400_004, 400_005));
    take(&mut text, b"a", (300_003, 300_004));
    let wanted =
        b"# kept\nb:100000:65536\na:300000:3\n\xff:1\na:400000:5\na:400004:2\na:300005:5\n";
    assert_eq!(text, wanted);
    clear(&mut text, b"a");
    assert_eq!(text, b"# kept\nb:100000:65536\n\xff:1\n");
    assert_eq!(parse(b"5-7"), Some((5, 7)));
    assert!(
        [&b"7-5"[..], b"5", b"-7", b"5-x"]
            .iter()
            .all(|v| parse(v).is_none())
    );
}
