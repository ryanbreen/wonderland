//! RFC 8536 §3.3. Footer dates are in the wall time immediately before
//! each change, even when the source names a universal or standard clock.
use super::*;

fn spec(k: &Kind, default_offset: Option<i64>) -> Option<String> {
    let name = std::str::from_utf8(&k.name).ok()?;
    // The reference takes a name of any length, though POSIX wants three
    // characters or more.
    if name.is_empty()
        || name.bytes().any(|b| b.is_ascii_control() || b == b'>')
        || k.offset.abs() > DAY
    {
        return None;
    }
    let n = if name.bytes().all(|b| b.is_ascii_alphabetic()) {
        name.to_owned()
    } else {
        format!("<{name}>")
    };
    if Some(k.offset) == default_offset {
        Some(n)
    } else {
        Some(format!("{n}{}", signed(-k.offset)))
    }
}
pub(super) fn fixed(k: &Kind) -> Option<String> {
    let text = spec(k, None)?;
    if k.dst {
        // RFC 8536 §3.3.1 allows year-round daylight time. Use the
        // same offset for both types so the two boundaries coincide.
        Some(format!("{text}{text},0/0,J365/24"))
    } else {
        Some(text)
    }
}
fn signed(s: i64) -> String {
    let t = hms(s, ":");
    format!(
        "{}{}",
        if s < 0 { "-" } else { "" },
        t.strip_prefix('0').unwrap_or(&t)
    )
}
fn date(when: When, base: i64, before: i64, moved: &mut bool) -> Option<String> {
    let mut time = when.time + before - when.subtract(base, before - base);
    let m = when.month;
    let day = match when.on {
        On::Last(d) => format!("M{m}.5.{d}"),
        On::Relative(n, d, dir) => {
            // Shift an arbitrary seven-day window to a POSIX week.
            let start = if dir > 0 { n } else { n - 6 };
            let week = ((start - 1).div_euclid(7) + 1).clamp(1, 4);
            let delta = start - (week - 1) * 7 - 1;
            time += delta * DAY;
            *moved |= delta != 0;
            format!("M{m}.{week}.{}", (d - delta).rem_euclid(7))
        }
        On::Exact(n) => format!("J{}", 1 + (midnight(1970, m, n) / DAY)),
    };
    if time.abs() >= 168 * 3600 {
        return None;
    }
    // The default applies to wall time, after any clock or date shift.
    if time == 2 * 3600 {
        Some(day)
    } else {
        Some(format!("{day}/{}", signed(time)))
    }
}
/// The text, when the rules last had an exception, and whether a weekday moved.
pub(super) fn footer(era: &Era, rules: &[Rule]) -> Option<(String, i64, bool)> {
    let active: Vec<_> = rules.iter().filter(|r| r.to == i64::MAX).collect();
    if active.len() != 2 {
        return None;
    }
    let end = active.iter().find(|r| !r.save.dst)?;
    let start = active.iter().find(|r| r.save.dst)?;
    let std = era.kind(&end.save);
    let dst = era.kind(&start.save);
    let mut moved = false;
    let text = format!(
        "{}{},{},{}",
        spec(&std, None)?,
        spec(&dst, Some(std.offset + 3600))?,
        date(start.when, era.base, std.offset, &mut moved)?,
        date(end.when, era.base, dst.offset, &mut moved)?
    );
    // A footer describes an annual cycle. Keep explicit transitions
    // through the last year in which either rule was missing.
    let missing = |r: &Rule, prior: &Rule| {
        r.when.nominal(r.from - 1) - r.when.subtract(era.base, prior.save.seconds)
    };
    let last = missing(start, end).max(missing(end, start));
    Some((text, last, moved))
}
fn kind(text: &mut &str, dst: bool, default: i64) -> Result<Kind> {
    let name = if let Some(s) = text.strip_prefix('<') {
        let (name, rest) = s.split_once('>').ok_or(BAD)?;
        *text = rest;
        name
    } else {
        let n = text.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (name, rest) = text.split_at(n);
        *text = rest;
        name
    };
    if name.is_empty() {
        return Err(BAD);
    }
    let n = text
        .bytes()
        .take_while(|b| b.is_ascii_digit() || matches!(*b, b'+' | b'-' | b':'))
        .count();
    let offset = if n == 0 { default } else { -clock(&text[..n])? };
    *text = &text[n..];
    Ok(Kind {
        offset,
        dst,
        name: name.as_bytes().to_vec(),
    })
}
fn transition(s: &str, y: i64, offset: i64) -> Result<i64> {
    let (date, time) = s.split_once('/').unwrap_or((s, "2"));
    let t = if let Some(d) = date.strip_prefix('M') {
        let mut fields = d.split('.');
        let m = number(fields.next().ok_or(BAD)?, 1, 12)?;
        let w = number(fields.next().ok_or(BAD)?, 1, 5)?;
        let d = number(fields.next().ok_or(BAD)?, 0, 6)?;
        if fields.next().is_some() {
            return Err(BAD);
        }
        if w == 5 {
            On::Last(d).date(y, m)
        } else {
            On::Relative(1 + (w - 1) * 7, d, 1).date(y, m)
        }
    } else if let Some(d) = date.strip_prefix('J') {
        let day = number(d, 1, 365)?;
        midnight(y, 1, day + i64::from(leap(y) && day >= 60))
    } else {
        midnight(y, 1, 1 + number(date, 0, 365)?)
    };
    Ok(t + clock(time)? - offset)
}
impl Zone {
    /// tzset(3): a zone that names a summer time and no rule takes the rules of the file
    /// posixrules, which is New York's. Its changes are at the same time of day here.
    pub(super) fn change_as(&mut self, rules: &Self) {
        let Some(dst) = self.changes.iter().map(|(_, k)| k).find(|k| k.dst).cloned() else {
            return;
        };
        let own = [self.initial.clone(), dst];
        self.changes.clear();
        self.footer_start = rules.footer_start;
        let (mut last, mut before) = (0, rules.initial.offset);
        for (t, k) in &rules.changes {
            let next = usize::from(k.dst);
            if next != last {
                self.change(t + before - own[last].offset, own[next].clone());
            }
            (last, before) = (next, k.offset);
        }
    }
    pub(super) fn extend(&mut self, spec: &str, through: i64) -> Result<()> {
        // A quoted name can hold a comma, so read the names first.
        let mut rest = spec;
        let std = kind(&mut rest, false, 0)?;
        let last = self.changes.last().map(|p| p.0);
        self.footer_start = last;
        if last.is_none() {
            self.initial = std.clone()
        }
        if rest.is_empty() || rest.starts_with(',') {
            return Ok(());
        }
        let dst = kind(&mut rest, true, std.offset + 3600)?;
        let dates = match rest {
            "" => "M3.2.0,M11.1.0",
            _ => rest.strip_prefix(',').ok_or(BAD)?,
        };
        let (begin, end) = dates.split_once(',').ok_or(BAD)?;
        let first = last.map_or(-10001, |t| {
            civil(t.clamp(midnight(-10000, 1, 1), midnight(10001, 1, 1))).0 - 1
        });
        let mut events = vec![];
        for y in first..=through + 1 {
            events.push((transition(begin, y, std.offset)?, &dst));
            events.push((transition(end, y, dst.offset)?, &std));
        }
        events.sort_by_key(|p| p.0);
        for (t, k) in events {
            if last.is_none_or(|s| t > s) {
                self.change(t, k.clone())
            }
        }
        Ok(())
    }
}
