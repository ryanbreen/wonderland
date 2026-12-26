//! Terminfo descriptions in termcap's words, within termcap's size.
use super::source::{escape, lay_out, split_padding, wrapped, Style};
use super::*;
use std::collections::VecDeque;

/// Older termcap libraries have a buffer of 1024 bytes for a description.
const LIMIT: usize = 1023;

/// What is left out so that a description fits.
#[derive(Clone, Copy)]
struct Cuts {
    untranslatable: bool,
    sgr: bool,
    acsc: bool,
    acs_modes: bool,
    subset: Option<u8>,
    /// The function keys from this one up.
    keys: u8,
}

impl Cuts {
    fn new(o: &tools::Options) -> Self {
        Cuts {
            untranslatable: o.has(b't'),
            sgr: false,
            acsc: false,
            acs_modes: false,
            subset: o.subset,
            keys: 10,
        }
    }

    fn leaves_out(&self, name: &[u8], spec: Option<&Name>) -> bool {
        let listed = |s: u8| spec.is_some_and(|k| k.subsets.contains(&s));
        self.subset.is_some_and(|s| !listed(s))
            || match name {
                b"sgr" => self.sgr,
                b"acsc" => self.acsc,
                b"smacs" | b"rmacs" => self.acs_modes,
                [b'k', b'f', d @ b'0'..=b'9'] => d - b'0' >= self.keys,
                _ => false,
            }
    }
}

/// How long a description is without the capabilities that termcap has no
/// words for, if that is above the limit.
pub(super) fn too_long(e: &Entry, o: &tools::Options) -> Option<usize> {
    let mut text = Vec::new();
    let cuts = Cuts {
        untranslatable: true,
        ..Cuts::new(o)
    };
    layout(e, o, &cuts, false, &mut text);
    Some(text.len()).filter(|n| *n > LIMIT && !o.has(b'T'))
}

/// Write a description, and before it a comment on each thing left out.
/// The result says how long a description is that stays above the limit.
pub(super) fn render(
    e: &Entry,
    o: &tools::Options,
    out: &mut dyn Write,
    show: bool,
) -> io::Result<Option<usize>> {
    let mut cuts = Cuts::new(o);
    let write = |cuts: &Cuts| {
        let mut text = Vec::new();
        layout(e, o, cuts, true, &mut text);
        text
    };
    let foreign = foreign_lines(e);
    let mut text = write(&cuts);
    let over = |text: &Vec<u8>| text.len() > LIMIT && !o.has(b'T');
    let mut removed = |name: &[u8], what: &str| -> io::Result<()> {
        out.write_all(b"# (")?;
        out.write_all(name)?;
        writeln!(out, "{what} to fit entry within {LIMIT} bytes)")
    };
    if over(&text) && !cuts.untranslatable {
        cuts.untranslatable = true;
        removed(b"untranslatable capabilities", " removed")?;
        text = write(&cuts);
    }
    // The reference names each capability of the user's own here, while it
    // is the attributes that go.
    for (name, _) in e.caps.iter().filter(|(k, v)| own(k, v)) {
        if over(&text) {
            cuts.sgr = true;
            if name.len() == 2 {
                removed(name, " removed")?;
            }
            text = write(&cuts);
        }
    }
    if over(&text) && !cuts.sgr && e.text("sgr").is_some() {
        cuts.sgr = true;
        removed(b"sgr", " removed")?;
        text = write(&cuts);
    }
    let excess = over(&text) && e.text("acsc").is_some();
    if foreign && !excess && cuts.leaves_out(b"acsc", find(b"acsc")) {
        cuts.acs_modes = true;
        writeln!(out, "# (rmacs/smacs removed for consistency)")?;
        text = write(&cuts);
    }
    if excess {
        cuts.acsc = true;
        if foreign {
            cuts.acs_modes = true;
            writeln!(out, "# (rmacs/smacs removed for consistency)")?;
        }
        out.write_all(b"# (acsc removed to fit entry within 1023 bytes)\n")?;
        text = write(&cuts);
    }
    if over(&text) {
        cuts.subset = Some(b'B');
        writeln!(
            out,
            "# (terminfo-only capabilities suppressed to fit entry within {LIMIT} bytes)"
        )?;
        text = write(&cuts);
    }
    if over(&text) {
        // How many keys go is reckoned from the length of their strings.
        let mut left = text.len();
        for key in (0..10).rev() {
            if left < LIMIT {
                break;
            }
            if let Some(t) = e.text(&format!("kf{key}")) {
                if cuts.keys == 10 {
                    writeln!(out, "# (some function-key capabilities suppressed to fit entry within {LIMIT} bytes)")?;
                }
                cuts.keys = key;
                left -= t.len() + 5;
            }
        }
        text = write(&cuts);
    }
    let long = over(&text).then_some(text.len());
    if let Some(n) = long {
        writeln!(
            out,
            "# WARNING: this entry, {n} bytes long, may core-dump older termcap libraries!"
        )?;
    }
    if show {
        out.write_all(&text)?;
        writeln!(out)?;
    }
    Ok(long)
}

/// Whether the lines have other characters than the VT100's: the modes for
/// them are then of no use without the map.
pub(super) fn foreign_lines(e: &Entry) -> bool {
    e.text("acsc").is_some_and(|map| {
        let mut pairs = map.chunks_exact(2);
        pairs.any(|p| b"jklmnqtuvwx".contains(&p[0]) && p[0] != p[1])
    })
}

/// A string that no table names.
fn own(name: &[u8], v: &Value) -> bool {
    v.kind() == 2 && find(name).is_none()
}

/// A capability to print: whether it is the user's own, its name, and its text.
type Field<'a> = (bool, &'a [u8], Vec<u8>);

fn layout(e: &Entry, o: &tools::Options, cuts: &Cuts, reduce: bool, out: &mut Vec<u8>) {
    // A colon would end the names.
    out.extend(e.names.iter().map(|&c| if c == b':' { b'=' } else { c }));
    out.push(b':');
    let has = |k: &str| e.caps.contains_key(k.as_bytes());
    let strict = o.has(b'K');
    let last = source::older(e, cuts.subset);
    let mut kinds: [Vec<Field>; 4] = Default::default();
    for (name, v) in &e.caps {
        let spec = find(name);
        // Termcap had two strings to start a terminal, and one to reset it:
        // the other systems do not have them under these names.
        let reset = name == b"rs2" && !has("rs1") && !has("rs3") && !has("OTrs");
        let renamed = reset || name == b"is3" && !has("OTi2");
        if match (renamed, cuts.subset) {
            (true, Some(subset)) => subset != b'B',
            _ => cuts.leaves_out(name, spec),
        } || name == b"rs2" && e.caps.get(b"OTrs".as_slice()) == Some(v)
        {
            continue;
        }
        if last.iter().any(|(n, _)| n == name) {
            continue;
        }
        let cap: &[u8] = match (spec, name.as_slice()) {
            (None, n) if n[0] == b'.' && v.kind() < 2 && !o.has(b't') => n,
            // An own string without a termcap name has no place here.
            (None, n) if n[0] != b'.' && (v.kind() < 2 || n.len() == 2) => n,
            (None, _) | (_, b"OTNL" | b"box1") => continue,
            (Some(k), b"meml" | b"memu") if cuts.subset.is_none() => k.termcap(),
            (_, b"is3") if !has("OTi2") => b"i2",
            (_, b"rs2") if reset => b"rs",
            (Some(k), _) => k.cap,
        };
        let item = match v {
            Value::Flag => cap.to_vec(),
            Value::Number(n) => [cap, format!("#{n}").as_bytes()].concat(),
            Value::Text(t) => {
                let trimmed = (reduce && name == b"sgr0")
                    .then(|| plain_sgr0(e, t))
                    .flatten();
                let t = trimmed.as_deref().unwrap_or(t);
                let t = if name == b"acsc" {
                    source::sorted_map(t)
                } else {
                    t.to_vec()
                };
                // The others are sent as they are.
                let parameters = match spec {
                    Some(k) => k.subsets.contains(&b'P'),
                    None => t.windows(2).any(|w| w == b"%p"),
                };
                match translate(&indexed_color(&t), strict, parameters) {
                    Some(text) => {
                        let item = [cap, b"=", &text].concat();
                        if o.has(b'W') {
                            wrapped(&item, cap.len() + 1, o.width, true)
                        } else {
                            item
                        }
                    }
                    None if cuts.untranslatable => continue,
                    None => [b"..", cap, b"=", &escape(&t, Style::Comment)].concat(),
                }
            }
        };
        kinds[v.kind()].push((spec.is_none(), cap, item));
    }
    if has("ich") || has("ich1") {
        // Without these a termcap program would not insert at all.
        for (name, cap) in [("smir", b"im"), ("rmir", b"ei")] {
            let known = e.named.contains_key(name.as_bytes());
            if !has(name) && !known && !e.cancel.iter().any(|c| c == name.as_bytes()) {
                kinds[2].push((false, cap, [cap.as_slice(), b"="].concat()));
            }
        }
    }
    // What an underlined text leaves on the screen is as wide as for the others.
    let glitch = find(b"OTug");
    if let Some(Value::Number(n)) = e.caps.get(b"xmc".as_slice()).filter(|_| {
        reduce
            && has("smul")
            && !has("OTug")
            && !e.cancel.iter().any(|c| c == b"OTug")
            && !cuts.leaves_out(b"OTug", glitch)
    }) {
        kinds[1].push((false, b"ug", format!("ug#{n}").into_bytes()));
    }
    for name in &e.cancel {
        let spec = find(name);
        if cuts.leaves_out(name, spec) {
            continue;
        }
        let cap = spec.map_or(name.as_slice(), |k| k.termcap());
        if cap.len() == 2 {
            let item = [cap, b"@"].concat();
            kinds[spec.map_or(2, |k| k.kind)].push((spec.is_none(), cap, item));
        }
    }
    let order = o.sort.unwrap_or(b'c');
    for (kind, list) in kinds.iter_mut().enumerate() {
        list.sort();
        // The other orders go by the terminfo capability with the termcap name.
        if order != b'c' {
            list.sort_by_cached_key(|(own, cap, _)| {
                let mut specs = catalog().iter();
                let spec = specs.find(|k| !own && k.kind == kind && k.termcap() == *cap);
                source::place(order, cap, spec)
            });
        }
    }
    kinds[3] = e
        .uses
        .iter()
        .map(|u| (false, &b"tc"[..], [b"tc=", u.as_slice()].concat()))
        .collect();
    let mut items = kinds.map(|k| k.into_iter().map(|(.., item)| item).collect::<Vec<_>>());
    if !cuts.acsc {
        let style = if strict {
            Style::Strict
        } else {
            Style::Termcap
        };
        items[2].extend(
            last.iter()
                .map(|(name, t)| [*name, b"=", &escape(t, style)].concat()),
        );
    }
    lay_out(&items, o, true, out);
}

/// The usual string for a color out of 256 has other forms for the first 16.
/// Termcap can only say the general one, which covers those too.
fn indexed_color(t: &[u8]) -> Vec<u8> {
    for (low, high, all) in [("3", "9", "38"), ("4", "10", "48")] {
        for sep in [';', ':'] {
            let form = format!(
                "[%?%p1%{{8}}%<%t{low}%p1%d%e%p1%{{16}}%<%t{high}%p1%{{8}}%-%d\
                 %e{all}{sep}5{sep}%p1%d%;m"
            );
            if let Some(at) = t.windows(form.len()).position(|w| w == form.as_bytes()) {
                let short = format!("[{all};5;%p1%dm");
                return [&t[..at], short.as_bytes(), &t[at + form.len()..]].concat();
            }
        }
    }
    t.to_vec()
}

/// `sgr0` ends the alternate character set too, which termcap's `me` must
/// not. Where `sgr` shows what ends it, that part is left out.
fn plain_sgr0(e: &Entry, end: &[u8]) -> Option<Vec<u8>> {
    let sgr = e.text("sgr")?;
    let leave = e.text("rmacs")?;
    let mut set = [const { Parameter::Number(0) }; 9];
    let off = expand(sgr, &set)?;
    set[8] = Parameter::Number(1);
    if expand(sgr, &set)? == off {
        return None;
    }
    // "ESC [ 0 m" and "ESC [ m" are the same.
    let same = |a: &[u8], b: &[u8]| {
        let short = |s: &[u8]| {
            let mut s = s.to_vec();
            while let Some(i) = s.windows(4).position(|w| w == b"\x1b[0m") {
                s.remove(i + 2);
            }
            s
        };
        short(a) == short(b)
    };
    let without = |s: &[u8], part: &[u8]| match s.windows(part.len().max(1)).position(|w| w == part)
    {
        Some(i) => [&s[..i], &s[i + part.len()..]].concat(),
        None => s.to_vec(),
    };
    let parameters = |s: &[u8]| -> Option<Vec<Vec<u8>>> {
        let inner = s.strip_prefix(b"\x1b[")?.strip_suffix(b"m")?;
        inner
            .iter()
            .all(|c| c.is_ascii_digit() || *c == b';')
            .then(|| inner.split(|&c| c == b';').map(<[u8]>::to_vec).collect())
    };
    let plain = unpadded(&off);
    let alike = same(&plain, &unpadded(end));
    if let (Some(mut all), Some(part)) = (parameters(&off), parameters(leave)) {
        if !alike {
            return None;
        }
        let i = all.windows(part.len()).position(|w| w == part)?;
        all.drain(i..i + part.len());
        return Some([b"\x1b[".as_slice(), &all.join(&b';'), b"m"].concat());
    }
    let bare = unpadded(leave);
    let trimmed = |s: &[u8]| {
        s.strip_prefix(bare.as_slice())
            .or_else(|| s.strip_suffix(bare.as_slice()))
            .unwrap_or(s)
            .to_vec()
    };
    let alike = alike || same(&trimmed(&plain), &trimmed(end));
    alike.then(|| unpadded(&without(&off, leave)))
}

/// A string in termcap's notation, or nothing where termcap has no words for
/// what it does. A delay moves from the end to the front.
fn translate(t: &[u8], strict: bool, parameters: bool) -> Option<Vec<u8>> {
    let style = if strict {
        Style::Strict
    } else {
        Style::Termcap
    };
    let (delay, text) = trailing_delay(t);
    let mut out = delay;
    let mut at = 0;
    // Where each part of the plain text goes: the escapes depend on the
    // whole string, so the operators are put in afterwards.
    let mut plain = Vec::new();
    let mut parts: VecDeque<(usize, Vec<u8>)> = VecDeque::new();
    let mut used = [false; 2];
    let mut reversed = false;
    let mut toggled = [false; 2];
    while at < text.len() {
        let rest = &text[at..];
        if rest[0] != b'%' || !parameters {
            plain.push(rest[0]);
            at += 1;
            continue;
        }
        let (n, op) = operator(rest).filter(|_| !strict || !newer(rest))?;
        at += n;
        let mut words = Vec::new();
        match op {
            Op::Push(p) => {
                if p > 2 {
                    return None;
                }
                if p == 2 && !used[0] && !reversed {
                    words.extend(b"%r");
                    reversed = true;
                }
                used[p - 1] = true;
            }
            Op::Word(w) => words = w,
            Op::Toggle(which, w) => {
                if !toggled[which] {
                    words.extend(w);
                    toggled[which] = true;
                }
            }
        }
        parts.push_back((plain.len(), words));
    }
    // The text is escaped as a whole, one byte of it at a time.
    let long = escape(&plain, style);
    let mut lengths = Vec::with_capacity(plain.len());
    let mut i = 0;
    while i < long.len() {
        let n = match long[i] {
            b'\\' if long.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                // "\0" stands alone; the others have three digits.
                if plain[lengths.len()] == 128 && !strict {
                    2
                } else {
                    4
                }
            }
            b'\\' | b'^' => 2,
            _ => 1,
        };
        lengths.push(n);
        i += n;
    }
    let mut from = 0;
    for (i, n) in lengths.iter().enumerate() {
        while parts.front().is_some_and(|(at, _)| *at == i) {
            out.extend(parts.pop_front()?.1);
        }
        out.extend(&long[from..from + n]);
        from += n;
    }
    out.extend(parts.into_iter().flat_map(|(_, w)| w));
    Some(out)
}

/// The delay at the end of a string, and the string without any delay.
fn trailing_delay(t: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (_, text) = split_padding(t);
    let last = t
        .windows(2)
        .rposition(|w| w == b"$<")
        .and_then(|i| t[i + 2..].strip_suffix(b">"));
    let delay = last.map_or(vec![], |d| d.strip_suffix(b"/").unwrap_or(d).to_vec());
    let digits = delay.strip_suffix(b"*").unwrap_or(&delay);
    if digits.is_empty() || !digits.iter().all(|c| c.is_ascii_digit() || *c == b'.') {
        return (vec![], text);
    }
    (delay, text)
}

enum Op {
    /// A parameter goes on the stack.
    Push(usize),
    Word(Vec<u8>),
    /// A mode for all parameters: `%n` and `%m`.
    Toggle(usize, &'static [u8]),
}

/// A character constant, `%'c'` or `%{n}`, and its length.
fn constant(t: &[u8]) -> Option<(usize, u8)> {
    if let [b'%', b'\'', c, b'\'', ..] = t {
        return Some((4, *c));
    }
    let digits = t.strip_prefix(b"%{")?;
    let n = digits.iter().position(|&c| c == b'}')?;
    let value = std::str::from_utf8(&digits[..n]).ok()?.parse().ok()?;
    Some((n + 3, value))
}

/// The operators that BSD's library did not have.
fn newer(t: &[u8]) -> bool {
    t.starts_with(b"%s") || t.starts_with(b"%4") || t.starts_with(b"%04")
}

/// The termcap operator for the start of a string, and how much it covers.
fn operator(t: &[u8]) -> Option<(usize, Op)> {
    let word = |n: usize, w: &[u8]| Some((n, Op::Word(w.to_vec())));
    // An offset as termcap has it: the character itself.
    let character = |c: u8| match c {
        b':' => b"\\:".to_vec(),
        b'\\' => b"\\\\".to_vec(),
        0..=31 => vec![b'^', c + 64],
        127.. => format!("\\{c:03o}").into_bytes(),
        _ => vec![c],
    };
    if let Some((n, c)) = constant(t) {
        let rest = &t[n..];
        if rest.starts_with(b"%+%c") {
            return word(n + 4, &[b"%+", character(c).as_slice()].concat());
        }
        return match c {
            96 if rest.starts_with(b"%^") => Some((n + 2, Op::Toggle(0, b"%n"))),
            127 if rest.starts_with(b"%^") => Some((n + 2, Op::Toggle(1, b"%m"))),
            // Binary coded decimal.
            10 => {
                let push = rest.strip_prefix(b"%/%{16}%*%p")?;
                push.get(1..)?.starts_with(b"%{10}%m%+").then_some(())?;
                word(n + 11 + 1 + 9, b"%B")
            }
            _ => None,
        };
    }
    match t.get(1)? {
        b'p' => {
            let d = t.get(2).filter(|d| (b'1'..=b'9').contains(d))?;
            Some((3, Op::Push(usize::from(d - b'0'))))
        }
        b'%' => word(2, b"%%"),
        b'i' => word(2, b"%i"),
        b'd' => word(2, b"%d"),
        b's' => word(2, b"%s"),
        b'c' => word(2, b"%."),
        b'0' if matches!(t.get(2..4), Some([b'2'..=b'4', b'd'])) => word(4, &[b'%', t[2]]),
        b'2'..=b'4' if t.get(2) == Some(&b'd') => word(3, &[b'%', t[1]]),
        // Add a constant to a value that is above another.
        b'?' => {
            let (n, above) = constant(&t[2..])?;
            let rest = t[2 + n..].strip_prefix(b"%>%t")?;
            let (m, add) = constant(rest)?;
            rest[m..].starts_with(b"%+%;").then_some(())?;
            let words = [b"%>".to_vec(), character(above), character(add)].concat();
            word(2 + n + 4 + m + 4, &words)
        }
        _ => None,
    }
}
