use super::*;

/// How a byte string is written in a description.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Style {
    Terminfo,
    /// Terminfo with the long names (-L) or without defaults (-N): punctuation in
    /// octal, and control characters with a caret.
    Long,
    Termcap,
    /// Termcap without the escapes that BSD's library did not read.
    Strict,
    /// A terminfo string that a termcap description carries as a comment.
    Comment,
}

/// The width of a byte that is not a plain control character.
fn width(c: u8, style: Style) -> usize {
    match c {
        27 | 10 | 13 | 128 | b'\\' => 2,
        b',' | b'^' if style == Style::Terminfo => 2,
        0..=31 | 127 => 0,
        127.. => 4,
        _ => 1,
    }
}

/// Write a string with its escapes. A control character has the caret form
/// in a short string and the octal form in a long one, except before a
/// digit, which an octal number would take in.
pub(super) fn escape(v: &[u8], style: Style) -> Vec<u8> {
    let tc = style != Style::Terminfo;
    let width: usize = v.iter().map(|&c| width(c, style)).sum();
    let long = width > 3 && style != Style::Long;
    let mut out = Vec::new();
    // The caret of the operator "%^" is not a control character's.
    let mut operator = false;
    for (i, &c) in v.iter().enumerate() {
        let after = operator;
        operator = c == b'%' && !after;
        let octal = long && !v.get(i + 1).is_some_and(u8::is_ascii_digit);
        match c {
            27 => out.extend(b"\\E"),
            10 => out.extend(b"\\n"),
            13 => out.extend(b"\\r"),
            0..=31 if !octal => out.extend([b'^', c + 64]),
            127 if !tc && !octal => out.extend(b"^?"),
            128 if style != Style::Strict => out.extend(b"\\0"),
            b' ' if style != Style::Long && (i == 0 || i + 1 == v.len()) => {
                out.extend(if style == Style::Strict {
                    b"\\040".as_slice()
                } else {
                    b"\\s"
                })
            }
            0..=31 | 127.. => out.extend(format!("\\{c:03o}").as_bytes()),
            b'\\' => out.extend(b"\\\\"),
            b'^' if after => out.push(c),
            b'^' if tc => out.extend(b"\\136"),
            b'^' | b',' if !tc => out.extend([b'\\', c]),
            b':' if style == Style::Comment => out.extend(b"\\:"),
            b',' | b'!' if style == Style::Long => out.extend(format!("\\{c:03o}").as_bytes()),
            b':' if tc => out.extend(b"\\072"),
            _ => out.push(c),
        }
    }
    out
}
// A termcap delay precedes the sequence. Terminfo puts it after the
// affected bytes and permits a mandatory padding suffix.
fn delay(s: &[u8]) -> usize {
    let mut i = s.iter().take_while(|c| c.is_ascii_digit()).count();
    if i == 0 {
        return 0;
    }
    if s.get(i) == Some(&b'.') && s.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 2
    }
    i + usize::from(s.get(i) == Some(&b'*'))
}
pub fn unpadded(s: &[u8]) -> Vec<u8> {
    split_padding(s).1
}
pub(super) fn split_padding(mut s: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut prefix = vec![];
    let mut text = vec![];
    while let Some(i) = s.windows(2).position(|w| w == b"$<") {
        text.extend(&s[..i]);
        s = &s[i + 2..];
        let n = delay(s);
        let end = n + usize::from(s.get(n) == Some(&b'/'));
        if n > 0 && s.get(end) == Some(&b'>') {
            prefix.extend(&s[..n]);
            s = &s[end + 1..];
        } else {
            text.extend(b"$<")
        }
    }
    text.extend(s);
    (prefix, text)
}
/// A termcap string as terminfo writes it: the delay after the text, and
/// the parameters by number. `plain` is how many bytes at its start were
/// written as themselves: a digit after an escape, or from one, is text.
pub(super) fn termcap_text(t: &[u8], plain: usize) -> Vec<u8> {
    let n = delay(&t[..plain]);
    let mut text = parameters(&t[n..]);
    if n > 0 {
        text.extend(b"$<");
        text.extend(&t[..n]);
        text.extend(b"/>");
    }
    text
}
// Translate sequential termcap parameters to terminfo's numbered stack.
fn parameters(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut n = 1;
    while i < v.len() {
        if v[i] != b'%' || i + 1 == v.len() {
            out.push(v[i]);
            i += 1;
            continue;
        }
        let op = v[i + 1];
        i += 2;
        if matches!(op, b'd' | b'2' | b'3' | b'.' | b'+') {
            out.extend(format!("%p{n}").as_bytes());
            n += 1;
            match op {
                b'2' | b'3' => out.extend([b'%', b'0', op, b'd']),
                b'.' => out.extend(b"%c"),
                b'+' if i < v.len() => {
                    out.extend(format!("%{{{}}}%+%c", v[i]).as_bytes());
                    i += 1
                }
                _ => out.extend([b'%', op]),
            }
        } else {
            out.extend([b'%', op]);
        }
    }
    out
}
pub(super) fn resolve(e: &Entry, all: &[Entry], stack: &mut Vec<Vec<u8>>) -> io::Result<Entry> {
    if stack.len() > 64 || stack.iter().any(|n| n == e.id()) {
        return Err(bad());
    }
    stack.push(e.id().to_vec());
    let mut result = e.clone();
    let mut cancelled: Vec<Vec<u8>> = Vec::new();
    for name in &e.uses {
        let parent = if let Some(parent) = all.iter().find(|p| p.aliases().any(|a| a == name)) {
            resolve(parent, all, stack)?
        } else {
            lookup(name, None)?.0
        };
        for (k, v) in parent.caps {
            // A flag that an earlier one cancels can still come from a later one.
            if !e.cancel.contains(&k) && (v == Value::Flag || !cancelled.contains(&k)) {
                result.caps.entry(k).or_insert(v);
            }
        }
        cancelled.extend(parent.cancel);
    }
    result.uses.clear();
    stack.pop();
    Ok(result)
}
/// What a listing for an older system (-R) has at its end: HP's memory locks,
/// or the lines that AIX draws boxes with, if all of them are there.
pub(super) fn older(e: &Entry, subset: Option<u8>) -> Vec<(&'static [u8], Vec<u8>)> {
    match subset {
        Some(b'H') => {
            let locks = [("meml", b"meml".as_slice()), ("memu", b"memu")];
            let given = |(key, name)| Some((name, e.text(key)?.to_vec()));
            locks.into_iter().filter_map(given).collect()
        }
        Some(b'A') => {
            let map = e.text("acsc").unwrap_or_default();
            let shown = |c: &u8| Some(map.chunks_exact(2).find(|p| p[0] == *c)?[1]);
            let lines: Option<Vec<u8>> = b"lqkxjmwuvtn".iter().map(shown).collect();
            lines.map(|t| (b"box1".as_slice(), t)).into_iter().collect()
        }
        _ => vec![],
    }
}
/// The map of the alternate character set in the order of its characters.
pub(super) fn sorted_map(t: &[u8]) -> Vec<u8> {
    let mut pairs: Vec<_> = t.chunks(2).collect();
    if t.len() % 2 == 0 {
        pairs.sort_by_key(|p| p[0]);
    }
    pairs.concat()
}
/// Where a capability stands among those of its kind: by its place in the
/// database (d), or by its name in terminfo (i), in C (l), or in termcap (c).
/// Names that no table has follow the others.
pub(super) fn place(order: u8, name: &[u8], spec: Option<&Name>) -> (bool, usize, Vec<u8>) {
    let Some(k) = spec else {
        return (true, 0, name.to_vec());
    };
    match order {
        b'd' => (false, k.index, vec![]),
        b'l' => (false, 0, k.long.to_vec()),
        b'c' => (false, 0, k.termcap().to_vec()),
        _ => (false, 0, k.short.to_vec()),
    }
}
/// Write a description as terminfo source.
pub(super) fn render(e: &Entry, o: &tools::Options, out: &mut dyn Write) -> io::Result<()> {
    let listed = |spec: Option<&Name>| {
        o.subset
            .is_none_or(|s| spec.is_some_and(|k| k.subsets.contains(&s)))
    };
    let no_lines = !listed(find(b"acsc")) && termcap::foreign_lines(e);
    if no_lines {
        writeln!(out, "# (rmacs/smacs removed for consistency)")?;
    }
    // Names that no table has, and those that only termcap had, are shown on
    // request. The order of the long names shows the latter too.
    let order = o.order();
    let shown = |name: &[u8], spec: Option<&Name>| {
        listed(spec)
            && (o.extended()
                || spec.is_some()
                    && (!name.starts_with(b"OT") || order == b'l' || o.has(b'L') || o.has(b'N')))
            && !(no_lines && matches!(name, b"smacs" | b"rmacs"))
    };
    // With -N the names stay short, in the order of the long ones, and the
    // strings are written as with the long names.
    let named = |name: &[u8], spec: Option<&Name>, long: bool| {
        spec.map_or(name.to_vec(), |k| {
            if long { k.long } else { k.short }.to_vec()
        })
    };
    // HP's memory locks and AIX's lines come last, and under these names.
    let last = older(e, o.subset);
    let mut text = e.names.clone();
    text.push(b',');
    let mut kinds: [Vec<Vec<u8>>; 4] = Default::default();
    for (kind, items) in kinds.iter_mut().enumerate().take(3) {
        let mut fields = vec![];
        for (name, v) in e.caps.iter().filter(|(_, v)| v.kind() == kind) {
            let spec = find(name);
            if !shown(name, spec)
                || name[0] == b'.' && o.has(b't')
                || last.iter().any(|(n, _)| n == name)
            {
                continue;
            }
            let mut item = named(name, spec, o.has(b'L') && !o.has(b'N'));
            let start = item.len() + 1;
            match v {
                Value::Number(n)
                    if *n >= 256
                        && ((*n as u32).is_power_of_two() || (*n as u32 + 1).is_power_of_two()) =>
                {
                    item.extend(format!("#{n:#x}").as_bytes())
                }
                Value::Number(n) => item.extend(format!("#{n}").as_bytes()),
                Value::Text(t) => {
                    let mut t = if name == b"acsc" {
                        sorted_map(t)
                    } else {
                        t.clone()
                    };
                    if o.has(b'g') || o.has(b'G') {
                        t = constants(&t, o.has(b'g'));
                    }
                    item.push(b'=');
                    let style = if o.has(b'L') || o.has(b'N') {
                        Style::Long
                    } else {
                        Style::Terminfo
                    };
                    let text = escape(&t, style);
                    item.extend(if o.has(b'f') { indented(&text) } else { text });
                    if o.has(b'W') && !item.contains(&b'\n') {
                        item = wrapped(&item, start, o.width, false);
                    }
                }
                Value::Flag => (),
            }
            fields.push((place(order, name, spec), item));
        }
        for key in &e.cancel {
            let spec = find(key);
            if !shown(key, spec) || key[0] == b'.' && o.has(b't') {
                continue;
            }
            if e.kind_of(key) == kind {
                let mut item = named(key, spec, o.has(b'L') && !o.has(b'N'));
                item.push(b'@');
                fields.push((place(order, key, spec), item))
            }
        }
        fields.sort();
        items.extend(fields.into_iter().map(|(_, item)| item));
    }
    let style = if o.has(b'L') {
        Style::Long
    } else {
        Style::Terminfo
    };
    kinds[2].extend(
        last.iter()
            .map(|(name, t)| [*name, b"=", &escape(t, style)].concat()),
    );
    kinds[3] = e
        .uses
        .iter()
        .map(|u| [o.uses, u.as_slice()].concat())
        .collect();
    lay_out(&kinds, o, false, &mut text);
    text.push(b'\n');
    out.write_all(&text)
}
/// The width counts the text of the capabilities alone, and leaves room for the tab stop
/// and what stands between them.
fn spare(tc: bool) -> usize {
    if tc {
        9
    } else {
        10
    }
}
/// Put the fields of each kind on lines of their own, up to the width.
pub(super) fn lay_out(kinds: &[Vec<Vec<u8>>; 4], o: &tools::Options, tc: bool, out: &mut Vec<u8>) {
    let line = o.has(b'0');
    let mut col = if line { out.len() } else { 0 };
    for (kind, items) in kinds.iter().enumerate() {
        // The other descriptions follow on the line of the last capability.
        if !line && kind < 3 && !items.is_empty() {
            col = 0;
        }
        for item in items {
            let full = col + item.len() + spare(tc) > o.width;
            if !line && col == 0 || full {
                out.extend(if tc { b"\\\n\t:".as_slice() } else { b"\n\t" });
                col = 0;
            } else if !tc && !line {
                out.push(b' ');
            }
            out.extend(item);
            out.push(if tc { b':' } else { b',' });
            col += item.len() + usize::from(line);
        }
    }
}
fn no_spaces(t: &[u8]) -> Vec<u8> {
    let words: Vec<_> = t.split(|&c| c == b' ').collect();
    words.join(b"\\s".as_slice())
}
/// Break a long string on lines of the width (-W), each one below the first
/// character of its text. An escape stays with the letters after it, and an
/// operator with what belongs to it. Termcap ends each line but the last with
/// a backslash.
pub(super) fn wrapped(item: &[u8], start: usize, width: usize, tc: bool) -> Vec<u8> {
    let (mut out, text) = (item[..start].to_vec(), no_spaces(&item[start..]));
    if item.len() + spare(tc) <= width {
        return item.to_vec();
    }
    let width = width.max(32);
    let indent = start.min(8);
    let mut left = width.saturating_sub(start);
    let mut at = 0;
    let mut lines = 1;
    let mut escape_last = false;
    while at < text.len() {
        let rest = &text[at..];
        let letters = |t: &[u8]| t.iter().take_while(|c| c.is_ascii_alphanumeric()).count();
        // How much stays together, and the room that it needs.
        let (n, room) = match rest {
            [b'\\', c, more @ ..] if c.is_ascii_alphanumeric() || *c == b'\\' => {
                let n = 2 + letters(more);
                // The end of the string needs more room.
                escape_last = n == rest.len();
                let last = if lines == 1 { 10 } else { 10 - indent };
                (n, n + if n < rest.len() { 1 } else { last })
            }
            [b'\\', _, ..] => (2, 2),
            [b'%', b'p' | b'P', _, ..] => (3, 3),
            [b'%', b'\'', c, b'\'', ..] if *c != b'\\' => (4, 4),
            [b'%', b'{', more @ ..] => {
                let n = 3 + more.iter().position(|&c| c == b'}').unwrap_or(0);
                (n.min(rest.len()), n)
            }
            [b'%', ..] => (1, 2),
            _ => (1, 1),
        };
        if room > left && (lines == 1 || left < width - indent) {
            // The colon before a termcap name takes a column too.
            out.extend(if tc { b"\\\n\t ".as_slice() } else { b"\n\t" });
            out.extend(std::iter::repeat_n(b' ', indent));
            left = width - indent;
            lines += 1;
        }
        out.extend(&rest[..n]);
        left = left.saturating_sub(n);
        at += n;
    }
    // One that is not broken after all has its blanks as escapes too.
    let whole = start + text.len();
    if whole <= width && !(escape_last && whole > width - 10) {
        return [&item[..start], text.as_slice()].concat();
    }
    out
}
/// Write the character constants of a string as numbers (-g), or its numbers
/// as characters where they have one (-G).
pub(super) fn constants(t: &[u8], numbers: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&c) = t.get(at) {
        let rest = &t[at..];
        if c != b'%' {
            out.push(c);
            at += 1;
            continue;
        }
        if let [b'%', b'\'', c, b'\'', ..] = rest {
            if numbers && (b' '..=b'~').contains(c) && *c != b'\\' {
                out.extend(format!("%{{{c}}}").as_bytes());
            } else {
                out.extend(&rest[..4]);
            }
            at += 4;
        } else if rest.starts_with(b"%{") {
            let n = rest
                .iter()
                .position(|&c| c == b'}')
                .map_or(rest.len(), |n| n + 1);
            let value = std::str::from_utf8(&rest[2..n.max(3) - 1])
                .ok()
                .and_then(|s| s.parse::<u8>().ok());
            match value.filter(|c| !numbers && (b' '..=b'~').contains(c)) {
                Some(c) => out.extend([b'%', b'\'', c, b'\'']),
                None => out.extend(&rest[..n]),
            }
            at += n;
        } else {
            out.extend(&rest[..rest.len().min(2)]);
            at += 2;
        }
    }
    out
}
/// Break an escaped string at its parameters and conditions (-f): each branch
/// on lines of its own, a tab further in for each level. A short string
/// without a condition stays on one line.
fn indented(t: &[u8]) -> Vec<u8> {
    let t = no_spaces(t);
    let mut out = Vec::new();
    let mut depth = 0;
    if t.len() <= 50 && !t.windows(2).any(|w| w == b"%?") {
        return t;
    }
    let start = |out: &mut Vec<u8>, depth: usize| {
        while out.ends_with(b"\t") {
            out.pop();
        }
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend(std::iter::repeat_n(b'\t', depth + 2));
    };
    if t[0] == b'%' {
        start(&mut out, 0);
    }
    let mut at = 0;
    while at < t.len() {
        let op = if t[at] == b'%' {
            t.get(at + 1).copied()
        } else {
            None
        };
        match op {
            Some(b'?') => {
                start(&mut out, depth);
                out.extend(b"%?");
                depth += 1;
            }
            Some(b't') => {
                start(&mut out, depth);
                out.extend(b"%t");
            }
            Some(b'e') => {
                start(&mut out, depth.saturating_sub(1));
                out.extend(b"%e");
                // A text goes on the line of the parameter that follows it.
                let rest = &t[at + 2..];
                let n = rest.iter().position(|&c| c == b'%').unwrap_or(rest.len());
                if n > 0 && !matches!(rest.get(n + 1), Some(b'p' | b'?')) {
                    start(&mut out, depth);
                }
            }
            Some(b';') => {
                depth = depth.saturating_sub(1);
                start(&mut out, depth);
                out.extend(b"%;");
                if at + 2 < t.len() {
                    start(&mut out, depth);
                }
            }
            Some(b'p') => {
                start(&mut out, depth);
                out.extend(b"%p");
            }
            Some(c) => out.extend([b'%', c]),
            None => {
                out.push(t[at]);
                at += 1;
                continue;
            }
        }
        at += 2;
    }
    out
}
