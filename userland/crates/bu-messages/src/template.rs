//! A message with places for its parts, as printf(3) writes them: `cannot open %s`. In a translation
//! the parts can stand in another order, as in `%2$s: %1$s` (fprintf(3), "the 'numbered argument'
//! forms"). A part is text already, so a place says only whether it is a number, and a width such as that
//! of `%04lo` is passed over: the program has written the part so. What a part holds is never read as a
//! place.

pub enum Piece<'a> {
    Text(&'a str),
    /// A part by its number, and its conversion: `s` or `c` for text, and `d` for each whole number in
    /// base 10.
    Part(usize, u8),
}

/// The place that the percent sign at `start` begins: the number of its part, its conversion, and where
/// it ends. `next` is the part of a place without a number. Nothing for one that is not known.
const fn place(text: &[u8], start: usize, next: usize) -> Option<(usize, u8, usize)> {
    let mut at = start + 1;
    let mut number = 0;
    let mut digits = at;
    while digits < text.len() && text[digits].is_ascii_digit() && digits < at + 4 {
        number = number * 10 + (text[digits] - b'0') as usize;
        digits += 1;
    }
    let mut part = next;
    if digits < text.len() && text[digits] == b'$' && number > 0 {
        part = number - 1;
        at = digits + 1;
    }
    while at < text.len() && matches!(text[at], b'0'..=b'9' | b'.' | b'-' | b'+' | b'#' | b'\'') {
        at += 1;
    }
    // How long a number is in C.
    while at < text.len() && matches!(text[at], b'l' | b'h' | b'z' | b'j' | b't') {
        at += 1;
    }
    if at == text.len() {
        return None;
    }
    let kind = match text[at] {
        b's' | b'c' | b'o' | b'x' | b'X' | b'p' | b'f' | b'g' => text[at],
        b'd' | b'i' | b'u' => b'd',
        _ => return None,
    };
    Some((part, kind, at + 1))
}

/// How many parts a message of ours takes. It is known when the program is compiled, where a mistake
/// ends the build.
pub const fn count(template: &str) -> usize {
    let text = template.as_bytes();
    let (mut at, mut count) = (0, 0);
    while at < text.len() {
        if text[at] != b'%' {
            at += 1;
        } else if at + 1 < text.len() && text[at + 1] == b'%' {
            at += 2;
        } else {
            match place(text, at, count) {
                Some((part, _, end)) if part == count => {
                    count += 1;
                    at = end;
                }
                _ => panic!("a message has its parts as %s, %c, %d, %o, %x, or %f, and a percent sign as %%"),
            }
        }
    }
    count
}

/// The pieces of a template, or nothing if it is malformed.
fn pieces(template: &str) -> Option<Vec<Piece<'_>>> {
    let mut pieces = Vec::new();
    let (mut start, mut next) = (0, 0);
    while let Some(found) = template[start..].find('%') {
        let sign = start + found;
        pieces.push(Piece::Text(&template[start..sign]));
        if template[sign + 1..].starts_with('%') {
            pieces.push(Piece::Text("%"));
            start = sign + 2;
            continue;
        }
        let (part, kind, end) = place(template.as_bytes(), sign, next)?;
        next += 1;
        pieces.push(Piece::Part(part, kind));
        start = end;
    }
    pieces.push(Piece::Text(&template[start..]));
    Some(pieces)
}

/// The conversion of each part, in the order of the parts.
fn parts(template: &str) -> Option<Vec<Option<u8>>> {
    let mut kinds = Vec::new();
    for piece in pieces(template)? {
        if let Piece::Part(part, kind) = piece {
            if part >= 32 {
                return None;
            }
            kinds.resize(kinds.len().max(part + 1), None);
            if kinds[part].is_some_and(|known| known != kind) {
                return None;
            }
            kinds[part] = Some(kind);
        }
    }
    Some(kinds)
}

/// Whether a translation takes the same parts as the message. One form of a plural can leave a part
/// out, as in "one file", and English has done so itself.
pub fn fits(message: &str, translation: &str, plural: bool) -> bool {
    let (Some(ours), Some(theirs)) = (parts(message), parts(translation)) else {
        return false;
    };
    if plural {
        return theirs.len() <= ours.len() && theirs.iter().zip(&ours).all(|(t, o)| t.is_none() || t == o);
    }
    ours == theirs
}

/// Fill a template in. `add` adds text, and `write` a part by its number.
pub fn fill<T>(template: &str, out: &mut T, add: fn(&mut T, &str), mut write: impl FnMut(usize, &mut T)) {
    for piece in pieces(template).unwrap_or_default() {
        match piece {
            Piece::Text(text) => add(out, text),
            Piece::Part(part, _) => write(part, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(template: &str, parts: &[&str]) -> String {
        let mut out = String::new();
        fill(template, &mut out, String::push_str, |n, out| out.push_str(parts[n]));
        out
    }

    #[test]
    fn parts_stand_where_the_template_has_them() {
        for (template, parts, expected) in [
            ("no parts", &[][..], "no parts"),
            ("%s: %s", &["a", "b"], "a: b"),
            ("%2$s, %1$s", &["a", "b"], "b, a"),
            ("%d%% of %lu", &["50", "7"], "50% of 7"),
            // A part is not read as a template.
            ("%s: %s", &["%2$s", "%n"], "%2$s: %n"),
            ("größer als %s", &["ß"], "größer als ß"),
            ("%1$s %1$s", &["a"], "a a"),
            ("mode %04lo, %.1f%%, and %-5s.", &["0644", "9.5", "x"], "mode 0644, 9.5%, and x."),
        ] {
            assert_eq!(filled(template, parts), expected, "{template}");
        }
        assert_eq!(count("%s %% %d"), 2);
    }

    #[test]
    fn a_translation_has_the_parts_of_its_message() {
        for (message, translation, plural, expected) in [
            ("%s: %s", "%2$s (%1$s)", false, true),
            ("%s: %s", "%s", false, false),
            ("%s: %s", "%s %s %s", false, false),
            ("%s: %s", "%3$s %1$s", false, false),
            ("%s", "%d", false, false),
            ("%d", "%lu", false, true),
            ("%s", "%1$s %1$s", false, true),
            ("%s", "%n", false, false),
            ("%s", "%", false, false),
            ("%s", "%1$", false, false),
            ("%s", "%0$s", false, false),
            ("%s", "%9999999999999999999999$s", false, false),
            ("%s", "%*s", false, false),
            ("%s", "%999999999s", false, true),
            ("%04lo", "%d", false, false),
            ("none", "100 %% ok", false, true),
            ("none", "100 % ok", false, false),
            ("%d files", "one file", true, true),
            ("%d files", "%d %d", true, false),
            ("%d files in %s", "%2$s", true, true),
        ] {
            assert_eq!(fits(message, translation, plural), expected, "{message} {translation}");
        }
    }
}
