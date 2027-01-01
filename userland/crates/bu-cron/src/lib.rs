//! crontab(5) records, personal and system. Each job sees only preceding assignments.
#![forbid(unsafe_code)]
pub mod anacron;
pub mod mail;
pub mod rotate;
pub mod spool;
use bu_time::{Timestamp, Zone};
use std::io;
/// Assignments in the order of the table, which a job's mail repeats.
#[derive(Clone, Default)]
pub struct Env(Vec<(Vec<u8>, Vec<u8>)>);
impl Env {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, name: &[u8]) -> Option<&Vec<u8>> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
    /// A second assignment replaces the value in the first one's place.
    pub fn insert(&mut self, name: Vec<u8>, value: Vec<u8>) {
        match self.0.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = value,
            None => self.0.push((name, value)),
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.0.iter().map(|(k, v)| (k.as_slice(), v.as_slice()))
    }
}
/// Why a table was refused, and the line that the reference names.
#[derive(Debug)]
pub struct Fault {
    pub line: usize,
    pub reason: &'static str,
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid crontab: line {}: {}", self.line, self.reason)
    }
}
impl std::error::Error for Fault {}
pub const NO_NEWLINE: &str = "missing newline before EOF";
fn fault(line: usize, reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, Fault { line, reason })
}
pub struct Job {
    pub env: Env,
    /// The account that a system table names, empty in a personal table.
    pub user: Vec<u8>,
    pub command: Vec<u8>,
    pub input: Vec<u8>,
    /// The command as its line gives it.
    pub text: Vec<u8>,
    /// The fields that start with an asterisk, from bit 0: minute, hour, day of the
    /// month, and day of the week. Bit 5 stands for a minus sign before the line.
    pub stars: u8,
    calendar: Option<Calendar>,
    zone: Zone,
}
struct Calendar {
    bits: [u64; 5],
    either: bool,
    fixed: bool,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid crontab")
}
fn value(s: &[u8], field: usize) -> Option<u8> {
    let names: &[u8] = match field {
        3 => b"janfebmaraprmayjunjulaugsepoctnovdec",
        4 => b"sunmontuewedthufrisat",
        _ => b"",
    };
    if let Some(i) = names.chunks(3).position(|n| n.eq_ignore_ascii_case(s)) {
        return Some(i as u8 + u8::from(field == 3));
    }
    if !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
const LIMITS: [(u8, u8); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];
/// A number that differs in every bit from its neighbor's: Steele, Lea, and Flood's SplitMix64.
pub fn mixed(n: u64) -> u64 {
    let n = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    n ^ (n >> 31)
}
/// cronie's `A~B`, one value of the range picked at random. Either end may be missing.
/// With a `seed` the same line and field pick the same value again.
fn pick(s: &[u8], field: usize, seed: Option<u64>) -> Option<u64> {
    let (min, max) = LIMITS[field];
    let i = s.iter().position(|&c| c == b'~')?;
    let end = |s: &[u8], none| {
        if s.is_empty() {
            Some(none)
        } else {
            value(s, field)
        }
    };
    let (start, end) = (end(&s[..i], min)?, end(&s[i + 1..], max)?);
    if start < min || end > max || start > end {
        return None;
    }
    let random = match seed {
        Some(seed) => mixed(seed ^ field as u64),
        None => {
            let mut random = [0; 8];
            bu_sys::random_bytes(&mut random).ok()?;
            u64::from_ne_bytes(random)
        }
    };
    let n = start + (random % u64::from(end - start + 1)) as u8;
    Some(1 << if field == 4 { n % 7 } else { n })
}
/// The minutes, hours, or days that a field names. A range that runs backward and
/// a step after a single number are accepted and match nothing, as Debian's cron
/// was seen to do, so that one such line does not stop the rest of a table.
fn mask(s: &[u8], field: usize, form: Form) -> Option<u64> {
    let (min, max) = LIMITS[field];
    let mut bits = 0;
    for (i, part) in s.split(|&c| c == b',').enumerate() {
        if let Form::Cronie { seed, .. } = form {
            if part.contains(&b'~') {
                bits |= pick(part, field, seed.map(|seed| seed ^ ((i as u64) << 8)))?;
                continue;
            }
        }
        let mut parts = part.split(|&c| c == b'/');
        let range = parts.next()?;
        let step = match parts.next() {
            None => 1,
            Some(s) => value(s, 0)?,
        };
        let single = !range.contains(&b'-') && range != b"*";
        let stepped = part.contains(&b'/');
        if step == 0 || parts.next().is_some() {
            return None;
        }
        let (start, end) = if range == b"*" {
            (min, max)
        } else if let Some(i) = range.iter().position(|&c| c == b'-') {
            (value(&range[..i], field)?, value(&range[i + 1..], field)?)
        } else {
            let n = value(range, field)?;
            (n, n)
        };
        if start < min || end < min || start > max || end > max {
            return None;
        }
        if single && stepped {
            continue;
        }
        for n in (start..=end).step_by(step.into()) {
            bits |= 1 << if field == 4 { n % 7 } else { n };
        }
    }
    Some(bits)
}
fn token<'a>(line: &mut &'a [u8]) -> Option<&'a [u8]> {
    let i = line.iter().position(u8::is_ascii_whitespace)?;
    let word = &line[..i];
    *line = line[i..].trim_ascii_start();
    Some(word)
}
fn command(line: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut cmd = Vec::new();
    let mut stdin = Vec::new();
    let mut output = &mut cmd;
    let mut redirected = false;
    let mut it = line.iter().copied().peekable();
    while let Some(c) = it.next() {
        match c {
            b'\\' => {
                if it.peek() != Some(&b'%') {
                    output.push(c)
                }
                if let Some(next) = it.next() {
                    output.push(next)
                }
            }
            b'%' if !redirected => {
                redirected = true;
                output = &mut stdin
            }
            b'%' => output.push(b'\n'),
            _ => output.push(c),
        }
    }
    if !stdin.is_empty() && !stdin.ends_with(b"\n") {
        stdin.push(b'\n')
    }
    (cmd, stdin)
}
/// What crontab(1) says about a step that is longer than its field. The daemon says
/// nothing. `never` adds the fields that can never match, which the reference
/// accepts without a word.
pub fn warnings(data: &[u8], never: bool) -> Vec<String> {
    let mut out = Vec::new();
    for line in data.split(|&b| b == b'\n').map(<[u8]>::trim_ascii_start) {
        if line.is_empty() || matches!(line[0], b'#' | b'@') || assignment(line).is_some() {
            continue;
        }
        let fields = line
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty());
        for (field, word) in fields.take(5).enumerate() {
            for part in word.split(|&c| c == b',') {
                let step = part
                    .iter()
                    .position(|&c| c == b'/')
                    .and_then(|i| value(&part[i + 1..], 0));
                if let Some(n) = step.filter(|n| *n > LIMITS[field].1) {
                    out.push(format!(
                        "Warning: Step size {n} higher than possible maximum of {}",
                        LIMITS[field].1
                    ));
                }
                if never && mask(part, field, Form::Debian) == Some(0) {
                    out.push(format!(
                        "Warning: {} never matches, so its job never runs",
                        String::from_utf8_lossy(part)
                    ));
                }
            }
        }
    }
    out
}
type Pair<'a> = (&'a [u8], &'a [u8]);
/// `NAME = value`, with the matching quotes around the name or the value removed.
/// `Some(None)` is an assignment whose quotes do not match.
fn assignment(line: &[u8]) -> Option<Option<Pair<'_>>> {
    let i = line.iter().position(|&c| c == b'=')?;
    let quoted = |s: &[u8]| matches!(s.first(), Some(b'\'' | b'"'));
    let mut key = line[..i].trim_ascii_end();
    if key.len() > 2 && quoted(key) && key.last() == key.first() {
        key = &key[1..key.len() - 1];
    }
    if key.is_empty() || !key.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        return None;
    }
    let mut val = line[i + 1..].trim_ascii();
    if quoted(val) {
        if val.len() < 2 || val.last() != val.first() {
            return Some(None);
        }
        val = &val[1..val.len() - 1];
    }
    Some(Some((key, val)))
}
/// Whose tables are read: cronie also takes `A~B`, and a minus sign before a line that
/// keeps its command out of the log.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Debian,
    Cronie { quiet: bool, seed: Option<u64> },
}
fn entry(mut line: &[u8], env: &Env, system: bool, form: Form) -> Option<Job> {
    let quiet = matches!(form, Form::Cronie { quiet: true, .. }) && line.starts_with(b"-");
    if quiet {
        line = &line[1..];
    }
    let special = line.starts_with(b"@");
    // Each word stands for a table entry of its own, whatever its fields say here.
    let mut stars = match line.split(u8::is_ascii_whitespace).next()? {
        b"@hourly" => 2,
        b"@weekly" => 4,
        b"@monthly" | b"@yearly" | b"@annually" => 8,
        _ => 0,
    };
    let mut spec = if special {
        match token(&mut line)? {
            b"@reboot" => b"".as_slice(),
            b"@yearly" | b"@annually" => b"0 0 1 1 * ",
            b"@monthly" => b"0 0 1 * * ",
            b"@weekly" => b"0 0 * * 0 ",
            b"@daily" | b"@midnight" => b"0 0 * * * ",
            b"@hourly" => b"0 * * * * ",
            _ => return None,
        }
    } else {
        line
    };
    let calendar = if spec.is_empty() {
        None
    } else {
        let mut bits = [0; 5];
        let mut either = true;
        let mut fixed = true;
        for (i, slot) in bits.iter_mut().enumerate() {
            let word = token(&mut spec)?;
            if i < 2 && word.contains(&b'*') {
                fixed = false
            }
            if word.starts_with(b"*") {
                either &= i != 2 && i != 4;
                if !special {
                    stars |= [1, 2, 4, 0, 8][i];
                }
            }
            *slot = mask(word, i, form)?;
        }
        if !special {
            line = spec
        }
        Some(Calendar {
            bits,
            either,
            fixed,
        })
    };
    if quiet {
        stars |= 1 << 5;
    }
    let user = if system {
        token(&mut line)?.to_vec()
    } else {
        Vec::new()
    };
    let text = line.to_vec();
    let (command, input) = command(line);
    if command.is_empty() || command.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let zone = match env.get(b"CRON_TZ") {
        Some(tz) => Zone::load(Some(std::str::from_utf8(tz).ok()?)),
        None => Zone::load(std::env::var("TZ").ok().as_deref()),
    }
    .ok()?;
    Some(Job {
        env: env.clone(),
        user,
        calendar,
        command,
        input,
        text,
        stars,
        zone,
    })
}
/// A personal table: five fields or an @ name, and then the command.
pub fn parse(data: &[u8]) -> io::Result<Vec<Job>> {
    table(data, false, Check::Whole, &mut Vec::new())
}
/// A personal table that somebody installs. The reference also refuses one with an
/// address in MAILTO or MAILFROM that no mail would go to.
pub fn check(data: &[u8]) -> io::Result<()> {
    table(data, false, Check::Addresses, &mut Vec::new()).map(drop)
}
/// /etc/crontab and /etc/cron.d, whose lines name an account before the command.
pub fn parse_system(data: &[u8]) -> io::Result<Vec<Job>> {
    table(data, true, Check::Whole, &mut Vec::new())
}
/// The entries of a table of cronie's that may have mistakes, without the lines that
/// have them. With `quiet`, a minus sign may come before a line.
pub fn valid(data: &[u8], system: bool, quiet: bool) -> io::Result<Vec<Job>> {
    table(data, system, Check::Nothing(quiet, None), &mut Vec::new())
}
/// The same for the daemon, which reads a table again each minute: with the same `seed`, `A~B`
/// stays what it was. The lines that are left out are the second part.
pub fn valid_for(data: &[u8], system: bool, quiet: bool, seed: u64) -> io::Result<(Vec<Job>, Vec<Fault>)> {
    let mut faults = Vec::new();
    let jobs = table(data, system, Check::Nothing(quiet, Some(seed)), &mut faults)?;
    Ok((jobs, faults))
}
#[derive(Clone, Copy, PartialEq)]
enum Check {
    Nothing(bool, Option<u64>),
    Whole,
    Addresses,
}
fn table(data: &[u8], system: bool, check: Check, faults: &mut Vec<Fault>) -> io::Result<Vec<Job>> {
    let (strict, form) = match check {
        Check::Nothing(quiet, seed) => (false, Form::Cronie { quiet, seed }),
        _ => (true, Form::Debian),
    };
    if !data.is_empty() && !data.ends_with(b"\n") {
        if strict {
            return Err(fault(0, NO_NEWLINE));
        }
        faults.push(Fault { line: 0, reason: NO_NEWLINE });
    }
    let mut env = Env::new();
    let mut jobs = Vec::new();
    let mut size = 0usize;
    // A last line that nothing ends is no entry.
    let whole = data.iter().rposition(|&b| b == b'\n').unwrap_or(0);
    for (n, line) in data[..whole].split(|&b| b == b'\n').enumerate() {
        let line = line.trim_ascii_start();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        if strict && line.contains(&0) {
            return Err(fault(n + 1, "bad command"));
        }
        if let Some(pair) = assignment(line) {
            match pair {
                Some((b"MAILTO" | b"MAILFROM", val))
                    if check == Check::Addresses
                        && !val.trim_ascii().is_empty()
                        && !mail::safe(val) =>
                {
                    return Err(fault(n + 1, "unsafe mail"));
                }
                Some((key, val)) => env.insert(key.to_vec(), val.to_vec()),
                None if strict => return Err(fault(n + 1, "bad command")),
                None => faults.push(Fault { line: n + 1, reason: "bad quotes" }),
            }
            continue;
        }
        size += env
            .iter()
            .map(|(k, v)| 64 + k.len() + v.len())
            .sum::<usize>();
        if size > 4 * 1024 * 1024 || jobs.len() >= 1000 {
            return Err(fault(n + 1, "too many entries"));
        }
        let form = match form {
            Form::Cronie { quiet, seed } => Form::Cronie { quiet, seed: seed.map(|seed| mixed(seed ^ n as u64)) },
            form => form,
        };
        if let Some(job) = entry(line, &env, system, form) {
            jobs.push(job)
        } else if !strict {
            faults.push(Fault { line: n + 1, reason: "bad entry" });
        } else {
            let mut rest = line;
            // The reference counts the line of an unknown @ name one short.
            return Err(match token(&mut rest) {
                Some(word) if word.starts_with(b"@") && !SPECIAL.contains(&word) => {
                    fault(n, "bad time specifier")
                }
                _ => fault(n + 1, "bad command"),
            });
        }
    }
    Ok(jobs)
}
const SPECIAL: [&[u8]; 8] = [
    b"@reboot",
    b"@yearly",
    b"@annually",
    b"@monthly",
    b"@weekly",
    b"@daily",
    b"@midnight",
    b"@hourly",
];
impl Job {
    // cron(8) treats a wall-clock change under three hours specially
    // for fixed hours and minutes. An empty history is daemon startup.
    pub fn scheduled(&self, times: &[i64]) -> io::Result<bool> {
        let Some((&now, past)) = times.split_last() else {
            return Ok(self.reboot());
        };
        if past.is_empty() || !self.calendar.as_ref().is_some_and(|c| c.fixed) {
            return self.due(now);
        }
        let mut high = None::<i64>;
        for &t in past {
            let minute = self.local_minute(t)?;
            high = Some(match high {
                Some(last) if minute.abs_diff(last) < 180 => minute.max(last),
                _ => minute,
            });
        }
        let current = self.local_minute(now)?;
        let last = high.ok_or_else(invalid)?;
        if current.abs_diff(last) >= 180 {
            return self.due(now);
        }
        let utc = Zone::utc();
        for minute in last + 1..=current {
            if self.matches(&utc, minute * 60)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn local_minute(&self, t: i64) -> io::Result<i64> {
        let offset = self
            .zone
            .format(Timestamp::new(t, 0).map_err(|_| invalid())?, "%z")
            .map_err(|_| invalid())?;
        let n = offset.parse::<i64>().map_err(|_| invalid())?;
        Ok(t.div_euclid(60) + (n / 100) * 60 + n % 100)
    }
    /// Whether a minus sign keeps the command out of the log.
    pub fn quiet(&self) -> bool {
        self.stars & (1 << 5) != 0
    }
    pub fn reboot(&self) -> bool {
        self.calendar.is_none()
    }
    pub fn due(&self, seconds: i64) -> io::Result<bool> {
        self.matches(&self.zone, seconds)
    }
    fn matches(&self, zone: &Zone, seconds: i64) -> io::Result<bool> {
        Ok(self.wait(zone, seconds)? == Some(0))
    }
    /// 0 when the job is due, or else the minutes to pass before it can be, if the clock
    /// does not change on the way.
    fn wait(&self, zone: &Zone, seconds: i64) -> io::Result<Option<i64>> {
        let Some(c) = &self.calendar else {
            return Ok(None);
        };
        let date = zone
            .format(
                Timestamp::new(seconds, 0).map_err(|_| invalid())?,
                "%M %H %d %m %w",
            )
            .map_err(|_| invalid())?;
        let mut hits = [false; 5];
        let mut now = [0i64; 5];
        for (((hit, now), mask), v) in hits
            .iter_mut()
            .zip(&mut now)
            .zip(c.bits)
            .zip(date.split_ascii_whitespace())
        {
            let n = v.parse::<u8>().map_err(|_| invalid())?;
            *hit = mask & (1 << n) != 0;
            *now = n.into();
        }
        let [min, hour, dom, month, dow] = hits;
        let day = month && if c.either { dom || dow } else { dom && dow };
        Ok(Some(match (day, hour, min) {
            (true, true, true) => 0,
            (true, true, false) => 1,
            (true, ..) => 60 - now[0],
            _ => (24 - now[1]) * 60 - now[0],
        }))
    }
    /// Search actual minute boundaries so skipped wall times never fire.
    pub fn next_after(&self, seconds: i64, minutes: u32) -> io::Result<Option<i64>> {
        // A field such as 55/10 matches no time at all, and a search would go through years.
        if self.calendar.as_ref().is_none_or(|c| c.bits.contains(&0)) {
            return Ok(None);
        }
        let mut t = seconds
            .checked_sub(seconds.rem_euclid(60))
            .ok_or_else(invalid)?;
        let last = t.saturating_add(i64::from(minutes) * 60);
        t += 60;
        while t <= last {
            match self.wait(&self.zone, t)? {
                Some(0) => return Ok(Some(t)),
                Some(mut n) => {
                    // Where the clock changes on the way, go less far, down to the
                    // next minute, so that no time after the change is passed over.
                    let now = self.local_minute(t)?;
                    let after = |n| t.checked_add(n * 60).ok_or_else(invalid);
                    while n > 1 && self.local_minute(after(n)?)? != now + n {
                        n /= 2;
                    }
                    t = after(n)?;
                }
                None => break,
            }
        }
        Ok(None)
    }
}
