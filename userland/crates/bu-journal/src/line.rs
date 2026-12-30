//! The forms that lines of the logs have.

/// The boot in the first line of a log that blogd keeps.
pub fn boot(line: &[u8]) -> Option<&str> {
    let fields = line.strip_prefix(crate::HEADER)?.split(|&b| b == b' ');
    let id = fields
        .into_iter()
        .find_map(|field| field.strip_prefix(b"boot="))?;
    std::str::from_utf8(id).ok().filter(|id| is_id(id))
}

/// Whether this can be the identifier of a start of the system.
pub fn is_id(id: &str) -> bool {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    (2..=64).contains(&id.len()) && id.bytes().all(good)
}

/// The time of the lines that follow, and the microseconds since the start of the system. An older blogd leaves the
/// second out.
pub fn mark(line: &[u8]) -> Option<(i64, Option<i64>)> {
    let (at, rest) = iso(line.strip_prefix(b"[time] ")?)?;
    if rest.is_empty() {
        return Some((at, None));
    }
    let (seconds, micros) = std::str::from_utf8(rest.strip_prefix(b" ")?)
        .ok()?
        .split_once('.')?;
    let micros = number(micros.as_bytes()).filter(|_| micros.len() == 6)?;
    Some((
        at,
        Some(number(seconds.as_bytes())?.checked_mul(1_000_000)? + micros),
    ))
}

/// Seconds since 1970 of a time in UTC.
fn seconds(date: [i64; 3], time: [i64; 3]) -> i64 {
    // Years that begin in March have their leap day last, and 400 of them have 146097 days.
    let [year, month, day] = date;
    let year = year - i64::from(month < 3);
    let days = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + days;
    (days - 719_468) * 86400 + time[0] * 3600 + time[1] * 60 + time[2]
}

fn number(digits: &[u8]) -> Option<i64> {
    let good = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits)
        .ok()
        .filter(|_| good)?
        .parse()
        .ok()
}

/// Hours, minutes, and seconds as 19:21:53.
fn clock(text: &[u8]) -> Option<[i64; 3]> {
    let good = text.len() == 8 && text[2] == b':' && text[5] == b':';
    let part = |at: usize, most| number(&text[at..at + 2]).filter(|&n| n <= most);
    good.then_some(())?;
    Some([part(0, 23)?, part(3, 59)?, part(6, 60)?])
}

/// A time like 2026-12-30T00:20:05Z, in microseconds, and the text after it.
fn iso(text: &[u8]) -> Option<(i64, &[u8])> {
    if text.len() < 20 || text[4] != b'-' || text[7] != b'-' || text[10] != b'T' {
        return None;
    }
    let date = [
        number(&text[..4])?,
        number(&text[5..7])?,
        number(&text[8..10])?,
    ];
    if !(1..=12).contains(&date[1]) || !(1..=31).contains(&date[2]) {
        return None;
    }
    let at = seconds(date, clock(&text[11..19])?) * 1_000_000;
    Some((at, text[19..].strip_prefix(b"Z")?))
}

/// The level that the kernel gave a message, and the message. One without a level is a warning, as
/// for dmesg.
pub fn kernel(line: &[u8]) -> (u8, &[u8]) {
    let text = line.strip_prefix(b"[kernel]").unwrap_or(line);
    let text = text.strip_prefix(b" ").unwrap_or(text);
    let levels: [(&[u8], u8); 5] = [
        (b"[ERROR] ", 3),
        (b"[ WARN] ", 4),
        (b"[ INFO] ", 6),
        (b"[DEBUG] ", 7),
        (b"[TRACE] ", 7),
    ];
    let level = levels
        .iter()
        .find_map(|(word, level)| Some((*level, text.strip_prefix(*word)?)));
    level.unwrap_or((4, text))
}

/// A line of init: milliseconds since the start, its name, and the text. The result has microseconds.
pub fn init(line: &[u8]) -> (Option<i64>, &[u8]) {
    let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
    match line[digits..].strip_prefix(b" [init] ") {
        Some(text) => (
            number(&line[..digits]).and_then(|ms| ms.checked_mul(1000)),
            text,
        ),
        None => (None, line),
    }
}

/// What a service wrote to its standard output or error.
pub fn service(line: &[u8]) -> &[u8] {
    let kinds: [&[u8]; 2] = [b"[stdout] ", b"[stderr] "];
    let bare = kinds.iter().find_map(|kind| line.strip_prefix(*kind));
    bare.unwrap_or(if line == b"[stdout]" || line == b"[stderr]" {
        b""
    } else {
        line
    })
}

/// NAME[PID] at the front, up to `end`.
pub fn sender<'a>(text: &'a [u8], end: &[u8]) -> Option<(&'a [u8], Option<u32>, &'a [u8])> {
    let length = text.iter().position(|b| b"[: ".contains(b))?;
    let (tag, mut rest) = text.split_at(length);
    let mut pid = None;
    if let Some(inner) = rest.strip_prefix(b"[") {
        let close = inner.iter().position(|&b| b == b']')?;
        pid = Some(number(&inner[..close])?.try_into().ok()?);
        rest = &inner[close + 1..];
    }
    let rest = rest.strip_prefix(end)?;
    (!tag.is_empty()).then_some((tag, pid, rest))
}
