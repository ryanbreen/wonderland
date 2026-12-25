//! Text in other letters than those of ASCII: the encodings of pages, lists,
//! and arguments, and the names of hosts. A URL holds UTF-8 (RFC 3987 section
//! 3.1), with the names that DNS knows (RFC 5890).
use super::*;
use bu_locale::charset::{self, Charset, Decoder, Error};
use std::borrow::Cow;

/// The encoding that a name stands for, if ASCII has its own bytes in it.
pub(super) fn named(name: &[u8]) -> Option<Charset> {
    let charset = Charset::parse(std::str::from_utf8(name).ok()?)?;
    match charset {
        Charset::EastAsian(_) => Some(charset),
        _ => charset::fits_locale(charset.name()).then_some(charset),
    }
}

/// The encoding of a document.
#[derive(Clone, Copy, Default)]
pub(super) struct Letters {
    /// None leaves the bytes alone, as it does for UTF-8.
    charset: Option<Charset>,
    /// What the document says of itself does not count.
    settled: bool,
}
impl Letters {
    pub fn named(charset: &[u8]) -> Self {
        Self {
            charset: named(charset),
            settled: true,
        }
    }
    /// What --remote-encoding says, or else the Content-Type field of a reply.
    pub fn remote(opt: &Options, field: Option<&[u8]>) -> Self {
        let field = field.and_then(charset);
        let (charset, settled) = match opt.remote_letters {
            _ if opt.no_iri => (None, true),
            Some(charset) => (Some(charset), true),
            None => (field.and_then(named), field.is_some()),
        };
        Self { charset, settled }
    }
    /// The encoding of what the user wrote.
    pub fn local(opt: &Options) -> Self {
        Self {
            charset: opt.names.letters,
            settled: true,
        }
    }
    /// The encoding of where a redirect leads. Its Content-Type field does not
    /// count, as in the original.
    pub fn moved(opt: &Options) -> Self {
        let charset = opt.remote_letters.or(opt.names.letters);
        Self {
            charset: charset.filter(|_| !opt.no_iri),
            settled: true,
        }
    }
    /// Whether bytes of ASCII can be parts of characters that have two of them.
    pub fn shifts(&self) -> bool {
        matches!(self.charset, Some(Charset::EastAsian(set)) if set.is_shifted())
    }
    /// The bytes of a text, with those of such characters as `Shift` marks them.
    pub fn marked<'a>(&self, raw: &'a [u8]) -> Cow<'a, [u8]> {
        if !self.shifts() {
            return raw.into();
        }
        let mut raw = raw.to_vec();
        Shift::default().mark(&mut raw, true);
        raw.into()
    }
    /// A part of a link in UTF-8, for a page that has its own bytes for the letters.
    pub fn quoted(&self, link: &[u8]) -> Vec<u8> {
        let own = other(self.charset, link).is_some();
        let mut out = Vec::with_capacity(link.len());
        for &byte in link {
            match own && !byte.is_ascii() {
                true => convert::quote(&mut out, byte),
                false => out.push(byte),
            }
        }
        out
    }
    /// Read the content of a meta that stands for a Content-Type field.
    pub fn meta(&mut self, content: &[u8]) {
        if !self.settled {
            if let Some(name) = charset(content) {
                (self.charset, self.settled) = (named(name), true);
            }
        }
    }
    /// The text in UTF-8, also of one that has marks. A byte that is no character
    /// stays.
    pub fn text<'a>(&self, raw: &'a [u8]) -> Cow<'a, [u8]> {
        let Some(charset) = other(self.charset, raw) else {
            return raw.into();
        };
        let mut raw = Cow::from(raw);
        if self.shifts() {
            Shift::default().mark(raw.to_mut(), false);
        }
        let mut letters = Decoder::new(charset);
        let mut out = Vec::with_capacity(raw.len() * 2);
        let mut at = 0;
        while at < raw.len() {
            at += match letters.next(&raw[at..]) {
                Ok((char, length)) => {
                    out.extend(char.iter().collect::<String>().as_bytes());
                    length
                }
                Err(Error::Invalid(_) | Error::Short) => {
                    out.push(raw[at]);
                    1
                }
            };
        }
        out.into()
    }
}
/// Where a text in ISO-2022-JP (RFC 1468) has characters of two bytes. Each of the
/// two can be the one of a quote or a bracket.
#[derive(Clone, Copy, Default)]
pub(super) struct Shift {
    double: bool,
    /// The last byte of an escape sequence that has not ended.
    escape: u8,
}
impl Shift {
    /// Set the high bit of the bytes of such characters, as EUC-JP has them, or
    /// clear it. No byte that is marked ends a value or a tag.
    pub fn mark(&mut self, text: &mut [u8], on: bool) {
        for byte in text {
            self.escape = match (self.escape, *byte) {
                (_, 0x1b) | (0x1b, b'$' | b'(') => *byte,
                (b'$', b'@' | b'B') | (b'(', b'B' | b'J') => {
                    self.double = self.escape == b'$';
                    0
                }
                (_, now) => {
                    if self.double && matches!(now & 0x7f, 0x21..=0x7e) {
                        *byte = now & 0x7f | if on { 0x80 } else { 0 };
                    }
                    0
                }
            };
        }
    }
}
/// The encoding, if this text may be another one in UTF-8.
fn other(charset: Option<Charset>, text: &[u8]) -> Option<Charset> {
    match charset? {
        Charset::Single(..) | Charset::Byte(_) if text.is_ascii() => None,
        charset @ (Charset::Single(..)
        | Charset::Byte(_)
        | Charset::Johab
        | Charset::EastAsian(_)) => Some(charset),
        _ => None,
    }
}
/// The charset of a media type (RFC 9110 section 8.3.2).
fn charset(field: &[u8]) -> Option<&[u8]> {
    field.split(|b| *b == b';').skip(1).find_map(|part| {
        let (key, value) = split(part.trim_ascii(), b'=');
        let value = value.trim_ascii();
        let quoted = value.strip_prefix(b"\"");
        let value = quoted.map_or(value, |value| split(value, b'"').0);
        key.trim_ascii()
            .eq_ignore_ascii_case(b"charset")
            .then_some(value)
    })
}

/// A name in the encoding of the user, or as it is when it has a character that
/// the encoding lacks. ISO-2022-JP has characters with the byte of a slash,
/// which must not lead to another directory.
pub(super) fn kept(name: Vec<u8>, letters: Option<Charset>) -> Vec<u8> {
    let slashes = |name: &[u8]| name.iter().filter(|b| **b == b'/').count();
    let own = other(letters, &name).and_then(|charset| {
        let text = std::str::from_utf8(&name).ok()?;
        charset::encode(charset, text).filter(|own| slashes(own) == slashes(&name))
    });
    own.unwrap_or(name)
}

/// A reference with the name of its host as DNS spells it. One that cannot be
/// spelled stays, and is no name of a host then. A percent sign that starts no
/// escape stands for itself.
pub(super) fn spelled<'a>(text: &'a [u8], opt: &Options) -> Cow<'a, [u8]> {
    let text = hosted(text, opt);
    let place = text.windows(2).position(|w| w == b"//");
    let place = place.map_or(0, |at| at + 2);
    let path = text[place..].iter().position(|b| b"/?#".contains(b));
    let path = path.map_or(text.len(), |at| place + at);
    let from = if place == 0 { 0 } else { path };
    let mut out = text[..from].to_vec();
    for (at, &byte) in text.iter().enumerate().skip(from) {
        out.push(byte);
        let code = text.get(at + 1..at + 3);
        if byte == b'%' && !code.is_some_and(|code| code.iter().all(u8::is_ascii_hexdigit)) {
            out.extend(b"25");
        }
    }
    match out.len() == text.len() {
        true => text,
        false => out.into(),
    }
}
fn hosted<'a>(text: &'a [u8], opt: &Options) -> Cow<'a, [u8]> {
    let scheme = |b: &u8| b.is_ascii_alphanumeric() || b"+-.".contains(b);
    let start = match text.windows(3).position(|w| w == b"://") {
        Some(at) if text[..at].iter().all(scheme) => at + 3,
        _ if text.starts_with(b"//") => 2,
        _ => return text.into(),
    };
    let rest = &text[start..];
    let end = rest.iter().position(|b| b"/?#".contains(b));
    let place = &rest[..end.unwrap_or(rest.len())];
    let login = place
        .iter()
        .rposition(|b| *b == b'@')
        .map_or(0, |at| at + 1);
    let start = start + login;
    let host = split(&place[login..], b':').0;
    match name(host).filter(|_| !opt.no_iri) {
        Some(name) => [&text[..start], &name, &text[start + host.len()..]]
            .concat()
            .into(),
        None => text.into(),
    }
}
/// The name for DNS of a host with other letters than those of ASCII.
fn name(host: &[u8]) -> Option<Vec<u8>> {
    let host = url::decode(host);
    if host.is_ascii() {
        return None;
    }
    bu_http::idn::ascii(&host)
}

#[test]
fn names_of_hosts() {
    let mut opt = Options::default();
    for (text, wanted) in [
        (
            "http://b\u{fc}cher.test/\u{e9}",
            "http://xn--bcher-kva.test/\u{e9}",
        ),
        (
            "ftp://u:\u{e9}@B%C3%9CCHER.test:21/",
            "ftp://u:\u{e9}@xn--bcher-kva.test:21/",
        ),
        ("//b\u{fc}cher.test?a@b", "//xn--bcher-kva.test?a@b"),
        ("http://a.test%q/b%zz%41?%", "http://a.test%q/b%25zz%41?%25"),
        ("a%b", "a%25b"),
        ("http://\u{e9}", "http://xn--9ca"),
        // Nothing but a host changes.
        (
            "a?u=http://b\u{fc}cher.test/",
            "a?u=http://b\u{fc}cher.test/",
        ),
        ("http://a.test/@\u{e9}", "http://a.test/@\u{e9}"),
        ("http://a%2Fb.test/", "http://a%2Fb.test/"),
        // What decodes to more than a name must not move the end of the host.
        ("http://\u{e9}%2F@a.test/", "http://\u{e9}%2F@a.test/"),
        ("http://\u{e9}%2F.test/", "http://\u{e9}%2F.test/"),
        ("http://bu\u{308}cher.test/", "http://xn--bcher-kva.test/"),
        ("http://\u{e9}\u{ff0f}.test/", "http://\u{e9}\u{ff0f}.test/"),
        ("http://-\u{e9}.test/", "http://-\u{e9}.test/"),
    ] {
        assert_eq!(spelled(text.as_bytes(), &opt), wanted.as_bytes());
    }
    opt.no_iri = true;
    let text = "http://\u{e9}.test/".as_bytes();
    assert_eq!(spelled(text, &opt), text);
}
#[test]
fn encodings_of_pages() {
    let mut opt = Options::default();
    let field = |text: &'static str| Some(text.as_bytes());
    let latin = field("text/html; Charset=\"ISO-8859-1\"");
    assert_eq!(
        *Letters::remote(&opt, latin).text(b"\xe9"),
        *"\u{e9}".as_bytes()
    );
    // The field counts before the page.
    let mut letters = Letters::remote(&opt, field("text/html; charset=utf-8"));
    letters.meta(b"text/html; charset=KOI8-R");
    assert_eq!(*letters.text(b"\xc1"), *b"\xc1");
    let mut letters = Letters::remote(&opt, field("text/html"));
    letters.meta(b"text/html; charset=KOI8-R");
    assert_eq!(*letters.text(b"\xc1"), *"\u{430}".as_bytes());
    // A redirect goes by the options alone.
    assert_eq!(*Letters::moved(&opt).text(b"\xe9"), *b"\xe9");
    opt.names.letters = named(b"latin1");
    assert_eq!(*Letters::moved(&opt).text(b"\xe9"), *"\u{e9}".as_bytes());
    opt.remote_letters = named(b"windows-1252");
    assert_eq!(*Letters::moved(&opt).text(b"\x80"), *b"\xe2\x82\xac");
    assert_eq!(
        *Letters::remote(&opt, latin).text(b"\x80\x81"),
        *b"\xe2\x82\xac\x81"
    );
    assert!(named(b"UTF-16").is_none());
    // The second byte of a character may be one of ASCII, and a byte that starts
    // no character stays.
    opt.remote_letters = named(b"Shift_JIS");
    let text = Letters::remote(&opt, None)
        .text(b"\x95\x5c%\x82 \x82")
        .into_owned();
    assert_eq!(text, [&b"\xe8\xa1\xa8%"[..], b"\x82 \x82"].concat());
    // ISO-2022-JP has nothing but bytes of ASCII.
    opt.remote_letters = named(b"ISO-2022-JP");
    let text = Letters::remote(&opt, None)
        .text(b"\x1b$B4A;z\x1b(B/")
        .into_owned();
    assert_eq!(text, "\u{6f22}\u{5b57}/".as_bytes());
    let japanese = named(b"ISO-2022-JP");
    assert_eq!(kept("\u{6f22}".into(), japanese), b"\x1b$B4A\x1b(B");
    // The second byte of this one would be a slash.
    let slash = "\u{6e25}";
    assert_eq!(kept(slash.into(), japanese), slash.as_bytes());
    let latin = named(b"latin1");
    assert_eq!(kept("\u{e9}".into(), latin), b"\xe9");
    assert_eq!(
        kept("\u{e9}\u{20ac}".into(), latin),
        "\u{e9}\u{20ac}".as_bytes()
    );
}
