//! Words of commands as `.screenrc` has them, and the names of keys.
use bu_mux::text;

/// What a variable stands for, or, with a colon before it, a capability of the terminal.
pub type Variables<'a> = &'a dyn Fn(&str) -> String;

/// A character with Control held.
fn control(c: char) -> char {
    if c == '?' {
        '\x7f'
    } else {
        char::from((c as u32 & 0x1f) as u8)
    }
}

/// Up to three octal digits, and how many there are.
fn octal(text: &str) -> Option<(u8, usize)> {
    let count = text
        .bytes()
        .take(3)
        .take_while(|byte| matches!(byte, b'0'..=b'7'))
        .count();
    u32::from_str_radix(text.get(..count)?, 8)
        .ok()
        .map(|value| (value as u8, count))
}

/// Take a variable after its `$`.
fn variable<'a>(rest: &'a str, variables: Variables<'_>, out: &mut String) -> &'a str {
    let (name, after) = if let Some(rest) = rest.strip_prefix('{') {
        rest.split_once('}').unwrap_or((rest, ""))
    } else if rest.starts_with(':') {
        rest[1..]
            .find(':')
            .map_or((rest, ""), |end| (&rest[..=end], &rest[end + 2..]))
    } else {
        rest.split_at(
            rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(rest.len()),
        )
    };
    if name.is_empty() && !rest.starts_with(['{', ':']) {
        out.push('$');
    } else {
        out.push_str(&variables(name));
    }
    after
}

/// Take a backslash or a `^` and what belongs to it. `first` is one of the two.
fn escape<'a>(first: char, rest: &'a str, quotes: bool, out: &mut String) -> &'a str {
    let Some(next) = rest.chars().next() else {
        return rest;
    };
    let after = &rest[next.len_utf8()..];
    if first == '^' {
        out.push(control(next));
        return after;
    }
    match next {
        '0'..='7' => {
            let (value, count) = octal(rest).unwrap_or_default();
            out.push_str(&text::from_bytes(&[value]));
            return &rest[count..];
        }
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        '\\' | '$' | '^' | '#' => out.push(next),
        '\'' | '"' if quotes => out.push(next),
        _ => {
            out.push('\\');
            return rest;
        }
    }
    after
}

/// Bytes that make up a character become one.
fn settled(word: String) -> String {
    if word.is_ascii() {
        word
    } else {
        text::from_bytes(&text::to_bytes(&word))
    }
}

/// The words of a line, or what is wrong with it.
pub fn words(line: &str, variables: Variables<'_>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() || rest.starts_with(['#', '\n']) {
            return Ok(out);
        }
        let mut word = String::new();
        let mut quote = None;
        while let Some(c) = rest.chars().next() {
            let after = &rest[c.len_utf8()..];
            match (c, quote) {
                (' ' | '\t' | '\n', None) => break,
                (_, Some(open)) if c == open => (quote, rest) = (None, after),
                ('"' | '\'', None) => (quote, rest) = (Some(c), after),
                ('$', None | Some('"')) => rest = variable(after, variables, &mut word),
                ('\\' | '^', None | Some('"')) => rest = escape(c, after, true, &mut word),
                _ => {
                    word.push(c);
                    rest = after;
                }
            }
        }
        if let Some(open) = quote {
            return Err(format!("Missing {open} quote."));
        }
        out.push(settled(word));
    }
}

/// One word that a shell has taken out of its line already.
pub fn word(given: &str, variables: Variables<'_>) -> String {
    let mut out = String::new();
    let mut rest = given;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = match c {
            '$' => variable(after, variables, &mut out),
            '\\' | '^' => escape(c, after, false, &mut out),
            _ => {
                out.push(c);
                after
            }
        };
    }
    settled(out)
}

/// The key at the start of a text, `x`, `^x`, `\x`, or `\032`, and the rest.
pub fn key(text: &str) -> Option<(u8, &str)> {
    let mut chars = text.chars();
    let first = chars.next()?;
    let one = |c: char| {
        if c.is_ascii() {
            Some(c as u8)
        } else {
            text::byte(c).or_else(|| u8::try_from(u32::from(c)).ok())
        }
    };
    match (first, chars.clone().next()) {
        ('^', Some(next)) if next.is_ascii() => {
            chars.next();
            Some((control(next) as u8, chars.as_str()))
        }
        ('\\', Some('0'..='7')) => {
            octal(chars.as_str()).map(|(value, count)| (value, &chars.as_str()[count..]))
        }
        ('\\', Some(next)) => {
            chars.next();
            one(next).map(|key| (key, chars.as_str()))
        }
        _ => one(first).map(|key| (key, chars.as_str())),
    }
}

pub fn one_key(text: &str) -> Option<u8> {
    key(text)
        .filter(|(_, rest)| rest.is_empty())
        .map(|(key, _)| key)
}

pub fn two_keys(text: &str) -> Option<(u8, u8)> {
    let (first, rest) = key(text)?;
    Some((first, one_key(rest)?))
}

/// A key as the help pages show it.
pub fn name(key: u8) -> String {
    match key {
        b' ' => "sp".to_owned(),
        0x7f => "^?".to_owned(),
        0..0x20 => format!("^{}", char::from(key + 0x40)),
        0x80.. => format!("\\{key:03o}"),
        _ => char::from(key).to_string(),
    }
}

/// A text as the lists of key bindings show it.
pub fn shown(text: &str) -> String {
    text::to_bytes(text)
        .iter()
        .map(|&byte| {
            if byte == b' ' {
                " ".to_owned()
            } else {
                name(byte)
            }
        })
        .collect()
}

/// `on` or `off`.
pub fn switch(word: &str) -> Option<bool> {
    match word {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// A number without a sign.
pub fn number(word: &str) -> Option<u32> {
    word.parse()
        .ok()
        .filter(|_| word.starts_with(|c: char| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(name: &str) -> String {
        match name {
            "AB" => "abc".to_owned(),
            ":cd" => "\x1b[J".to_owned(),
            _ => String::new(),
        }
    }

    #[test]
    fn words_of_a_line() {
        let cases: &[(&str, &[&str])] = &[
            ("a  b\tc", &["a", "b", "c"]),
            ("a#b #c", &["a#b"]),
            (r#""a"b'c d'"#, &["abc d"]),
            (r"a\tb\eb\012", &["a\tb\\eb\n"]),
            (r"'\n^M$AB'", &[r"\n^M$AB"]),
            (r#"$AB "$AB" ${AB}x $NOPE."#, &["abc", "abc", "abcx", "."]),
            (r"\^M \$AB ^M ^? ^", &["^M", "$AB", "\r", "\x7f", ""]),
            (r"a\ b", &[r"a\", "b"]),
            (r#""$ |sh" $"#, &["$ |sh", "$"]),
            ("$:cd:x", &["\x1b[Jx"]),
            (r"\303\251", &["é"]),
            (r#""""#, &[""]),
            ("# all", &[]),
        ];
        for (line, all) in cases {
            assert_eq!(words(line, &variables).unwrap(), *all, "{line}");
        }
        assert_eq!(words("a \"b", &variables).unwrap_err(), "Missing \" quote.");
        assert_eq!(
            word(r#""x" 'y'\015^C\eb\"#, &variables),
            "\"x\" 'y'\r\x03\\eb"
        );
    }

    #[test]
    fn keys() {
        assert_eq!(two_keys("^Aa"), Some((1, b'a')));
        assert_eq!(two_keys(r"\001\\"), Some((1, b'\\')));
        assert_eq!(
            (two_keys("a"), two_keys("abc"), one_key("^"), one_key("^?")),
            (None, None, Some(b'^'), Some(0x7f))
        );
    }
}
