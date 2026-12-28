//! The names of the real-time signals, signal(7): RTMIN, RTMIN+N, RTMAX-N, and RTMAX.
use std::ops::RangeInclusive;

/// The numbers from SIGRTMIN to SIGRTMAX. On Linux they are those of Debian's C library.
/// The one linked here can keep more of them for itself, and a name has to mean the same
/// signal to every program.
#[cfg(target_os = "linux")]
pub fn range() -> RangeInclusive<i32> {
    34..=64
}
#[cfg(not(target_os = "linux"))]
pub fn range() -> RangeInclusive<i32> {
    crate::signal::real_time()
}

/// Every signal that a program can mask or ignore, each in its bit of a mask. On Linux, Debian's
/// C library keeps 32 and 33 for itself.
pub fn every() -> std::io::Result<u64> {
    #[cfg(target_os = "linux")]
    return Ok(!(0b11 << 31));
    #[cfg(not(target_os = "linux"))]
    crate::screen::signal_mask()
}

/// The number of a name in capitals, without SIG.
pub fn number(name: &str) -> Option<i32> {
    let distance = |rest: &str, sign| match rest.strip_prefix(sign) {
        None => rest.is_empty().then_some(0),
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => digits.parse::<i32>().ok(),
        Some(_) => None,
    };
    let range = range();
    let number = match name.strip_prefix("RTMIN") {
        Some(rest) => range.start().checked_add(distance(rest, '+')?)?,
        None => range.end().checked_sub(distance(name.strip_prefix("RTMAX")?, '-')?)?,
    };
    range.contains(&number).then_some(number)
}

/// The name of a number, from the nearer end.
pub fn name(number: i32) -> Option<String> {
    let range = range();
    let (first, last) = (*range.start(), *range.end());
    range.contains(&number).then(|| match (number - first, last - number) {
        (0, _) => "RTMIN".into(),
        (_, 0) => "RTMAX".into(),
        (up, _) if up <= (last - first) / 2 => format!("RTMIN+{up}"),
        (_, down) => format!("RTMAX-{down}"),
    })
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn names_count_from_both_ends() {
    for (text, want) in [("RTMIN", 34), ("RTMIN+15", 49), ("RTMAX-14", 50), ("RTMAX", 64)] {
        assert_eq!((number(text), name(want).as_deref()), (Some(want), Some(text)));
    }
    assert_eq!((number("RTMIN+02"), number("RTMIN+30"), number("RTMAX-30")), (Some(36), Some(64), Some(34)));
    for text in ["", "RT", "RTMIN+", "RTMIN-1", "RTMIN+31", "RTMAX-31", "RTMAX+1", "RTMIN+ 2", "RTMIN+-1"] {
        assert_eq!(number(text), None, "{text}");
    }
    assert_eq!((name(33), name(65)), (None, None));
}
