//! Messages as mail has them (RFC 8551 section 3): headers, and what is signed or sealed behind
//! them.
use super::super::{
    base64::{Decoder, Encoder},
    make::no_random,
    text::capitals,
    Result,
};

/// Which of the two commands reads or writes: they name the types of what they send in an old way
/// and in a new one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Cms,
    Smime,
}
impl Dialect {
    fn prefix(self) -> &'static str {
        match self {
            Self::Cms => "application/pkcs7-",
            Self::Smime => "application/x-pkcs7-",
        }
    }
    /// The label of its blocks of PEM.
    pub fn label(self) -> &'static str {
        match self {
            Self::Cms => "CMS",
            Self::Smime => "PKCS7",
        }
    }
}

/// How a text is made the same for everyone who signs or reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// As it is.
    Binary,
    /// With a carriage return and a line feed at the end of each line.
    Lines,
    /// The same without spaces at the end of a line, and without empty lines at the end of all.
    Ascii,
}
/// A text in one of these forms.
pub fn canonical(raw: Vec<u8>, how: Text) -> Vec<u8> {
    if how == Text::Binary {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 32);
    for line in raw.split_inclusive(|b| *b == b'\n') {
        let mut own = line;
        let ends = line.ends_with(b"\n");
        if ends {
            own = &own[..own.len() - 1];
            while let Some(rest) = own.strip_suffix(b"\r") {
                own = rest;
            }
        }
        if how == Text::Ascii {
            while let Some(rest) = own.strip_suffix(b" ") {
                own = rest;
            }
        }
        out.extend(own);
        if ends {
            out.extend(b"\r\n");
        }
    }
    if how == Text::Ascii {
        while out.ends_with(b"\r\n\r\n") {
            out.truncate(out.len() - 2);
        }
        if out == b"\r\n" {
            out.clear();
        }
    }
    out
}

/// The headers of a message or of one of its parts, and what stands behind the empty line.
struct Part<'a> {
    headers: Vec<(String, String)>,
    body: &'a [u8],
}
/// The first line without its end, and the rest.
fn line(raw: &[u8]) -> (&[u8], &[u8]) {
    let end = raw.iter().position(|b| *b == b'\n');
    let (own, rest) = raw.split_at(end.map_or(raw.len(), |end| end + 1));
    let own = own.strip_suffix(b"\n").unwrap_or(own);
    (own.strip_suffix(b"\r").unwrap_or(own), rest)
}
impl<'a> Part<'a> {
    fn read(raw: &'a [u8]) -> Self {
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut rest = raw;
        while !rest.is_empty() {
            let (own, next) = line(rest);
            rest = next;
            if own.is_empty() {
                break;
            }
            let own = String::from_utf8_lossy(own);
            // A line that begins with a space goes on with the one before it.
            if own.starts_with([' ', '\t']) {
                if let Some(last) = headers.last_mut() {
                    last.1.push_str(&own);
                }
                continue;
            }
            if let Some((name, value)) = own.split_once(':') {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().into()));
            }
        }
        Self {
            headers,
            body: rest,
        }
    }
    fn header(&self, name: &str) -> Option<&str> {
        let mut own = self.headers.iter();
        own.find(|own| own.0 == name).map(|own| &own.1[..])
    }
    /// The type in small letters, and the value of a parameter as it is.
    fn kind(&self) -> Option<(String, Vec<(String, String)>)> {
        let mut parts = fields(self.header("content-type")?).into_iter();
        let kind = parts.next()?.trim().to_ascii_lowercase();
        let more = parts.filter_map(|own| {
            let (name, value) = own.split_once('=')?;
            let value = value.trim();
            let bare = value
                .strip_prefix('"')
                .and_then(|own| own.strip_suffix('"'));
            let value = bare.unwrap_or(value).into();
            Some((name.trim().to_ascii_lowercase(), value))
        });
        Some((kind, more.collect()))
    }
}
/// The parts between semicolons that no quotes are around.
fn fields(text: &str) -> Vec<&str> {
    let mut quoted = false;
    let split = |c: char| {
        quoted ^= c == '"';
        c == ';' && !quoted
    };
    text.split(split).collect()
}

/// What a message is: the structure alone, or that and the content that it signs.
#[derive(Debug, PartialEq, Eq)]
pub struct Read {
    pub structure: Vec<u8>,
    pub content: Option<Vec<u8>>,
}
/// Whether base64 can have this, or the space between its digits.
fn is_digit(b: &u8) -> bool {
    b.is_ascii_alphanumeric() | matches!(b, b'+' | b'/' | b'=' | b' ' | b'\t' | b'\r' | b'\n')
}
fn decoded(body: &[u8]) -> Option<Vec<u8>> {
    // Digits end where a line has something else. Large pieces are looked at first.
    let mut whole = body.chunks(1 << 12);
    let whole = whole.position(|own| !own.iter().fold(true, |all, b| all & is_digit(b)));
    let digits = match whole {
        None => body,
        Some(at) => {
            let from = at << 12;
            let end = body[from..].iter().position(|b| !is_digit(b))?;
            let own = &body[..from + end];
            let line = own.iter().rposition(|b| *b == b'\n');
            &own[..line.map_or(0, |at| at + 1)]
        }
    };
    let (mut out, mut own) = (Vec::new(), Decoder::default());
    own.add(digits, &mut out)?;
    own.end()?;
    (!out.is_empty()).then_some(out)
}
/// The parts of a message with several, each without the end of the line ahead of the next one. None
/// if the last one has no end.
fn split<'a>(body: &'a [u8], boundary: &str) -> Option<Vec<&'a [u8]>> {
    let mut parts = Vec::new();
    let (mut start, mut at) = (None, 0);
    while at < body.len() {
        let (own, next) = line(&body[at..]);
        let mark = own.strip_prefix(b"--");
        let mark = mark.and_then(|own| own.strip_prefix(boundary.as_bytes()));
        if let Some(rest @ (b"" | b"--")) = mark.map(<[u8]>::trim_ascii_end) {
            if let Some(start) = start {
                let own: &[u8] = &body[start..at.max(start)];
                let own = own.strip_suffix(b"\n").unwrap_or(own);
                parts.push(own.strip_suffix(b"\r").unwrap_or(own));
            }
            if rest == b"--" {
                return Some(parts);
            }
            start = Some(body.len() - next.len());
        }
        at = body.len() - next.len();
    }
    None
}
pub fn read(raw: &[u8]) -> Option<Read> {
    let own = Part::read(raw);
    let (kind, more) = own.kind()?;
    let is = |kind: &str, what: &[&str]| {
        let own = kind.strip_prefix("application/");
        let own = own.map(|own| own.strip_prefix("x-").unwrap_or(own));
        own.is_some_and(|own| what.contains(&own))
    };
    if kind == "multipart/signed" {
        let boundary = more.iter().find(|own| own.0 == "boundary")?;
        let parts = split(own.body, &boundary.1)?;
        let [content, signature] = parts[..] else {
            return None;
        };
        let own = Part::read(signature);
        if !is(&own.kind()?.0, &["pkcs7-signature"]) {
            return None;
        }
        return Some(Read {
            structure: decoded(own.body)?,
            content: Some(content.to_vec()),
        });
    }
    let whole = is(&kind, &["pkcs7-mime", "pkcs7-signature"]);
    let structure = whole.then(|| decoded(own.body))??;
    Some(Read {
        structure,
        content: None,
    })
}
/// The body of a text with headers, if they say that it is plain.
pub fn plain(raw: &[u8]) -> Option<&[u8]> {
    let own = Part::read(raw);
    (own.kind()?.0 == "text/plain").then_some(own.body)
}
/// The headers for a plain text.
pub const PLAIN: &[u8] = b"Content-Type: text/plain\r\n\r\n";

/// How a message goes out.
pub struct Write<'a> {
    pub dialect: Dialect,
    /// Lines of its own that stand ahead of it: To, From, and Subject.
    pub ahead: Vec<(&'static str, &'a str)>,
    /// A carriage return at the end of each line.
    pub returns: bool,
}
fn base64(raw: &[u8], out: &mut Vec<u8>) {
    let mut own = Encoder::new(true);
    own.add(raw, out);
    own.end(out);
}
/// A block of PEM.
pub fn block(label: &str, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 48 * 65 + 200);
    out.extend(format!("-----BEGIN {label}-----\n").bytes());
    base64(raw, &mut out);
    out.extend(format!("-----END {label}-----\n").bytes());
    out
}
impl Write<'_> {
    /// Lines whose ends are those of the mail: a text, what is in base64, and another text.
    fn lines(&self, head: &str, raw: &[u8], tail: &str, out: &mut Vec<u8>) {
        out.reserve(raw.len() / 48 * 65 + head.len() + tail.len() + 200);
        let start = out.len();
        out.extend(head.bytes());
        base64(raw, out);
        out.extend(tail.bytes());
        if self.returns {
            let own = out.split_off(start);
            for b in own {
                if b == b'\n' {
                    out.push(b'\r');
                }
                out.push(b);
            }
        }
    }
    fn ahead(&self) -> String {
        let own = self.ahead.iter();
        own.map(|(name, value)| format!("{name}: {value}\n"))
            .collect()
    }
    /// A structure that has all in itself. `kind` is for the type of S/MIME, if it has one.
    pub fn whole(&self, structure: &[u8], kind: Option<&str>) -> Vec<u8> {
        // What is compressed has an ending of its own.
        let end = if kind == Some("compressed-data") {
            "p7z"
        } else {
            "p7m"
        };
        let kind = kind.map(|own| format!(" smime-type={own};"));
        let head = format!(
            "{}MIME-Version: 1.0\nContent-Disposition: attachment; filename=\"smime.{end}\"\n\
             Content-Type: {}mime;{} name=\"smime.{end}\"\nContent-Transfer-Encoding: base64\n\n",
            self.ahead(),
            self.dialect.prefix(),
            kind.unwrap_or_default(),
        );
        let mut out = Vec::new();
        self.lines(&head, structure, "\n", &mut out);
        out
    }
    /// A content and the structure that signs it, whose digests have these names, as the parts that
    /// go out one behind the other.
    pub fn signed(&self, content: &[u8], structure: &[u8], digests: &str) -> Result<[Vec<u8>; 2]> {
        let random = bu_cipher::random::<16>().map_err(|_| no_random())?;
        let mark = format!("----{}", capitals(&random, ""));
        let kind = self.dialect.prefix();
        let head = format!(
            "{}MIME-Version: 1.0\nContent-Type: multipart/signed; \
             protocol=\"{kind}signature\"; micalg=\"{digests}\"; boundary=\"{mark}\"\n\n\
             This is an S/MIME signed message\n\n--{mark}\n",
            self.ahead()
        );
        let (mut first, mut last) = (Vec::new(), Vec::new());
        self.lines(&head, &[], "", &mut first);
        // The end of a line ahead of the mark is not the content's, so one that ends with half of
        // it needs all of another one.
        if content.ends_with(b"\r") && !self.returns {
            last.push(b'\r');
        }
        let head = format!(
            "\n--{mark}\nContent-Type: {kind}signature; name=\"smime.p7s\"\n\
             Content-Transfer-Encoding: base64\n\
             Content-Disposition: attachment; filename=\"smime.p7s\"\n\n"
        );
        self.lines(&head, structure, &format!("\n--{mark}--\n\n"), &mut last);
        Ok([first, last])
    }
}

#[test]
fn texts_for_everyone() {
    let text = b"a\r\nb\nc\rd\r\r\n\n  e  \n\t\n\n";
    let lines = &b"a\r\nb\r\nc\rd\r\n\r\n  e  \r\n\t\r\n\r\n"[..];
    let ascii = &b"a\r\nb\r\nc\rd\r\n\r\n  e\r\n\t\r\n"[..];
    assert_eq!(canonical(text.to_vec(), Text::Binary), text);
    assert_eq!(canonical(text.to_vec(), Text::Lines), lines);
    assert_eq!(canonical(text.to_vec(), Text::Ascii), ascii);
    assert_eq!(canonical(b"one".to_vec(), Text::Lines), b"one");
}
#[test]
fn messages_in_parts() {
    let own = |returns| {
        let write = Write {
            dialect: Dialect::Cms,
            ahead: vec![("To", "a")],
            returns,
        };
        let content = b"a\r\n--b\r\n\r";
        let [first, last] = write.signed(content, b"xyz", "md5").unwrap();
        let signed = [&first[..], content, &last].concat();
        (signed, write.whole(b"xyz", None))
    };
    for returns in [false, true] {
        let (signed, whole) = own(returns);
        let mut want = Read {
            structure: b"xyz".to_vec(),
            content: Some(b"a\r\n--b\r\n\r".to_vec()),
        };
        assert_eq!(read(&signed), Some(want));
        // Without its last lines it is not whole.
        assert_eq!(read(&signed[..signed.len() - 8]), None);
        want = Read {
            structure: b"xyz".to_vec(),
            content: None,
        };
        assert_eq!(read(&whole), Some(want));
    }
    let folded = b"content-TYPE: application/x-pkcs7-mime;\n name=\"a;b\"\n\neHl6\n\n";
    assert!(read(folded).is_some());
    assert_eq!(read(b"Content-Type: text/plain\n\neHl6\n"), None);
    assert_eq!(
        plain(b"Content-Type: text/PLAIN; a=b\n\nx"),
        Some(&b"x"[..])
    );
}
