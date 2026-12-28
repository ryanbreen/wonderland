//! Sizes and times, as "Configuration file measurement units" of the documentation has them.
use std::time::Duration;

/// Bytes, or with k or m at the end, 1024 of them, and so on.
pub fn size(word: &[u8]) -> Option<u64> {
    let has_g = matches!(word.last(), Some(b'g' | b'G'));
    offset(word).filter(|_| !has_g)
}
/// The same for the few directives that take g as well. They are about whole files and disks.
pub fn offset(word: &[u8]) -> Option<u64> {
    let (digits, factor) = match word.split_last()? {
        (b'k' | b'K', digits) => (digits, 1 << 10),
        (b'm' | b'M', digits) => (digits, 1 << 20),
        (b'g' | b'G', digits) => (digits, 1 << 30),
        _ => (word, 1),
    };
    let size = number(digits)?.checked_mul(factor)?;
    i64::try_from(size).ok().map(|_| size)
}
pub fn number(word: &[u8]) -> Option<u64> {
    if word.is_empty() || !word.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// A time of one or more parts, the greatest unit first, each of them once at most. A number
/// without a unit is seconds.
pub fn time(word: &[u8]) -> Option<Duration> {
    // Years and months are 365 and 30 days long.
    const UNITS: [(&str, u64); 8] = [
        ("y", 31_536_000_000),
        ("M", 2_592_000_000),
        ("w", 604_800_000),
        ("d", 86_400_000),
        ("h", 3_600_000),
        ("m", 60_000),
        ("s", 1000),
        ("ms", 1),
    ];
    let mut rest = word;
    let (mut next, mut total) = (0, 0u64);
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let value = number(&rest[..digits])?;
        rest = &rest[digits..];
        let unit = rest
            .iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count();
        let name = std::str::from_utf8(&rest[..unit]).ok()?;
        rest = &rest[unit..];
        let place = match name {
            "" if rest.is_empty() => 6,
            "" => return None,
            name => UNITS.iter().position(|(known, _)| *known == name)?,
        };
        if place < next {
            return None;
        }
        next = place + 1;
        total = total.checked_add(value.checked_mul(UNITS[place].1)?)?;
        rest = rest.trim_ascii_start();
    }
    i64::try_from(total)
        .ok()
        .map(|_| Duration::from_millis(total))
}
/// The same in whole seconds, for what counts them.
pub fn seconds(word: &[u8]) -> Option<i64> {
    let time = time(word)?;
    let is_whole = !word.ends_with(b"ms") && time.subsec_millis() == 0;
    is_whole.then_some(time.as_secs() as i64)
}

#[test]
fn units() {
    let ms = |text: &str| time(text.as_bytes()).map(|time| time.as_millis());
    assert_eq!(ms("1d 2h"), Some(93_600_000));
    assert_eq!(ms("1m30s"), Some(90_000));
    assert_eq!(ms("5"), Some(5000));
    assert_eq!(ms("1h 5"), Some(3_605_000));
    assert_eq!(ms("10ms"), Some(10));
    for wrong in ["", "5x", "-1", "1s1m", "1s1s", "5 5", "99999999999y"] {
        assert_eq!(ms(wrong), None, "{wrong}");
    }
    assert_eq!(
        (offset(b"5g"), offset(b"1G")),
        (Some(5 << 30), Some(1 << 30))
    );
    assert_eq!((size(b"8K"), offset(b"8K")), (Some(8192), Some(8192)));
    assert_eq!((size(b"5g"), size(b"1G")), (None, None));
    for wrong in [&b""[..], b"k", b"-1", b"5x", b"99999999999g"] {
        assert_eq!(offset(wrong), None);
    }
}
