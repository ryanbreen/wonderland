//! Try patterns on a file, and write what they say.
use super::{Amount, Clock, Entry, Flags, Kind, Line, Order, Patterns, Pointer, Value};
use crate::Input;
use std::{borrow::Cow, cell::OnceCell};

/// How much of a string is read to print it.
const STRING_LIMIT: usize = 127;
/// How much of a value a message shows.
const VALUE_LIMIT: usize = 511;
/// How much a regular expression looks at, for each line that it can match.
const LINE_LENGTH: usize = 80;

/// The bounds that -P sets.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub indirect: usize,
    pub named: usize,
    pub regex: usize,
}
impl Default for Bounds {
    fn default() -> Self {
        Self {
            indirect: 50,
            named: 100,
            regex: 8192,
        }
    }
}

/// What the lines of one pattern said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// A line with a message matched, even if the message came out empty.
    pub said: bool,
    pub description: Vec<u8>,
    pub mime: Vec<u8>,
    pub extensions: Vec<u8>,
    pub apple: Vec<u8>,
}

/// How to look and what to keep.
pub struct Options<'a> {
    /// The answer a caller wants, which decides when a pattern has one.
    pub wanted: fn(&Found) -> bool,
    /// Give every answer, not only the first.
    pub all: bool,
    /// The answers are MIME types, and the type of the text is one of its own.
    pub kinds: bool,
    /// The file is text.
    pub readable: bool,
    /// Do not escape strings from the file.
    pub raw: bool,
    pub bounds: Bounds,
    /// Where -d writes.
    pub trace: Option<&'a dyn Fn(String)>,
}

/// The end of a file, as much of it as there is of the start.
struct Tail<'a> {
    input: &'a Input<'a>,
    bytes: OnceCell<Option<Cow<'a, [u8]>>>,
}
impl Tail<'_> {
    /// The end of a stream is not known.
    fn get(&self) -> Option<&[u8]> {
        let read = || {
            let head = self.input.head;
            match self.input.size?.checked_sub(head.len() as u64) {
                None | Some(0) => Some(head.into()),
                Some(start) => self.input.slice(start, head.len()).map(Cow::Owned),
            }
        };
        self.bytes.get_or_init(read).as_deref()
    }
}

/// What patterns see of a file.
#[derive(Clone, Copy)]
struct View<'a> {
    head: &'a [u8],
    tail: &'a Tail<'a>,
    /// The offset of the end.
    size: i64,
}
impl<'a> View<'a> {
    /// The bytes from a place on. Beyond what was read there are none.
    fn from(self, spot: Spot) -> Option<&'a [u8]> {
        if !spot.back {
            return self.head.get(usize::try_from(spot.at).ok()?..);
        }
        let tail = self.tail.get()?;
        let left = usize::try_from(self.size.checked_sub(spot.at)?).ok()?;
        tail.get(tail.len().checked_sub(left)?..)
    }
}

/// A place in a file.
#[derive(Clone, Copy)]
struct Spot {
    at: i64,
    /// It was counted from the end, so the bytes are those of the tail.
    back: bool,
}
impl Spot {
    fn front(at: i64) -> Self {
        Self { at, back: false }
    }
    fn plus(self, distance: i64) -> Option<Self> {
        let at = self.at.checked_add(distance)?;
        Some(Self { at, ..self })
    }
}

/// Try the patterns of each set, the strongest first. With a `text`, which is
/// the file as UTF-8, these are the patterns for text, and else the others.
/// Without `all`, a set with an answer is the last one.
pub fn search(
    sets: &[Patterns],
    input: &Input,
    text: Option<&[u8]>,
    search: &Options,
) -> Result<Vec<Found>, Vec<u8>> {
    let tail = Tail {
        input,
        bytes: OnceCell::new(),
    };
    let head = text.unwrap_or(input.head);
    let view = View {
        head,
        tail: &tail,
        // A character of an 8-bit set can take two bytes in the text.
        size: head.len().min(input.head.len()) as i64,
    };
    let mut answers = Vec::new();
    for set in sets {
        answers.extend(set.search(sets, view, text.is_some(), search)?);
        if !search.all && !answers.is_empty() {
            break;
        }
    }
    Ok(answers)
}

impl Patterns {
    /// The patterns that a search tries, the strongest first.
    pub(super) fn tried(&self, text: bool) -> impl Iterator<Item = &Entry> {
        let entries = self.entries.iter();
        entries.filter(move |entry| entry.text == text && entry.strength > 0)
    }

    /// The patterns of this set can use those of all `sets`.
    fn search(
        &self,
        sets: &[Patterns],
        view: View,
        text: bool,
        search: &Options,
    ) -> Result<Vec<Found>, Vec<u8>> {
        let mut answers = Vec::new();
        for entry in self.tried(text) {
            // The flags t and b limit a test to one kind of file, and a search
            // for other bytes than text is one for the other kind.
            let first = &entry.lines[0];
            let searches = matches!(first.kind, Kind::Regex | Kind::Search) && !text;
            let binary = first.flags.binary || searches;
            if binary && (search.readable || first.flags.text) {
                continue;
            }
            let mut run = Run {
                sets,
                search,
                found: Found::default(),
                separate: false,
                nested: 0,
                calls: 0,
                depth: 0,
            };
            if let Err(problem) = run.entry(self, entry, view, Spot::front(0), false) {
                let mut text = run.found.description;
                if !text.is_empty() {
                    text.push(b' ');
                }
                text.extend(problem.bytes());
                return Err(text);
            }
            if run.found.said {
                // One MIME type is enough for any search.
                let done = !search.all || search.kinds && !run.found.mime.is_empty();
                answers.push(run.found);
                if done {
                    break;
                }
            }
        }
        Ok(answers)
    }
}

struct Run<'a> {
    sets: &'a [Patterns],
    search: &'a Options<'a>,
    found: Found,
    /// A blank goes before the next message.
    separate: bool,
    /// How many patterns have spoken inside of `indirect`.
    nested: usize,
    calls: usize,
    depth: usize,
}

/// What a line read from the file, for its message.
enum Shown {
    Nothing,
    /// The value and its size in bytes.
    Number(u64, usize),
    Float(f64),
    Text(Vec<u8>),
}

struct Hit {
    /// Where relative offsets count from.
    end: Spot,
    shown: Shown,
}

impl Run<'_> {
    /// Gives whether the first line matched. A name always does. The entry is one
    /// of `set`.
    fn entry(
        &mut self,
        set: &Patterns,
        entry: &Entry,
        view: View,
        base: Spot,
        flip: bool,
    ) -> Result<bool, String> {
        let mut ends = vec![base];
        // Whether a line has matched at each level, for `default`.
        let mut matched = vec![false; 2];
        // The deepest level whose lines are to be tried.
        let mut open = 0;
        let mut any = false;
        for line in &entry.lines {
            let level = line.level;
            if level > open {
                continue;
            }
            open = level;
            ends.resize(ends.len().max(level + 2), base);
            matched.resize(matched.len().max(level + 2), false);
            let last = ends[level.saturating_sub(1)];
            let hit = match line.kind {
                Kind::Name => Some(Hit {
                    end: base,
                    shown: Shown::Nothing,
                }),
                Kind::Clear => {
                    matched[level] = false;
                    Some(Hit {
                        end: last,
                        shown: Shown::Nothing,
                    })
                }
                Kind::Default if matched[level] => None,
                _ => self.line(line, view, base, last, flip)?,
            };
            if let Some(trace) = self.search.trace {
                let result = if hit.is_some() { "matches" } else { "no" };
                let file = String::from_utf8_lossy(&set.files[entry.file]);
                trace(format!(
                    "{file}, {}: {}: {result}",
                    line.number,
                    line.show()
                ));
            }
            let Some(hit) = hit else {
                if level == 0 {
                    return Ok(false);
                }
                continue;
            };
            if line.kind != Kind::Clear {
                matched[level] = true;
            }
            any |= line.kind != Kind::Name;
            ends[level] = hit.end;
            matched[level + 1] = false;
            open = level + 1;
            if !matches!(line.kind, Kind::Name | Kind::Use | Kind::Indirect) {
                self.say(line, &hit.shown);
            }
            for (kept, given) in [
                (&mut self.found.mime, &line.mime),
                (&mut self.found.extensions, &line.extensions),
                (&mut self.found.apple, &line.apple),
            ] {
                if kept.is_empty() {
                    kept.clone_from(given);
                }
            }
        }
        Ok(any)
    }

    fn say(&mut self, line: &Line, shown: &Shown) {
        if line.message.is_empty() {
            return;
        }
        if line.level > 0 && self.separate && !line.joined {
            self.found.description.push(b' ');
        }
        self.separate = true;
        self.found.said = true;
        let text = write(&line.message, shown, line.kind, self.search.raw);
        self.found.description.extend(text);
    }

    fn line(
        &mut self,
        line: &Line,
        view: View,
        base: Spot,
        last: Spot,
        flip: bool,
    ) -> Result<Option<Hit>, String> {
        let Some(spot) = offset(line, view, base, last, flip) else {
            return Ok(None);
        };
        let hit = |distance: usize, shown| {
            let end = spot.plus(distance as i64)?;
            Some(Hit { end, shown })
        };
        Ok(match line.kind {
            Kind::Default => hit(0, Shown::Nothing),
            Kind::Offset => {
                let number = Value::Number(spot.at as u64);
                self.numbers(line, number).and_then(|shown| hit(0, shown))
            }
            Kind::Use => self.call(line, view, spot, flip)?,
            Kind::Indirect => self.indirect(line, view, spot)?,
            kind => {
                let least = match kind {
                    Kind::Counted => line.prefix.0,
                    Kind::Guid(_) => 16,
                    kind => kind.width().unwrap_or(0),
                };
                let bytes = view.from(spot).filter(|bytes| bytes.len() >= least);
                match (kind, bytes) {
                    // Bytes that are not there differ from any value.
                    (_, None) if line.operator == b'!' => hit(0, Shown::Nothing),
                    (_, None) => None,
                    (Kind::Guid(order), Some(bytes)) => bytes.first_chunk().and_then(|bytes| {
                        let text = guid(bytes, turn(order, flip));
                        let same = matches!(&line.value, Value::Bytes(value) if *value == text);
                        holds(line, same).then_some(())?;
                        hit(least, Shown::Text(text))
                    }),
                    (kind, Some(bytes)) if kind.is_text() => self
                        .text(line, bytes, flip)
                        .and_then(|(length, shown)| hit(length, shown)),
                    (_, Some(bytes)) => {
                        let value = read(line, &bytes[..least], flip);
                        self.numbers(line, value)
                            .and_then(|shown| hit(least, shown))
                    }
                }
            }
        })
    }

    fn numbers(&self, line: &Line, value: Value) -> Option<Shown> {
        let width = line.kind.width().unwrap_or(8);
        match (value, &line.value) {
            (Value::Float(value), wanted) => {
                // A float has only its own precision, also in a pattern.
                let own = |value: f64| match width {
                    4 => f64::from(value as f32),
                    _ => value,
                };
                let value = match line.mask {
                    Some((operator, mask)) => own(change_float(operator, value, own(mask as f64))),
                    None => value,
                };
                let holds = match (line.operator, wanted) {
                    (b'x', _) => true,
                    (operator, Value::Float(wanted)) => {
                        let wanted = own(*wanted);
                        match operator {
                            b'=' => value == wanted,
                            b'!' => value != wanted,
                            b'<' => value < wanted,
                            b'>' => value > wanted,
                            _ => false,
                        }
                    }
                    _ => false,
                };
                holds.then_some(Shown::Float(value))
            }
            (Value::Number(value), wanted) => {
                let value = match line.mask {
                    Some((operator, mask)) => change(operator, value, mask),
                    None => value,
                };
                let value = extend(value, width, line.unsigned);
                let wanted = match wanted {
                    Value::Number(wanted) => *wanted,
                    _ => 0,
                };
                let below = if line.unsigned {
                    value < wanted
                } else {
                    (value as i64) < wanted as i64
                };
                let holds = match line.operator {
                    b'x' => true,
                    b'=' => value == wanted,
                    b'!' => value != wanted,
                    b'<' => below,
                    b'>' => !below && value != wanted,
                    b'&' => value & wanted == wanted,
                    _ => value & wanted != wanted,
                };
                holds.then_some(Shown::Number(value, width))
            }
            _ => None,
        }
    }

    /// `use` tries the lines of a `name` from this offset. The first set that has
    /// the name counts.
    fn call(
        &mut self,
        line: &Line,
        view: View,
        spot: Spot,
        flip: bool,
    ) -> Result<Option<Hit>, String> {
        let Value::Bytes(name) = &line.value else {
            return Ok(None);
        };
        let (name, turned) = match name.strip_prefix(b"^") {
            Some(name) => (name, true),
            None => (&name[..], false),
        };
        let named = |set| Some((set, Patterns::name(set, name)?));
        let Some((set, entry)) = self.sets.iter().find_map(named) else {
            let name = String::from_utf8_lossy(name);
            return Err(format!("cannot find entry `{name}'"));
        };
        self.calls += 1;
        let limit = self.search.bounds.named;
        if self.calls >= limit {
            return Err(format!("name use count ({limit}) exceeded"));
        }
        let before = self.found.description.len();
        let found = self.entry(set, entry, view, spot, flip != turned)?;
        self.calls -= 1;
        self.nested += usize::from(self.found.description.len() > before);
        if found && !line.message.is_empty() && !line.joined {
            self.found.description.push(b' ');
        }
        Ok(found.then_some(Hit {
            end: spot,
            shown: Shown::Nothing,
        }))
    }

    /// `indirect` tries every pattern on the file from this offset.
    fn indirect(&mut self, line: &Line, view: View, spot: Spot) -> Result<Option<Hit>, String> {
        let limit = self.search.bounds.indirect;
        if self.depth >= limit {
            return Err(format!("more than {limit} indirect tests"));
        }
        // At the start of the file it would only meet itself again.
        let head = view.from(spot).filter(|_| spot.at > 0);
        let Some(head) = head.filter(|head| !head.is_empty()) else {
            return Ok(None);
        };
        let inner = View {
            head,
            size: head.len() as i64,
            ..view
        };
        let outer = std::mem::take(&mut self.found);
        let separate = self.separate;
        let nested = self.nested;
        self.depth += 1;
        let mut answer = None;
        let sets = self.sets.iter();
        for (set, entry) in sets.flat_map(|set| set.tried(false).map(move |entry| (set, entry))) {
            self.found = Found::default();
            self.separate = false;
            self.entry(set, entry, inner, Spot::front(0), false)?;
            if self.found.said {
                answer = Some(std::mem::take(&mut self.found));
                break;
            }
        }
        self.depth -= 1;
        self.found = outer;
        self.separate = separate;
        let Some(answer) = answer else {
            return Ok(None);
        };
        let out = &mut self.found;
        out.said = true;
        out.description.extend(&line.message);
        {
            if nested > 0 {
                out.description.extend(b"\n- ");
            }
            self.nested += 1;
            self.separate = true;
        }
        out.description.extend(answer.description);
        if !line.message.is_empty() && !line.joined {
            out.description.push(b' ');
        }
        for (kept, given) in [
            (&mut out.mime, answer.mime),
            (&mut out.extensions, answer.extensions),
            (&mut out.apple, answer.apple),
        ] {
            if kept.is_empty() {
                *kept = given;
            }
        }
        Ok(Some(Hit {
            end: spot,
            shown: Shown::Nothing,
        }))
    }

    /// `bytes` start at the offset. Gives how far the match goes.
    fn text(&self, line: &Line, bytes: &[u8], flip: bool) -> Option<(usize, Shown)> {
        let wanted = match &line.value {
            Value::Bytes(wanted) => &wanted[..],
            _ => b"",
        };
        let hit = |end: usize, text: &[u8]| {
            let text = if line.flags.trim {
                text.trim_ascii()
            } else {
                text
            };
            Some((end, Shown::Text(self.shown(text))))
        };
        match line.kind {
            Kind::Regex => {
                let limit = match (line.range, line.flags.lines) {
                    (0, _) => self.search.bounds.regex,
                    (range, true) => range.saturating_mul(LINE_LENGTH),
                    (range, false) => range,
                };
                let limit = limit.min(self.search.bounds.regex);
                let mut part = &bytes[..bytes.len().min(limit)];
                if line.flags.lines && line.range > 0 {
                    let ends = part.iter().enumerate().filter(|end| *end.1 == b'\n');
                    if let Some((end, _)) = { ends }.nth(line.range - 1) {
                        part = &part[..=end];
                    }
                }
                // The last byte is not looked at, and nothing after a NUL is.
                let part = &part[..part.len().saturating_sub(1)];
                let part = until(part, |b| b == 0);
                let found = match &line.regex {
                    Some(regex) => regex.find_bytes(part).ok()?,
                    None => return hit(0, b""),
                };
                match (line.operator, found) {
                    (b'=', Some(found)) => {
                        let end = if line.flags.start {
                            found.start
                        } else {
                            found.end
                        };
                        hit(end, &part[found])
                    }
                    (b'!', None) => hit(0, b""),
                    _ => None,
                }
            }
            Kind::Search => {
                if line.operator == b'x' {
                    return hit(0, until(bytes, |b| b == 0));
                }
                // The last place where the characters still fit.
                let most = (bytes.len() + 1).saturating_sub(wanted.len().max(1));
                let places = match line.range {
                    0 => most,
                    range => range.min(most),
                };
                let found =
                    (0..places).find(|&at| compare(wanted, &bytes[at..], line.flags).is_eq());
                match (line.operator, found) {
                    (b'=', Some(at)) => {
                        let end = if line.flags.start {
                            at
                        } else {
                            at + wanted.len()
                        };
                        // The reference prints from the start of its search,
                        // and as many bytes as are left after the match.
                        hit(end, until(&bytes[..bytes.len() - at], |b| b == 0))
                    }
                    (b'!', None) => hit(wanted.len(), b""),
                    (b'<' | b'>', _) if ordered(line, wanted, bytes) => hit(wanted.len(), b""),
                    _ => None,
                }
            }
            Kind::Text16(order) => {
                let text = narrow(bytes, turn(order, flip));
                // Here a NUL at the end of a value also stands for the end of the
                // file, as in the reference.
                let mut padded = text.clone();
                padded.resize(text.len().max(wanted.len()), 0);
                let holds = line.operator == b'x' || ordered(line, wanted, &padded);
                holds.then_some(())?;
                match line.operator {
                    b'=' | b'!' => hit(wanted.len(), until(wanted, |b| b == 0)),
                    _ => hit(text.len(), until(&text, |b| b == b'\n')),
                }
            }
            Kind::Counted => {
                let (width, order, inclusive) = line.prefix;
                let length = join(bytes.get(..width)?, order) as usize;
                let length = length.checked_sub(if inclusive { width } else { 0 })?;
                let text = &bytes[width..];
                let text = &text[..text.len().min(length)];
                (line.operator == b'x' || ordered(line, wanted, text)).then_some(())?;
                let any = line.operator == b'x';
                hit(width + length, until(text, |b| b == 0 || any && b == b'\n'))
            }
            Kind::Octal => {
                (line.operator == b'x' || ordered(line, wanted, bytes)).then_some(())?;
                let digits = bytes.iter().take_while(|b| (b'0'..=b'7').contains(b));
                let value = digits
                    .clone()
                    .fold(0u64, |n, b| n << 3 | u64::from(b - b'0'));
                hit(digits.count(), value.to_string().as_bytes())
            }
            _ => {
                let bytes = match line.range {
                    0 => bytes,
                    range => &bytes[..bytes.len().min(range)],
                };
                let any = line.operator == b'x';
                (any || ordered(line, wanted, bytes)).then_some(())?;
                if matches!(line.operator, b'=' | b'!') {
                    return hit(wanted.len(), until(wanted, |b| b == 0));
                }
                let window = &bytes[..bytes.len().min(STRING_LIMIT)];
                let mut text = until(window, |b| b == 0);
                // What is printed for its own sake ends with the line.
                if any || wanted == b"\0" {
                    text = until(text, |b| b == b'\n' || b == b'\r');
                }
                if window.len() == STRING_LIMIT && text.len() == STRING_LIMIT {
                    return hit(0, text);
                }
                let end = if line.flags.trim {
                    let lead = text.len() - text.trim_ascii_start().len();
                    lead + text.trim_ascii().len()
                } else {
                    text.len()
                };
                hit(end, text)
            }
        }
    }

    fn shown(&self, text: &[u8]) -> Vec<u8> {
        if self.search.raw {
            return text[..text.len().min(VALUE_LIMIT)].to_vec();
        }
        let text = &text[..text.len().min(VALUE_LIMIT)];
        let mut out = Vec::with_capacity(text.len());
        for &b in text {
            if b == b' ' || b.is_ascii_graphic() {
                out.push(b);
            } else {
                out.extend(format!("\\{b:03o}").bytes());
            }
        }
        out.truncate(VALUE_LIMIT);
        out
    }
}

/// Printing ASCII, and the controls that text holds.
pub fn is_plain(b: u8) -> bool {
    matches!(b, 7..=13 | 27 | 0x20..=0x7e)
}

fn until(bytes: &[u8], end: impl Fn(u8) -> bool) -> &[u8] {
    let end = bytes.iter().position(|&b| end(b));
    &bytes[..end.unwrap_or(bytes.len())]
}

/// Where a line looks. An offset before the start is nowhere.
fn offset(line: &Line, view: View, base: Spot, last: Spot, flip: bool) -> Option<Spot> {
    let place = &line.place;
    let start = if place.relative { last } else { base };
    let spot = match &place.pointer {
        _ if place.from_end => {
            view.tail.get()?;
            Spot {
                at: view.size.checked_add(place.offset)?,
                back: true,
            }
        }
        None if line.kind == Kind::Indirect && !line.from_entry && !place.relative => {
            Spot::front(place.offset)
        }
        None => start.plus(place.offset)?,
        Some(pointer) => {
            let from = if pointer.relative { last } else { base };
            let value = follow(pointer, view, from.plus(place.offset)?, flip)?;
            if place.relative {
                last.plus(value)?
            } else {
                Spot::front(value)
            }
        }
    };
    (spot.at >= 0).then_some(spot)
}

/// The value of a pointer, with its change.
fn follow(pointer: &Pointer, view: View, at: Spot, flip: bool) -> Option<i64> {
    let get = |at: Spot| {
        let (width, order) = match pointer.letter {
            b'b' | b'c' | b'B' | b'C' => (1, Order::Little),
            b'h' | b's' => (2, Order::Little),
            b'H' | b'S' => (2, Order::Big),
            b'i' | b'l' => (4, Order::Little),
            b'I' | b'L' => (4, Order::Big),
            b'm' => (4, Order::Middle),
            b'e' | b'f' | b'g' | b'q' => (8, Order::Little),
            b'o' => (0, Order::Native),
            _ => (8, Order::Big),
        };
        let bytes = view.from(at)?;
        if width == 0 {
            let digits = bytes.iter().skip_while(|b| **b == b' ');
            let digits = digits.take_while(|b| (b'0'..=b'7').contains(b)).take(21);
            return Some(digits.fold(0, |n, b| n << 3 | i64::from(b - b'0')));
        }
        let raw = join(bytes.get(..width)?, turn(order, flip));
        Some(match pointer.letter {
            b'i' | b'I' => id3(raw) as i64,
            b'e' | b'f' | b'g' | b'E' | b'F' | b'G' => f64::from_bits(raw) as i64,
            _ => extend(raw, width, !pointer.signed) as i64,
        })
    };
    let value = get(at)?;
    let Some((operator, amount)) = pointer.change else {
        return Some(value);
    };
    let amount = match amount {
        Amount::Number(n) => n,
        Amount::At(distance) => get(at.plus(distance)?)?,
    };
    Some(match operator {
        b'+' => value.wrapping_add(amount),
        b'-' => value.wrapping_sub(amount),
        b'*' => value.wrapping_mul(amount),
        b'/' => value.checked_div(amount)?,
        b'%' => value.checked_rem(amount)?,
        b'&' => value & amount,
        b'|' => value | amount,
        _ => value ^ amount,
    })
}

fn turn(order: Order, flip: bool) -> Order {
    match order {
        Order::Little if flip => Order::Big,
        Order::Big if flip => Order::Little,
        order => order,
    }
}

/// An unsigned number from up to eight bytes.
fn join(bytes: &[u8], order: Order) -> u64 {
    let up = |n: u64, &b: &u8| n << 8 | u64::from(b);
    match order {
        Order::Big => bytes.iter().fold(0, up),
        Order::Middle => match bytes {
            &[a, b, c, d] => u64::from(u32::from_be_bytes([b, a, d, c])),
            _ => 0,
        },
        Order::Little => bytes.iter().rev().fold(0, up),
        Order::Native if cfg!(target_endian = "big") => bytes.iter().fold(0, up),
        Order::Native => bytes.iter().rev().fold(0, up),
    }
}

fn id3(raw: u64) -> u64 {
    (0..4).fold(0, |n, i| n | (raw >> (8 * i) & 0x7f) << (7 * i))
}

/// Keep `width` bytes of a number, with the sign unless there is none.
pub fn extend(value: u64, width: usize, unsigned: bool) -> u64 {
    if width >= 8 {
        return value;
    }
    let shift = 64 - 8 * width;
    if unsigned {
        value << shift >> shift
    } else {
        ((value << shift) as i64 >> shift) as u64
    }
}

fn read(line: &Line, bytes: &[u8], flip: bool) -> Value {
    let order = match line.kind {
        Kind::Integer(_, order)
        | Kind::Float(_, order)
        | Kind::Date(_, order, _)
        | Kind::DosDate(order)
        | Kind::DosTime(order)
        | Kind::Id3(order) => turn(order, flip),
        _ => Order::Native,
    };
    let raw = join(bytes, order);
    match line.kind {
        Kind::Float(4, _) => Value::Float(f32::from_bits(raw as u32).into()),
        Kind::Float(..) => Value::Float(f64::from_bits(raw)),
        Kind::Id3(_) => Value::Number(id3(raw)),
        _ => Value::Number(raw),
    }
}

/// Division by nothing leaves the value as it is.
fn change(operator: u8, value: u64, by: u64) -> u64 {
    match operator {
        b'&' => value & by,
        b'|' => value | by,
        b'^' => value ^ by,
        b'+' => value.wrapping_add(by),
        b'-' => value.wrapping_sub(by),
        b'*' => value.wrapping_mul(by),
        b'/' => value.checked_div(by).unwrap_or(value),
        _ => value.checked_rem(by).unwrap_or(value),
    }
}

fn change_float(operator: u8, value: f64, by: f64) -> f64 {
    match operator {
        b'+' => value + by,
        b'-' => value - by,
        b'*' => value * by,
        b'/' if by != 0.0 => value / by,
        _ => value,
    }
}

fn holds(line: &Line, same: bool) -> bool {
    match line.operator {
        b'x' => true,
        b'=' => same,
        b'!' => !same,
        _ => false,
    }
}

fn ordered(line: &Line, wanted: &[u8], bytes: &[u8]) -> bool {
    // With fewer bytes than the value has, there is nothing to put in order.
    if bytes.len() < wanted.len() {
        return line.operator == b'!';
    }
    let order = compare(wanted, bytes, line.flags);
    match line.operator {
        b'=' => order.is_eq(),
        b'!' => order.is_ne(),
        b'<' => order.is_lt(),
        b'>' => order.is_gt(),
        _ => false,
    }
}

/// How the start of `bytes` compares with a pattern, which decides how much of
/// it counts. The end of the bytes comes before any character, a NUL too.
fn compare(wanted: &[u8], bytes: &[u8], flags: Flags) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Less};
    let blank = |b: &u8| b.is_ascii_whitespace();
    let mut left = bytes;
    let mut pattern = wanted;
    while let Some((&want, after)) = pattern.split_first() {
        pattern = after;
        if flags.compact && blank(&want) {
            let run = left.iter().take_while(|b| blank(b)).count();
            if run == 0 {
                return left.first().map_or(Less, |have| have.cmp(&want));
            }
            left = &left[1..];
            if !pattern.first().is_some_and(blank) {
                left = left.trim_ascii_start();
            }
            continue;
        }
        if flags.optional && blank(&want) {
            left = left.trim_ascii_start();
            continue;
        }
        let Some(&have) = left.first() else {
            return Less;
        };
        let folded = if flags.lower && want.is_ascii_lowercase() {
            have.to_ascii_lowercase()
        } else if flags.upper && want.is_ascii_uppercase() {
            have.to_ascii_uppercase()
        } else {
            have
        };
        match folded.cmp(&want) {
            Equal => left = &left[1..],
            other => return other,
        }
    }
    let goes_on = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    if flags.word && left.first().is_some_and(goes_on) {
        return std::cmp::Ordering::Greater;
    }
    Equal
}

/// Text of two bytes a character. One whose low byte is empty becomes a blank.
fn narrow(bytes: &[u8], order: Order) -> Vec<u8> {
    let mut out = Vec::new();
    for pair in bytes.chunks_exact(2).take(STRING_LIMIT) {
        let (low, high) = match order {
            Order::Big => (pair[1], pair[0]),
            _ => (pair[0], pair[1]),
        };
        match (low, high) {
            (0, 0) => break,
            (0, _) => out.push(b' '),
            _ => out.push(low),
        }
    }
    out
}

/// RFC 9562 gives the text form. The first fields can be little-endian.
fn guid(bytes: &[u8; 16], order: Order) -> Vec<u8> {
    let part = |from: usize, to: usize| join(&bytes[from..to], order);
    let tail = bytes[10..].iter().map(|b| format!("{b:02X}"));
    format!(
        "{:08X}-{:04X}-{:04X}-{:04X}-{}",
        part(0, 4),
        part(4, 6),
        part(6, 8),
        join(&bytes[8..10], Order::Big),
        tail.collect::<String>()
    )
    .into_bytes()
}

/// The conversion of a message: where it starts, where its letter is, and any
/// size letters before that.
fn conversion(message: &[u8]) -> Option<(usize, usize, usize)> {
    let start = message.iter().position(|&b| b == b'%')?;
    let mut end = start + 1;
    let skip = |end: &mut usize, set: &dyn Fn(u8) -> bool| {
        while message.get(*end).is_some_and(|&b| set(b)) {
            *end += 1;
        }
    };
    skip(&mut end, &|b| b"#-0+ '".contains(&b));
    skip(&mut end, &|b| b.is_ascii_digit());
    if message.get(end) == Some(&b'.') {
        end += 1;
        skip(&mut end, &|b| b.is_ascii_digit());
    }
    let size = end;
    skip(&mut end, &|b| b"hlqjzLt".contains(&b));
    Some((start, size, end))
}

/// A message holds at most one conversion, and it suits the type.
pub fn check(message: &[u8], kind: Kind) -> Result<(), &'static str> {
    let Some((start, size, end)) = conversion(message) else {
        return Ok(());
    };
    let suits = matches!(
        (kind, &message[size..end], message.get(end)),
        (Kind::Integer(1, _), b"", Some(b'c'))
            | (
                Kind::Integer(1..=4, _) | Kind::Id3(_),
                b"",
                Some(b'd' | b'i' | b'o' | b'u' | b'x' | b'X')
            )
            | (
                Kind::Integer(8, _) | Kind::Offset,
                b"ll",
                Some(b'd' | b'i' | b'o' | b'u' | b'x' | b'X')
            )
            | (
                Kind::Float(..),
                b"",
                Some(b'e' | b'E' | b'f' | b'F' | b'g' | b'G')
            )
            | (
                Kind::Date(..) | Kind::DosDate(_) | Kind::DosTime(_) | Kind::Guid(_),
                b"",
                Some(b's')
            )
    ) || kind.is_text() && size == end && message.get(end) == Some(&b's');
    let flags = message[start..size].iter().any(|b| b"+ '".contains(b));
    let long = message[start..size]
        .split(|b| !b.is_ascii_digit())
        .any(|n| n.len() > 4);
    if !suits || flags || long {
        return Err("the conversion is not valid");
    }
    if message[end..].contains(&b'%') {
        return Err("there is more than one conversion");
    }
    Ok(())
}

fn write(message: &[u8], shown: &Shown, kind: Kind, raw: bool) -> Vec<u8> {
    let Some((start, size, end)) = conversion(message) else {
        return message.to_vec();
    };
    let letter = message[end];
    // `check` let only digits, flags, and a dot come here.
    let layout = String::from_utf8_lossy(&message[start..size]).into_owned();
    let value = match shown {
        Shown::Number(value, width) => match kind {
            Kind::Date(4, _, clock) => pad(&layout, date((*value as u32).into(), clock).as_bytes()),
            Kind::Date(_, _, clock) => pad(&layout, date(*value, clock).as_bytes()),
            Kind::DosDate(_) => pad(&layout, dos_date(*value).as_bytes()),
            Kind::DosTime(_) => pad(&layout, dos_time(*value).as_bytes()),
            _ if letter == b'c' && raw => vec![*value as u8],
            _ if letter == b'c' && is_plain(*value as u8) => pad(&layout, &[*value as u8]),
            _ if letter == b'c' => pad(&layout, format!("\\{:03o}", *value as u8).as_bytes()),
            _ => {
                let signed = matches!(letter, b'd' | b'i');
                let text = match (signed, *width) {
                    (true, 8) => (*value as i64).to_string(),
                    (true, _) => (*value as i32).to_string(),
                    (false, 8) => value.to_string(),
                    (false, _) => (*value as u32).to_string(),
                };
                number(&layout, letter, &text)
            }
        },
        Shown::Float(value) if value.is_nan() => {
            let sign = if value.is_sign_negative() { "-" } else { "" };
            let text = format!("{sign}nan");
            let text = if letter.is_ascii_uppercase() {
                text.to_uppercase()
            } else {
                text
            };
            // Neither zeros nor a precision apply.
            let width = layout.split('.').next().unwrap_or_default();
            let width = width.trim_start_matches(['%', '#', '0', '-']);
            let left = if layout.contains('-') { "-" } else { "" };
            let layout = format!("%{left}{width}");
            pad(&layout, text.as_bytes())
        }
        Shown::Float(value) => number(&layout, letter, &value.to_string()),
        Shown::Text(text) => pad(&layout, text),
        Shown::Nothing => Vec::new(),
    };
    [&message[..start], &value, &message[end + 1..]].concat()
}

fn number(layout: &str, letter: u8, text: &str) -> Vec<u8> {
    let spec = format!("{layout}{}", letter as char);
    bu_fmt::number(&spec, text)
        .unwrap_or_else(|| text.to_owned())
        .into_bytes()
}

/// `%-12.5s`
fn pad(layout: &str, text: &[u8]) -> Vec<u8> {
    let left = layout.contains('-');
    let digits = layout.trim_start_matches(|c: char| !c.is_ascii_digit() && c != '.');
    let (width, most) = digits
        .split_once('.')
        .map_or((digits, None), |(w, p)| (w, Some(p)));
    let width: usize = width.parse().unwrap_or(0);
    let most = most.map_or(usize::MAX, |n| n.parse().unwrap_or(0));
    let text = &text[..text.len().min(most)];
    let blanks = vec![b' '; width.saturating_sub(text.len())];
    if left {
        [text, &blanks].concat()
    } else {
        [&blanks, text].concat()
    }
}

const INVALID: &str = "*Invalid datetime*";

pub(super) fn date(value: u64, clock: Clock) -> String {
    let seconds = match clock {
        // 1601 is 134774 days before 1970.
        Clock::Windows => value as i64 / 10_000_000 - 134_774 * 86_400,
        _ => value as i64,
    };
    let zone = match clock {
        Clock::Local => {
            let name = std::env::var("TZ").ok();
            bu_time::Zone::load(name.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
        }
        _ => bu_time::Zone::utc(),
    };
    bu_time::Timestamp::new(seconds, 0)
        .and_then(|time| zone.format(time, "%a %b %e %H:%M:%S %Y"))
        .ok()
        // A year has at most four characters there.
        .filter(|text| text.rsplit(' ').next().is_some_and(|year| year.len() <= 4))
        .unwrap_or_else(|| INVALID.into())
}

/// FAT counts days, months, and years since 1980 in 5, 4, and 7 bits.
pub(super) fn dos_date(value: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = (value >> 5 & 15) as usize;
    let month = MONTHS.get(month.wrapping_sub(1)).unwrap_or(&"?");
    format!("{month} {:02} {}", value & 31, 1980 + (value >> 9 & 127))
}

/// Pairs of seconds, minutes, and hours in 5, 6, and 5 bits.
pub(super) fn dos_time(value: u64) -> String {
    let (hour, minute) = (value >> 11 & 31, value >> 5 & 63);
    format!("{hour:02}:{minute:02}:{:02}", (value & 31) * 2)
}
