//! GNU-style file name quoting. Callers supply QUOTING_STYLE and tty state.
//! Display policies such as ls -q apply separately to the result.
#![forbid(unsafe_code)]
use bu_bytes::{ByteSlice, Charset, Unit};
use bu_locale::Class;
use bu_messages::{raw, Form, Message, Part, Say};
use std::{borrow::Cow, ffi::OsStr, fmt, io::Write, ops::Deref, os::unix::ffi::OsStrExt, sync::OnceLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Style {
    Literal,
    Shell,
    ShellAlways,
    ShellEscape,
    ShellEscapeAlways,
    C,
    CMaybe,
    Escape,
    Locale,
    CLocale,
}

impl Style {
    /// Every style, in the order in which GNU lists them.
    pub const NAMES: [(&str, Self); 10] = [
        ("literal", Self::Literal),
        ("shell", Self::Shell),
        ("shell-always", Self::ShellAlways),
        ("shell-escape", Self::ShellEscape),
        ("shell-escape-always", Self::ShellEscapeAlways),
        ("c", Self::C),
        ("c-maybe", Self::CMaybe),
        ("escape", Self::Escape),
        ("locale", Self::Locale),
        ("clocale", Self::CLocale),
    ];
    pub fn parse(name: &str) -> Option<Self> {
        let found = Self::NAMES.into_iter().find(|(n, _)| *n == name);
        found.map(|(_, style)| style)
    }
    pub fn name(self) -> &'static str {
        let found = Self::NAMES.into_iter().find(|(_, style)| *style == self);
        found.map_or("literal", |(n, _)| n)
    }
    pub fn for_ls(option: Option<&str>, quoting_style: Option<&str>, tty: bool) -> Option<Self> {
        match option.or(quoting_style) {
            Some(s) => Self::parse(s),
            None => Some(if tty {
                Self::ShellEscape
            } else {
                Self::Literal
            }),
        }
    }
    pub fn quote(self, text: &str) -> String {
        String::from_utf8(self.quote_bytes(text.as_bytes())).expect("quoting preserves UTF-8")
    }

    pub fn quote_bytes(self, text: &[u8]) -> Vec<u8> {
        self.write(text, Charset::of_locale(), plain_marks(), false)
    }


    /// Quote the name of a directory that ls puts before a colon, so that no
    /// colon of the name is taken for that one.
    pub fn quote_heading(self, text: &[u8]) -> Vec<u8> {
        self.write(text, Charset::of_locale(), plain_marks(), true)
    }

    /// Quote text whose characters are those of CHARSET.
    pub fn quote_in(self, text: &[u8], charset: Charset) -> Vec<u8> {
        self.write(text, charset, charset == Charset::Bytes, false)
    }

    fn write(self, text: &[u8], charset: Charset, plain: bool, heading: bool) -> Vec<u8> {
        let colon = heading && text.contains(&b':');
        let (open, close) = match self {
            Self::Literal => return text.to_vec(),
            Self::Shell | Self::ShellEscape => return shell(text, self, colon, false, charset),
            Self::ShellAlways => return shell(text, self, true, heading, charset),
            Self::ShellEscapeAlways => {
                return shell(text, Self::ShellEscape, true, heading, charset)
            }
            Self::CMaybe => {
                // Quotation marks only where a character needs its escape.
                let escaped = colon || text.contains(&b'"');
                let escaped = escaped || charset.units(text).any(nonprinting);
                return if escaped {
                    Self::C.write(text, charset, plain, false)
                } else {
                    text.to_vec()
                };
            }
            Self::C => ("\"", "\""),
            Self::Locale | Self::CLocale if !plain => ("‘", "’"),
            Self::Locale => ("'", "'"),
            Self::CLocale => ("\"", "\""),
            Self::Escape => ("", ""),
        };
        [open.as_bytes(), &self.inside(text, charset, close.as_bytes(), heading), close.as_bytes()].concat()
    }

    /// What stands between the marks.
    fn inside(self, text: &[u8], charset: Charset, close: &[u8], heading: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        for (i, unit) in charset.unit_indices(text) {
            let bytes = &text[i..i + unit.width()];
            if nonprinting(unit) {
                escape(&mut out, bytes);
            } else {
                if bytes == b"\\"
                    || bytes == close
                    || (self == Self::Escape && bytes == b" " && !heading)
                    || (heading && bytes == b":")
                {
                    out.push(b'\\');
                }
                out.extend_from_slice(bytes);
            }
        }
        out
    }
}

/// A name that nothing but its quotation puts into a message: what does not print is in octal. It is text, and a
/// part of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quoted(String);
impl Quoted {
    fn new(style: Style, name: &OsStr) -> Self {
        let quoted = String::from_utf8(style.quote_bytes(name.as_bytes()));
        Self(quoted.expect("shell-escape encodes every malformed byte"))
    }
}
impl Deref for Quoted {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for Quoted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}
impl From<Quoted> for String {
    fn from(quoted: Quoted) -> Self {
        quoted.0
    }
}
/// Words of the program itself in the place of a name, such as `'standard input'`.
impl From<&'static str> for Quoted {
    fn from(words: &'static str) -> Self {
        Self(words.into())
    }
}
impl From<Quoted> for Message {
    fn from(quoted: Quoted) -> Self {
        quoted.said()
    }
}
impl PartialEq<&str> for Quoted {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}
impl Part for Quoted {
    fn put(&self, out: &mut Message, form: Form) {
        // Escaped by its quotation.
        raw(&self.0).put(out, form);
    }
}
impl Say for Quoted {
    fn said(&self) -> Message {
        Message::default() + self
    }
}

/// File diagnostics quote even simple names, escaping nonprinting spans.
pub fn diagnostic(name: impl AsRef<OsStr>) -> Quoted {
    Quoted::new(Style::ShellEscapeAlways, name.as_ref())
}

/// The same for a place where a name has quotation marks only if it needs them.
pub fn plain(name: impl AsRef<OsStr>) -> Quoted {
    Quoted::new(Style::ShellEscape, name.as_ref())
}
/// The same before a colon, as [`Style::quote_heading`] does it.
pub fn plain_heading(name: impl AsRef<OsStr>) -> Quoted {
    let quoted = Style::ShellEscape.quote_heading(name.as_ref().as_bytes());
    Quoted(String::from_utf8(quoted).expect("shell-escape encodes every malformed byte"))
}

/// A name from an archive, for a message that GNU prints unquoted. On a
/// terminal its control characters become escapes, so it cannot move the
/// cursor or rewrite the screen (CVE-2025-46394). A pipe or file gets the
/// exact bytes. Bytes that are not UTF-8 pass through.
pub fn shown(name: &[u8], terminal: bool) -> Cow<'_, [u8]> {
    let control = |unit: Unit| unit.scalar().is_some_and(char::is_control);
    if !terminal || !name.units().any(control) {
        return Cow::Borrowed(name);
    }
    let mut out = Vec::with_capacity(name.len() + 8);
    for (i, unit) in name.unit_indices() {
        let bytes = &name[i..i + unit.width()];
        if control(unit) {
            escape(&mut out, bytes);
        } else {
            out.extend_from_slice(bytes);
        }
    }
    Cow::Owned(out)
}

/// Where marks are plain, a curly one in a name is an escape too: marks()
/// would take it for one of the message's own.
fn nonprinting(unit: Unit) -> bool {
    !unit.scalar().is_some_and(|c| {
        Class::Print.matches(c) && !(matches!(c, '\u{2018}' | '\u{2019}') && plain_marks())
    })
}

fn escape(out: &mut Vec<u8>, bytes: &[u8]) {
    let code = match bytes {
        b"\x07" => b'a',
        b"\x08" => b'b',
        b"\t" => b't',
        b"\n" => b'n',
        b"\x0b" => b'v',
        b"\x0c" => b'f',
        b"\r" => b'r',
        _ => {
            for b in bytes {
                write!(out, "\\{b:03o}").unwrap();
            }
            return;
        }
    };
    out.extend_from_slice(&[b'\\', code]);
}

fn shell(text: &[u8], style: Style, force: bool, colons: bool, charset: Charset) -> Vec<u8> {
    let unprintable = charset.units(text).any(nonprinting);
    let ansi = style == Style::ShellEscape && unprintable;
    let needs_quotes = force
        || ansi
        || text.is_empty()
        || matches!(text.first(), Some(b'~' | b'#'))
        || matches!(text, b"{" | b"}")
        || text
            .iter()
            .any(|b| b" \t\n\r!\"$&'()*;<=>?[\\^\x60|".contains(b));
    if !needs_quotes {
        return text.to_vec();
    }
    let apostrophe = text.contains(&b'\'');
    if apostrophe
        && !ansi
        && !unprintable
        && !text.iter().enumerate().any(|(i, b)| {
            // The two that start a comment or a home do so without quotes.
            b"!\"#$&()*;<=>?[\\^\x60{|}~".contains(b) && (i > 0 || !b"#~".contains(b))
        })
    {
        let mut out = vec![b'"'];
        for &b in text {
            // The original does this, though a shell keeps the backslash.
            out.extend((colons && b == b':').then_some(b'\\'));
            out.push(b);
        }
        out.push(b'"');
        return out;
    }
    // Alternate single-quoted text and ANSI-C strings. Adjacent nonprinting
    // units share one dollar-quoted span, even across malformed sequences.
    // GNU keeps an empty quoted prefix before a leading escape.
    let mut out = vec![b'\''];
    let mut escaping = false;
    for (i, unit) in charset.unit_indices(text) {
        let bytes = &text[i..i + unit.width()];
        let encoded = ansi && nonprinting(unit);
        if escaping != encoded {
            escaping = encoded;
            if encoded {
                out.extend_from_slice(b"'$'");
            } else if bytes == b"'" {
                out.extend_from_slice(br"'\''");
                continue;
            } else {
                out.extend_from_slice(b"''");
            }
        }
        if encoded {
            escape(&mut out, bytes);
        } else if bytes == b"'" {
            out.extend_from_slice(b"'\\''");
        } else {
            out.extend_from_slice(bytes);
        }
    }
    out.push(b'\'');
    out
}

#[test]
fn apostrophe_with_shell_punctuation_uses_single_quotes() {
    for style in [Style::Shell, Style::ShellAlways, Style::ShellEscape] {
        for (name, expected) in [
            ("Don't Panic!.mp3", r"'Don'\''t Panic!.mp3'"),
            ("What's New?.txt", r"'What'\''s New?.txt'"),
            ("it's (1).txt", r"'it'\''s (1).txt'"),
            ("it's fine", "\"it's fine\""),
        ] {
            assert_eq!(style.quote(name), expected, "{style:?} {name}");
        }
    }
}

// bcapture, GNU ls -1dU --quoting-style=STYLE, C.UTF-8, the pinned coreutils release.
#[test]
fn shown_escapes_controls_only_on_a_terminal() {
    let name = b"a\x1b[2K\n\x7f\xc2\x9b\x9b\xff\\\xc3\xa9";
    assert_eq!(shown(name, false), &name[..]);
    assert_eq!(
        shown(name, true),
        &b"a\\033[2K\\n\\177\\302\\233\x9b\xff\\\xc3\xa9"[..]
    );
}

#[test]
fn adjacent_invalid_bytes() {
    use Style::*;
    for (style, expected) in [
        (Literal, &b"a\xff\xfeb"[..]),
        (Shell, b"a\xff\xfeb"),
        (ShellAlways, b"'a\xff\xfeb'"),
        (ShellEscape, br"'a'$'\377\376''b'"),
        (Escape, br"a\377\376b"),
        (C, br#""a\377\376b""#),
        (Locale, "‘a\\377\\376b’".as_bytes()),
        (CLocale, "‘a\\377\\376b’".as_bytes()),
        (CMaybe, br#""a\377\376b""#),
        (ShellEscapeAlways, br"'a'$'\377\376''b'"),
    ] {
        let quoted = style.quote_in(b"a\xff\xfeb", Charset::Utf8);
        assert_eq!(quoted, expected, "{style:?}");
    }
}

// GNU ls -1dU, the pinned coreutils release, C.UTF-8.
#[test]
fn shell_nonprinting_boundaries() {
    use Style::*;
    for (style, name, expected) in [
        (Shell, &b"q\rz"[..], &b"'q\rz'"[..]),
        (Shell, b"it's\xff", b"'it'\\''s\xff'"),
        (ShellAlways, b"it's\xff", b"'it'\\''s\xff'"),
        (ShellEscape, b"\xffb", br"''$'\377''b'"),
        (ShellEscape, b"it's\xff", br"'it'\''s'$'\377'"),
        (ShellEscape, b"a\xff'b", br"'a'$'\377'\''b'"),
    ] {
        let quoted = style.quote_in(name, Charset::Utf8);
        assert_eq!(quoted, expected, "{style:?} {name:?}");
    }
}

// The same in the C locale, where no byte outside ASCII is printable.
#[test]
fn the_c_locale_quotes_each_byte_of_an_accent() {
    use Style::*;
    for (style, expected) in [
        (Shell, "né".as_bytes()),
        (ShellEscape, br"'n'$'\303\251'"),
        (Escape, br"n\303\251"),
        (Locale, br"'n\303\251'"),
        (CLocale, br#""n\303\251""#),
    ] {
        let quoted = style.quote_in("né".as_bytes(), Charset::Bytes);
        assert_eq!(quoted, expected, "{style:?}");
    }
}

/// The quotation marks of messages in the user's language. The names in a listing have no others than in
/// English, as those of the originals.
fn own_marks() -> Option<&'static (Message, Message)> {
    static MARKS: OnceLock<Option<(Message, Message)>> = OnceLock::new();
    let read = || Some((bu_messages::known("`")?, bu_messages::known("'")?));
    MARKS.get_or_init(read).as_ref()
}

/// Whether messages have the plain quotation mark `'`. The curly ones need a locale
/// whose characters are UTF-8, and without one of these variables the locale is C.
fn plain_marks() -> bool {
    !["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .is_some_and(|v| {
            let name = v.as_bytes().to_ascii_lowercase();
            [&b"utf-8"[..], b"utf8"]
                .iter()
                .any(|set| name.windows(set.len()).any(|part| part == *set))
        })
}

/// A message that was written with ‘ and ’, with the marks of the locale.
pub fn marks(message: &str) -> Cow<'_, str> {
    if message.contains(['‘', '’']) && plain_marks() {
        message.replace(['‘', '’'], "'").into()
    } else {
        message.into()
    }
}

/// The same for a whole message.
pub fn message_marks(message: &Message) -> Message {
    let is_curly = |bytes: &[u8]| matches!(bytes, [0xe2, 0x80, 0x98 | 0x99]);
    if !plain_marks() || !message.windows(3).any(is_curly) {
        return message.clone();
    }
    message.with_plain(|mut text, out| {
        while let Some(at) = text.windows(3).position(is_curly) {
            out.extend_from_slice(&text[..at]);
            out.push(b'\'');
            text = &text[at + 3..];
        }
        out.extend_from_slice(text);
    })
}

/// A name or a value in the quotation marks of the user's language, as a part of a message. What is no
/// character is in octal.
pub fn marked(value: impl AsRef<OsStr>) -> Message {
    let (open, close) = message_quotes();
    let inside = Style::Locale.inside(value.as_ref().as_bytes(), Charset::of_locale(), &close, false);
    // Escaped in the line above.
    open + raw(inside) + close
}

/// Words of the program itself in the same marks.
pub fn in_marks(words: impl Part) -> Message {
    let (open, close) = message_quotes();
    open + words + close
}

fn message_quotes() -> (Message, Message) {
    match own_marks() {
        Some(own) => own.clone(),
        None if plain_marks() => ("'".into(), "'".into()),
        None => ("‘".into(), "’".into()),
    }
}

/// The same as text, for a program that does not speak the user's language.
pub fn locale(value: impl AsRef<OsStr>) -> String {
    String::from_utf8(Style::Locale.quote_bytes(value.as_ref().as_bytes()))
        .expect("locale quoting escapes malformed bytes")
}
