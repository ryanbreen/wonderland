use bu_bytes::{Charset, Unit};
use bu_collate::{bytes, word, Collation, Decimal, Marks, Weights, PRIMARY_ROOM};
use bu_hash::{Digest, Md5};
use bu_nls::{Letters, Numbers, Times};
use std::{cmp::Ordering, io, ops::Range};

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
    /// Whether a key is compared without some of its bytes, or in upper case.
    fn cleans(self) -> bool {
        self.dict || self.print || self.fold
    }
    fn clean<'a>(self, s: &'a [u8], letters: &'a Letters) -> impl Iterator<Item = u8> + Clone + 'a {
        s.iter()
            .copied()
            .filter(move |&b| {
                if self.dict {
                    blank(b) || letters.is_alnum[usize::from(b)]
                } else {
                    !self.print || letters.is_print[usize::from(b)]
                }
            })
            .map(move |b| match self.fold {
                true => letters.upper[usize::from(b)],
                false => b,
            })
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
    /// The end of the key, or its start, in the text that begins with field `first`.
    fn index(&self, s: &[u8], first: usize, sep: Option<u8>, start: bool, trim: bool) -> usize {
        let i = fields(s, sep, self.field - first);
        if self.column != 0 && i < s.len() {
            let i = if trim || self.trim { skip(s, i) } else { i };
            let columns = self.column - usize::from(start);
            i.saturating_add(columns).min(s.len())
        } else {
            i + field(&s[i..], sep)
        }
    }
}
/// The length of the field at the front.
fn field(s: &[u8], sep: Option<u8>) -> usize {
    match sep {
        Some(sep) => s.iter().position(|&b| b == sep),
        None => {
            let from = skip(s, 0);
            s[from..].iter().position(|&b| blank(b)).map(|n| from + n)
        }
    }
    .unwrap_or(s.len())
}
/// Where the text after this many fields starts.
fn fields(s: &[u8], sep: Option<u8>, count: usize) -> usize {
    let mut i = 0;
    for _ in 0..count {
        i += field(&s[i..], sep);
        if i == s.len() {
            break;
        }
        i += usize::from(sep.is_some());
    }
    i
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
    fn range(&self, s: &[u8], sep: Option<u8>, flags: Flags) -> Range<usize> {
        let first = self.start.field;
        let from = fields(s, sep, first - 1);
        let a = from + self.start.index(&s[from..], first, sep, true, flags.blank);
        let b = match &self.end {
            None => s.len(),
            Some(end) if end.field < first => end.index(s, 1, sep, false, flags.blank),
            Some(end) => from + end.index(&s[from..], first, sep, false, flags.blank),
        };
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
    pub marks: Marks,
    /// How texts are ordered.
    pub collation: Collation,
    pub letters: Letters,
    /// How the marks of --debug count characters.
    pub charset: Charset,
    /// Whether LC_COLLATE has a locale, other than that of C, that is there.
    pub transformed: bool,
    /// The names of the months, unless they are the English ones.
    pub months: Option<Months>,
}
/// A digest that takes a key by single bytes.
struct Seeded {
    digest: Md5,
    bytes: [u8; 64],
    used: usize,
}
impl Seeded {
    fn new(seed: &[u8]) -> Self {
        let mut digest = Md5::new();
        digest.update(seed);
        Self {
            digest,
            bytes: [0; 64],
            used: 0,
        }
    }
    fn push(&mut self, byte: u8) {
        self.bytes[self.used] = byte;
        self.used += 1;
        if self.used == self.bytes.len() {
            self.digest.update(&self.bytes);
            self.used = 0;
        }
    }
    fn finish(mut self) -> u64 {
        self.digest.update(&self.bytes[..self.used]);
        let digest = self.digest.digest();
        digest[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b))
    }
}

/// The short names of the months in the locale, in upper case, without blanks.
pub struct Months([Vec<u8>; 12]);
impl Months {
    fn new(times: &Times) -> Self {
        Self(times.short_months.each_ref().map(|name| {
            let name = name.iter().filter(|&&b| !blank(b));
            name.map(u8::to_ascii_uppercase).collect()
        }))
    }
    /// The month whose name is at the front, and the length of the name.
    fn find(&self, text: &[u8]) -> Option<(u8, usize)> {
        let starts = |name: &&Vec<u8>| {
            let front = text.get(..name.len());
            !name.is_empty() && front.is_some_and(|front| front.eq_ignore_ascii_case(name))
        };
        let found = (1..).zip(&self.0).filter(|(_, name)| starts(name));
        let longest = found.max_by_key(|(_, name)| name.len());
        longest.map(|(month, name)| (month, name.len()))
    }
}
fn decimal(s: &[u8], marks: Marks) -> Decimal<'_> {
    Decimal::new(&s[skip(s, 0)..], marks)
}
fn numeric(a: &[u8], b: &[u8], marks: Marks) -> Ordering {
    let (a, b) = (decimal(a, marks), decimal(b, marks));
    a.sign.cmp(&b.sign).then_with(|| {
        let order = a.magnitude(&b);
        if a.sign < 0 {
            order.reverse()
        } else {
            order
        }
    })
}
/// The word at the front, and whether it holds all of the text.
fn front(text: &[u8]) -> (u64, bool) {
    (word(text), text.len() <= 8 && text.last() != Some(&0))
}
fn token(bytes: &[u8], mode: char, marks: Marks) -> usize {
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
    let separator = marks.separator.filter(|_| mode != 'g');
    i += bu_collate::grouped(&bytes[i..], separator);
    if bytes.get(i) == Some(&marks.point) {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if !bytes[start..i].iter().any(u8::is_ascii_digit) {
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
    /// Learn from the locale what the ways to compare need.
    pub fn localize(&mut self) -> Numbers {
        let keys = self.keys.iter().filter_map(|key| key.flags);
        let modes: Vec<char> = keys.chain([self.flags]).filter_map(|f| f.mode).collect();
        let numbers = if modes.iter().any(|mode| "ngh".contains(*mode)) {
            Numbers::current()
        } else {
            bu_nls::numbers::C.clone()
        };
        // Marks of more than one byte have no effect in the original.
        if let [point] = numbers.point[..] {
            self.marks.point = point;
        }
        if let [separator] = numbers.separator[..] {
            self.marks.separator = Some(separator);
        }
        if modes.contains(&'M') {
            let times = Times::current();
            if times.short_months != bu_nls::times::C.short_months {
                self.months = Some(Months::new(&times));
            }
        }
        let flags = self.keys.iter().map(|key| key.flags.unwrap_or(self.flags));
        let mut flags = flags.chain(self.keys.is_empty().then_some(self.flags));
        let is_last = !(self.stable || self.unique);
        if self.debug || is_last || flags.any(|f| matches!(f.mode, None | Some('R'))) {
            self.collation = Collation::current();
        }
        // The original asks strxfrm(3) for the keys of any locale but that of C.
        let (order, _) = bu_nls::current("LC_COLLATE");
        self.transformed = self.random()
            && !matches!(order.as_encoded_bytes(), b"C" | b"POSIX")
            && bu_nls::is_installed();
        if self.debug {
            self.charset = match bu_nls::is_installed() {
                true => Charset::of_locale(),
                false => Charset::Bytes,
            };
        }
        let keys = self.keys.iter().filter_map(|key| key.flags);
        if keys.chain([self.flags]).any(Flags::cleans) {
            self.letters = Letters::current();
        }
        numbers
    }
    fn month(&self, text: &[u8]) -> Option<u8> {
        match &self.months {
            None => bu_collate::month(text),
            Some(months) => months.find(&text[skip(text, 0)..]).map(|(month, _)| month),
        }
    }
    pub fn validate(&self) -> io::Result<()> {
        for key in &self.keys {
            key.flags.unwrap_or(self.flags).validate()?;
        }
        if self.keys.is_empty() {
            self.flags.validate()?;
        }
        Ok(())
    }
    pub fn explain(&self, numbers: &Numbers) {
        let (locale, _) = bu_nls::current("LC_COLLATE");
        let is_installed = bu_nls::is_installed();
        if !is_installed {
            bu_sys::eprintln!("sort: failed to set locale");
        }
        let quoted = |mark: u8| match is_installed {
            true => bu_quote::locale(char::from(mark).to_string()),
            false => format!("'{}'", char::from(mark)),
        };
        // The rules of C.UTF-8 are those of its bytes.
        let is_named = self.collation.weights().is_some()
            || is_installed && bu_nls::is_plain(&locale) && locale != "C" && locale != "POSIX";
        if is_named {
            bu_sys::eprintln!(
                "sort: text ordering performed using {} sorting rules",
                bu_quote::locale(&locale)
            )
        } else {
            bu_sys::eprintln!("sort: text ordering performed using simple byte comparison")
        }
        let mut modes = Vec::new();
        modes.extend(self.flags.mode.filter(|_| self.keys.is_empty()));
        let mut spanning = Vec::new();
        for (i, k) in self.keys.iter().enumerate() {
            let f = k.flags.unwrap_or(self.flags);
            let end = |field| k.end.as_ref().filter(|e| e.field == field && e.column > 0);
            // Blanks count where the key is text, and where they move an end.
            // A key inside the first field starts at the start of the line.
            let is_text = !matches!(f.mode, Some('n' | 'g' | 'h' | 'M')) || k.start.column > 1;
            let is_fixed = k.start.field == 1 && end(1).is_some();
            let is_open = !(k.start.trim || f.blank) && is_text;
            let is_open_end = |e: &Pos| e.column > 0 && !(e.trim || f.blank);
            if k.end.as_ref().is_some_and(|e| e.field < k.start.field) {
                bu_sys::eprintln!("sort: key {} has zero width and will be ignored", i + 1);
            } else if self.sep.is_none()
                && !is_fixed
                && (is_open || k.end.as_ref().is_some_and(is_open_end))
            {
                bu_sys::eprintln!(
                    "sort: leading blanks are significant in key {}; consider also specifying 'b'",
                    i + 1
                );
            }
            if let Some(mode @ ('n' | 'g' | 'h')) = f.mode {
                modes.push(mode);
                if k.end.as_ref().is_none_or(|e| e.field > k.start.field) {
                    spanning.push(mode);
                    bu_sys::eprintln!("sort: key {} is numeric and spans multiple fields", i + 1);
                }
            }
        }
        let grouped = |modes: &[char]| modes.iter().any(|mode| matches!(mode, 'n' | 'h'));
        let mut is_clear = true;
        if let Some(sep) = self.sep {
            let mark = |role| {
                let sep = quoted(sep);
                bu_sys::eprintln!("sort: field separator {sep} is treated as a {role} in numbers");
            };
            if grouped(&spanning) && self.marks.separator == Some(sep) {
                mark("group separator");
                is_clear = false;
            }
            if spanning.is_empty() {
            } else if sep == self.marks.point {
                mark("decimal point");
                is_clear = false;
            } else if sep == b'-' {
                mark("minus sign");
            } else if sep == b'+' && spanning.contains(&'g') {
                mark("plus sign");
            }
        }
        if is_clear && modes.iter().any(|mode| matches!(mode, 'n' | 'g' | 'h')) {
            bu_sys::eprintln!(
                "sort: numbers use {} as a decimal point in this locale",
                quoted(self.marks.point)
            );
        }
        if grouped(&modes) && numbers.separator.len() > 1 {
            bu_sys::eprintln!(
                "sort: the multi-byte number group separator in this locale is not supported"
            );
        }
        self.explain_ignored();
    }

    /// Name the options that every key overrides without one of the same.
    fn explain_ignored(&self) {
        let own: Vec<_> = self.keys.iter().filter_map(|key| key.flags).collect();
        if own.is_empty() || own.len() < self.keys.len() {
            return;
        }
        let global = self.flags;
        let trims = |k: &Key| k.start.trim && k.end.as_ref().is_some_and(|e| e.trim);
        let none = |has: fn(&Flags) -> bool| has(&global) && !own.iter().any(has);
        let is_reversed = none(|f| f.reverse);
        let is_last = !(self.stable || self.unique);
        let mut ignored = String::new();
        ignored.extend((global.blank && !self.keys.iter().any(trims)).then_some('b'));
        ignored.extend(none(|f| f.dict).then_some('d'));
        ignored.extend(none(|f| f.fold).then_some('f'));
        ignored.extend(none(|f| f.print && !f.dict).then_some('i'));
        let is_other = |mode: &char| own.iter().all(|f| f.mode != Some(*mode));
        if let Some(mode) = global.mode.filter(is_other) {
            let at = ignored.find('i').filter(|_| matches!(mode, 'g' | 'h'));
            ignored.insert(at.unwrap_or(ignored.len()), mode);
        }
        if is_reversed && !is_last {
            let at = ignored.find('V').unwrap_or(ignored.len());
            ignored.insert(at, 'r');
        }
        match ignored.len() {
            0 => {}
            1 => bu_sys::eprintln!("sort: option '-{ignored}' is ignored"),
            _ => bu_sys::eprintln!("sort: options '-{ignored}' are ignored"),
        }
        if is_reversed && is_last {
            bu_sys::eprintln!("sort: option '-r' only applies to last-resort comparison");
        }
    }

    /// Write a line, and marks under its keys.
    pub fn annotate(&self, w: &mut dyn io::Write, line: &[u8]) -> io::Result<()> {
        for &b in line {
            w.write_all(&[if b == b'\t' { b'>' } else { b }])?
        }
        // This is for people, also where the lines end with a NUL.
        w.write_all(b"\n")?;
        // How many columns a terminal needs.
        let width = |text: &[u8]| -> usize {
            let width = |unit: Unit| match unit.scalar() {
                None | Some('\t') => 1,
                Some(c) => bu_locale::wcwidth(c),
            };
            self.charset
                .units(text)
                .map(|unit| width(unit).max(0) as usize)
                .sum()
        };
        let mut mark = |r: Range<usize>| -> io::Result<()> {
            w.write_all(&vec![b' '; width(&line[..r.start])])?;
            match width(&line[r]) {
                0 => w.write_all(b"^ no match for key")?,
                width => w.write_all(&vec![b'_'; width])?,
            }
            w.write_all(b"\n")
        };
        let mut annotate = |mut span: Range<usize>, flags: Flags| {
            if let Some(mode @ ('n' | 'g' | 'h' | 'M')) = flags.mode {
                span.start = skip(&line[..span.end], span.start);
                let text = &line[span.clone()];
                let length = match (mode, &self.months) {
                    ('M', Some(months)) => months.find(text).map_or(0, |(_, length)| length),
                    ('M', None) => bu_collate::month(text).map_or(0, |_| 3),
                    _ => token(text, mode, self.marks),
                };
                span.end = span.start + length;
            }
            mark(span)
        };
        for key in &self.keys {
            let f = key.flags.unwrap_or(self.flags);
            annotate(key.range(line, self.sep, f), f)?
        }
        let global = self.flags;
        let implicit = self.keys.is_empty()
            && (global.mode.is_some()
                || global.blank
                || global.dict
                || global.fold
                || global.print);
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
    /// Whether any key is in random order. One with options of its own takes none of the others.
    pub fn random(&self) -> bool {
        let of_key = |key: &Key| key.flags.unwrap_or(self.flags).mode == Some('R');
        self.keys.iter().any(of_key) || self.keys.is_empty() && self.flags.mode == Some('R')
    }
    /// The start of the MD5 digest of the seed and the key, by which the
    /// original orders keys, so that a file of random bytes gives its order.
    /// It takes a key as strxfrm(3) leaves it, with a NUL, and an empty one as it is.
    fn hash(&self, key: impl Iterator<Item = u8>) -> u64 {
        let mut hash = Seeded::new(&self.seed);
        let mut is_empty = true;
        key.for_each(|b| {
            hash.push(b);
            is_empty = false;
        });
        if self.transformed && !is_empty {
            hash.push(0);
        }
        hash.finish()
    }
    /// Compare two keys. This takes no memory, because it can run while the
    /// output replaces the input.
    fn compare(&self, a: &[u8], b: &[u8], f: Flags) -> Ordering {
        let order = match (f.mode, self.collation.weights()) {
            (None, Some(weights)) if f.cleans() => {
                weights.compare(f.clean(a, &self.letters), f.clean(b, &self.letters))
            }
            (None, Some(weights)) => weights.compare_texts(a, b),
            (Some('R'), Some(weights)) => self
                .weigh(weights, f.clean(a, &self.letters))
                .cmp(&self.weigh(weights, f.clean(b, &self.letters)))
                .then_with(|| {
                    weights.compare(f.clean(a, &self.letters), f.clean(b, &self.letters))
                }),
            _ => self.compare_bytes(a, b, f),
        };
        if f.reverse {
            order.reverse()
        } else {
            order
        }
    }
    /// The same for the first key, when what `load` stored is equal, and has
    /// this length.
    fn compare_rest(&self, a: &[u8], b: &[u8], f: Flags, key: usize) -> Ordering {
        let order = match (f.mode, self.collation.weights()) {
            (None, Some(weights)) if f.cleans() => {
                weights.compare_rest(f.clean(a, &self.letters), f.clean(b, &self.letters), key)
            }
            (None, Some(weights)) => {
                weights.compare_rest(a.iter().copied(), b.iter().copied(), key)
            }
            _ => return self.compare(a, b, f),
        };
        if f.reverse {
            order.reverse()
        } else {
            order
        }
    }
    /// The same where the bytes of a text decide.
    #[inline]
    fn compare_bytes(&self, a: &[u8], b: &[u8], f: Flags) -> Ordering {
        match f.mode {
            None if f.cleans() => f.clean(a, &self.letters).cmp(f.clean(b, &self.letters)),
            None => bytes(a, b),
            Some('n') => numeric(a, b, self.marks),
            Some('R') => self
                .hash(f.clean(a, &self.letters))
                .cmp(&self.hash(f.clean(b, &self.letters)))
                .then_with(|| f.clean(a, &self.letters).cmp(f.clean(b, &self.letters))),
            Some('V') if f.cleans() => {
                bu_collate::version(f.clean(a, &self.letters), f.clean(b, &self.letters))
            }
            Some('V') => bu_collate::version(a.iter().copied(), b.iter().copied()),
            Some('h') => bu_collate::human_numeric(a, b, f.fold, self.marks),
            Some('g') => {
                let rank = |s| bu_collate::general_rank(s, self.marks);
                rank(a).cmp(&rank(b))
            }
            _ => self.month(a).cmp(&self.month(b)),
        }
    }
    /// A hash that is equal for texts that compare equal.
    fn weigh(&self, weights: &Weights, text: impl Iterator<Item = u8> + Clone) -> u64 {
        let mut hash = Seeded::new(&self.seed);
        if text.clone().next().is_some() {
            weights.each(text, |b| hash.push(b));
        }
        hash.finish()
    }
    /// How the first key is compared.
    fn lead(&self) -> Flags {
        self.keys
            .first()
            .and_then(|key| key.flags)
            .unwrap_or(self.flags)
    }
    fn lead_range(&self, line: &[u8]) -> Range<usize> {
        match self.keys.first() {
            Some(key) => key.range(line, self.sep, self.lead()),
            None if self.flags.blank => skip(line, 0)..line.len(),
            None => 0..line.len(),
        }
    }
    /// The most that `load` can add to the keys for a line of this length.
    pub fn room(&self, line: usize) -> usize {
        let lead = self.lead();
        match lead.mode {
            Some('V') => bu_collate::version_key_room(line),
            None if self.collation.weights().is_some() => PRIMARY_ROOM,
            Some('R') if self.collation.weights().is_some() => 0,
            None | Some('R') if lead.cleans() => line,
            _ => 0,
        }
    }
    /// Prepare the first key of a line. Later keys matter to few pairs of
    /// lines, and are found when they do.
    pub fn load(&self, line: &[u8], keys: &mut Vec<u8>) -> Lead {
        let lead = self.lead();
        let weights = self.collation.weights();
        if weights.is_none() && self.is_line() {
            let (rank, whole) = front(line);
            return Lead {
                rank: if lead.reverse { !rank } else { rank },
                span: 0..line.len(),
                whole,
            };
        }
        let mut span = self.lead_range(line);
        let text = &line[span.clone()];
        let at = keys.len();
        let (rank, whole) = match lead.mode {
            None if weights.is_some() => {
                match weights {
                    Some(weights) if lead.cleans() => {
                        weights.primary(lead.clean(text, &self.letters), keys)
                    }
                    Some(weights) => weights.primary(text.iter().copied(), keys),
                    None => {}
                }
                span = at..keys.len();
                (word(&keys[at..]), false)
            }
            Some('n' | 'h' | 'g' | 'M') => self.value(text, lead),
            Some('V') => {
                let whole = if lead.cleans() {
                    bu_collate::version_key(lead.clean(text, &self.letters), keys)
                } else {
                    bu_collate::version_key(text.iter().copied(), keys)
                };
                span = at..keys.len();
                let (rank, all) = front(&keys[at..]);
                (rank, whole && all)
            }
            // The key itself is not kept, as `room` says.
            Some('R') if weights.is_some() => {
                let weigh = |weights| match lead.cleans() {
                    true => self.weigh(weights, lead.clean(text, &self.letters)),
                    false => self.weigh(weights, text.iter().copied()),
                };
                (weights.map_or(0, weigh), false)
            }
            mode => {
                let mut text = text;
                if lead.cleans() {
                    if lead.dict || lead.print {
                        keys.extend(lead.clean(text, &self.letters));
                    } else if self.letters.is_ascii {
                        keys.extend_from_slice(text);
                        keys[at..].make_ascii_uppercase();
                    } else {
                        let upper = |b: &u8| self.letters.upper[usize::from(*b)];
                        keys.extend(text.iter().map(upper));
                    }
                    span = at..keys.len();
                    text = &keys[at..];
                }
                if mode == Some('R') {
                    (self.hash(text.iter().copied()), false)
                } else {
                    front(text)
                }
            }
        };
        Lead {
            rank: if lead.reverse { !rank } else { rank },
            span,
            whole,
        }
    }
    /// A number for the value of a key, in the order of the values, and whether it has all of
    /// it. This is for the kinds of keys that have one.
    fn value(&self, text: &[u8], flags: Flags) -> (u64, bool) {
        match flags.mode {
            Some('n') => {
                const MOST: u64 = 1_000_000_000_000_000_000;
                let number = decimal(text, self.marks);
                let (size, whole) = number.thousandths(15, MOST);
                let rank = if number.sign < 0 {
                    MOST - size
                } else {
                    MOST + size
                };
                (rank, whole)
            }
            Some('h') => bu_collate::human_rank(text, flags.fold, self.marks),
            Some('g') => (bu_collate::general_rank(text, self.marks), true),
            Some('M') => (self.month(text).map_or(0, u64::from), true),
            _ => (0, false),
        }
    }
    /// How the rank of a line, as `load` finds it, tells lines apart.
    pub fn first(&self) -> Way {
        let is_text = self.lead().mode.is_none() && self.collation.weights().is_none();
        match is_text {
            true => Way::Text { key: 0, from: 0 },
            false => Way::Value(0),
        }
    }
    /// What `load` found, as a part of the first key.
    pub fn first_part(&self, rank: u64, length: usize, whole: bool) -> Part {
        let rest = match self.first() {
            Way::Text { .. } => rest(length, self.lead()),
            _ => u32::from(!whole),
        };
        Part { rank, rest }
    }
    /// The part of a line for a way that is not `Compare`.
    pub fn part(&self, way: Way, line: Line) -> Part {
        let (key, from) = match way {
            Way::Text { key, from } => (key, from),
            Way::Value(key) => (key, 0),
            Way::Compare => return Part { rank: 0, rest: 0 },
        };
        let flags = self.flags_of(key);
        let text = match (key, self.keys.get(key)) {
            (0, _) => line.key,
            (_, Some(key)) => &line.text[key.range(line.text, self.sep, flags)],
            (_, None) => line.text,
        };
        let (rank, rest) = match way {
            Way::Text { .. } => {
                let text = text.get(from..).unwrap_or(&[]);
                (word(text), rest(text.len(), flags))
            }
            _ => {
                let (rank, whole) = self.value(text, flags);
                (rank, u32::from(!whole))
            }
        };
        let rank = if flags.reverse { !rank } else { rank };
        Part { rank, rest }
    }
    /// The way to tell lines apart that have the same part, or None if they are equal. REST is
    /// the greatest that one of them has.
    pub fn after(&self, way: Way, rest: u32) -> Option<Way> {
        let key = match way {
            Way::Text { key, from } => {
                if rest == self::rest(usize::MAX, self.flags_of(key)) {
                    return Some(Way::Text {
                        key,
                        from: from + 8,
                    });
                }
                key
            }
            Way::Value(_) if rest != 0 => return Some(Way::Compare),
            Way::Value(key) => key,
            Way::Compare => return None,
        };
        let next = key + 1;
        let is_text = self.collation.weights().is_none();
        if next < self.keys.len() {
            let flags = self.flags_of(next);
            return Some(match flags.mode {
                None if is_text && !flags.cleans() => Way::Text { key: next, from: 0 },
                Some('n' | 'h' | 'g' | 'M') => Way::Value(next),
                _ => Way::Compare,
            });
        }
        // The whole line comes after all keys.
        if key >= self.keys.len().max(1) || self.stable || self.unique || self.is_line() {
            return None;
        }
        Some(match is_text {
            true => Way::Text {
                key: self.keys.len().max(1),
                from: 0,
            },
            false => Way::Compare,
        })
    }
    /// How a key is compared, or the whole line after all keys.
    fn flags_of(&self, key: usize) -> Flags {
        if key == 0 {
            return self.lead();
        }
        match self.keys.get(key) {
            Some(key) => key.flags.unwrap_or(self.flags),
            None => Flags {
                reverse: self.flags.reverse,
                ..Flags::default()
            },
        }
    }
    /// Whether the first key is in the bytes that `load` adds, not in the line.
    pub fn stored(&self) -> bool {
        self.room(1) != 0
    }
    /// Whether nothing but the first key can tell two lines apart.
    pub fn settled(&self) -> bool {
        self.keys.len() < 2 && (self.is_line() || self.stable || self.unique)
    }
    /// Whether the first key is all of the line.
    fn is_line(&self) -> bool {
        let lead = self.lead();
        self.keys.is_empty() && lead.mode.is_none() && !lead.cleans() && !lead.blank
    }
    /// Compare lines that their ranks leave equal.
    pub fn settle(&self, a: Line, b: Line) -> Ordering {
        let lead = self.lead();
        let weights = self.collation.weights();
        if weights.is_none() && self.is_line() {
            // The line is all that there is to compare.
            let order = bytes(a.text, b.text);
            return if lead.reverse { order.reverse() } else { order };
        }
        if weights.is_some() && a.text == b.text {
            return Ordering::Equal;
        }
        let order = if a.whole && b.whole {
            Ordering::Equal
        } else {
            let order = match lead.mode {
                Some('R') if weights.is_some() => Ordering::Equal,
                None | Some('R' | 'V') => bytes(a.key, b.key),
                Some(_) => Ordering::Equal,
            };
            let order = if lead.reverse { order.reverse() } else { order };
            match lead.mode {
                None | Some('R') if weights.is_some() && order.is_eq() => {
                    let (x, y) = (self.lead_range(a.text), self.lead_range(b.text));
                    self.compare_rest(&a.text[x], &b.text[y], lead, a.key.len())
                }
                // The extensions, or what a rank has no room for.
                Some(mode) if mode != 'R' && order.is_eq() => {
                    let (x, y) = (self.lead_range(a.text), self.lead_range(b.text));
                    self.compare(&a.text[x], &b.text[y], lead)
                }
                _ => order,
            }
        };
        let order = order.then_with(|| {
            self.keys
                .iter()
                .skip(1)
                .map(|key| {
                    let f = key.flags.unwrap_or(self.flags);
                    let (x, y) = (
                        key.range(a.text, self.sep, f),
                        key.range(b.text, self.sep, f),
                    );
                    self.compare(&a.text[x], &b.text[y], f)
                })
                .find(|order| !order.is_eq())
                .unwrap_or(Ordering::Equal)
        });
        if self.stable || self.unique || !order.is_eq() || weights.is_some() && self.is_line() {
            order
        } else if self.flags.reverse {
            self.collation.compare(b.text, a.text)
        } else {
            self.collation.compare(a.text, b.text)
        }
    }
}
/// What stands for a part of a line.
pub struct Part {
    pub rank: u64,
    /// What sets lines with equal ranks apart: how much of a text the rank has, or whether it
    /// lacks something of a value.
    pub rest: u32,
}
/// What tells lines apart.
#[derive(Clone, Copy, Debug)]
pub enum Way {
    /// The bytes of a key from one place on, as they are. The key after the last one is the
    /// whole line.
    Text { key: usize, from: usize },
    /// The value of a key.
    Value(usize),
    /// `settle`, which compares two lines.
    Compare,
}
/// How much text there is for a rank of eight bytes, where 9 is for all that is more. Of two
/// texts with the same rank, the shorter one is the start of the other.
fn rest(length: usize, flags: Flags) -> u32 {
    let rest = length.min(9) as u32;
    if flags.reverse {
        9 - rest
    } else {
        rest
    }
}

/// What `Order::load` finds out about the first key of a line.
#[derive(Clone, Default)]
pub struct Lead {
    /// A number that never puts two lines in the wrong order.
    pub rank: u64,
    /// Where the key is, in the line or in the keys.
    pub span: Range<usize>,
    /// Whether the rank holds all that the key compares.
    pub whole: bool,
}
/// A line and its first key.
#[derive(Clone, Copy)]
pub struct Line<'a> {
    pub text: &'a [u8],
    pub key: &'a [u8],
    pub whole: bool,
}
