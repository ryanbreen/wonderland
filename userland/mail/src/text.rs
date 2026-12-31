//! The parts of a message: its first line, its header, its body, and the addresses in it.
use std::ops::Range;

const WEEKDAYS: [&[u8]; 7] = [b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat", b"Sun"];
const MONTHS: [&[u8]; 12] =
    [b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec"];

/// The sender and the date of the line that begins a message in a mailbox, as mbox(5) has it:
/// `From SENDER Mon Dec 28 09:15:00 2026`. Any other line that starts with `From ` is text.
pub fn envelope(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = line.strip_prefix(b"From ")?.trim_ascii_end();
    // The date is at the end, so what looks like one in the sender's name is not taken. It has no
    // more than seven words, however many the line has.
    let (mut at, mut words) = (rest.len(), Vec::new());
    while words.len() < 7 {
        let end = rest[..at].trim_ascii_end().len();
        at = rest[..end].iter().rposition(|c| *c == b' ')?;
        words.insert(0, &rest[at + 1..end]);
        if is_date(&words) {
            return Some((rest[..at].trim_ascii(), &rest[at + 1..]));
        }
    }
    None
}
/// `Mon Dec 28 09:15:00 2026`, where a time zone can be before the year or after it.
fn is_date(words: &[&[u8]]) -> bool {
    let [day, month, number, time, rest @ ..] = words else { return false };
    let digits = |word: &[u8], most| (1..=most).contains(&word.len()) && word.iter().all(u8::is_ascii_digit);
    let is_year = |word: &&[u8]| word.len() == 4 && digits(word, 4);
    let is_zone = |word: &&[u8]| match word {
        [b'+' | b'-', number @ ..] => number.len() == 4 && digits(number, 4),
        name => (1..=5).contains(&name.len()) && name.iter().all(u8::is_ascii_uppercase),
    };
    let parts: Vec<_> = time.split(|c| *c == b':').collect();
    WEEKDAYS.contains(day)
        && MONTHS.contains(month)
        && digits(number, 2)
        && (2..=3).contains(&parts.len())
        && parts.iter().all(|part| digits(part, 2))
        && rest.iter().filter(|word| is_year(word)).count() == 1
        && rest.iter().all(|word| is_year(word) || is_zone(word))
}

/// Where the lines are, each with its line end.
pub fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let end = bu_bytes::find_byte(rest, b'\n').map_or(rest.len(), |at| at + 1);
        let (line, more) = rest.split_at(end);
        rest = more;
        (!line.is_empty()).then_some(line)
    })
}
fn is_blank(line: &[u8]) -> bool {
    matches!(line, b"\n" | b"\r\n")
}

/// Find the messages of a mailbox: each starts with an envelope line, which is the first line
/// or comes after an empty one.
pub fn split(text: &[u8]) -> Vec<Range<usize>> {
    let mut starts = Vec::new();
    let (mut at, mut after_blank) = (0, true);
    for line in lines(text) {
        if after_blank && envelope(line).is_some() {
            starts.push(at);
        }
        after_blank = is_blank(line);
        at += line.len();
    }
    let ends = starts.iter().skip(1).copied().chain([text.len()]);
    starts.iter().copied().zip(ends).map(|(start, end)| start..end).collect()
}

/// A message without its envelope line, cut into the header's fields and the body.
pub struct Parts<'a> {
    pub envelope: &'a [u8],
    /// Each field with its continued lines and its line ends.
    pub fields: Vec<&'a [u8]>,
    pub body: &'a [u8],
}
impl<'a> Parts<'a> {
    pub fn of(message: &'a [u8]) -> Self {
        let first = lines(message).next().filter(|line| envelope(line).is_some()).unwrap_or_default();
        let rest = &message[first.len()..];
        let (mut fields, mut start, mut at) = (Vec::new(), 0, 0);
        for line in lines(rest) {
            let continues = matches!(line[0], b' ' | b'\t') && at > 0 && !is_blank(line);
            if !continues {
                if at > start {
                    fields.push(&rest[start..at]);
                }
                start = at;
                if is_blank(line) {
                    at += line.len();
                    return Self { envelope: first, fields, body: &rest[at..] };
                }
                if name(line).is_none() {
                    return Self { envelope: first, fields, body: &rest[at..] };
                }
            }
            at += line.len();
        }
        if at > start {
            fields.push(&rest[start..at]);
        }
        Self { envelope: first, fields, body: b"" }
    }
    /// The value of a field in one line, or nothing if the message has no such field.
    pub fn field(&self, wanted: &str) -> Option<Vec<u8>> {
        let field = self.fields.iter().find(|field| is_named(field, wanted.as_bytes()))?;
        Some(unfolded(&field[wanted.len() + 1..]))
    }
}
/// The name of a header field, which is what comes before the first colon.
pub fn name(field: &[u8]) -> Option<&[u8]> {
    let end = field.iter().position(|c| *c == b':')?;
    let name = &field[..end];
    (!name.is_empty() && name.iter().all(u8::is_ascii_graphic)).then_some(name)
}
pub fn is_named(field: &[u8], wanted: &[u8]) -> bool {
    name(field).is_some_and(|name| name.eq_ignore_ascii_case(wanted))
}
/// Make one line of several, so that nothing in it can begin another field.
pub fn unfolded(value: &[u8]) -> Vec<u8> {
    let value: Vec<u8> = value.iter().map(|c| if matches!(c, b'\n' | b'\r' | 0) { b' ' } else { *c }).collect();
    let mut out = Vec::with_capacity(value.len());
    let mut lines = value.trim_ascii();
    while let Some(at) = lines.windows(2).position(|pair| pair == b"  ") {
        out.extend_from_slice(&lines[..=at]);
        lines = lines[at..].trim_ascii_start();
    }
    out.extend_from_slice(lines);
    out
}

/// Cut a list of addresses at its commas, or also at blanks as someone types them. Quoted
/// text, comments, and what is between angle brackets stay whole.
pub fn addresses(text: &[u8], at_blanks: bool) -> Vec<Vec<u8>> {
    let (mut all, mut one) = (Vec::new(), Vec::new());
    let (mut quoted, mut depth, mut angle, mut skip) = (false, 0u32, false, false);
    // A name before an angle bracket is a part of the address.
    let has_angle = |rest: &[u8]| rest.trim_ascii_start().starts_with(b"<");
    for (i, &c) in text.iter().enumerate() {
        let is_free = !quoted && depth == 0 && !angle && !skip;
        let ends = c == b',' || (at_blanks && c.is_ascii_whitespace() && !has_angle(&text[i..]));
        if is_free && ends {
            all.push(std::mem::take(&mut one));
            continue;
        }
        one.push(c);
        if skip {
            skip = false;
            continue;
        }
        match c {
            b'\\' => skip = true,
            b'"' if depth == 0 => quoted = !quoted,
            b'(' if !quoted => depth += 1,
            b')' if !quoted => depth = depth.saturating_sub(1),
            b'<' if !quoted => angle = true,
            b'>' if !quoted => angle = false,
            _ => (),
        }
    }
    all.push(one);
    all.iter().map(|one| one.trim_ascii().to_vec()).filter(|one| !one.is_empty()).collect()
}
/// The bare address of `Name <address>` or `address (Name)`.
pub fn bare(address: &[u8]) -> Vec<u8> {
    let (mut plain, mut inside) = (Vec::new(), None);
    let (mut quoted, mut depth) = (false, 0u32);
    let mut bytes = address.iter().copied();
    while let Some(c) = bytes.next() {
        let to = inside.as_mut().unwrap_or(&mut plain);
        match c {
            b'\\' if quoted || depth > 0 => {
                let next = bytes.next();
                if depth == 0 {
                    to.push(c);
                    to.extend(next);
                }
            }
            b'"' if depth == 0 => {
                quoted = !quoted;
                to.push(c);
            }
            b'(' if !quoted => depth += 1,
            b')' if !quoted && depth > 0 => depth -= 1,
            _ if depth > 0 => (),
            b'<' if !quoted => inside = Some(Vec::new()),
            b'>' if !quoted => break,
            _ => to.push(c),
        }
    }
    let found = inside.unwrap_or(plain);
    // `Friends: ann, ben;` is a group, whose name is no address.
    let start = match found.iter().rposition(|c| *c == b':') {
        Some(at) if !found.contains(&b'"') && !found.contains(&b'!') => at + 1,
        _ => 0,
    };
    let found = found[start..].trim_ascii();
    found.strip_suffix(b";").unwrap_or(found).trim_ascii().to_vec()
}

/// Whether `text` has `part` in it, without regard to case.
pub fn contains(text: &[u8], part: &[u8]) -> bool {
    part.is_empty() || text.windows(part.len()).any(|window| window.eq_ignore_ascii_case(part))
}

/// Text for a terminal. A message must not be able to give it commands.
pub fn harmless(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for part in bu_utmp::message::printable(text).split_inclusive(|c| *c == 7) {
        match part.split_last() {
            Some((7, before)) => {
                out.extend_from_slice(before);
                out.extend_from_slice(b"^G");
            }
            _ => out.extend_from_slice(part),
        }
    }
    out
}
/// Text of the user or of a message in one of our own lines.
pub fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(&harmless(text)).into_owned()
}
/// As much of the text as this many columns can hold, and how many it takes.
pub fn cut(text: &[u8], columns: usize) -> (&[u8], usize) {
    let (mut end, mut used) = (0, 0);
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            let width = usize::try_from(bu_locale::wcwidth(c)).unwrap_or(1);
            if used + width > columns {
                return (&text[..end], used);
            }
            used += width;
            end += c.len_utf8();
        }
        let invalid = chunk.invalid().len();
        if used + invalid > columns {
            break;
        }
        used += invalid;
        end += invalid;
    }
    (&text[..end], used)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_starts_at_an_envelope_line_after_an_empty_one() {
        let text = b"From a Mon Dec 28 09:15:00 2026\nSubject: s\n\nFrom b Mon Dec 28 09:15 2026\nx\nFrom c Mon Dec 28 09:15:00 2026\n\nFrom here on\n\nFrom d e Tue Jan  5 09:15:00 EST 2027\n";
        // A body that begins with such a line would have been quoted when it was delivered.
        let starts: Vec<_> = split(text).iter().map(|span| &text[span.start..span.start + 7]).collect();
        assert_eq!(starts, [b"From a ", b"From b ", b"From d "]);
        assert_eq!(envelope(b"From d e Tue Jan  5 09:15:00 EST 2027\n").unwrap().0, b"d e");
        assert_eq!(envelope(b"From Mon Dec 28 2026\n"), None);
        for date in ["Mon Dec 28 09:15:00 2026 +0000", "Mon Dec 28 09:15:00 +0000 2026", "Mon Dec 28 09:15 EST 2026"] {
            assert_eq!(envelope(format!("From a {date}\n").as_bytes()), Some((&b"a"[..], date.as_bytes())));
        }
        assert_eq!(envelope(b"From a Mon Dec 28 09:15:00 2026 and more\n"), None);
    }

    /// The length of a line takes no more time than reading it does.
    #[test]
    fn a_long_line_is_read_once() {
        let start = std::time::Instant::now();
        for word in ["x ", " ", "Mon ", "x"] {
            assert_eq!(split(format!("From {}\n", word.repeat(1 << 20)).as_bytes()).len(), 0);
        }
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    #[test]
    fn a_header_ends_at_the_first_line_that_is_no_field() {
        let parts = Parts::of(b"From a Mon Dec 28 09:15:00 2026\nTo: a,\n b\nSubject:x\n\nbody\n\nmore\n");
        assert_eq!(parts.fields, [&b"To: a,\n b\n"[..], b"Subject:x\n"]);
        assert_eq!(parts.field("to").unwrap(), b"a, b");
        assert_eq!(parts.body, b"body\n\nmore\n");
        let parts = Parts::of(b"Subject: x\nno field\n");
        assert_eq!((parts.fields.len(), parts.body), (1, &b"no field\n"[..]));
        assert!(Parts::of(b"").fields.is_empty());
    }

    #[test]
    fn addresses_are_cut_and_bared() {
        let all = addresses(br#""Dell, Dan" <dan@x>, ann (Ann, A), <b@y>,, "#, false);
        let bared: Vec<_> = all.iter().map(|one| String::from_utf8(bare(one)).unwrap()).collect();
        assert_eq!(bared, ["dan@x", "ann", "b@y"]);
        let typed = addresses(br#"ann ben,carl "D E" <d@x> Eve <e@x>"#, true);
        assert_eq!(typed, [&b"ann"[..], b"ben", b"carl", br#""D E" <d@x>"#, b"Eve <e@x>"]);
        assert_eq!(bare(b"undisclosed-recipients:;"), b"");
    }

    #[test]
    fn a_terminal_gets_no_commands() {
        let shown = harmless(b"\x1b[2J\x07 a\r\x9b1m \xc2\x9b \x00\x7f tab\t\xc3\xa9\n");
        assert!(shown.iter().all(|c| !c.is_ascii_control() || matches!(c, b'\t' | b'\n')), "{shown:?}");
        assert!(std::str::from_utf8(&shown).unwrap().chars().all(|c| !('\u{80}'..'\u{a0}').contains(&c)));
        assert_eq!(cut("aé日本".as_bytes(), 5).1, 4);
    }
}
