//! The forms that lines of the logs have.
use bu_time::Zone;

/// The boot in the first line of a log that blogd keeps.
pub fn boot(line: &[u8]) -> Option<&str> {
    let fields = line.strip_prefix(crate::HEADER)?.split(|&b| b == b' ');
    let id = fields
        .into_iter()
        .find_map(|field| field.strip_prefix(b"boot="))?;
    let id = std::str::from_utf8(id).ok()?;
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(good)).then_some(id)
}

/// The time of the lines that follow.
pub fn mark(line: &[u8]) -> Option<i64> {
    let (at, rest) = iso(line.strip_prefix(b"[time] ")?)?;
    rest.is_empty().then_some(at)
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

/// A time like 2026-12-30T00:20:05.123456+01:00 or 2026-12-30T00:20:05Z, in microseconds, and the
/// text after it.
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
    let mut at = seconds(date, clock(&text[11..19])?) * 1_000_000;
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix(b".") {
        let count = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
        let digits = &fraction[..count.min(6)];
        at += number(digits)? * 10_i64.pow(6 - digits.len() as u32);
        rest = &fraction[count..];
    }
    match rest.split_first()? {
        (b'Z', rest) => Some((at, rest)),
        (sign @ (b'+' | b'-'), rest) if rest.len() >= 5 && rest[2] == b':' => {
            let offset = number(&rest[..2])? * 3600 + number(&rest[3..5])? * 60;
            let offset = if *sign == b'-' { -offset } else { offset };
            Some((at - offset * 1_000_000, &rest[5..]))
        }
        _ => None,
    }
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

/// A line of init: milliseconds since the start, its name, and the text.
pub fn init(line: &[u8]) -> &[u8] {
    let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
    line[digits..].strip_prefix(b" [init] ").unwrap_or(line)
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

/// A line of the system log.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    pub at: Option<i64>,
    pub priority: Option<u8>,
    pub host: Option<Vec<u8>>,
    pub tag: Vec<u8>,
    pub pid: Option<u32>,
    pub text: Vec<u8>,
    /// A program wrote it there itself, and not syslogd.
    pub signed: bool,
}

/// NAME[PID] at the front, up to `end`.
fn sender<'a>(text: &'a [u8], end: &[u8]) -> Option<(&'a [u8], Option<u32>, &'a [u8])> {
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

/// Take a line of syslogd apart, with the time when the file was last changed for the year that
/// the older form leaves out. What has no known form is the text.
pub fn system(line: &[u8], zone: &Zone, changed: i64) -> Found {
    modern(line)
        .or_else(|| older(line, zone, changed))
        .or_else(|| signed(line))
        .unwrap_or_else(|| Found {
            text: line.into(),
            ..Found::default()
        })
}

/// RFC 5424, as the file /var/log/messages has it.
fn modern(line: &[u8]) -> Option<Found> {
    let rest = line.strip_prefix(b"<")?;
    let close = rest.iter().position(|&b| b == b'>').filter(|&n| n <= 3)?;
    let priority = number(&rest[..close]).filter(|&n| n < 192)? as u8;
    let mut fields = rest[close + 1..]
        .strip_prefix(b"1 ")?
        .splitn(7, |&b| b == b' ');
    let (at, after) = iso(fields.next()?)?;
    let field = |field: &[u8]| Some(field.to_vec()).filter(|field| field != b"-");
    let host = field(fields.next()?);
    let tag = field(fields.next()?).unwrap_or_default();
    let pid = number(fields.next()?).and_then(|pid| pid.try_into().ok());
    let (_, data) = (fields.next()?, fields.next()?);
    let text = fields.next().unwrap_or_default();
    (after.is_empty() && data == b"-").then(|| Found {
        at: Some(at),
        priority: Some(priority),
        host,
        tag,
        pid,
        text: text.into(),
        signed: false,
    })
}

/// `Dec 29 19:21:53 host cron[28]: text`, in the time of this zone.
fn older(line: &[u8], zone: &Zone, changed: i64) -> Option<Found> {
    const MONTHS: &[u8] = b"JanFebMarAprMayJunJulAugSepOctNovDec";
    let good = line.len() > 16 && line[3] == b' ' && line[6] == b' ' && line[15] == b' ';
    good.then_some(())?;
    let month = MONTHS.chunks(3).position(|name| name == &line[..3])? as i64 + 1;
    let day = number(line[4..6].trim_ascii_start())?;
    let time = clock(&line[7..15])?;
    // The latest year in which it was before the file's last change.
    let changed = changed / 1_000_000;
    let mut near = 0;
    let year = 1970 + changed.div_euclid(31_556_952) + 1;
    let at = (0..3).find_map(|back| {
        let at = zone
            .told(seconds([year - back, month, day], time), None, &mut near)
            .ok()?;
        (at <= changed + 86400).then_some(at)
    })?;
    let rest = &line[16..];
    let host = rest.iter().position(|&b| b == b' ')?;
    let (host, text) = (&rest[..host], &rest[host + 1..]);
    let (tag, pid, text) = sender(text, b":").unwrap_or((b"", None, text));
    Some(Found {
        at: Some(at * 1_000_000),
        host: Some(host.into()),
        tag: tag.into(),
        pid,
        text: text.strip_prefix(b" ").unwrap_or(text).into(),
        ..Found::default()
    })
}

/// `2026-12-30T00:21:54Z sshd[49] user=...`, as sshd, sudo, and login write it to auth.log.
fn signed(line: &[u8]) -> Option<Found> {
    let (at, rest) = iso(line)?;
    let (tag, pid, text) = sender(rest.strip_prefix(b" ")?, b" ")?;
    Some(Found {
        at: Some(at),
        // LOG_AUTHPRIV and LOG_INFO: what that file is for.
        priority: Some(10 << 3 | 6),
        tag: tag.into(),
        pid,
        text: text.into(),
        signed: true,
        ..Found::default()
    })
}
