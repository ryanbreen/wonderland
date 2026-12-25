//! The multipart/form-data body (RFC 7578) of -F and --form-string, and the
//! mail (RFC 2045) that they make for SMTP and IMAP.
use super::*;
use crate::body::Body;
use crate::transfer::UNREAD;

const MISUSED: Error = (2, "option -F: is badly used here");

/// How the bytes of a part go out.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Coding {
    /// These two only name what the bytes are.
    Plain(&'static str),
    Base64,
    Quoted,
}
impl Coding {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Plain(name) => name,
            Self::Base64 => "base64",
            Self::Quoted => "quoted-printable",
        }
    }
}
#[derive(Default)]
pub(crate) struct Part {
    pub(crate) file: Option<Vec<u8>>,
    pub(crate) kind: Option<Vec<u8>>,
    pub(crate) headers: Vec<Vec<u8>>,
    pub(crate) coding: Option<Coding>,
    pub(crate) bytes: Body,
}
/// What the name and the type of a file are if the user gives none.
#[derive(Clone, Copy, PartialEq)]
enum Usual {
    Web,
    /// Plain text is what a mail holds without a type.
    Mail,
    /// None, for what only tells the options.
    Bare,
}
/// Parts under one roof: the form, or a "=(" inside it.
struct Level {
    /// The disposition and the attributes of the part that holds them.
    head: Vec<u8>,
    part: Part,
    boundary: Vec<u8>,
    body: Text,
}
/// What is written of a form. A large file in it stays where it is.
#[derive(Default)]
struct Text {
    parts: Vec<Body>,
    end: Vec<u8>,
}
impl Text {
    fn extend(&mut self, bytes: impl AsRef<[u8]>) {
        self.end.extend(bytes.as_ref());
    }
    fn add(&mut self, body: &Body) {
        if body.lies() {
            self.parts.push(std::mem::take(&mut self.end).into());
            self.parts.push(body.clone());
        } else {
            self.end.extend(body.held());
        }
    }
    fn done(mut self) -> Body {
        self.parts.push(self.end.into());
        Body::join(self.parts)
    }
}

/// How a form is written.
#[derive(Clone, Copy)]
struct Style {
    /// Whether quotes get backslashes instead of escapes of URLs.
    escape: bool,
    mail: bool,
}

/// The form that the options describe, or None without any. A `mail` starts
/// with a header of its own.
pub(crate) fn build(opts: &Options, mail: bool) -> Result<Option<Payload>> {
    let names = ["form", "form-string"];
    if opts.uses(&names).next().is_none() {
        return Ok(None);
    }
    let style = Style {
        escape: opts.has("form-escape") || mail,
        mail,
    };
    let mut levels = vec![Level {
        head: Vec::new(),
        part: Part::default(),
        boundary: boundary()?,
        body: Text::default(),
    }];
    // The parts of another kind of body than a form are no fields of one.
    let mut kinds = opts.headers.iter().map(|row| split(row, b':'));
    let kind = kinds.find(|row| row.0.eq_ignore_ascii_case(b"Content-Type"));
    let kind = kind.map(|(_, value)| split(value, b';').0.trim_ascii());
    let other = kind.is_some_and(|kind| !kind.eq_ignore_ascii_case(b"multipart/form-data"));
    let mut quoted = false;
    // The first part that wants the standard input gets all of it.
    let mut typed = opts.typed.as_deref();
    let mut read = |path: &[u8], header| match path {
        _ if header => Ok(fields(path).into()),
        b"-" => typed
            .replace(b"")
            .map(|own| own.to_vec().into())
            .ok_or(UNREAD),
        _ => file(path),
    };
    for given in opts.uses(&names) {
        let raw = given.value.unwrap_or_default();
        let (name, content) = split(raw, b'=');
        let inner = levels.len() > 1;
        let around = levels.last().and_then(|level| level.part.kind.as_ref());
        let form = match inner {
            true => around.is_some_and(|kind| {
                split(kind, b';')
                    .0
                    .eq_ignore_ascii_case(b"multipart/form-data")
            }),
            false => !mail && !other,
        };
        let head: &[u8] = if form { b"form-data" } else { b"attachment" };
        let mut head = head.to_vec();
        if !name.is_empty() {
            attribute(&mut head, b"name", name, style.escape);
        }
        let form = given.name == "form";
        if form && content.starts_with(b"(") {
            let mut part = Part::default();
            let mut rest = &content[1..];
            word(&mut rest, b";");
            attributes(&mut rest, b";", &mut part, &mut read)?;
            levels.push(Level {
                head,
                part,
                boundary: boundary()?,
                body: Text::default(),
            });
            continue;
        }
        if form && name.is_empty() && content.starts_with(b")") {
            if !inner {
                return Err(MISUSED);
            }
            close(&mut levels, style)?;
            continue;
        }
        let mut parts = if form {
            let usual = if mail { Usual::Mail } else { Usual::Web };
            parse(content, usual, &mut read)?
        } else {
            vec![Part {
                bytes: content.to_vec().into(),
                ..Part::default()
            }]
        };
        quoted |= parts.iter().any(|part| part.coding == Some(Coding::Quoted));
        if parts.len() > 1 {
            // Several files under one name are a part of parts.
            let line = boundary()?;
            let mut mixed = Text::default();
            for part in &parts {
                write(&mut mixed, &line, b"attachment", part, style)?;
            }
            finish(&mut mixed, &line);
            parts = vec![Part {
                kind: Some([b"multipart/mixed; boundary=", &line[..]].concat()),
                bytes: mixed.done(),
                ..Part::default()
            }];
        }
        if let Some(level) = levels.last_mut() {
            for part in &parts {
                write(&mut level.body, &level.boundary, &head, part, style)?;
            }
        }
    }
    while levels.len() > 1 {
        close(&mut levels, style)?;
    }
    let Some(mut form) = levels.pop() else {
        return Ok(None);
    };
    finish(&mut form.body, &form.boundary);
    if mail {
        let start = heading(opts, &form.boundary).into();
        return Ok(Some(Payload {
            bytes: Body::join(vec![start, form.body.done()]),
            kind: None,
            sized: !quoted,
            asks: false,
        }));
    }
    Ok(Some(Payload {
        bytes: form.body.done(),
        kind: Some([b"multipart/form-data; boundary=", &form.boundary[..]].concat()),
        sized: !quoted,
        asks: quoted,
    }))
}

/// The header of a mail, where -H adds fields or replaces the first two.
fn heading(opts: &Options, boundary: &[u8]) -> Vec<u8> {
    let given = |name: &str| {
        opts.headers
            .iter()
            .find(|row| split(row, b':').0.eq_ignore_ascii_case(name.as_bytes()))
    };
    let kind = given("Content-Type").map_or(&b"multipart/mixed"[..], |row| {
        split(row, b':').1.trim_ascii()
    });
    let version = given("Mime-Version").map_or(&b"Mime-Version: 1.0"[..], |row| row);
    let kind = [b"Content-Type: ", kind, b"; boundary=", boundary].concat();
    let own = |row: &&Vec<u8>| {
        let name = split(row, b':').0;
        !name.eq_ignore_ascii_case(b"Content-Type") && !name.eq_ignore_ascii_case(b"Mime-Version")
    };
    let rest = opts.headers.iter().filter(own).map(Vec::as_slice);
    let mut out = Vec::new();
    for row in [&kind[..], version].into_iter().chain(rest) {
        out.extend(row);
        out.extend(b"\r\n");
    }
    out.extend(b"\r\n");
    out
}

/// End the inner level, which becomes a part of the one around it.
fn close(levels: &mut Vec<Level>, style: Style) -> Result<()> {
    let Some(mut done) = levels.pop() else {
        return Ok(());
    };
    finish(&mut done.body, &done.boundary);
    let kind = done.part.kind.take();
    let kind = kind.unwrap_or_else(|| b"multipart/mixed".to_vec());
    done.part.kind = Some([&kind[..], b"; boundary=", &done.boundary].concat());
    done.part.bytes = done.body.done();
    if let Some(level) = levels.last_mut() {
        write(
            &mut level.body,
            &level.boundary,
            &done.head,
            &done.part,
            style,
        )?;
    }
    Ok(())
}

/// A line that no file is likely to hold: 131 random bits.
fn boundary() -> Result<Vec<u8>> {
    const LETTERS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut random = [0; 22];
    if bu_sys::random_bytes(&mut random).ok() != Some(random.len()) {
        return Err((2, "cannot read random bytes"));
    }
    let letters = random.map(|b| LETTERS[usize::from(b) % LETTERS.len()]);
    Ok([&b"------------------------"[..], &letters].concat())
}

/// Add an attribute. Its quotes become escapes of URLs or, for --form-escape,
/// get backslashes.
fn attribute(line: &mut Vec<u8>, key: &[u8], value: &[u8], escape: bool) {
    line.extend([b"; ", key, b"=\""].concat());
    for &b in value {
        match b {
            b'"' | b'\\' if escape => line.extend([b'\\', b]),
            b'"' => line.extend(b"%22"),
            b'\r' => line.extend(b"%0D"),
            b'\n' => line.extend(b"%0A"),
            _ => line.push(b),
        }
    }
    line.push(b'"');
}
fn write(out: &mut Text, boundary: &[u8], head: &[u8], part: &Part, style: Style) -> Result<()> {
    let mut line = head.to_vec();
    if let Some(name) = &part.file {
        attribute(&mut line, b"filename", name, style.escape);
    }
    out.extend([b"--", boundary, b"\r\n"].concat());
    // A part without a name is no attachment.
    if line != b"attachment" {
        out.extend([b"Content-Disposition: ", &line[..], b"\r\n"].concat());
    }
    if let Some(kind) = &part.kind {
        out.extend([b"Content-Type: ", &kind[..], b"\r\n"].concat());
    }
    let typed = part.kind.as_ref();
    let text = typed.is_some_and(|kind| !kind.starts_with(b"multipart/"));
    let coding = match part.coding {
        // A mail can go through servers that take only ASCII otherwise.
        None if style.mail && text => Some("8bit"),
        None => None,
        Some(coding) => Some(coding.name()),
    };
    if let Some(coding) = coding {
        out.extend(format!("Content-Transfer-Encoding: {coding}\r\n"));
    }
    for header in &part.headers {
        out.extend([header, &b"\r\n"[..]].concat());
    }
    out.extend(b"\r\n");
    match part.coding {
        Some(Coding::Base64) => {
            let text = bu_http::auth::base64(&part.bytes.whole()?);
            out.extend(text.chunks(76).collect::<Vec<_>>().join(&b"\r\n"[..]));
        }
        Some(Coding::Quoted) => out.extend(printable(&part.bytes.whole()?)),
        _ => out.add(&part.bytes),
    }
    out.extend(b"\r\n");
    Ok(())
}
fn finish(out: &mut Text, boundary: &[u8]) {
    out.extend([b"--", boundary, b"--\r\n"].concat());
}
/// Quoted-printable text (RFC 2045 section 6.7) in lines of 76 columns.
fn printable(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut column = 0;
    for (at, &byte) in bytes.iter().enumerate() {
        let rest = &bytes[at + 1..];
        let ends = rest.is_empty() || rest.starts_with(b"\r\n");
        if byte == b'\r' && rest.starts_with(b"\n") {
            out.push(byte);
            continue;
        }
        if byte == b'\n' && at > 0 && bytes[at - 1] == b'\r' {
            out.push(byte);
            column = 0;
            continue;
        }
        let blank = matches!(byte, b' ' | b'\t') && !ends;
        let plain = blank || byte.is_ascii_graphic() && byte != b'=';
        let width = if plain { 1 } else { 3 };
        // The last column is for the sign that the line goes on.
        if column + width > if ends { 76 } else { 75 } {
            out.extend(b"=\r\n");
            column = 0;
        }
        if plain {
            out.push(byte);
        } else {
            out.extend(format!("={byte:02X}").bytes());
        }
        column += width;
    }
    out
}

fn file(path: &[u8]) -> Result<Body> {
    use std::os::unix::ffi::OsStrExt;
    Body::at(std::ffi::OsStr::from_bytes(path)).map_err(|_| UNREAD)
}
/// The fields of a file. One that cannot be read has none, and a dash is no
/// more than the name of a file, as in the reference.
fn fields(path: &[u8]) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    std::fs::read(std::ffi::OsStr::from_bytes(path)).unwrap_or_else(|error| {
        let (name, why) = (String::from_utf8_lossy(path), reason(&error));
        console::warn(&format!("Cannot read from {name}: {why}"));
        Vec::new()
    })
}
/// Whether the value of a -F sends the standard input.
pub(crate) fn typed(raw: &[u8]) -> bool {
    let mut typed = false;
    let mut look = |path: &[u8], header: bool| {
        typed |= path == b"-" && !header;
        Ok(Body::default())
    };
    // `build` tells what is wrong with it.
    let _ = parse(split(raw, b'=').1, Usual::Web, &mut look);
    typed
}

/// Where a part has its content. That of a file stands for it by the name of the file.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum From {
    Text,
    /// A file whose name the server gets.
    File,
    /// Only what is in a file.
    Content,
}
/// One use of -F or --form-string.
pub(crate) enum Piece {
    /// A form inside the form begins, as with "=(". It has no content of its own.
    Open(Part),
    Close,
    /// The parts of one name.
    Parts(Vec<Part>, From),
}
/// What the options say about the form, each with the name of its part. What is wrong
/// with them shows when the form is made.
pub(crate) fn pieces(opts: &Options) -> Vec<(Vec<u8>, Piece)> {
    use std::os::unix::ffi::OsStrExt;
    let mut read = |path: &[u8], header: bool| match header {
        true => Ok(std::fs::read(std::ffi::OsStr::from_bytes(path))
            .unwrap_or_default()
            .into()),
        false => Ok(path.to_vec().into()),
    };
    let mut pieces = Vec::new();
    for given in opts.uses(&["form", "form-string"]) {
        let (name, content) = split(given.value.unwrap_or_default(), b'=');
        let piece = if given.name == "form-string" {
            let bytes = content.to_vec().into();
            let part = Part {
                bytes,
                ..Part::default()
            };
            Piece::Parts(vec![part], From::Text)
        } else if let Some(mut rest) = content.strip_prefix(b"(") {
            let mut part = Part::default();
            word(&mut rest, b";");
            let _ = attributes(&mut rest, b";", &mut part, &mut read);
            Piece::Open(part)
        } else if name.is_empty() && content.starts_with(b")") {
            Piece::Close
        } else {
            let parts = parse(content, Usual::Bare, &mut read).unwrap_or_default();
            let from = match content.first() {
                Some(b'@') => From::File,
                Some(b'<') => From::Content,
                _ => From::Text,
            };
            Piece::Parts(parts, from)
        };
        pieces.push((name.to_vec(), piece));
    }
    pieces
}

/// How to get the bytes of a file. The flag is for one with header fields.
type Source<'a> = &'a mut dyn FnMut(&[u8], bool) -> Result<Body>;
/// What follows "NAME=": @FILES, <FILE, or the value itself.
fn parse(content: &[u8], usual: Usual, read: Source) -> Result<Vec<Part>> {
    let shown = |kind: Option<&[u8]>| {
        let kind = kind.filter(|kind| usual != Usual::Mail || *kind != b"text/plain");
        kind.map(<[u8]>::to_vec)
    };
    if let Some(mut rest) = content.strip_prefix(b"@") {
        let mut parts = Vec::new();
        loop {
            let path = word(&mut rest, b";,");
            let mut part = Part {
                bytes: read(&path, false)?,
                ..Part::default()
            };
            attributes(&mut rest, b";,", &mut part, read)?;
            if usual == Usual::Bare && path != b"-" {
                parts.push(part);
                match rest.strip_prefix(b",") {
                    Some(more) => rest = more,
                    None => return Ok(parts),
                }
                continue;
            }
            let base = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
            let name = part.file.get_or_insert_with(|| base.to_vec());
            if part.kind.is_none() {
                let kind = guess(name).or_else(|| guess(&path));
                // Nothing tells about standard input but a name that it is given.
                let kind = kind.or((path != b"-").then_some(b"application/octet-stream"));
                part.kind = shown(kind);
            }
            parts.push(part);
            match rest.strip_prefix(b",") {
                Some(more) => rest = more,
                None => return Ok(parts),
            }
        }
    }
    let mut part = Part::default();
    let mut rest = content.strip_prefix(b"<").unwrap_or(content);
    let value = word(&mut rest, b";");
    part.bytes = if content.starts_with(b"<") {
        read(&value, false)?
    } else {
        value.into()
    };
    attributes(&mut rest, b";", &mut part, read)?;
    if content.starts_with(b"<") && usual != Usual::Bare {
        // The text of a file is no file itself.
        part.file = None;
    }
    if let (Some(name), None) = (&part.file, &part.kind) {
        part.kind = shown(guess(name)).filter(|_| usual != Usual::Bare);
    }
    Ok(vec![part])
}
/// A quoted word, or the trimmed text before any of the `stops`.
fn word(rest: &mut &[u8], stops: &[u8]) -> Vec<u8> {
    *rest = rest.trim_ascii_start();
    let stop = |text: &[u8]| {
        let end = text.iter().position(|b| stops.contains(b));
        end.unwrap_or(text.len())
    };
    let mut quoted = rest.strip_prefix(b"\"").unwrap_or_default();
    let mut out = Vec::new();
    while let Some((&byte, tail)) = quoted.split_first() {
        quoted = tail;
        match (byte, tail.first()) {
            (b'"', _) => {
                *rest = &tail[stop(tail)..];
                return out;
            }
            (b'\\', Some(&next @ (b'"' | b'\\'))) => {
                out.push(next);
                quoted = &tail[1..];
            }
            _ => out.push(byte),
        }
    }
    let (text, tail) = rest.split_at(stop(rest));
    *rest = tail;
    text.trim_ascii_end().to_vec()
}

fn key(text: &[u8]) -> Vec<u8> {
    split(text, b'=').0.trim_ascii().to_ascii_lowercase()
}
fn known(text: &[u8]) -> bool {
    matches!(
        &key(text)[..],
        b"type" | b"filename" | b"headers" | b"encoder"
    )
}
fn attributes(rest: &mut &[u8], stops: &[u8], part: &mut Part, read: Source) -> Result<()> {
    while let Some(more) = rest.strip_prefix(b";") {
        if !known(more) {
            *rest = more;
            word(rest, stops);
            continue;
        }
        *rest = split(more, b'=').1;
        match &key(more)[..] {
            b"type" => {
                let mut kind = word(rest, stops);
                // A media type has parameters of its own.
                while let Some(more) = rest.strip_prefix(b";").filter(|m| !known(m)) {
                    let end = more.iter().position(|b| stops.contains(b));
                    let (parameter, tail) = more.split_at(end.unwrap_or(more.len()));
                    kind.extend([b";", parameter].concat());
                    *rest = tail;
                }
                part.kind = Some(kind.trim_ascii_end().to_vec());
            }
            b"filename" => part.file = Some(word(rest, stops)),
            b"headers" => {
                let value = word(rest, stops);
                match value.strip_prefix(b"@").or(value.strip_prefix(b"<")) {
                    Some(path) => part.headers.extend(
                        read(path, true)?
                            .held()
                            .split(|b| *b == b'\n')
                            .map(|line| line.trim_ascii().to_vec())
                            .filter(|line| !line.is_empty() && !line.starts_with(b"#")),
                    ),
                    None => part.headers.push(value),
                }
            }
            _ => {
                let name = word(rest, stops);
                let known = ["binary", "7bit", "8bit"];
                let plain = known.iter().find(|own| own.as_bytes() == name);
                part.coding = Some(match (plain, &name[..]) {
                    (Some(own), _) => Coding::Plain(own),
                    (_, b"base64") => Coding::Base64,
                    (_, b"quoted-printable") => Coding::Quoted,
                    _ => return Err(MISUSED),
                });
            }
        }
    }
    // Nothing the user quotes can end a field early.
    let control = |line: &Vec<u8>| line.iter().any(|b| b.is_ascii_control() && *b != b'\t');
    if part.kind.iter().chain(&part.headers).any(control) {
        return Err(MISUSED);
    }
    Ok(())
}

/// The type of a file with this name.
fn guess(name: &[u8]) -> Option<&'static [u8]> {
    let extension = name.rsplit(|b| *b == b'.').next().unwrap_or_default();
    let kind: &[u8] = match &extension.to_ascii_lowercase()[..] {
        _ if extension.len() == name.len() => return None,
        b"gif" => b"image/gif",
        b"jpg" | b"jpeg" => b"image/jpeg",
        b"png" => b"image/png",
        b"svg" => b"image/svg+xml",
        b"txt" => b"text/plain",
        b"htm" | b"html" => b"text/html",
        b"pdf" => b"application/pdf",
        b"xml" => b"application/xml",
        _ => return None,
    };
    Some(kind)
}

#[test]
fn values_and_attributes() {
    // What the reference sends for each of these.
    for (content, kind, file, bytes) in [
        (
            "x;type=text/plain; charset=utf-8",
            "text/plain; charset=utf-8",
            "",
            "x",
        ),
        ("x;type=a/b;foo=1;filename=z", "a/b;foo=1", "z", "x"),
        (" pad  ", "", "", "pad"),
        ("\"q;\\\"z\" tail;type=a/b", "a/b", "", "q;\"z"),
        ("\"unclosed", "", "", "\"unclosed"),
        ("x;other=1", "", "", "x"),
    ] {
        let part = &parse(content.as_bytes(), Usual::Web, &mut |path, _| {
            self::file(path)
        })
        .unwrap()[0];
        assert_eq!(part.bytes.held(), bytes.as_bytes(), "{content}");
        assert_eq!(part.kind.as_deref().unwrap_or_default(), kind.as_bytes());
        assert_eq!(part.file.as_deref().unwrap_or_default(), file.as_bytes());
    }
    assert!(
        parse(b"x;headers=\"A: 1\r\nB: 2\"", Usual::Web, &mut |path, _| {
            file(path)
        })
        .is_err()
    );
    let long = [b'a'; 80];
    let want = [&long[..75], b"=\r\n", &long[75..]].concat();
    assert_eq!(printable(&long), want);
    assert_eq!(printable(b"a=b \r\n\n"), b"a=3Db=20\r\n=0A");
}
