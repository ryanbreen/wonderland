//! String escapes: what `%` and a letter stand for in the status line, in captions, in messages, and in the names of files.
use crate::model::{Id, Over, Session, Window};
use bu_mux::cell::{self, Colour, Glyph, Look};
use std::time::Duration;

/// No text gets longer, whatever its escapes ask for, and no number in them is bigger.
const MOST: usize = 1 << 16;
const BIGGEST: usize = 10_000;

/// The usual look of messages, captions, and the status line.
pub const STANDOUT: Look = Look {
    fg: Colour::Default,
    bg: Colour::Default,
    line: Colour::Default,
    attrs: cell::REVERSE,
    link: 0,
};

/// The bit of standout, which no window has: a program that asks for italics gets standout.
const STANDS_OUT: u16 = cell::ITALICS;

/// Bits of attributes for letters, and for the digits of hexadecimal numbers.
const ATTRIBUTES: [(char, u16); 6] = [
    ('d', cell::DIM),
    ('u', cell::UNDERSCORE),
    ('b', cell::BOLD),
    ('r', cell::REVERSE),
    ('s', STANDS_OUT),
    ('B', cell::BLINK),
];

/// A color, or `None` to leave it as it is.
fn color(letter: char, now: Colour) -> Option<Colour> {
    if letter == '.' {
        return Some(now);
    }
    let at = "krgybmcw"
        .find(letter.to_ascii_lowercase())
        .map(|at| at as u8);
    match letter {
        'd' | 'D' => Some(Colour::Default),
        'i' => Some(match now {
            Colour::Basic(n @ 8..=15) => Colour::Basic(n - 8),
            now => now,
        }),
        'I' => Some(match now {
            Colour::Basic(n @ 0..=7) => Colour::Basic(n + 8),
            now => now,
        }),
        '0'..='7' => Some(Colour::Basic(letter as u8 - b'0')),
        '8' => Some(Colour::Basic(8)),
        '9' => Some(Colour::Default),
        letter => at.map(|at| {
            Colour::Basic(if letter.is_ascii_uppercase() {
                at + 8
            } else {
                at
            })
        }),
    }
}

/// Change a look as `[attribute modifier] [color description]` says.
pub fn restyle(before: Look, change: &str) -> Option<Look> {
    let mut look = before;
    let change = change.trim();
    let kind = change.chars().next().filter(|c| "+-!=".contains(*c));
    let rest = if kind.is_some() { &change[1..] } else { change };
    // Without a kind of change, a word is one of attributes only before a color, or if it is a number.
    let (word, color_of) = match rest.split_once(' ') {
        Some((word, color)) => (word, color.trim()),
        None if kind.is_some()
            || rest.len() < 3 && rest.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (rest, "")
        }
        None => ("", rest),
    };
    let mut bits = 0;
    if let Some(number) = Some(word)
        .filter(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(|word| u16::from_str_radix(word, 16).ok())
    {
        for (at, (_, bit)) in ATTRIBUTES.iter().enumerate() {
            if number >> at & 1 != 0 {
                bits |= bit;
            }
        }
    } else {
        for letter in word.chars() {
            bits |= ATTRIBUTES.iter().find(|&&(known, _)| known == letter)?.1;
        }
    }
    match kind {
        Some('=') => look.attrs = bits,
        Some('-') => look.attrs &= !bits,
        Some('!') => look.attrs ^= bits,
        Some(_) => look.attrs |= bits,
        None => {
            if !word.is_empty() {
                look.attrs = bits;
            }
        }
    }
    // A color alone is that of the letters, which are drawn in the background when all is reversed.
    let swaps = look.attrs & (cell::REVERSE | STANDS_OUT) != 0;
    let (bg, fg, swaps) = match *color_of.chars().collect::<Vec<_>>() {
        [] => return Some(look),
        [fg] => ('.', fg, swaps),
        [bg, fg] => (bg, fg, false),
        ['.', bg, fg] => (bg, fg, swaps),
        _ => return None,
    };
    let (bg, fg) = if swaps { (fg, bg) } else { (bg, fg) };
    (look.fg, look.bg) = (color(fg, look.fg)?, color(bg, look.bg)?);
    Some(look)
}

/// Exchange the bits of a look of the outside for those here, where standout and reverse are two things.
fn inside(mut look: Look) -> Look {
    if look.attrs & cell::REVERSE != 0 {
        look.attrs = look.attrs & !cell::REVERSE | STANDS_OUT;
    }
    look
}

fn outside(mut look: Look) -> Look {
    if look.attrs & STANDS_OUT != 0 {
        look.attrs = look.attrs & !STANDS_OUT | cell::REVERSE;
    }
    look
}

/// For whom a text is, and where.
#[derive(Clone, Copy)]
pub struct Place {
    pub display: Option<Id>,
    /// Who reads it, if that is not the user of the display.
    pub user: Option<usize>,
    pub window: Option<Id>,
    /// The region has the focus, and shows a window in copy mode.
    pub focus: bool,
    pub copies: bool,
    /// As many columns as there are for it.
    pub width: Option<usize>,
    pub base: Look,
    /// The escape is `^E`, as in the status of a window.
    pub inner: bool,
    /// It is the name of a file, in which programs have no say: a title is the last one that a person gave.
    pub file: bool,
}

impl Place {
    pub fn of(window: Option<Id>) -> Self {
        Self {
            display: None,
            user: None,
            window,
            focus: false,
            copies: false,
            width: None,
            base: Look::default(),
            inner: false,
            file: false,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Mark {
    at: usize,
    percent: usize,
    dots: bool,
}

struct Line<'a> {
    session: &'a Session,
    place: Place,
    out: Vec<Glyph>,
    look: Look,
    looks: Vec<Look>,
    /// How soon it is out of date.
    fresh: Option<u64>,
    /// Where something fills up, and with which look.
    pads: Vec<(usize, Look)>,
    last: usize,
    mark: Option<Mark>,
}

impl Session {
    /// A text with all escapes carried out, and when that changes.
    pub fn expand(&self, place: Place, text: &str) -> (Vec<Glyph>, Option<Duration>) {
        let place = Place {
            base: inside(place.base),
            ..place
        };
        let mut line = Line {
            session: self,
            place,
            out: Vec::new(),
            look: place.base,
            looks: Vec::new(),
            fresh: None,
            pads: Vec::new(),
            last: 0,
            mark: None,
        };
        line.run(text);
        for glyph in &mut line.out {
            glyph.look = outside(glyph.look);
        }
        (line.out, line.fresh.map(Duration::from_secs))
    }

    /// The same without looks.
    pub fn expand_text(&self, place: Place, text: &str) -> String {
        plain(&self.expand(place, text).0)
    }

    /// How the name of a window looks in a list, when something happened in it.
    pub fn noticed(&self, window: &Window, base: Look) -> Look {
        [
            (window.bell, "bell"),
            (window.active && window.monitor, "monitor"),
            (window.silent, "silence"),
        ]
        .iter()
        .find(|(is, _)| *is)
        .and_then(|(_, name)| self.settings.renditions.get(*name))
        .and_then(|change| restyle(base, change))
        .unwrap_or(base)
    }

    /// What the flags of a window say.
    pub fn flags(&self, window: &Window, place: &Place) -> String {
        let mut out = String::new();
        let other = place
            .display
            .and_then(|id| self.displays.get(&id))
            .and_then(|display| display.other);
        if place.window != Some(window.id) && other == Some(window.id) {
            out.push('-');
        }
        let mine = place
            .display
            .and_then(|id| self.displays.get(&id))
            .map(|display| display.user);
        if self.showing(window.id).count() > 1
            || self
                .showing(window.id)
                .any(|display| Some(display.user) != mine)
        {
            out.push('&');
        }
        if window.monitor && window.active {
            out.push('@');
        }
        if window.bell {
            out.push('!');
        }
        if window.log.is_some() {
            out.push_str("(L)");
        }
        if window.is_zombie {
            out.push('Z');
        }
        out
    }

    /// The load averages, read anew after a while.
    pub fn load_averages(&self) -> String {
        let mut load = self.load.borrow_mut();
        if load
            .0
            .is_none_or(|time| time.elapsed() > Duration::from_secs(5))
        {
            let all = bu_proc::Proc::new("/")
                .loadavg()
                .map(|load| load.averages.map(|one| format!("{one:.2}")).join(" "))
                .unwrap_or_default();
            *load = (Some(std::time::Instant::now()), all);
        }
        load.1.clone()
    }
}

pub fn plain(glyphs: &[Glyph]) -> String {
    let mut out = String::new();
    for glyph in glyphs {
        glyph.push_to(&mut out);
    }
    out
}

/// Glyphs for a text. A control character is shown as `^X`, but in a message there is none.
pub fn glyphs(text: &str, look: Look) -> Vec<Glyph> {
    let mut out = Vec::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        cell::push(&mut out, bu_mux::text::seen(c), look);
    }
    out
}

impl Line<'_> {
    fn put(&mut self, text: &str) {
        for c in text.chars() {
            if self.out.len() < MOST {
                cell::push(&mut self.out, bu_mux::text::seen(c), self.look);
            }
        }
    }

    fn user(&self) -> usize {
        self.place
            .user
            .or_else(|| Some(self.session.displays.get(&self.place.display?)?.user))
            .unwrap_or(0)
    }

    fn title<'a>(&self, window: &'a Window) -> &'a str {
        if self.place.file {
            &window.given_title
        } else {
            self.session.title_for(self.user(), window)
        }
    }

    fn number(&mut self, number: i64, width: usize, zero: bool) {
        self.put(&if zero {
            format!("{number:0width$}")
        } else {
            format!("{number:width$}")
        });
    }

    fn sooner(&mut self, seconds: u64) {
        self.fresh = Some(
            self.fresh
                .map_or(seconds, |fresh| fresh.min(seconds))
                .max(1),
        );
    }

    fn date(&mut self, format: &str) {
        let now = bu_mux::now();
        let Ok(time) = bu_time::Timestamp::new(now, 0) else {
            return;
        };
        let text = self
            .session
            .zone
            .strftime(time, format.as_bytes(), &self.session.names)
            .unwrap_or_default();
        self.put(&String::from_utf8_lossy(&text));
        self.sooner(60 - now.rem_euclid(60) as u64);
    }

    fn windows(&mut self, long: bool, from: Option<u32>, to: Option<u32>, without: Option<u32>) {
        let session = self.session;
        let group = session
            .window(self.place.window)
            .and_then(|window| window.group);
        let all: Vec<&Window> = session
            .in_order()
            .into_iter()
            .filter(|window| window.group == group)
            .collect();
        let within: Vec<&&Window> = all
            .iter()
            .filter(|window| {
                from.is_none_or(|from| window.number > from)
                    && to.is_none_or(|to| window.number < to)
                    && Some(window.number) != without
            })
            .collect();
        for (at, window) in within.iter().enumerate() {
            if self.out.len() >= MOST {
                return;
            }
            if at > 0 || from.is_some() {
                self.put("  ");
            }
            let base = self.look;
            self.look = session.noticed(window, base);
            let current = self.place.display.is_some() && self.place.window == Some(window.id);
            self.put(&format!(
                "{}{}{} {}",
                window.number,
                if current { "*" } else { "" },
                if long {
                    session.flags(window, &self.place)
                } else {
                    String::new()
                },
                self.title(window)
            ));
            self.look = base;
        }
        // What comes before the current window ends in the space between the two.
        if to.is_some() && !within.is_empty() {
            self.put("  ");
        }
    }

    fn run(&mut self, text: &str) {
        let session = self.session;
        let escape = if self.place.inner { '\x05' } else { '%' };
        let window = session.window(self.place.window);
        let mut rest = text;
        // Where a part with a condition began, whether something in it was there, and whether that was the part before `%:`.
        let mut part: Option<(usize, bool, Look)> = None;
        let mut skips = false;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            if c != escape {
                // The number of the window, as in older messages.
                if !skips {
                    self.put(c.encode_utf8(&mut [0; 4]));
                }
                continue;
            }
            let bytes = rest.as_bytes();
            let mut at = 0;
            let sign = bytes
                .first()
                .copied()
                .filter(|byte| matches!(byte, b'+' | b'-'));
            at += usize::from(sign.is_some());
            let zero = bytes.get(at) == Some(&b'0');
            at += usize::from(zero);
            let digits = at;
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            let count = (zero || at > digits).then(|| {
                rest[digits..at].bytes().fold(0, |count, digit| {
                    (count * 10 + usize::from(digit - b'0')).min(BIGGEST)
                })
            });
            let long = bytes.get(at) == Some(&b'L');
            at += usize::from(long);
            let width = count.unwrap_or(0).min(1000);
            let letter = rest[at..].chars().next();
            rest = letter.map_or("", |letter| &rest[at + letter.len_utf8()..]);
            match letter {
                Some('?') => {
                    match part.take() {
                        Some((begin, there, look)) if !skips => {
                            if !there {
                                self.out.truncate(begin);
                                self.look = look;
                            }
                        }
                        Some(_) => {}
                        None => {
                            part = Some((self.out.len(), false, self.look));
                            continue;
                        }
                    }
                    skips = false;
                    continue;
                }
                Some(':') if part.is_some() => {
                    let Some((begin, there, look)) = part else {
                        continue;
                    };
                    // What was there stands, and the other part does not come.
                    if there {
                        skips = true;
                    } else {
                        self.out.truncate(begin);
                        self.look = look;
                    }
                    part = Some((self.out.len(), true, look));
                    continue;
                }
                _ if skips => {
                    if letter == Some('{') {
                        rest = rest.split_once('}').map_or("", |(_, after)| after);
                    }
                    continue;
                }
                _ => {}
            }
            let before = self.out.len();
            let mut there = false;
            match letter {
                Some(letter) if letter == escape => self.put(letter.encode_utf8(&mut [0; 4])),
                Some('{') => {
                    let Some((change, after)) = rest.split_once('}') else {
                        self.put("{");
                        continue;
                    };
                    rest = after;
                    if change == "-" {
                        self.look = self.looks.pop().unwrap_or(self.place.base);
                    } else if let Some(look) = restyle(self.look, change) {
                        self.looks.push(self.look);
                        self.look = look;
                    }
                    continue;
                }
                Some('=' | '<') => {
                    self.pad(letter == Some('='), sign, zero, count, long);
                    continue;
                }
                Some('>') => {
                    self.mark = Some(Mark {
                        at: self.out.len(),
                        percent: width.min(100),
                        dots: long,
                    });
                    continue;
                }
                Some('n') => match window {
                    Some(window) => self.number(window.number.into(), width, false),
                    None => self.put(&if width == 0 {
                        "-".to_owned()
                    } else {
                        format!("{:>width$}", "--")
                    }),
                },
                Some('t') => {
                    if let Some(window) = window {
                        self.put(self.title(window));
                    }
                }
                Some('f') => {
                    if let Some(window) = window {
                        let flags = session.flags(window, &self.place);
                        self.put(&flags);
                    }
                }
                Some('h') => {
                    if let Some(window) = window.filter(|window| {
                        !window.hstatus.is_empty()
                            && !self.place.inner
                            && !self.place.file
                            && self.out.len() < MOST
                            && session.may_see(self.user(), window)
                    }) {
                        // It is there once: a status within itself would have no end.
                        let (inner, fresh) = session.expand(
                            Place {
                                inner: true,
                                base: outside(self.look),
                                width: None,
                                ..self.place
                            },
                            &window.hstatus,
                        );
                        self.out.extend(inner);
                        if let Some(fresh) = fresh {
                            self.sooner(fresh.as_secs());
                        }
                    }
                }
                Some('H') => self.put(&session.start.host),
                Some('S') => self.put(session.name()),
                Some('p') => self.put(&session.pid.to_string()),
                Some('e') => {
                    if let Some(window) = window {
                        self.put(&format!(" {}", window.encoding.name()));
                    }
                }
                Some('E') => {
                    there = self
                        .place
                        .display
                        .and_then(|id| session.displays.get(&id))
                        .is_some_and(|display| display.keys.class.is_some())
                }
                Some('F') => there = self.place.focus,
                Some('P') => there = self.place.copies,
                Some('x' | 'X') => {
                    if let Some(window) = window {
                        let shell = [session.settings.shell.clone()];
                        let words = if window.words.is_empty() {
                            &shell[..]
                        } else {
                            &window.words
                        };
                        self.put(&if letter == Some('x') {
                            words.join(" ")
                        } else {
                            words[0].clone()
                        });
                    }
                }
                Some('u') => {
                    if let Some(window) = window {
                        let mine = self
                            .place
                            .display
                            .and_then(|id| session.displays.get(&id))
                            .map(|display| display.user);
                        let mut names: Vec<&str> = session
                            .showing(window.id)
                            .filter(|display| Some(display.user) != mine)
                            .map(|display| &session.users[display.user].name[..])
                            .collect();
                        names.dedup();
                        self.put(&names.join(","));
                    }
                }
                Some('w') => match (sign, window.map(|window| window.number)) {
                    // Without a window here all of them come after it.
                    (Some(b'-'), None) => {}
                    (Some(b'-'), number) => self.windows(long, None, number, None),
                    (Some(_), None) => {
                        self.put("  ");
                        self.windows(long, None, None, None);
                    }
                    (Some(_), number) => self.windows(long, number, None, None),
                    _ => self.windows(long, None, None, None),
                },
                Some('W') => self.windows(
                    long,
                    None,
                    None,
                    window
                        .filter(|_| self.place.display.is_some())
                        .map(|window| window.number),
                ),
                Some('a') => self.date("%P"),
                Some('A') => self.date("%p"),
                Some(letter @ ('c' | 'C')) => self.date(match (letter, zero) {
                    ('c', false) => "%k:%M",
                    ('c', true) => "%H:%M",
                    (_, false) => "%l:%M",
                    _ => "%I:%M",
                }),
                Some('s') => {
                    self.date("%S");
                    self.sooner(1);
                }
                Some('d') => self.date("%d"),
                Some('m') => self.date("%m"),
                Some('y') => self.date("%y"),
                Some('Y') => self.date("%Y"),
                Some('D') => self.date(if long { "%A" } else { "%a" }),
                Some('M') => self.date(if long { "%B" } else { "%b" }),
                Some('l') => {
                    self.put(&session.load_averages());
                    self.sooner(60);
                }
                Some('`') => {
                    if let Some(tick) = session.backticks.get(&(width as u32)) {
                        self.put(tick.shown());
                    }
                }
                other => {
                    match window {
                        Some(window) => self.number(window.number.into(), width, false),
                        None => self.put("-"),
                    }
                    if let Some(letter) = other {
                        self.put(letter.encode_utf8(&mut [0; 4]));
                    }
                }
            }
            if let Some((_, seen, _)) = &mut part {
                *seen |= there || self.out.len() > before;
            }
        }
        if let Some((begin, false, look)) = part {
            self.out.truncate(begin);
            self.look = look;
        }
        if let Some(width) = self.place.width {
            if !self.pads.is_empty() {
                self.settle(width, false);
            }
            self.out.truncate(width);
            // A color goes on to the end of the line.
            if !self.place.inner && self.look != self.place.base {
                self.out.resize(width, Glyph::space(self.look));
            }
        }
    }

    /// Fill up to a place, or cut what is after it.
    fn pad(&mut self, fills: bool, sign: Option<u8>, zero: bool, count: Option<usize>, long: bool) {
        let width = self.place.width;
        let Some(count) = count else {
            if fills {
                self.pads.push((self.out.len(), self.look));
                if width.is_none() {
                    self.put(" ");
                }
            } else if let Some(width) = width.filter(|&width| self.out.len() > width && !long) {
                self.cut(width);
            }
            return;
        };
        let target = match (sign, width) {
            (Some(b'+'), _) if zero => self.last.saturating_add(count),
            (None, _) if zero => count,
            (_, None) => return,
            // A share of all, or of what is left, and columns from the right.
            (None, Some(width)) => count.saturating_mul(width) / 100,
            (Some(b'+'), Some(width)) => self
                .last
                .saturating_add(count.saturating_mul(width.saturating_sub(self.last)) / 100),
            (_, Some(width)) => width.saturating_sub(count),
        };
        if target > 1000 {
            return;
        }
        if fills {
            self.pads.push((self.out.len(), self.look));
        }
        self.settle(target, long);
    }

    fn settle(&mut self, target: usize, long: bool) {
        if self.out.len() > target {
            if !long {
                self.cut(target);
            }
        } else if !self.pads.is_empty() {
            let missing = target - self.out.len();
            let pads = std::mem::take(&mut self.pads);
            for (at, &(place, look)) in pads.iter().enumerate().rev() {
                let share = missing * (at + 1) / pads.len() - missing * at / pads.len();
                self.out.splice(
                    place.min(self.out.len())..place.min(self.out.len()),
                    std::iter::repeat_n(Glyph::space(look), share),
                );
            }
        }
        self.pads.clear();
        self.last = self.out.len();
        self.mark = None;
    }

    fn cut(&mut self, target: usize) {
        let begin = self.last.min(target);
        let excess = self.out.len() - target;
        let (mut front, mut dots) = (0, false);
        if let Some(mark) = self.mark.filter(|mark| mark.at >= begin) {
            let wanted = begin + mark.percent * (target - begin) / 100;
            front = mark.at.saturating_sub(wanted).min(excess);
            dots = mark.dots;
        }
        self.out.drain(begin..begin + front);
        self.out.truncate(target);
        if dots {
            let dot = |out: &mut Vec<Glyph>, from: usize| {
                for glyph in out.iter_mut().skip(from).take(3) {
                    *glyph = Glyph::new('.', glyph.look);
                }
            };
            if front > 0 {
                dot(&mut self.out, begin);
            }
            if front < excess {
                dot(&mut self.out, target.saturating_sub(3).max(begin));
            }
        }
        // Half of a wide character is a space.
        for at in [begin, target.wrapping_sub(1)] {
            if let Some(glyph) = self.out.get_mut(at).filter(|glyph| {
                if at == begin {
                    glyph.width == 0
                } else {
                    glyph.width == 2
                }
            }) {
                *glyph = Glyph::space(glyph.look);
            }
        }
        self.pads.clear();
        self.last = self.out.len();
        self.mark = None;
    }
}

impl crate::model::Region {
    pub fn copies(&self) -> bool {
        self.over.iter().any(|over| matches!(over, Over::Copy(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks() {
        let look = |fg, bg, attrs| {
            Some(Look {
                fg,
                bg,
                attrs,
                ..Look::default()
            })
        };
        let (basic, none) = (Colour::Basic, Colour::Default);
        assert_eq!(restyle(STANDOUT, "= kG"), look(basic(10), basic(0), 0));
        assert_eq!(restyle(STANDOUT, "=kw"), None);
        assert_eq!(restyle(STANDOUT, "r"), look(none, basic(1), cell::REVERSE));
        assert_eq!(
            restyle(Look::default(), "+b r"),
            look(basic(1), none, cell::BOLD)
        );
        assert_eq!(
            restyle(STANDOUT, ".R."),
            look(basic(9), none, cell::REVERSE)
        );
        assert_eq!(
            restyle(Look::default(), "=ub"),
            look(none, none, cell::UNDERSCORE | cell::BOLD)
        );
        assert_eq!(restyle(STANDOUT, "= yd"), look(none, basic(3), 0));
        assert_eq!(restyle(Look::default(), "zz"), None);
    }
}
