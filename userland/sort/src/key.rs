use std::borrow::Cow;
use std::{cmp::Ordering, io};

#[derive(Clone, Copy, Default)]
pub struct Flags {
    pub mode: Option<char>,
    pub reverse: bool,
    pub blank: bool,
    fold: bool,
    dict: bool,
    print: bool,
    /// One bit for each letter of `LETTERS` that was given.
    seen: u16,
}
/// The letters that choose how a key is compared, in the order that a message lists them.
const LETTERS: &str = "dfghiMnRV";
impl Flags {
    pub fn set(&mut self, c: char) -> io::Result<()> {
        match c {
            'r' => self.reverse = true,
            'b' => self.blank = true,
            'f' => self.fold = true,
            'd' => self.dict = true,
            'i' => self.print = true,
            // Names that are equal as versions are still told apart at random.
            'V' if self.mode == Some('R') => {}
            'n' | 'h' | 'M' | 'g' | 'V' | 'R' => self.mode = Some(c),
            _ => {
                return Err(io::Error::other(format!(
                    "invalid key option {}",
                    bu_quote::locale(c.to_string())
                )));
            }
        }
        if let Some(bit) = LETTERS.find(c) {
            self.seen |= 1 << bit;
        }
        Ok(())
    }
    /// Letters that cannot apply to one key together.
    fn validate(self) -> io::Result<()> {
        let given = |letters: &str| {
            let given = |c: &char| {
                self.seen & 1 << LETTERS.find(*c).unwrap_or(0) != 0 && !(*c == 'i' && self.dict)
            };
            letters.chars().filter(given).collect::<String>()
        };
        let text = usize::from(!given("diRV").is_empty());
        if given("ghMn").len() + text > 1 {
            return Err(io::Error::other(format!(
                "options '-{}' are incompatible",
                given(LETTERS)
            )));
        }
        Ok(())
    }
    fn clean(self, s: &[u8]) -> Cow<'_, [u8]> {
        if !self.dict && !self.print && !self.fold {
            return Cow::Borrowed(s);
        }
        Cow::Owned(
            s.iter()
                .copied()
                .filter(|b| {
                    if self.dict {
                        blank(*b) || b.is_ascii_alphanumeric()
                    } else {
                        !self.print || matches!(b, b' '..=b'~')
                    }
                })
                .map(|b| if self.fold { b.to_ascii_uppercase() } else { b })
                .collect(),
        )
    }
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n')
}
fn skip(s: &[u8], mut pos: usize) -> usize {
    while pos < s.len() && blank(s[pos]) {
        pos += 1
    }
    pos
}
struct Pos {
    field: usize,
    column: usize,
    trim: bool,
}
/// Take a number from the front of `rest`. One past the largest integer means the end of the line.
fn count(rest: &mut &str, place: &str) -> io::Result<usize> {
    let (digits, after) = rest.split_at(rest.bytes().take_while(u8::is_ascii_digit).count());
    if digits.is_empty() {
        return Err(io::Error::other(format!(
            "invalid number {place}: invalid count at start of {}",
            bu_quote::locale(rest)
        )));
    }
    *rest = after;
    Ok(digits.parse().unwrap_or(usize::MAX - 1).min(usize::MAX - 1))
}
const STRAY: &str = "stray character in field spec";
fn invalid(problem: &str, key: &str) -> io::Error {
    io::Error::other(format!(
        "{problem}: invalid field specification {}",
        bu_quote::locale(key)
    ))
}
impl Pos {
    /// Read one end of the key from the front of `rest`.
    fn parse(
        key: &str,
        rest: &mut &str,
        start: bool,
        flags: &mut Flags,
        local: &mut bool,
    ) -> io::Result<Self> {
        *rest = rest.trim_start();
        *rest = rest.strip_prefix('+').unwrap_or(rest);
        let place = if start { "at field start" } else { "after ','" };
        let field = count(rest, place)?;
        if field == 0 {
            return Err(invalid("field number is zero", key));
        }
        let mut column = usize::from(start);
        if let Some(after) = rest.strip_prefix('.') {
            *rest = after;
            column = count(rest, "after '.'")?;
        }
        if start && column == 0 {
            return Err(invalid("character offset is zero", key));
        }
        let length = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (opts, after) = rest.split_at(length);
        *rest = after;
        *local |= !opts.is_empty();
        for opt in opts.chars().filter(|&c| c != 'b') {
            if !"dfighMnRrV".contains(opt) {
                return Err(invalid(STRAY, key));
            }
            flags.set(opt)?
        }
        Ok(Self {
            field,
            column,
            trim: opts.contains('b'),
        })
    }
    fn index(&self, s: &[u8], sep: Option<u8>, start: bool, trim: bool) -> usize {
        let mut i = 0;
        for field in 1..=self.field {
            if i == s.len() {
                break;
            }
            let last = field == self.field;
            if last && self.column != 0 {
                if trim || self.trim {
                    i = skip(s, i)
                }
                return i
                    .saturating_add(self.column - usize::from(start))
                    .min(s.len());
            }
            if let Some(delim) = sep {
                i += s[i..]
                    .iter()
                    .position(|&b| b == delim)
                    .unwrap_or(s.len() - i);
                if !last && i < s.len() {
                    i += 1
                }
            } else {
                i = skip(s, i);
                while i < s.len() && !blank(s[i]) {
                    i += 1
                }
            }
        }
        i
    }
}
pub struct Key {
    start: Pos,
    end: Option<Pos>,
    flags: Option<Flags>,
}
impl Key {
    pub fn parse(s: &str) -> io::Result<Self> {
        let mut flags = Flags::default();
        let mut local = false;
        let mut rest = s;
        let start = Pos::parse(s, &mut rest, true, &mut flags, &mut local)?;
        let mut end = None;
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            end = Some(Pos::parse(s, &mut rest, false, &mut flags, &mut local)?);
        }
        if !rest.is_empty() {
            return Err(invalid(STRAY, s));
        }
        Ok(Self {
            start,
            end,
            flags: local.then_some(flags),
        })
    }
    fn range(&self, s: &[u8], sep: Option<u8>, flags: Flags) -> std::ops::Range<usize> {
        let a = self.start.index(s, sep, true, flags.blank);
        let b = self
            .end
            .as_ref()
            .map_or(s.len(), |end| end.index(s, sep, false, flags.blank));
        a..b.max(a)
    }
}

#[derive(Default)]
pub struct Order {
    pub flags: Flags,
    pub keys: Vec<Key>,
    pub sep: Option<u8>,
    pub stable: bool,
    pub unique: bool,
    pub seed: Vec<u8>,
    pub debug: bool,
}
fn decimal(s: &[u8]) -> (i8, &[u8], &[u8]) {
    let s = &s[skip(s, 0)..];
    let unsigned = s.strip_prefix(b"-").unwrap_or(s);
    let n = unsigned.iter().take_while(|c| c.is_ascii_digit()).count();
    let whole = &unsigned[..n];
    let whole = &whole[whole.iter().take_while(|&&c| c == b'0').count()..];
    let frac = unsigned[n..].strip_prefix(b".").unwrap_or_default();
    let frac = &frac[..frac.iter().take_while(|c| c.is_ascii_digit()).count()];
    let frac = &frac[..frac.iter().rposition(|&c| c != b'0').map_or(0, |i| i + 1)];
    let sign = if whole.is_empty() && frac.is_empty() {
        0
    } else if s.starts_with(b"-") {
        -1
    } else {
        1
    };
    (sign, whole, frac)
}
fn numeric(a: &[u8], b: &[u8]) -> Ordering {
    let (sa, ia, fa) = decimal(a);
    let (sb, ib, fb) = decimal(b);
    sa.cmp(&sb).then_with(|| {
        let cmp = (ia.len(), ia, fa).cmp(&(ib.len(), ib, fb));
        if sa < 0 {
            cmp.reverse()
        } else {
            cmp
        }
    })
}
// Conversion grammars stop at the first malformed byte. Tie-breaking
// still compares the original, complete records.
fn prefix(bytes: &[u8]) -> &str {
    bytes.utf8_chunks().next().map_or("", |part| part.valid())
}

fn token(bytes: &[u8], mode: char) -> usize {
    if mode == 'M' {
        return if bu_collate::month(prefix(bytes)).is_some() {
            3
        } else {
            0
        };
    }
    let mut i =
        usize::from(bytes.first() == Some(&b'-') || mode == 'g' && bytes.first() == Some(&b'+'));
    if mode == 'g' {
        for literal in [b"infinity".as_slice(), b"inf", b"nan"] {
            if bytes[i..]
                .get(..literal.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(literal))
            {
                return i + literal.len();
            }
        }
    }
    let start = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if i == start || &bytes[start..i] == b"." {
        return 0;
    }
    if mode == 'h' && bytes.get(i).is_some_and(|b| b"kKMGTPEZYRQ".contains(b)) {
        i += 1;
    }
    if mode == 'g' && matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        while bytes.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
            i = j;
        }
    }
    i
}
impl Order {
    pub fn validate(&self) -> io::Result<()> {
        for key in &self.keys {
            key.flags.unwrap_or(self.flags).validate()?;
        }
        if self.keys.is_empty() {
            self.flags.validate()?;
        }
        Ok(())
    }
    pub fn explain(&self) {
        let locale = ["LC_ALL", "LC_COLLATE", "LANG"]
            .iter()
            .filter_map(std::env::var_os)
            .find(|s| !s.is_empty());
        match locale.as_deref().and_then(std::ffi::OsStr::to_str) {
            Some(s) if s != "C" && s != "POSIX" => {
                eprintln!(
                    "sort: text ordering performed using {} sorting rules",
                    bu_quote::locale(s)
                )
            }
            _ => eprintln!("sort: text ordering performed using simple byte comparison"),
        }
        let mut numeric = self.keys.is_empty() && matches!(self.flags.mode, Some('n' | 'g' | 'h'));
        for (i, k) in self.keys.iter().enumerate() {
            let f = k.flags.unwrap_or(self.flags);
            if matches!(f.mode, Some('n' | 'g' | 'h')) {
                numeric = true;
                if k.end.as_ref().is_none_or(|e| e.field > k.start.field) {
                    eprintln!("sort: key {} is numeric and spans multiple fields", i + 1);
                }
            } else if self.sep.is_none() && !k.start.trim && !f.blank && k.start.column > 0 {
                eprintln!(
                    "sort: leading blanks are significant in key {}; consider also specifying 'b'",
                    i + 1
                );
            }
        }
        if !self.keys.is_empty() && self.keys.iter().all(|k| k.flags.is_some()) {
            if let Some(m) = self.flags.mode {
                if self.keys.iter().all(|k| k.flags.unwrap().mode != Some(m)) {
                    eprintln!("sort: option '-{m}' is ignored");
                }
            }
        }
        if numeric {
            eprintln!(
                "sort: numbers use {} as a decimal point in this locale",
                bu_quote::locale(".")
            );
        }
    }

    pub fn emit(&self, w: &mut dyn io::Write, line: &[u8], end: u8) -> io::Result<()> {
        if !self.debug {
            w.write_all(line)?;
            return w.write_all(&[end]);
        }
        for &b in line {
            w.write_all(&[if b == b'\t' { b'>' } else { b }])?
        }
        w.write_all(&[end])?;
        let mut mark = |r: std::ops::Range<usize>| -> io::Result<()> {
            w.write_all(&vec![b' '; r.start])?;
            if r.is_empty() {
                w.write_all(b"^ no match for key")?
            } else {
                w.write_all(&vec![b'_'; r.len()])?
            }
            w.write_all(&[end])
        };
        let mut annotate = |mut span: std::ops::Range<usize>, flags: Flags| {
            if let Some(mode @ ('n' | 'g' | 'h' | 'M')) = flags.mode {
                span.start = skip(&line[..span.end], span.start);
                span.end = span.start + token(&line[span.clone()], mode);
            }
            mark(span)
        };
        for key in &self.keys {
            let f = key.flags.unwrap_or(self.flags);
            annotate(key.range(line, self.sep, f), f)?
        }
        let implicit = self.keys.is_empty() && (self.flags.mode.is_some() || self.flags.blank);
        if implicit {
            annotate(
                (if self.flags.blank { skip(line, 0) } else { 0 })..line.len(),
                self.flags,
            )?;
        }
        if self.keys.is_empty() && !implicit || !(self.stable || self.unique) {
            mark(0..line.len())?
        }
        Ok(())
    }
    pub fn random(&self) -> bool {
        self.flags.mode == Some('R')
            || self
                .keys
                .iter()
                .any(|k| k.flags.is_some_and(|f| f.mode == Some('R')))
    }
    fn compare(&self, a: &[u8], b: &[u8], f: Flags) -> Ordering {
        let (a, b) = (f.clean(a), f.clean(b));
        let cmp = match f.mode {
            None => a.cmp(&b),
            Some('n') => numeric(&a, &b),
            Some('R') => {
                let hash = |v: &[u8]| {
                    let mut h = std::hash::DefaultHasher::new();
                    std::hash::Hasher::write(&mut h, &self.seed);
                    std::hash::Hasher::write(&mut h, v);
                    std::hash::Hasher::finish(&h)
                };
                hash(&a).cmp(&hash(&b)).then_with(|| a.cmp(&b))
            }
            Some('V') => bu_collate::version_bytes(&a, &b),
            Some(mode) => {
                let (x, y) = (prefix(&a), prefix(&b));
                match mode {
                    'h' => bu_collate::human_numeric(x, y),
                    'g' => bu_collate::general_numeric(x, y),
                    'M' => bu_collate::month(x).cmp(&bu_collate::month(y)),
                    _ => unreachable!(),
                }
            }
        };
        if f.reverse {
            cmp.reverse()
        } else {
            cmp
        }
    }
    /// A number that never puts two rows in the wrong order, and whether it
    /// holds all that the first key compares.
    pub fn rank(&self, row: &[u8]) -> (u64, bool) {
        let (flags, span) = match self.keys.first() {
            Some(key) => {
                let flags = key.flags.unwrap_or(self.flags);
                (flags, key.range(row, self.sep, flags))
            }
            None if self.flags.blank => (self.flags, skip(row, 0)..row.len()),
            None => (self.flags, 0..row.len()),
        };
        if flags.dict || flags.print || flags.fold {
            return (0, false);
        }
        let text = &row[span];
        let (rank, whole) = match flags.mode {
            None => {
                let mut front = [0; 8];
                let n = text.len().min(front.len());
                front[..n].copy_from_slice(&text[..n]);
                (
                    u64::from_be_bytes(front),
                    n == text.len() && text.last() != Some(&0),
                )
            }
            Some('n') => {
                // Thousandths. Every number of 16 digits or more shares one rank.
                const MOST: u64 = 1_000_000_000_000_000_000;
                let (sign, whole, frac) = decimal(text);
                let all = whole.len() <= 15 && frac.len() <= 3;
                let size = if whole.len() > 15 {
                    MOST
                } else {
                    let digits = whole.iter().chain(frac).chain(b"000");
                    digits
                        .take(whole.len() + 3)
                        .fold(0, |n, &c| n * 10 + u64::from(c - b'0'))
                };
                let rank = if sign < 0 { MOST - size } else { MOST + size };
                (rank, all)
            }
            _ => return (0, false),
        };
        (if flags.reverse { !rank } else { rank }, whole)
    }
    /// Compare rows by their ranks first, and by their text when those do not settle it.
    pub fn ranked(&self, a: (&(u64, bool), &[u8]), b: (&(u64, bool), &[u8])) -> Ordering {
        a.0 .0
            .cmp(&b.0 .0)
            .then_with(|| self.settle(a.1, b.1, a.0 .1 && b.0 .1))
    }
    pub fn cmp(&self, a: &[u8], b: &[u8]) -> Ordering {
        self.settle(a, b, false)
    }
    /// Compare two rows, whose first keys can be known to be equal.
    fn settle(&self, a: &[u8], b: &[u8], first_equal: bool) -> Ordering {
        let cmp = if self.keys.is_empty() && first_equal {
            Ordering::Equal
        } else if self.keys.is_empty() {
            let trim = |s: &[u8]| if self.flags.blank { skip(s, 0) } else { 0 };
            self.compare(&a[trim(a)..], &b[trim(b)..], self.flags)
        } else {
            self.keys
                .iter()
                .skip(usize::from(first_equal))
                .map(|key| {
                    let f = key.flags.unwrap_or(self.flags);
                    self.compare(
                        &a[key.range(a, self.sep, f)],
                        &b[key.range(b, self.sep, f)],
                        f,
                    )
                })
                .find(|o| !o.is_eq())
                .unwrap_or(Ordering::Equal)
        };
        if self.stable || self.unique || !cmp.is_eq() {
            cmp
        } else if self.flags.reverse {
            b.cmp(a)
        } else {
            a.cmp(b)
        }
    }
}
