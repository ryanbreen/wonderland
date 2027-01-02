//! A message with places for its parts, as printf(3) writes them: `cannot open %s`. In a translation
//! the parts can stand in another order, as in `%2$s: %1$s` (fprintf(3), "the 'numbered argument'
//! forms"). How a part is written is what our English message says, as in `%04lo`, and a translation has no
//! say in that. What a part holds is never read as a place.
use bu_locale::Class;

pub enum Piece<'a> {
    Text(&'a str),
    /// A part by its number.
    Part(usize, Form),
}

/// How a part is written, from what stands between the percent sign and its letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    /// The letter: `s` or `c` for text, and another one for a number.
    pub(crate) kind: u8,
    /// In bytes, as C counts it.
    pub(crate) width: usize,
    precision: Option<usize>,
    pub(crate) is_left: bool,
    has_zeros: bool,
    has_plus: bool,
    has_mark: bool,
    has_groups: bool,
}

impl Form {
    /// That of `%s`.
    pub const TEXT: Self = Self::of(b's');

    const fn of(kind: u8) -> Self {
        Self {
            kind,
            width: 0,
            precision: None,
            is_left: false,
            has_zeros: false,
            has_plus: false,
            has_mark: false,
            has_groups: false,
        }
    }

    /// The letter by which a translation has to agree. C has three for a whole number in base 10.
    const fn group(self) -> u8 {
        match self.kind {
            b'd' | b'i' | b'u' => b'd',
            kind => kind,
        }
    }

    /// A whole number as printf(3) writes it, but for the spaces around it. `bits` is it without a sign, in
    /// the size of its type, as C takes it for `%u`, `%o`, and `%x`.
    pub(crate) fn number(self, value: i128, bits: u128) -> String {
        // To take it here would bring 40 KB for fractions into every program that writes a number.
        debug_assert!(self.kind != b'f', "%f takes a fraction: make the number an f64");
        let (mark, digits) = match self.kind {
            b'c' => return u32::try_from(bits).ok().and_then(char::from_u32).map(character).unwrap_or_default(),
            b'u' => ("", bits.to_string()),
            b'o' => ("", format!("{bits:o}")),
            b'x' => ("0x", format!("{bits:x}")),
            b'X' => ("0X", format!("{bits:X}")),
            b'p' => return format!("{bits:#x}"),
            _ => ("", value.unsigned_abs().to_string()),
        };
        let mark = if self.has_mark && bits != 0 { mark } else { "" };
        let is_signed = !matches!(self.kind, b'u' | b'o' | b'x' | b'X');
        let sign = match (is_signed, value < 0, self.has_plus) {
            (true, true, _) => "-",
            (true, false, true) => "+",
            _ => "",
        };
        let least = match self.precision {
            Some(least) => least,
            None => self.zeros(sign.len() + mark.len()),
        };
        // The mark of an octal number is a zero in front.
        let least = if self.has_mark && self.kind == b'o' && bits != 0 { least.max(digits.len() + 1) } else { least };
        format!("{sign}{mark}{digits:0>least$}")
    }

    /// A number with a fraction. `%f` has six digits of it without a precision, and the point of the locale.
    pub(crate) fn fraction(self, value: f64) -> String {
        if !matches!(self.kind, b'f' | b's') {
            return self.number(value as i128, value as i128 as u128);
        }
        let digits = match self.kind {
            _ if !value.is_finite() => return value.to_string().to_ascii_lowercase(),
            b's' => value.abs().to_string(),
            _ => {
                let digits = format!("{:.*}", self.precision.unwrap_or(6), value.abs());
                digits.replace('.', &String::from_utf8_lossy(&bu_nls::Numbers::current().point))
            }
        };
        let sign = match (value.is_sign_negative(), self.has_plus) {
            (true, _) => "-",
            (false, true) => "+",
            _ => "",
        };
        let least = self.zeros(sign.len());
        format!("{sign}{digits:0>least$}")
    }

    /// How many digits a number has at least to fill the width with zeros.
    fn zeros(self, others: usize) -> usize {
        if self.has_zeros && !self.is_left { self.width.saturating_sub(others) } else { 0 }
    }
}

/// A character, or the codes of its bytes in octal if it does not print.
pub(crate) fn character(c: char) -> String {
    if Class::Print.matches(c) {
        return c.into();
    }
    c.encode_utf8(&mut [0; 4]).bytes().map(|b| format!("\\{b:03o}")).collect()
}

/// The place that the percent sign at `start` begins: the number of its part, its form, and where
/// it ends. `next` is the part of a place without a number. Nothing for one that is not known.
const fn place(text: &[u8], start: usize, next: usize) -> Option<(usize, Form, usize)> {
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
    let mut form = Form::TEXT;
    while at < text.len() && matches!(text[at], b'0' | b'-' | b'+' | b'#' | b'\'') {
        match text[at] {
            b'0' => form.has_zeros = true,
            b'-' => form.is_left = true,
            b'+' => form.has_plus = true,
            b'#' => form.has_mark = true,
            _ => form.has_groups = true,
        }
        at += 1;
    }
    while at < text.len() && text[at].is_ascii_digit() {
        form.width = form.width.saturating_mul(10).saturating_add((text[at] - b'0') as usize);
        at += 1;
    }
    if at < text.len() && text[at] == b'.' {
        at += 1;
        let mut precision = 0usize;
        while at < text.len() && text[at].is_ascii_digit() {
            precision = precision.saturating_mul(10).saturating_add((text[at] - b'0') as usize);
            at += 1;
        }
        form.precision = Some(precision);
    }
    // How long a number is in C.
    while at < text.len() && matches!(text[at], b'l' | b'h' | b'z' | b'j' | b't') {
        at += 1;
    }
    if at == text.len() {
        return None;
    }
    form.kind = text[at];
    match form.kind {
        b's' | b'c' | b'd' | b'i' | b'u' | b'o' | b'x' | b'X' | b'p' | b'f' => Some((part, form, at + 1)),
        _ => None,
    }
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
                Some((part, form, end)) if part == count => {
                    if form.has_groups {
                        panic!("a number has no marks between its groups of digits here: group it first, and write %s");
                    }
                    if form.precision.is_some() && matches!(form.kind, b's' | b'c' | b'p') {
                        panic!("text is not cut by a precision: cut it before it becomes a part");
                    }
                    if form.width > 999 || matches!(form.precision, Some(1000..)) {
                        panic!("a part is not that wide");
                    }
                    count += 1;
                    at = end;
                }
                _ => panic!("a message has its parts as %s, %c, %d, %u, %o, %x, %p, or %f, and a percent sign as %%"),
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
        let (part, form, end) = place(template.as_bytes(), sign, next)?;
        next += 1;
        pieces.push(Piece::Part(part, form));
        start = end;
    }
    pieces.push(Piece::Text(&template[start..]));
    Some(pieces)
}

/// The letter of each part, in the order of the parts.
fn parts(template: &str) -> Option<Vec<Option<u8>>> {
    let mut kinds = Vec::new();
    for piece in pieces(template)? {
        if let Piece::Part(part, form) = piece {
            let kind = form.group();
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

/// How our message writes its parts.
pub fn forms(message: &str) -> Vec<Form> {
    let forms = pieces(message).unwrap_or_default().into_iter().filter_map(|piece| match piece {
        Piece::Part(_, form) => Some(form),
        Piece::Text(_) => None,
    });
    forms.collect()
}

/// Fill a template in, by writing each of its pieces.
pub fn fill(template: &str, write: impl FnMut(Piece<'_>)) {
    pieces(template).unwrap_or_default().into_iter().for_each(write);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(template: &str, parts: &[&str]) -> String {
        let mut out = String::new();
        fill(template, |piece| match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Part(n, _) => out.push_str(parts[n]),
        });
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

    /// The expected text is that of printf in C, where the numbers have the types that they have here.
    #[test]
    fn a_number_obeys_the_template() {
        macro_rules! all {
            ($($template:literal, $part:expr => $expected:literal;)+) => {$(
                assert_eq!(crate::text!($template, $part), $expected, "{}", $template);
            )+};
        }
        all! {
            "[%d]", -7 => "[-7]";
            "[%5d]", -7 => "[   -7]";
            "[%-5d]", -7 => "[-7   ]";
            "[%05d]", -7 => "[-0007]";
            "[%+d]", 7 => "[+7]";
            "[%.3d]", -7 => "[-007]";
            "[%6.3d]", 7 => "[   007]";
            "[%u]", -1i32 => "[4294967295]";
            "[%lu]", -1i64 => "[18446744073709551615]";
            "[%04lo]", 0o644u32 => "[0644]";
            "[%o]", 0o7755u32 => "[7755]";
            "[%#o]", 8u8 => "[010]";
            "[%#x]", 255u16 => "[0xff]";
            "[%#06x]", 255u16 => "[0x00ff]";
            "[%X]", 255u16 => "[FF]";
            "[%x]", -1i8 => "[ff]";
            "[%c]", b'j' => "[j]";
            "[%3c]", b'j' => "[  j]";
            "[%c]", 0x1bu8 => "[\\033]";
            "[%p]", 255usize => "[0xff]";
            "[%f]", 1.5 => "[1.500000]";
            "[%.1f%%]", 66.66 => "[66.7%]";
            "[%07.2f]", -1.5 => "[-001.50]";
            "[%.0f]", 9.6 => "[10]";
            "[%d]", 3.9 => "[3]";
            // Text has a width too, in bytes.
            "[%8s]", "日本" => "[  日本]";
            "[%-6s]", "ab" => "[ab    ]";
            "[%2s]", "abc" => "[abc]";
            "[%s]", u64::MAX => "[18446744073709551615]";
            "[%s]", i64::MIN => "[-9223372036854775808]";
        }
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
