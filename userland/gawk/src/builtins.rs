//! Built-in functions. Their arguments are on the stack, with arrays and
//! patterns already resolved.
use super::{
    case,
    code::{Builtin, Edit, Regex, Separator, RLENGTH, RSTART, SUBSEP},
    exact::{self, Exact},
    folded,
    lint::Once,
    pattern::Matches,
    record::{csv_fields, replace_few, separators, Splitter},
    syntax,
    table::{Key, Look, Table},
    units,
    value::{number_order, prefix, Array, Shape, Value},
    vm::{subscripted, Place, Vm},
    ByteSlice, Failure, Flow, Res, Unit,
};
use bu_num::{Context, Float};
use bu_time::{Times, Timestamp, Zone};
use std::{
    cmp::Ordering,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};
use Value::*;

fn kind(v: &Value) -> &'static str {
    match v {
        Num(_) | Big(_) => "number",
        Bool(_) => "number|bool",
        Pattern(_) => "regexp",
        _ if v.is_input() && v.numeric().is_some() => "strnum",
        _ if v.bytes().is_some() => "string",
        Blank | Absent => "unassigned",
        Pending(cell) if matches!(*cell.borrow(), Shape::Scalar) => "unassigned",
        _ if v.is_unset() => "untyped",
        _ => "array",
    }
}

/// How many arguments a function of the language takes.
pub(super) fn arity(name: &str) -> std::ops::RangeInclusive<usize> {
    match name {
        "rand" | "systime" => 0..=0,
        "length" | "srand" | "fflush" => 0..=1,
        "strftime" => 0..=3,
        "mktime" | "close" | "bindtextdomain" => 1..=2,
        "dcgettext" => 1..=3,
        "dcngettext" => 3..=5,
        "sprintf" => 1..=usize::MAX,
        "and" | "or" | "xor" => 2..=usize::MAX,
        "asort" | "asorti" => 1..=3,
        "gensub" => 3..=4,
        "gsub" | "sub" | "substr" | "match" => 2..=3,
        "patsplit" | "split" => 2..=4,
        "atan2" | "index" | "lshift" | "rshift" => 2..=2,
        _ => 1..=1,
    }
}

/// The time now, as a profile shows it.
pub(super) fn date() -> String {
    let now = Timestamp::new(now(), 0);
    let text = now.map(|now| local(std::env::var("TZ").ok()).format(now, "%a %b %e %H:%M:%S %Y"));
    text.ok().and_then(Result::ok).unwrap_or_default()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |x| x.as_secs() as i64)
}

fn local(name: Option<String>) -> Zone {
    Zone::load(name.as_deref()).unwrap_or_else(|_| Zone::utc())
}

/// The days from 1970 to the first of a month of the Gregorian calendar, whose year starts in March.
fn first_day(year: i64, month: i64) -> i64 {
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    year * 365 + leaps + (month * 153 + 2) / 5 - 719_468
}

/// Take a number of a time from the front of S. What does not fit wraps, as in scanf().
fn taken(s: &mut &[u8]) -> Option<i64> {
    *s = s.trim_ascii_start();
    let (sign, digits) = match s.first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, *s),
    };
    let len = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    let (number, rest) = digits.split_at(len);
    *s = rest;
    let add = |n: i64, b: &u8| {
        n.saturating_mul(10)
            .saturating_add(sign * i64::from(b - b'0'))
    };
    (len > 0).then(|| number.iter().fold(0, add))
}

// Normalize overflowing months, days and times before applying the local
// zone. Relative days are calendar days even across a daylight saving change.
// A seventh number says whether the clock was in daylight saving time.
fn mktime(mut s: &[u8], zone: &Zone, utc: bool, near: &mut i64) -> Option<i64> {
    let y = taken(&mut s)?;
    let mut next = || taken(&mut s).map(|n| i64::from(n as i32));
    let month = next()? - 1;
    let days = next()? - 1;
    let clock = next()? * 3600 + next()? * 60 + next()?;
    let dst = next().filter(|&n| n >= 0).map(|n| n > 0);
    // The C library counts years from 1900, in 32 bits.
    let fits = |y: &i64| i32::try_from(y.saturating_sub(1900)).is_ok();
    let y = Some(y).filter(fits)?;
    let year = Some(y + month.div_euclid(12)).filter(fits)?;
    let wall = (first_day(year, month.rem_euclid(12) + 1) + days) * 86400 + clock;
    let mut other = *near;
    let time = zone.told(wall, dst, near).ok()?;
    // A zone that never had daylight saving time gets an hour of it, except UTC by its own name.
    let none =
        dst == Some(true) && !utc && zone.told(wall, Some(false), &mut other).ok() == Some(time);
    Some(if none { time - 3600 } else { time })
}

impl Vm {
    /// The zone of a time. It is read again when TZ has changed.
    fn zone(&self, utc: bool) -> Rc<Zone> {
        // The C library calls it GMT.
        let name = if utc {
            Some(b"GMT0".to_vec())
        } else {
            self.streams.environ.get(b"TZ")
        };
        let mut kept = self.zones[usize::from(utc)].borrow_mut();
        match &*kept {
            Some((known, zone)) if *known == name => zone.clone(),
            _ => {
                let text = name.clone().and_then(|name| String::from_utf8(name).ok());
                let zone = Rc::new(local(text));
                *kept = Some((name, zone.clone()));
                zone
            }
        }
    }
    pub(super) fn split(&mut self, by: Separator, content: bool, keep: bool) -> Res<usize> {
        let separators_in = keep.then(|| self.pop_array());
        let by = match by {
            Separator::Fixed(i) => Some(Splitter::Regex(self.regex(Regex::Fixed(i))?)),
            Separator::Every => {
                self.every()?;
                Some(Splitter::Every)
            }
            Separator::Dynamic => {
                let value = self.pop();
                let spec = self.text(&value)?;
                match (spec.is_empty(), content) {
                    (true, true) => {
                        return Err("patsplit: third argument must be non-null".into());
                    }
                    (true, false) => self.every()?,
                    _ => {}
                }
                // A typed pattern in a variable divides as its text does.
                Some(if content {
                    Splitter::Regex(self.dynamic(&spec)?)
                } else {
                    self.splitter_for(&spec, false)?
                })
            }
            Separator::Default if content => {
                let spec = self.plain_global(super::code::FPAT);
                Some(Splitter::Regex(self.dynamic(&spec)?))
            }
            Separator::Default if self.cfg.csv => None,
            // What FS mostly is needs no copy of it.
            Separator::Default if self.globals[super::code::FS as usize].bytes() == Some(b" ") => {
                Some(Splitter::Space)
            }
            Separator::Default => {
                let spec = self.plain_global(super::code::FS);
                let whole = spec.is_empty()
                    && self.cfg.traditional
                    && !matches!(self.separator, crate::streams::Separator::Paragraph);
                Some(if whole {
                    Splitter::Char(spec, false)
                } else if self.globals[super::code::FS as usize].is_pattern() {
                    Splitter::Regex(self.dynamic(&spec)?)
                } else {
                    self.splitter_for(&spec, false)?
                })
            }
        };
        let by = match by {
            Some(Splitter::Regex(re)) if content => Some(Splitter::Content(re)),
            by => by,
        };
        if keep && !content {
            self.extension(Once::Separators, "split: fourth argument")?;
        }
        let dest = self.pop_array();
        if separators_in.as_ref().is_some_and(|a| Rc::ptr_eq(a, &dest)) {
            let name = if content { "patsplit" } else { "split" };
            let text = "cannot use the same array for second and fourth args";
            return Err(format!("{name}: {text}").into());
        }
        let v = self.pop();
        let text = self.text(&v)?;
        let mut dest = dest.borrow_mut();
        let Some(by) = by else {
            let fields = csv_fields(&text);
            dest.fill(fields.iter().map(|s| Value::input(s)));
            return Ok(fields.len());
        };
        if separators_in.is_none() {
            dest.start_fill();
            let mut n = 0;
            let add = |span| {
                v.put_piece(&text, span, dest.place_to_fill(n));
                n += 1;
            };
            if by.divides(&text, 0, add) {
                dest.end_fill(n);
                v.discard();
                return Ok(n);
            }
        }
        let mut spans = std::mem::take(&mut self.spans);
        spans.clear();
        by.split(&text, &mut 0, usize::MAX, self.cfg.bytes, &mut spans)?;
        dest.fill(spans.iter().map(|span| v.piece(&text, span.clone())));
        if let Some(seps) = separators_in {
            let mut seps = seps.borrow_mut();
            seps.clear();
            // Only blanks and contents have separators at the ends.
            let last = spans.len();
            separators(&text, &spans, |i, s| {
                let end = i == 0 || i == last;
                let kept = match by {
                    Splitter::Content(_) => !text.is_empty(),
                    Splitter::Space => !end || !s.is_empty(),
                    _ => !end,
                };
                if kept {
                    seps.insert(Look::Int(i as i64), Value::text(s));
                }
            });
        }
        let n = spans.len();
        self.spans = spans;
        Ok(n)
    }

    pub(super) fn match_call(&mut self, regex: Regex, groups: bool) -> Res<f64> {
        let dest = groups.then(|| self.pop_array());
        let re = self.regex(regex)?;
        let v = self.pop();
        if self.lint {
            self.string_first("match", &v)?;
        }
        let s = self.text(&v)?;
        let mut matches = Matches::new(&re, &s, self.cfg.bytes, 0);
        let caps = match matches.next()? {
            None => Vec::new(),
            Some(m) if groups => matches.captures(m)?,
            Some(m) => vec![Some(m)],
        };
        if let Some(a) = &dest {
            a.borrow_mut().clear();
        }
        if !caps.is_empty() {
            self.check_characters(&s);
        }
        let (mut start, mut length) = (0., -1.);
        for (i, r) in caps.into_iter().enumerate() {
            let Some(r) = r else {
                continue;
            };
            let offset = self.count(&s[..r.start]) as f64 + 1.;
            let count = self.count(&s[r.clone()]) as f64;
            if i == 0 {
                (start, length) = (offset, count);
            }
            if let Some(a) = &dest {
                let mut a = a.borrow_mut();
                a.insert(Look::Int(i as i64), Value::input(&s[r]));
                let mut key = i.to_string().into_bytes();
                key.extend_from_slice(&self.globals[SUBSEP as usize].plain());
                let size = key.len();
                for (name, n) in [("start", offset), ("length", count)] {
                    key.truncate(size);
                    key.extend_from_slice(name.as_bytes());
                    a.insert(Look::text(&key), Num(n));
                }
            }
        }
        self.globals[RSTART as usize] = Num(start);
        self.globals[RLENGTH as usize] = Num(length);
        Ok(start)
    }

    pub(super) fn substitute(&mut self, regex: Regex, all: bool, edit: Edit) -> Res<usize> {
        let (place, original) = match edit {
            Edit::Record => (None, self.field(0)?),
            Edit::Target(target) => {
                let place = self.place(target)?;
                let v = self.read(&place)?;
                (Some(place), v)
            }
            Edit::Text => (None, self.pop()),
        };
        let replacement = self.pop();
        let replacement = self.text(&replacement)?;
        let re = self.regex(regex)?;
        let s = self.text(&original)?;
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        let literal = !replacement.contains(&b'&') && !replacement.contains(&b'\\');
        let few = if all && literal {
            replace_few(&re, &s, &replacement, &mut out)
        } else {
            None
        };
        // After the few bytes nothing is left to look for.
        let (mut end, mut count) = few.map_or((0, 0), |count| (s.len(), count));
        let mut matches = Matches::new(&re, &s, self.cfg.bytes, end);
        while let Some(m) = matches.next()? {
            count += 1;
            out.extend_from_slice(&s[end..m.start]);
            end = m.end;
            if literal {
                out.extend_from_slice(&replacement);
            } else {
                replace(&mut out, &s, &[Some(m)], &replacement, false);
            }
            if !all {
                break;
            }
        }
        if count > 0 {
            out.extend_from_slice(&s[end..]);
            // The record can then use its buffer again.
            drop(s);
            drop(original);
            match (place, edit) {
                (Some(place), _) => self.write(place, Value::text(&out))?,
                (None, Edit::Record) => {
                    self.set_record(&mut out);
                    self.record.is_string();
                }
                _ => {}
            }
        } else if let Some(Place::Field(i)) = place {
            if i > self.record.count(&self.splitter)? {
                // Finish any earlier assignment before extending NF without
                // rebuilding $0.
                self.build_record()?;
                self.record.extend(i, &self.splitter)?;
            }
        }
        self.scratch = out;
        Ok(count)
    }

    pub(super) fn gensub(&mut self, regex: Regex, given: bool) -> Res<Value> {
        let original = if given { self.pop() } else { self.field(0)? };
        let how = self.pop();
        let nth = match how.plain().first() {
            Some(b'g' | b'G') => 0,
            _ => {
                if how.num() <= 0. {
                    let shown = how.plain();
                    let shown = shown.diagnostic();
                    self.warn(&format!("gensub: third argument `{shown}' treated as 1"));
                }
                (how.num() as usize).max(1)
            }
        };
        let replacement = self.pop();
        let replacement = self.text(&replacement)?;
        let re = self.regex(regex)?;
        let s = self.text(&original)?;
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        let groups = replacement
            .windows(2)
            .any(|w| w[0] == b'\\' && matches!(w[1], b'1'..=b'9'));
        let mut matches = Matches::new(&re, &s, self.cfg.bytes, 0);
        // A number counts each match, also an empty one after another.
        matches.each = nth != 0;
        let (mut end, mut count) = (0, 0);
        while let Some(m) = matches.next()? {
            count += 1;
            if nth != 0 && count != nth {
                continue;
            }
            out.extend_from_slice(&s[end..m.start]);
            end = m.end;
            let caps = if groups {
                matches.captures(m)?
            } else {
                vec![Some(m)]
            };
            replace(&mut out, &s, &caps, &replacement, true);
            if nth != 0 {
                break;
            }
        }
        let result = if count == 0 || count < nth {
            None
        } else {
            out.extend_from_slice(&s[end..]);
            Some(Value::text(&out))
        };
        self.scratch = out;
        Ok(result.unwrap_or(original))
    }

    pub(super) fn sorted(&mut self, a: &Array, order: &str) -> Res<Vec<(Key, Value)>> {
        // Copy the entries before invoking a user comparator: the function
        // is free to look up other elements of the array being sorted.
        let mut entries: Vec<_> = a
            .borrow()
            .iter()
            .map(|(k, v)| (k.key(), v.clone()))
            .collect();
        let counts = a.borrow().counts();
        let desc = order.ends_with("_desc");
        let key = order
            .strip_suffix("_asc")
            .or_else(|| order.strip_suffix("_desc"))
            .unwrap_or(order);
        let named = matches!(
            key,
            "@ind_str" | "@ind_num" | "@val_str" | "@val_num" | "@val_type"
        );
        // Each of these says which way, and @unsorted has none.
        if (key == order) == named || !named && key != "@unsorted" {
            // What the function finds equal stays as a loop without an order has it.
            entries.sort_by(|(i, _), (j, _)| match (i, j) {
                (Key::Int(i), Key::Int(j)) => i.cmp(j),
                (Key::Int(_), _) => Ordering::Greater,
                (_, Key::Int(_)) => Ordering::Less,
                _ => i.text().cmp(&j.text()),
            });
            return self.merge(entries, order);
        }
        let icase = self.icase;
        let (cfg, exact) = (&self.cfg, self.exact);
        let compare = |x: &[u8], y: &[u8]| {
            if icase {
                folded(x, cfg).cmp(folded(y, cfg)).then_with(|| x.cmp(y))
            } else {
                x.cmp(y)
            }
        };
        let rank = |v: &Value| match v {
            // What an unset variable gives is a zero, and a field that a record does not have
            // is an empty text.
            Num(_) | Big(_) | Bool(_) | Blank => 1,
            _ if v.is_input() && v.numeric().is_some() => 1,
            Absent => 2,
            _ if v.bytes().is_some() => 2,
            _ if v.is_unset() => 0,
            _ => 3,
        };
        let numbers = |v: &Value, w: &Value| {
            let context = exact?;
            Some(v.exact(context).order(&w.exact(context)))
        };
        // What most comparisons need is found once for each entry.
        let weigh = |(at, (i, v)): (usize, &(Key, Value))| {
            let (rank, n) = match key {
                "@ind_num" => (0, prefix(&i.text())),
                // Those of -M do not fit in a double.
                "@val_num" if rank(v) == 0 => (0, f64::NEG_INFINITY),
                "@val_num" if exact.is_none() => (1, v.num()),
                "@val_type" => match rank(v) {
                    1 => (1, v.num()),
                    rank => (rank, 0.),
                },
                _ => (1, 0.),
            };
            (rank, n, at)
        };
        let mut places: Vec<_> = entries.iter().enumerate().map(weigh).collect();
        places.sort_unstable_by(|&(r, x, at), &(s, y, to)| {
            let ((i, v), (j, w)) = (&entries[at], &entries[to]);
            let order = r.cmp(&s).then_with(|| match key {
                "@ind_str" => compare(&i.text(), &j.text()),
                "@ind_num" => number_order(x, y),
                "@val_num" => numbers(v, w)
                    .unwrap_or_else(|| number_order(x, y))
                    .then_with(|| compare(&v.plain(), &w.plain())),
                "@val_str" => compare(&v.plain(), &w.plain()),
                "@val_type" if r == 2 => compare(&v.plain(), &w.plain()),
                "@val_type" => number_order(x, y).then_with(|| v.cmp_value(w, exact)),
                _ => Ordering::Equal,
            });
            let way = |order: Ordering| if desc { order.reverse() } else { order };
            way(order).then_with(|| {
                // Integers with equal values count as empty texts, and go up in both directions.
                let count = |k| counts(k).filter(|_| key != "@ind_num");
                let (m, n) = (count(i), count(j));
                let (i, j) = (i.text(), j.text());
                let text = |s: &[u8], n: Option<i64>| s.len() * usize::from(n.is_none());
                way(i[..text(&i, m)].cmp(&j[..text(&j, n)])).then(m.cmp(&n))
            })
        });
        let take = |(_, _, at)| std::mem::replace(&mut entries[at], (Key::Int(0), Value::Unset));
        Ok(places.into_iter().map(take).collect())
    }
    /// Sort by a function of the program. It can itself sort, or fail, so
    /// merge runs here, where that is of no consequence.
    fn merge(&mut self, entries: Vec<(Key, Value)>, order: &str) -> Res<Vec<(Key, Value)>> {
        let Some(f) = self.code.function(order) else {
            return Err(format!("sort comparison function `{order}' is not defined").into());
        };
        let text = |key: &Key| Value::text(&key.text());
        let mut indices: Vec<_> = (0..entries.len()).collect();
        let mut out = Vec::with_capacity(indices.len());
        let mut width = 1;
        while width < indices.len() {
            for run in indices.chunks(2 * width) {
                let (mut left, mut right) = run.split_at(width.min(run.len()));
                while let (Some(&a), Some(&b)) = (left.first(), right.first()) {
                    let ((i, v), (j, w)) = (&entries[a], &entries[b]);
                    let args = [text(i), v.clone(), text(j), w.clone()];
                    if self.invoke(f, args)?.num() > 0. {
                        out.push(b);
                        right = &right[1..];
                    } else {
                        out.push(a);
                        left = &left[1..];
                    }
                }
                out.extend_from_slice(left);
                out.extend_from_slice(right);
            }
            std::mem::swap(&mut indices, &mut out);
            out.clear();
            width *= 2;
        }
        Ok(indices.into_iter().map(|i| entries[i].clone()).collect())
    }

    pub(super) fn sort_array(&mut self, n: usize, indices: bool) -> Res<usize> {
        let mut order = if n > 2 {
            syntax(&self.pop().plain())
        } else {
            String::new()
        };
        if order.is_empty() {
            order = if indices {
                "@ind_str_asc"
            } else {
                "@val_type_asc"
            }
            .to_owned();
        }
        let dest = (n > 1).then(|| self.pop_array());
        let a = self.pop_array();
        let mut sorted = Table::default();
        let elements = self.sorted(&a, &order)?.into_iter();
        sorted.fill(elements.map(|(key, v)| if indices { key.value() } else { v }));
        let count = sorted.len();
        *dest.unwrap_or(a).borrow_mut() = sorted;
        Ok(count)
    }

    /// Call the function of the language NAME, which only the running program
    /// knows, on the last N values. Patterns are strings here.
    pub(super) fn named(&mut self, name: &str, n: usize) -> Res<Value> {
        if matches!(name, "sub" | "gsub") && n != 2 {
            return Err(format!("{name}: can be called indirectly only with two arguments").into());
        }
        if matches!(name, "and" | "or" | "xor") && n < 2 {
            return Err(format!("{name}: called with less than two arguments").into());
        }
        if !arity(name).contains(&n) || name == "length" && n == 0 {
            return Err(format!("{name}: called with {n} arguments").into());
        }
        let base = self.stack.len() - n;
        let arrays: &[(usize, &str)] = match name {
            "split" | "patsplit" => &[(1, "second"), (3, "fourth")],
            "match" => &[(2, "third")],
            "asort" | "asorti" => &[(0, "first"), (1, "second")],
            _ => &[],
        };
        for &(i, which) in arrays {
            if i < n && subscripted(&mut self.stack[base + i]).is_none() {
                return Err(format!("{name}: {which} argument is not an array").into());
            }
        }
        let separator = if n > 2 {
            Separator::Dynamic
        } else {
            Separator::Default
        };
        Ok(match name {
            "sub" | "gsub" => {
                Num(self.substitute(Regex::Dynamic, name == "gsub", Edit::Record)? as f64)
            }
            "split" | "patsplit" => Num(self.split(separator, name == "patsplit", n > 3)? as f64),
            "match" => Num(self.match_call(Regex::Dynamic, n > 2)?),
            "gensub" => self.gensub(Regex::Dynamic, n > 3)?,
            "asort" | "asorti" => Num(self.sort_array(n, name == "asorti")? as f64),
            _ => match super::code::builtin(name) {
                Some(builtin) => self.builtin(builtin, n)?,
                None => return Err(format!("function `{name}' not defined").into()),
            },
        })
    }

    /// Run a function on the last N values, and take them off the stack.
    pub(super) fn builtin(&mut self, name: Builtin, n: usize) -> Res<Value> {
        let base = self.stack.len() - n;
        if self.lint {
            self.arguments(name, &self.stack[base..])?;
        }
        let v = match name {
            Builtin::Length if n == 0 => {
                if self.lint {
                    self.field(0)?;
                }
                self.build_record()?;
                self.check_characters(self.record.text());
                Num(self.count(self.record.text()) as f64)
            }
            // The operand is a field, which has no type of its own.
            Builtin::Typeof if n == 0 => {
                let v = self.pop();
                return Ok(Value::text(match kind(&v) {
                    "untyped" => b"unassigned",
                    kind => kind.as_bytes(),
                }));
            }
            Builtin::Sprintf => {
                let mut out = std::mem::take(&mut self.scratch);
                out.clear();
                self.formatted(n, &mut out)?;
                let v = Value::text(&out);
                self.scratch = out;
                return Ok(v);
            }
            Builtin::Srand => {
                let seed = match (self.stack[base..].first(), self.exact) {
                    (None, _) => Num(now() as f64),
                    (Some(v), Some(context)) => match v.exact(context).int() {
                        n if n.is_finite() => n.into(),
                        _ => Num(0.),
                    },
                    (Some(v), None) => Num(v.num() as i64 as f64),
                };
                let low = seed.num() as i64 as u64;
                self.rng = low.wrapping_add(1).wrapping_mul(6364136223846793005);
                std::mem::replace(&mut self.seed, seed)
            }
            Builtin::Rand => {
                // A full-period affine recurrence with multiplier 1 mod 4
                // and odd increment. Use only its upper 53 bits.
                self.rng = self.rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                Num((self.rng >> 11) as f64 / (1u64 << 53) as f64)
            }
            Builtin::System | Builtin::Close | Builtin::Fflush => {
                if self.cfg.sandbox && name == Builtin::System {
                    return Err("'system' function not allowed in sandbox mode".into());
                }
                let mut words = [Vec::new(), Vec::new()];
                for (word, v) in words.iter_mut().zip(&self.stack[base..]) {
                    *word = self.text(v)?.to_vec();
                }
                let [path, direction] = words;
                if name == Builtin::Close && n > 1 && !matches!(&*direction, b"to" | b"from") {
                    return Err("close: second argument must be `to' or `from'".into());
                }
                let status = match name {
                    Builtin::System => {
                        self.flush_all()?;
                        self.with_room(|vm| vm.streams.system(&path))?
                    }
                    Builtin::Close => self.close(&path, &direction, n > 1),
                    _ => self.flush(&path).map(|done| if done { 0 } else { -1 }),
                };
                Num(match status {
                    // POSIX says less of what a command came to, and more of its signal.
                    Ok(1..) if self.cfg.posix && name == Builtin::Close => 0.,
                    Ok(n @ 0..=255) if self.cfg.posix => f64::from(n << 8),
                    Ok(n @ 256..) if self.cfg.posix => f64::from(n % 256),
                    Ok(n @ 256..) if self.cfg.traditional && name == Builtin::System => {
                        f64::from(n % 256) / 256.
                    }
                    Ok(n) => f64::from(n),
                    Err(Flow::Fail(e)) if matches!(*e, Failure::Error(_)) => {
                        self.failed(e.text());
                        -1.
                    }
                    Err(f) => return Err(f),
                })
            }
            _ => self.pure(name, &self.stack[base..])?,
        };
        self.stack.truncate(base);
        Ok(v)
    }

    /// Close the file or command PATH. The status is -1 if it was not open, or not all that was
    /// printed could be written.
    fn close(&mut self, path: &[u8], direction: &[u8], given: bool) -> Res<i32> {
        let kind = self.streams.kind(path);
        let (status, lost) = self.streams.close(path, direction)?;
        if let Some(lost) = lost {
            self.unwritten(lost)?;
        }
        if self.lint {
            self.closed(path, kind, given, status)?;
        }
        if kind.is_none() {
            self.failed("close of redirection that was never opened");
        }
        Ok(status)
    }

    /// Write out what was printed to PATH, or all if that is empty. Whether nothing was lost.
    fn flush(&mut self, path: &[u8]) -> Res<bool> {
        if path.is_empty() {
            return Ok(!self.flush_all()?);
        }
        if let Some(lost) = self.streams.flush(path) {
            let done = lost.is_none();
            lost.map_or(Ok(()), |lost| self.unwritten(lost))?;
            return Ok(done);
        }
        match path {
            b"/dev/stdout" => return Ok(!self.flush_standard()?),
            // Nothing of it is held.
            b"/dev/stderr" => return Ok(true),
            _ => {}
        }
        let shown = path.diagnostic();
        self.warn(&match self.streams.reading(path) {
            Some(what) => {
                format!("fflush: cannot flush: {what} `{shown}' opened for reading, not writing")
            }
            None => format!("fflush: `{shown}' is not an open file, pipe or co-process"),
        });
        Ok(false)
    }

    /// Functions that change nothing.
    fn pure(&self, name: Builtin, args: &[Value]) -> Res<Value> {
        let x = args.first().unwrap_or(&Unset);
        if let Some(context) = self.exact {
            if let Some(v) = self.exactly(name, args, context)? {
                return Ok(v);
            }
        }
        let second = || args.get(1).map_or(0., Value::num);
        let bytes = self.cfg.bytes;
        Ok(match name {
            Builtin::Length if self.cfg.posix && x.array().is_some() => {
                return Err("length: received array argument".into())
            }
            Builtin::Length => Num(match x.array() {
                Some(a) => a.borrow().len(),
                None => {
                    let s = self.text(x)?;
                    self.check_characters(&s);
                    self.count(&s)
                }
            } as f64),
            Builtin::Typeof => Value::text(kind(x).as_bytes()),
            Builtin::Isarray => x.array().is_some().into(),
            Builtin::Substr => {
                let s = self.text(x)?;
                let skip = (second() as usize).saturating_sub(1);
                let take = args.get(2).map_or(usize::MAX, |v| v.num() as usize);
                if bytes || s.is_ascii() {
                    let start = skip.min(s.len());
                    let end = start.saturating_add(take).min(s.len());
                    return Ok(x.part(&s, start..end, false));
                }
                self.check_characters(&s);
                let width = |s: &[u8], n| units(s, false).take(n).map(Unit::width).sum::<usize>();
                let start = width(&s, skip);
                let end = start + width(&s[start..], take);
                x.part(&s, start..end, false)
            }
            Builtin::Tolower | Builtin::Toupper => {
                let upper = name == Builtin::Toupper;
                let s = self.text(x)?;
                self.check_characters(&s);
                Value::text(&case(&s, upper, bytes || s.is_ascii()))
            }
            Builtin::Index => {
                let (s, needle) = (self.text(x)?, self.text(&args[1])?);
                self.check_characters(&s);
                self.check_characters(&needle);
                Num(self.index(&s, &needle) as f64)
            }
            Builtin::Int => Num(x.num().trunc()),
            Builtin::Mkbool => Bool(x.truth(self.exact)),
            // There are no translations, so a message stands for itself.
            Builtin::Dcgettext => self.text(x)?.into_value(),
            Builtin::Dcngettext => {
                let one = args.get(2).is_some_and(|n| n.num() == 1.);
                self.text(&args[usize::from(!one)])?.into_value()
            }
            Builtin::Bindtextdomain => self.text(x)?.into_value(),
            Builtin::Sqrt | Builtin::Log => {
                let n = x.num();
                if n < 0. {
                    let name = if name == Builtin::Sqrt { "sqrt" } else { "log" };
                    self.warn(&format!("{name}: received negative argument {n}"));
                }
                Num(if name == Builtin::Sqrt {
                    n.sqrt()
                } else {
                    n.ln()
                })
            }
            Builtin::Sin => Num(x.num().sin()),
            Builtin::Cos => Num(x.num().cos()),
            Builtin::Exp => {
                let n = x.num();
                let v = n.exp();
                if n.is_finite() && (v == 0. || v.is_infinite()) {
                    let n = self.number_text(&Num(n), false)?;
                    let n = n.diagnostic();
                    self.warn(&format!("exp: argument {n} is out of range"));
                }
                Num(v)
            }
            Builtin::Atan2 => Num(x.num().atan2(second())),
            Builtin::Strtonum => {
                // Only a text that begins with it has another base. Input that looks like a
                // number is that number.
                let text = x.bytes().filter(|_| !x.is_input() || x.numeric().is_none());
                Num(match text {
                    Some([b'0', b'x' | b'X', digits @ ..]) => radix_number(digits, 16),
                    Some(s @ [b'0', ..]) if !s.iter().any(|b| b".eE89".contains(b)) => {
                        radix_number(s, 8)
                    }
                    Some(s) => prefix(s),
                    None => x.num(),
                })
            }
            Builtin::Systime => Num(now() as f64),
            Builtin::Mktime => {
                let utc = second() != 0.;
                let zone = self.zone(utc);
                let mut near = if utc { 0 } else { self.offset.get() };
                let text = syntax(&x.plain());
                if self.lint {
                    self.date(&text)?;
                }
                let time = mktime(text.as_bytes(), &zone, utc, &mut near);
                if !utc {
                    self.offset.set(near);
                }
                Num(time.unwrap_or(-1) as f64)
            }
            Builtin::Strftime => {
                let default = b"%a %b %e %H:%M:%S %Z %Y";
                let fmt = match (args.is_empty(), self.settings()) {
                    (false, _) => x.plain().to_vec(),
                    (_, Some(a)) => a
                        .borrow()
                        .get(Look::Bytes(b"strftime"))
                        .map_or_else(|| default.to_vec(), |v| v.plain().to_vec()),
                    _ => default.to_vec(),
                };
                let t = Timestamp::new(args.get(1).map_or_else(now, |v| v.num() as i64), 0)
                    .map_err(|_| "time out of range")?;
                let utc = args.get(2).is_some_and(|v| v.num() != 0.);
                let times = self.times.get_or_init(Times::current);
                let text = self.zone(utc).strftime(t, &fmt, times);
                Value::text(&text.map_err(|_| "invalid time format")?)
            }
            Builtin::Compl => bits("compl", args)?,
            Builtin::And => bits("and", args)?,
            Builtin::Or => bits("or", args)?,
            Builtin::Xor => bits("xor", args)?,
            Builtin::Lshift => bits("lshift", args)?,
            Builtin::Rshift => bits("rshift", args)?,
            _ => unreachable!("{name:?} has effects"),
        })
    }

    /// The functions that find another number under -M than with doubles.
    #[cold]
    fn exactly(&self, name: Builtin, args: &[Value], context: Context) -> Res<Option<Value>> {
        let of = |i: usize| args.get(i).unwrap_or(&Unset).exact(context);
        match (name, args.first()) {
            (Builtin::Int, Some(Num(n))) => return Ok(Some(Num(n.trunc() + 0.))),
            (Builtin::Sqrt, Some(x)) => {
                if let Some(root) = exact::root(x, context) {
                    return Ok(Some(root));
                }
            }
            _ => {}
        }
        // A result is as precise as the argument, or as PREC.
        let alone = |f: fn(Context, &Float) -> Float| {
            let x = of(0);
            let x = x.float();
            let precision = context.precision.max(x.precision());
            let context = context.with_precision(precision);
            Exact::found(f(context, &x), precision)
        };
        let wave = |f: fn(Context, &Float) -> Option<Float>, name: &str| {
            let x = of(0);
            let x = x.float();
            let precision = context.precision.max(x.precision());
            match f(context.with_precision(precision), &x) {
                Some(n) => Ok(Exact::found(n, precision)),
                None => Err(Flow::from(format!("{name}: argument is too large"))),
            }
        };
        let named = |name| {
            let args: Vec<_> = args.iter().map(|v| v.exact(context).into_owned()).collect();
            exact::bits(name, &args)
        };
        Ok(Some(
            match name {
                Builtin::Int => of(0).int(),
                Builtin::Sqrt | Builtin::Log => {
                    let (word, f): (_, fn(Context, &Float) -> Float) = match name {
                        Builtin::Sqrt => ("sqrt", Context::sqrt),
                        _ => ("log", Context::log),
                    };
                    if of(0).is_negative() {
                        let shown = self.text(&args[0])?;
                        let shown = shown.diagnostic();
                        self.warn(&format!("{word}: received negative argument {shown}"));
                    }
                    alone(f)
                }
                Builtin::Exp => alone(Context::exp),
                Builtin::Sin => wave(Context::sin, "sin")?,
                Builtin::Cos => wave(Context::cos, "cos")?,
                Builtin::Atan2 => {
                    let n = context.atan2(&of(0).float(), &of(1).float());
                    Exact::found(n, context.precision)
                }
                Builtin::Strtonum => match args[0].bytes() {
                    Some(s) => exact::from_any_base(s, context),
                    None => of(0).into_owned(),
                },
                Builtin::Compl => named("compl")?,
                Builtin::And => named("and")?,
                Builtin::Or => named("or")?,
                Builtin::Xor => named("xor")?,
                Builtin::Lshift => named("lshift")?,
                Builtin::Rshift => named("rshift")?,
                _ => return Ok(None),
            }
            .into(),
        ))
    }

    /// The place of NEEDLE in S in characters, from 1, or 0.
    fn index(&self, s: &[u8], needle: &[u8]) -> usize {
        let bytes = self.cfg.bytes;
        let Some((&first, rest)) = needle.split_first() else {
            return 1;
        };
        if self.icase {
            let needle: Vec<_> = folded(needle, &self.cfg).collect();
            let text: Vec<_> = folded(s, &self.cfg).collect();
            return text
                .windows(needle.len())
                .position(|w| w == needle)
                .map_or(0, |i| i + 1);
        }
        let mut at = 0;
        while let Some(i) = s[at..].iter().position(|&b| b == first) {
            at += i;
            let end = at + needle.len();
            if s[at + 1..].starts_with(rest) && (bytes || s.is_boundary(at) && s.is_boundary(end)) {
                return self.count(&s[..at]) + 1;
            }
            at += 1;
        }
        0
    }
}

fn radix_number(s: &[u8], base: u32) -> f64 {
    s.iter()
        .map_while(|b| char::from(*b).to_digit(base))
        .fold(0.0, |n, d| n * f64::from(base) + f64::from(d))
}

fn replace(
    out: &mut Vec<u8>,
    s: &[u8],
    caps: &[Option<std::ops::Range<usize>>],
    repl: &[u8],
    gensub: bool,
) {
    let mut chars = repl.iter().copied().peekable();
    while let Some(c) = chars.next() {
        let group = match c {
            b'&' => 0,
            b'\\' => match chars.peek().copied() {
                Some(d) if gensub && d.is_ascii_digit() => {
                    chars.next();
                    (d - b'0') as usize
                }
                Some(d) if gensub || d == b'&' || d == b'\\' => {
                    chars.next();
                    out.push(d);
                    continue;
                }
                _ => {
                    out.push(c);
                    continue;
                }
            },
            _ => {
                out.push(c);
                continue;
            }
        };
        if let Some(Some(span)) = caps.get(group) {
            out.extend_from_slice(&s[span.clone()]);
        }
    }
}

fn bits(name: &str, values: &[Value]) -> Res<Value> {
    let n = |i: usize| values.get(i).map_or(0., Value::num);
    match name {
        "compl" if n(0) < 0. => {
            return Err(format!("compl({:.6}): negative value is not allowed", n(0)).into());
        }
        "lshift" | "rshift" if n(0) < 0. || n(1) < 0. => {
            return Err(format!(
                "{name}({:.6}, {:.6}): negative values are not allowed",
                n(0),
                n(1)
            )
            .into());
        }
        _ => {}
    }
    if let Some(i) = values.iter().rposition(|v| v.num() < 0.0) {
        return Err(format!(
            "{name}: argument {} negative value {} is not allowed",
            i + 1,
            super::lint::general(values[i].num())
        )
        .into());
    }
    let shift = values.get(1).map_or(0, |v| v.num() as usize);
    let first = values[0].num() as u64;
    let mut n = match name {
        "compl" => !first,
        "lshift" if shift < 64 => first << shift,
        "rshift" if shift < 64 => first >> shift,
        "lshift" | "rshift" => 0,
        _ => values[1..].iter().fold(first, |x, v| {
            let y = v.num() as u64;
            match name {
                "and" => x & y,
                "or" => x | y,
                _ => x ^ y,
            }
        }),
    };
    // gawk strips high bits until the unsigned result is exact in binary64.
    while u128::from(n) != (n as f64) as u128 {
        n ^= 1u64 << (63 - n.leading_zeros());
    }
    Ok(Num(n as f64))
}
