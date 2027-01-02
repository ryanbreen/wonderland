//! The current record and its fields. Fields are found only as far as the
//! program asks for them, and stay places in the record until one of them is
//! assigned.
use super::{
    pattern::{Matches, Pattern},
    units,
    value::Value,
    Res,
};
use bu_sys::places::{in_block, BLOCK};
use std::{ops::Range, rc::Rc};

pub(super) type Span = Range<usize>;

/// How FS, FPAT, FIELDWIDTHS, or an argument of split() divides a text.
/// The flag says that a newline separates fields too.
#[derive(Clone)]
pub(super) enum Splitter {
    Space,
    Byte(u8, bool),
    Char(Vec<u8>, bool),
    Every,
    Regex(Rc<Pattern>),
    Content(Rc<Pattern>),
    Widths(Vec<(usize, usize)>),
    Csv,
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n')
}

/// How long a text is that it pays to look through in blocks.
const WIDE: usize = 32;

/// What divides a text.
#[derive(Clone, Copy, PartialEq)]
enum Divider {
    /// Each run, except at the ends of the text.
    Blanks,
    Runs,
    Each,
}

/// Call ADD with each field of S from AT on, in order, and look at 64 bytes at a time. SEPS are
/// the bytes that divide S.
#[inline(always)]
fn divide(s: &[u8], at: usize, seps: &[u8], how: Divider, mut add: impl FnMut(Span)) {
    let (blocks, rest) = s[at..].as_chunks::<BLOCK>();
    let places = |block: &[u8; BLOCK]| seps.iter().fold(0, |all, &sep| all | in_block(block, sep));
    let last = match s.last_chunk() {
        _ if rest.is_empty() => 0,
        // Only the end of these 64 bytes is new.
        Some(block) => places(block) >> (BLOCK - rest.len()),
        None => {
            let mut block = [0; BLOCK];
            block[..rest.len()].copy_from_slice(rest);
            places(&block)
        }
    };
    // The bytes behind the end, which count as blanks, and never as another separator.
    let past = !0 << rest.len();
    let end = if how == Divider::Blanks { past } else { 0 };
    let all = blocks.iter().map(places).chain([last & !past | end]);
    if how == Divider::Each {
        let (mut start, mut from) = (at, at);
        for mut places in all {
            while places != 0 {
                let place = from + places.trailing_zeros() as usize;
                places &= places - 1;
                add(start..place);
                start = place + 1;
            }
            from += BLOCK;
        }
        return add(start..s.len());
    }
    // Where a field begins if one has, and whether the byte before a block is a separator.
    let blanks = how == Divider::Blanks;
    let (mut start, mut before) = ((!blanks).then_some(at), u64::from(blanks));
    let mut from = at;
    for places in all {
        // The first byte of each field, and of the separators behind it, in turns.
        let mut edges = places ^ (places << 1 | before);
        before = places >> (BLOCK - 1);
        while edges != 0 {
            let edge = from + edges.trailing_zeros() as usize;
            edges &= edges - 1;
            match start.take() {
                Some(start) => add(start..edge),
                None => start = Some(edge),
            }
        }
        from += BLOCK;
    }
    if let Some(start) = start {
        add(start..s.len());
    }
}

/// Put S into OUT with TEXT in place of each match of RE, if every match is one of a few bytes.
/// Returns how many there were.
pub(super) fn replace_few(
    re: &Pattern,
    s: &[u8],
    text: &[u8],
    out: &mut Vec<u8>,
) -> Option<usize> {
    let few = re.few().filter(|few| !few.runs)?;
    let mut spans = 0;
    if let [byte] = text {
        let from = out.len();
        out.extend_from_slice(s);
        let out = &mut out[from..];
        divide(s, 0, &few.bytes, Divider::Each, |span| {
            spans += 1;
            if let Some(place) = out.get_mut(span.end) {
                *place = *byte;
            }
        });
    } else {
        divide(s, 0, &few.bytes, Divider::Each, |span| {
            if spans > 0 {
                out.extend_from_slice(text);
            }
            spans += 1;
            out.extend_from_slice(&s[span]);
        });
    }
    Some(spans - 1)
}

impl Splitter {
    /// Call ADD with each field of S from AT on, in order, if S is long enough and a few bytes
    /// divide it. Otherwise the answer is false, and nothing has happened.
    #[inline]
    pub(super) fn divides(&self, s: &[u8], at: usize, add: impl FnMut(Span)) -> bool {
        if s.len() - at < WIDE {
            return false;
        }
        match self {
            Self::Space => divide(s, at, b" \t\n", Divider::Blanks, add),
            Self::Byte(sep, false) => divide(s, at, &[*sep], Divider::Each, add),
            Self::Regex(re) => match re.few() {
                Some(few) if few.runs => divide(s, at, &few.bytes, Divider::Runs, add),
                Some(few) => divide(s, at, &few.bytes, Divider::Each, add),
                None => return false,
            },
            _ => return false,
        }
        true
    }
    /// Add the fields of S that start at AT or later to OUT until it holds
    /// WANT of them. Whether S has no more.
    pub(super) fn split(
        &self,
        s: &[u8],
        at: &mut usize,
        want: usize,
        bytes: bool,
        out: &mut Vec<Span>,
    ) -> Res<bool> {
        if s.is_empty() {
            return Ok(true);
        }
        if want == usize::MAX && self.divides(s, *at, |span| out.push(span)) {
            return Ok(true);
        }
        match self {
            Self::Space => {
                let mut i = *at;
                while out.len() < want {
                    while i < s.len() && blank(s[i]) {
                        i += 1;
                    }
                    if i == s.len() {
                        return Ok(true);
                    }
                    let start = i;
                    while i < s.len() && (s[i] > b' ' || !blank(s[i])) {
                        i += 1;
                    }
                    out.push(start..i);
                }
                *at = i;
                return Ok(i == s.len());
            }
            Self::Byte(sep, newline) => {
                while out.len() < want {
                    let start = *at;
                    let end = s[start..]
                        .iter()
                        .position(|&b| b == *sep || *newline && b == b'\n');
                    let Some(n) = end else {
                        out.push(start..s.len());
                        return Ok(true);
                    };
                    out.push(start..start + n);
                    *at = start + n + 1;
                }
                return Ok(false);
            }
            Self::Char(sep, newline) => {
                let (mut start, mut i) = (0, 0);
                for c in units(s, bytes) {
                    let end = i + c.width();
                    if s[i..end] == **sep || *newline && s[i] == b'\n' {
                        out.push(start..i);
                        start = end;
                    }
                    i = end;
                }
                out.push(start..s.len());
            }
            Self::Every => {
                let mut i = 0;
                for c in units(s, bytes) {
                    out.push(i..i + c.width());
                    i += c.width();
                }
            }
            Self::Regex(re) => {
                // Without a view of its own, a record costs the same however
                // many times the scan takes up again.
                let want = if bytes { usize::MAX } else { want };
                let mut matches = Matches::new(re, s, bytes, *at);
                while out.len() < want {
                    match matches.next()? {
                        Some(m) if m.is_empty() => {}
                        Some(m) => {
                            out.push(*at..m.start);
                            *at = m.end;
                        }
                        None => {
                            out.push(*at..s.len());
                            return Ok(true);
                        }
                    }
                }
                return Ok(false);
            }
            Self::Content(re) => {
                let mut matches = Matches::new(re, s, bytes, 0);
                matches.fresh = true;
                while let Some(m) = matches.next()? {
                    out.push(m);
                }
            }
            Self::Widths(widths) => {
                let mut rest = units(s, bytes).peekable();
                let mut i = 0;
                for &(skip, size) in widths {
                    i += rest.by_ref().take(skip).map(|c| c.width()).sum::<usize>();
                    if rest.peek().is_none() {
                        break;
                    }
                    let start = i;
                    i += rest.by_ref().take(size).map(|c| c.width()).sum::<usize>();
                    out.push(start..i);
                }
            }
            Self::Csv => unreachable!("fields without their quotes are no spans"),
        }
        Ok(true)
    }

    /// The value of FIELDWIDTHS, with an unlimited last width for a star.
    pub(super) fn widths(spec: &str) -> Res<Self> {
        let mut widths = Vec::new();
        for (i, word) in spec.split_whitespace().enumerate() {
            let (skip, width) = word.split_once(':').unwrap_or(("0", word));
            let size = match width {
                "*" => Some(usize::MAX),
                _ => width.parse().ok().filter(|&n| n > 0),
            };
            let (Ok(skip), Some(size)) = (skip.parse(), size) else {
                let at = spec.find(word).unwrap_or(0);
                return Err(format!(
                    "invalid FIELDWIDTHS value, for field {}, near `{}'",
                    i + 1,
                    &spec[at..]
                )
                .into());
            };
            widths.push((skip, size));
            if width == "*" {
                break;
            }
        }
        Ok(Self::Widths(widths))
    }
}

pub(super) fn csv_fields(s: &[u8]) -> Vec<Vec<u8>> {
    let mut fields = Vec::new();
    let mut chars = s.iter().copied().peekable();
    while chars.peek().is_some() {
        let mut quoted = chars.peek() == Some(&b'"');
        if quoted {
            chars.next();
        }
        let mut field = Vec::new();
        loop {
            match chars.next() {
                Some(b'"') if quoted => {
                    if chars.peek() == Some(&b'"') {
                        chars.next();
                        field.push(b'"');
                    } else {
                        quoted = false;
                    }
                }
                Some(b',') if !quoted => {
                    fields.push(field);
                    if chars.peek().is_none() {
                        fields.push(Vec::new());
                    }
                    break;
                }
                Some(c) => field.push(c),
                None => {
                    fields.push(field);
                    break;
                }
            }
        }
    }
    fields
}

#[derive(Debug, Default)]
pub(super) struct Record {
    /// The text is a part of this, which can be the buffer of a reader.
    buf: Rc<Vec<u8>>,
    start: usize,
    end: usize,
    input: bool,
    /// The program has put a string here, which is no number even if it looks like one.
    string: bool,
    /// Or what it has put here is a number, or has no value yet.
    given: Option<Value>,
    spans: Vec<Span>,
    at: usize,
    /// The fields in place of SPANS, once one was assigned.
    values: Vec<Value>,
    changed: bool,
    /// Every field is known.
    split: bool,
    /// So is their number, for --lint. A change of one alone does not ask for that.
    pub(super) counted: bool,
    /// OFS as it was at the last assignment to a field. The text is to be
    /// built from the fields.
    stale: Option<Value>,
    bytes: bool,
    /// The text is known to be ASCII.
    pub(super) ascii: bool,
}

impl Record {
    pub(super) fn new(bytes: bool) -> Self {
        Self {
            bytes,
            split: true,
            counted: true,
            ..Self::default()
        }
    }
    /// Take a new record, and leave a buffer to read the next one into.
    pub(super) fn load(&mut self, text: &mut Vec<u8>) {
        self.replace(text);
        self.begin();
    }
    /// Say that the record just taken is a string of the program.
    pub(super) fn is_string(&mut self) {
        (self.input, self.string) = (false, true);
    }
    /// Say that the program has put V, which is no string, in the place of the record.
    pub(super) fn is(&mut self, v: Value) {
        self.given = Some(v);
    }
    /// Take a new record that is a part of BUF.
    #[inline]
    pub(super) fn point(&mut self, buf: &Rc<Vec<u8>>, part: Span, ascii: bool) {
        if !Rc::ptr_eq(&self.buf, buf) {
            self.buf = buf.clone();
        }
        (self.start, self.end) = (part.start, part.end);
        self.begin();
        self.ascii = ascii;
    }
    #[inline]
    fn begin(&mut self) {
        (self.input, self.string) = (true, false);
        self.ascii = false;
        self.spans.clear();
        self.at = 0;
        if self.changed {
            self.values.clear();
            self.changed = false;
        }
        self.split = false;
        self.counted = false;
        self.stale = None;
        self.given = None;
    }
    fn replace(&mut self, text: &mut Vec<u8>) {
        match Rc::get_mut(&mut self.buf) {
            Some(old) => std::mem::swap(old, text),
            // A value or a reader holds the old text. The next one needs room as well.
            None => {
                let room = Vec::with_capacity(text.capacity());
                self.buf = Rc::new(std::mem::replace(text, room));
            }
        }
        (self.start, self.end) = (0, self.buf.len());
    }
    /// Find fields until there are WANT, or all.
    fn find(&mut self, want: usize, how: &Splitter) -> Res<()> {
        if self.split {
            return Ok(());
        }
        if matches!(how, Splitter::Csv) {
            let fields = csv_fields(self.text()).into_iter();
            self.values.extend(fields.map(|s| Value::input(&s)));
            self.changed = true;
            self.split = true;
        } else {
            let text = &self.buf[self.start..self.end];
            self.split = how.split(text, &mut self.at, want, self.bytes, &mut self.spans)?;
        }
        self.counted = self.split;
        Ok(())
    }
    pub(super) fn find_all(&mut self, how: &Splitter) -> Res<()> {
        self.find(usize::MAX, how)
    }
    pub(super) fn count(&mut self, how: &Splitter) -> Res<usize> {
        self.find_all(how)?;
        self.counted = true;
        Ok(if self.changed {
            self.values.len()
        } else {
            self.spans.len()
        })
    }
    /// Field I, counted from 1.
    #[inline]
    pub(super) fn field(&mut self, i: usize, how: &Splitter) -> Res<Value> {
        if self.spans.len() < i {
            self.find(i, how)?;
        }
        if self.changed {
            return Ok(self.values.get(i - 1).cloned().unwrap_or(Value::Absent));
        }
        Ok(match self.spans.get(i - 1) {
            Some(span) => self.part(span),
            None => Value::Absent,
        })
    }
    /// A part of the text.
    #[inline]
    fn part(&self, span: &Span) -> Value {
        Value::slice(
            &self.buf,
            self.start + span.start..self.start + span.end,
            true,
        )
    }
    /// Find field I, so that it can be looked at.
    #[inline]
    pub(super) fn reach(&mut self, i: usize, how: &Splitter) -> Res<()> {
        if self.spans.len() < i {
            self.find(i, how)?;
        }
        Ok(())
    }
    /// The text of field I, or of the record for 0, if it is known and there is one.
    #[inline]
    pub(super) fn known(&self, i: usize) -> Option<&[u8]> {
        if i == 0 {
            let some = self.stale.is_none() && self.start < self.end;
            return some.then(|| self.text());
        }
        if self.changed {
            return self.values.get(i - 1)?.bytes();
        }
        self.text().get(self.spans.get(i - 1)?.clone())
    }
    /// The fields as values that can be replaced. OFS is what will separate
    /// them in the text.
    pub(super) fn fields(&mut self, how: &Splitter, ofs: Value) -> Res<&mut Vec<Value>> {
        self.find_all(how)?;
        self.convert();
        (self.stale, self.ascii) = (Some(ofs), false);
        Ok(&mut self.values)
    }
    fn convert(&mut self) {
        if !self.changed {
            self.changed = true;
            let spans = std::mem::take(&mut self.spans);
            self.values.clear();
            self.values.extend(spans.iter().map(|span| {
                let (start, end) = (self.start + span.start, self.start + span.end);
                Value::slice(&self.buf, start..end, true)
            }));
            self.spans = spans;
            self.spans.clear();
        }
    }
    /// Add fields without a value, and leave the text as it is.
    pub(super) fn extend(&mut self, count: usize, how: &Splitter) -> Res<()> {
        self.find_all(how)?;
        self.convert();
        self.values.resize(count, Value::Absent);
        Ok(())
    }
    pub(super) fn is_stale(&self) -> bool {
        self.stale.is_some()
    }
    /// The parts of a text that is to be built.
    pub(super) fn parts(&self) -> (&[Value], &Value) {
        (&self.values, self.stale.as_ref().unwrap_or(&Value::Blank))
    }
    pub(super) fn rebuilt(&mut self, text: &mut Vec<u8>) {
        self.replace(text);
        self.ascii = false;
        (self.input, self.string) = (false, false);
        self.stale = None;
        self.given = None;
    }
    #[inline]
    pub(super) fn text(&self) -> &[u8] {
        &self.buf[self.start..self.end]
    }
    pub(super) fn value(&self) -> Value {
        if let Some(v) = &self.given {
            return v.clone();
        }
        if self.start == self.end && !self.input && !self.changed && !self.string {
            return Value::Absent;
        }
        if self.start > 0 || self.end < self.buf.len() {
            return Value::slice(&self.buf, self.start..self.end, self.input);
        }
        Value::shared(&self.buf, self.input)
    }
}

/// The text between the fields: before the first, after each, and after the
/// last.
pub(super) fn separators(s: &[u8], fields: &[Span], mut add: impl FnMut(usize, &[u8])) {
    let mut end = 0;
    for (i, field) in fields.iter().enumerate() {
        add(i, &s[end..field.start]);
        end = field.end;
    }
    add(fields.len(), &s[end..]);
}

#[cfg(test)]
fn joined(fields: &[Span], s: &[u8]) -> String {
    let parts: Vec<_> = fields
        .iter()
        .map(|f| String::from_utf8_lossy(&s[f.clone()]).into_owned())
        .collect();
    parts.join("|")
}

#[test]
fn fields_are_the_same_however_they_are_asked_for() {
    let regex = |s: &str| Rc::new(Pattern::new(s.as_bytes(), Default::default()).unwrap());
    for (how, text, expected) in [
        (Splitter::Space, "  a b\t\nc  ", "a|b|c"),
        (Splitter::Byte(b':', false), ":a::b:", "|a||b|"),
        (Splitter::Byte(b':', true), "a:b\nc", "a|b|c"),
        (Splitter::Char("é".into(), false), "aébéc", "a|b|c"),
        (Splitter::Every, "aéb", "a|é|b"),
        (Splitter::Regex(regex("x*")), "axxbxc", "a|b|c"),
        (Splitter::Content(regex("[a-z]*")), "ab,,c", "ab||c"),
        (Splitter::widths("1 2:2 *").unwrap(), "abcdefg", "a|de|fg"),
    ] {
        let s = text.as_bytes();
        let mut all = Vec::new();
        assert!(how.split(s, &mut 0, usize::MAX, false, &mut all).unwrap());
        assert_eq!(joined(&all, s), expected);
        let (mut at, mut some, mut want) = (0, Vec::new(), 1);
        while !how.split(s, &mut at, want, false, &mut some).unwrap() {
            want += 1;
        }
        assert_eq!(some, all);
    }
}

#[test]
fn words_are_the_same_in_blocks() {
    let mut x = 5u64;
    for size in (0..300).chain(0..300) {
        let mut text = Vec::new();
        for _ in 0..size {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            // Runs that are longer and shorter than a block.
            let runs = if size % 3 == 0 { 40 } else { 3 };
            text.push(if (x >> 40) % runs > 0 {
                b'x'
            } else {
                b" \t\n"[(x >> 50) as usize % 3]
            });
        }
        let regex = |s: &str| {
            let pattern = Pattern::new(s.as_bytes(), Default::default()).unwrap();
            assert!(pattern.few().is_some());
            Splitter::Regex(Rc::new(pattern))
        };
        for how in [
            Splitter::Space,
            Splitter::Byte(b' ', false),
            regex("[ \t]"),
            regex("[ \t[.\n.]]+"),
            regex(" +"),
        ] {
            let (mut one, mut all) = (Vec::new(), Vec::new());
            how.split(&text, &mut 0, usize::MAX - 1, false, &mut one)
                .unwrap();
            how.split(&text, &mut 0, usize::MAX, false, &mut all)
                .unwrap();
            assert_eq!(one, all);
        }
    }
}

#[test]
fn a_few_bytes_are_replaced_as_any_match_is() {
    let text: Vec<u8> = (0..200u8).map(|i| b"ab\xc3\xa9o o"[i as usize * 5 % 7]).collect();
    for pattern in ["o", "[ab]", "[ o]"] {
        let re = Pattern::new(pattern.as_bytes(), Default::default()).unwrap();
        for (len, with) in (0..=text.len()).flat_map(|n| [(n, ""), (n, "-"), (n, "four")]) {
            let (s, mut out, mut want) = (&text[..len], b"x".to_vec(), b"x".to_vec());
            let mut count = 0;
            for byte in s {
                if pattern.as_bytes().contains(byte) {
                    want.extend_from_slice(with.as_bytes());
                    count += 1;
                } else {
                    want.push(*byte);
                }
            }
            assert_eq!(replace_few(&re, s, with.as_bytes(), &mut out), Some(count));
            assert_eq!(out, want);
        }
    }
    let runs = Pattern::new(b"o+", Default::default()).unwrap();
    assert_eq!(replace_few(&runs, &text, b"-", &mut Vec::new()), None);
}

#[test]
fn a_field_keeps_its_text_when_the_buffer_is_used_again() {
    let mut record = Record::default();
    let mut buf = b"a field that is too long to copy, and another".to_vec();
    record.load(&mut buf);
    let how = Splitter::Byte(b',', false);
    let first = record.field(1, &how).unwrap();
    let mut buf = b"second record, longer than twenty-one bytes".to_vec();
    record.load(&mut buf);
    assert_eq!(first.bytes().unwrap(), b"a field that is too long to copy");
    assert_eq!(record.count(&how).unwrap(), 2);
}
