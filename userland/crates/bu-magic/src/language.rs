//! What readable text is written in: data formats, mail, markup, and the
//! languages of programs. A format says so in its first bytes. For a language,
//! some line has to be one that its grammar has and prose does not.
use crate::{picture, say, string, text::Text, Match};

/// An answer, and how the words about the character set end it.
pub struct Kind {
    pub text: Vec<u8>,
    pub mime: &'static str,
    pub extensions: &'static str,
    pub end: End,
}
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// , ASCII text
    Text,
    /// , ASCII text executable
    Executable,
    /// The answer says what the text is.
    Bare,
}
pub use End::{Bare, Executable};

pub fn kind(text: impl Into<Vec<u8>>, mime: &'static str) -> Kind {
    Kind {
        text: text.into(),
        mime,
        extensions: "",
        end: End::Text,
    }
}
impl Kind {
    fn extensions(mut self, extensions: &'static str) -> Self {
        self.extensions = extensions;
        self
    }
    pub fn end(mut self, end: End) -> Self {
        self.end = end;
        self
    }
    fn answer(self) -> Match {
        Match::new(self.text, self.mime).extensions(self.extensions)
    }
}

const PLAIN: &str = "text/plain";
/// How far a language is looked for, and how far from there its other line is.
const REACH: usize = 8192;

type Find = fn(&[u8]) -> Option<Kind>;
const FORMATS: [Find; 9] = [
    data, markup, message, object, patterns, difference, page, key, image,
];

/// Text that its first bytes name, so that no words about its characters follow.
pub fn marked(head: &[u8], text: &Text) -> Option<Match> {
    let start = text.decode(&head[..head.len().min(4 * REACH)]);
    let found = FORMATS.iter().find_map(|find| find(&start))?;
    (found.end == Bare).then(|| found.answer())
}

/// All that text can be, the clearest first.
pub fn written(head: &[u8], text: &Text) -> Vec<Kind> {
    let start = text.decode(&head[..head.len().min(4 * REACH)]);
    let found = FORMATS.iter().find_map(|find| find(&start));
    let mut found: Vec<Kind> = found.filter(|kind| kind.end != Bare).into_iter().collect();
    found.extend(changes(&start));
    found.extend(program(&start[..start.len().min(2 * REACH)]));
    found
}

/// Changes to files say more than the text in front of them does: a script, a
/// page, or the note of who made them. Only what holds them whole comes first.
pub fn changes_first(kinds: &mut [Kind]) {
    let Some(at) = kinds.iter().position(|kind| kind.text.starts_with(CHANGES)) else {
        return;
    };
    let whole = |kind: &Kind| {
        kind.end == Bare || kind.text.starts_with(b"XML") || kind.text.starts_with(b"SMTP")
    };
    if !kinds[..at].iter().any(whole) {
        kinds[..=at].rotate_right(1);
    }
}

pub fn objects(head: &[u8], text: &Text) -> Option<Match> {
    json(&text.decode(head)).map(Kind::answer)
}
pub fn fields(head: &[u8], text: &Text) -> Option<Match> {
    let start = text.decode(&head[..head.len().min(4 * REACH)]);
    let mut found = commas(&start)?;
    // The way the lines end is not said here.
    let words = text.describe(false);
    let words = words.split(", with").next().unwrap_or_default();
    say!(found.text, " {words}");
    Some(found.answer())
}

/// Compares the start without regard to case.
fn starts(line: &[u8], word: &str) -> bool {
    line.get(..word.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(word.as_bytes()))
}
fn has(text: &[u8], word: &str) -> bool {
    text.windows(word.len()).any(|part| part == word.as_bytes())
}
/// What follows a word and at least one blank.
fn after<'a>(line: &'a [u8], word: &str) -> Option<&'a [u8]> {
    let rest = line.strip_prefix(word.as_bytes())?;
    matches!(rest.first(), Some(b' ' | b'\t')).then(|| rest.trim_ascii_start())
}
/// A name at the start, and the rest.
fn name(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = line
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or(line.len());
    (end > 0).then(|| line.split_at(end))
}
/// The lines without their ends.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
}

/// RFC 8259: a whole object or array. More of the same kind behind it is a
/// sequence, one on each line.
fn json(text: &[u8]) -> Option<Kind> {
    let first = text.trim_ascii_start();
    let &(b'{' | b'[') = first.first()? else {
        return None;
    };
    let rest = json_value(first, 0)?.trim_ascii_start();
    if rest.is_empty() {
        return Some(kind("JSON text data", "application/json").end(Bare));
    }
    (rest[0] == first[0] && json_value(rest, 0).is_some())
        .then(|| kind("New Line Delimited JSON text data", "application/x-ndjson").end(Bare))
}
/// RFC 4180: at least two lines, and three fields or more, as many in each. The
/// first ten lines decide. The words about the characters are part of the name.
fn commas(text: &[u8]) -> Option<Kind> {
    let (mut fields, mut lines) = (1, 0);
    let mut first = 0;
    let mut quoted = false;
    for &b in text {
        match b {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b',' => fields += 1,
            b'\n' => {
                if lines == 0 {
                    first = fields;
                }
                if fields < 3 || fields != first {
                    return None;
                }
                lines += 1;
                fields = 1;
                if lines == 10 {
                    break;
                }
            }
            _ => {}
        }
    }
    (lines >= 2 && !quoted).then(|| kind("CSV", "text/csv"))
}
/// Gives what follows the value. A comma may come before the closing bracket,
/// which many programs write.
fn json_value(text: &[u8], depth: usize) -> Option<&[u8]> {
    if depth > 500 {
        return None;
    }
    let (&first, rest) = text.split_first()?;
    let close = match first {
        b'{' => b'}',
        b'[' => b']',
        b'"' => {
            let mut at = 0;
            loop {
                match *rest.get(at)? {
                    b'"' => return Some(&rest[at + 1..]),
                    b'\\' => {
                        at += match rest.get(at + 1)? {
                            b'u' => {
                                let digits = rest.get(at + 2..at + 6)?;
                                digits.iter().all(u8::is_ascii_hexdigit).then_some(6)?
                            }
                            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => 2,
                            _ => return None,
                        }
                    }
                    _ => at += 1,
                }
            }
        }
        b'-' | b'.' | b'0'..=b'9' => {
            let number = |b: &u8| matches!(b, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E');
            let end = text.iter().position(|b| !number(b));
            return Some(&text[end.unwrap_or(text.len())..]);
        }
        _ => {
            let words: [&[u8]; 3] = [b"true", b"false", b"null"];
            return words.iter().find_map(|word| text.strip_prefix(*word));
        }
    };
    let mut rest = rest.trim_ascii_start();
    loop {
        if rest.first() == Some(&close) {
            return Some(&rest[1..]);
        }
        if close == b'}' {
            if rest.first() != Some(&b'"') {
                return None;
            }
            rest = json_value(rest, depth)?.trim_ascii_start();
            rest = rest.strip_prefix(b":")?.trim_ascii_start();
        }
        rest = json_value(rest, depth + 1)?.trim_ascii_start();
        match rest.strip_prefix(b",") {
            Some(more) => rest = more.trim_ascii_start(),
            None if rest.first() == Some(&close) => {}
            None => return None,
        }
    }
}

/// Formats that hold data in lines.
fn data(text: &[u8]) -> Option<Kind> {
    let mut all = lines(text);
    let first = all.next()?;
    let second = all.next().unwrap_or_default();
    // RFC 6350 and RFC 5545 section 3.4, with versions 1.0 of the Versit
    // Consortium. Both end a line with CR and LF.
    let crlf = text.get(first.len()) == Some(&b'\r');
    if first == b"BEGIN:VCARD" {
        let mut out = b"vCard visiting card".to_vec();
        if let Some(version) = lines(text).find_map(|line| line.strip_prefix(b"VERSION:")) {
            out.extend(b", version ");
            out.extend(version);
            if !second.starts_with(b"VERSION:") {
                out.extend(b", 2nd line does not start with VERSION:");
            }
        }
        if !crlf {
            out.extend(b", lines not separated by CRLF");
        }
        return Some(kind(out, "text/vcard").extensions("vcf/vcard").end(Bare));
    }
    if first == b"BEGIN:VCALENDAR" {
        let version = lines(text).find_map(|line| line.strip_prefix(b"VERSION:"));
        let (mut words, mime, extensions) = match version {
            Some(b"1.0") => ("vCalendar", "text/x-vcalendar", "vcs"),
            Some(_) => ("iCalendar", "text/calendar", "ics"),
            None => ("vCalendar", "text/x-vcalendar", "ics/vcs"),
        };
        let mut out = words.as_bytes().to_vec();
        words = match (version.is_some(), crlf) {
            (false, _) => ", without VERSION",
            (true, false) => ", without CRLF",
            _ => "",
        };
        say!(out, " calendar file{words}");
        return Some(kind(out, mime).extensions(extensions).end(Bare));
    }
    // The FamilySearch GEDCOM Specification 7.0 and GEDCOM 5.5.1.
    if first == b"0 HEAD" && second.starts_with(b"1 ") {
        let mut rest = lines(text).skip_while(|line| *line != b"1 GEDC").skip(1);
        let version = rest.next().and_then(|line| line.strip_prefix(b"2 VERS "));
        let mut out = b"GEDCOM genealogy".to_vec();
        if let Some(version) = version {
            out.extend(b" text version ");
            out.extend(version);
        }
        return Some(kind(out, "text/vnd.familysearch.gedcom").extensions("ged"));
    }
    // The subtitles of SubRip: a number, and two times with an arrow.
    if first == b"1" && second.get(12..17) == Some(b" --> ") && second.get(8) == Some(&b',') {
        return Some(kind("SubRip", "application/x-subrip").extensions("srt"));
    }
    // W3C, "WebVTT: The Web Video Text Tracks Format", section 4.1: the name, and a cue.
    if first.starts_with(b"WEBVTT") && lines(text).any(|line| timing(line)) {
        return Some(kind("WebVTT subtitles", "text/vtt").extensions("vtt"));
    }
    // The JAR File Specification, "JAR Manifest" and "Signature File".
    if first == b"Manifest-Version: 1.0" {
        return Some(kind("JAR Manifest", PLAIN).extensions("MF"));
    }
    if first == b"Signature-Version: 1.0" {
        return Some(kind("JAR Signature File", PLAIN).extensions("SF"));
    }
    // Adobe Technical Note 5003, "PostScript Printer Description File Format
    // Specification" 4.3, section 5.2.
    if let Some(version) = first.strip_prefix(b"*PPD-Adobe: ") {
        let words = [b"PPD file, version ", version].concat();
        let answer = kind(words, "application/vnd.cups-ppd").extensions("ppd");
        return Some(answer.end(Bare));
    }
    // Pixar, "USD File Formats".
    if let Some(version) = first.strip_prefix(b"#usda ") {
        let words = [b"USD ASCII, version ", version].concat();
        return Some(kind(words, PLAIN).extensions("usd").end(Bare));
    }
    // PuTTY's manual, appendix C, "PPK file format".
    if let Some(rest) = first.strip_prefix(b"PuTTY-User-Key-File-") {
        let (version, algorithm) = rest.split_at_checked(3)?;
        let mut out = b"PuTTY Private Key File, version ".to_vec();
        out.extend([version.strip_suffix(b": ")?, b", algorithm ", algorithm].concat());
        if let Some(way) = second.strip_prefix(b"Encryption: ") {
            out.extend([b", Encryption ", way].concat());
        }
        if let Some(note) = all.next().and_then(|line| line.strip_prefix(b"Comment: ")) {
            out.extend([b" \"", note, b"\""].concat());
        }
        let answer = kind(out, "application/x-putty-private-key").extensions("ppk");
        return Some(answer.end(Bare));
    }
    // Wikipedia, "UTF-7", "Byte order mark".
    if first.starts_with(b"+/v") && first.get(3).is_some_and(|b| b"89+/".contains(b)) {
        return Some(kind("Unicode text, UTF-7", PLAIN).end(Bare));
    }
    // "Environment Modules", "modulefile", "The modulefile".
    if first.starts_with(b"#%Module") {
        return Some(kind("modulefile", "text/x-modulefile").end(Bare));
    }
    // M. Winterhoff, "Windows Help File Format", and the list of Wikipedia, "Help Contents".
    let mut base = lines(text)
        .take(4)
        .filter_map(|line| line.strip_prefix(b":Base "));
    if let Some(base) = base.next().filter(|_| first.starts_with(b":")) {
        let words = [b"MS Windows help file Content, based \"", base, b"\""].concat();
        return Some(kind(words, PLAIN).extensions("cnt"));
    }
    // Wikipedia, "Symbolic Link (Microsoft)": the first record names the program.
    if let Some(program) = first.strip_prefix(b"ID;P") {
        let mut out = b"spreadsheet interchange document".to_vec();
        let program = program.split(|&b| b == b';').next().unwrap_or_default();
        out.extend(match program {
            b"WXL" => &b", created by Excel"[..],
            b"CALCOOO32" => b", created by OpenOffice.org or LibreOffice Calc",
            _ => b"",
        });
        return Some(
            kind(out, "application/x-sylk")
                .extensions("slk/sylk")
                .end(Bare),
        );
    }
    // RFC 8216 section 4.3.1.1.
    if first == b"#EXTM3U" {
        return Some(kind("M3U playlist", "audio/x-mpegurl"));
    }
    if first == b"[playlist]" {
        return Some(kind("PLS playlist", PLAIN));
    }
    // The PHP project, "Writing Tests": what a test starts with, and what it runs.
    if text.trim_ascii_start().starts_with(b"--TEST--") && has(text, "\n--FILE--") {
        return Some(kind("PHP core test", PLAIN).extensions("phpt"));
    }
    settings(text, first)
        .or_else(|| hexadecimal(first))
        .or_else(|| affixes(text))
}

/// hunspell(5): the names of the character set or of the kind of flags come first, after
/// comments.
fn affixes(text: &[u8]) -> Option<Kind> {
    let mut known = lines(text).filter(|line| !line.is_empty() && !line.starts_with(b"#"));
    let first = known.next().filter(|_| !text.starts_with(b"\n"))?;
    let set = after(first, "SET").filter(|set| {
        let start: [&[u8]; 6] = [b"UTF-8", b"ISO", b"KOI8", b"microsoft-", b"cp", b"TIS620"];
        start.iter().any(|name| set.starts_with(name))
    });
    let flag = after(first, "FLAG").is_some_and(|kind| {
        let kinds: [&[u8]; 3] = [b"long", b"num", b"UTF-8"];
        kinds.contains(&kind)
    });
    if set.is_none() && !flag {
        return None;
    }
    let mut out = b"affix definition for MySpell/Hunspell".to_vec();
    if let Some(set) = set {
        out.extend([b", \"", set, b"\" encoded"].concat());
    }
    let mut start = ["1st", "2nd", "3rd"].iter().zip(lines(text));
    let shown = start.by_ref().filter(|(_, line)| !line.is_empty()).take(2);
    for (place, line) in shown {
        say!(out, ", {place} line \"");
        out.extend(line);
        out.push(b'"');
    }
    Some(kind(out, "text/x-affix").extensions("aff").end(Bare))
}

/// Whether a line holds the two times of a WebVTT cue, as in 00:01.000 --> 00:02.000.
fn timing(line: &[u8]) -> bool {
    let Some(at) = line.windows(5).position(|w| w == b" --> ") else {
        return false;
    };
    let time = |text: &[u8]| {
        text.len() == 9
            && text.iter().enumerate().all(|(i, c)| match i {
                2 => *c == b':',
                5 => *c == b'.',
                _ => c.is_ascii_digit(),
            })
    };
    let after = &line[at + 5..];
    let begins = line[..at].last_chunk::<9>().is_some_and(|text| time(text));
    begins && (after.get(..9).is_some_and(time) || after.get(3..12).is_some_and(time))
}

/// Microsoft Learn, "Autorun.inf Entries", "INF Version Section", and
/// "Distributing Registry Changes" (.reg files), and the text of a shortcut.
fn settings(text: &[u8], first: &[u8]) -> Option<Kind> {
    const SETUP: &str = "application/x-setupscript";
    const REGISTRY: &str = "text/x-ms-regedit";
    let value = |name: &str| {
        let mut rest = lines(text).filter(|line| starts(line, name));
        rest.next().map(|line| &line[name.len()..])
    };
    // Comments and empty lines can come before the first section of these files.
    let notes = |line: &&[u8]| line.is_empty() || line.starts_with(b";");
    let section = lines(text).find(|line| !notes(line)).unwrap_or_default();
    let near = &text[..text.len().min(REACH)];
    let setup = |line: &[u8]| starts(line, "[version]");
    let (words, mime, extensions) = match first {
        b"REGEDIT4" => ("Windows Registry text (Win95 or above)", REGISTRY, "reg"),
        b"REGEDIT" => ("Windows Registry text", REGISTRY, "reg"),
        _ if first == b"Windows Registry Editor Version 5.00" => {
            ("Windows Registry text (Win2K or above)", REGISTRY, "reg")
        }
        _ if starts(section, "[autorun]") => ("Microsoft Windows Autorun file", SETUP, "inf"),
        _ if starts(section, "[strings]")
            || section.starts_with(b"[") && lines(near).any(setup) =>
        {
            ("Windows setup INFormation", SETUP, "inf")
        }
        // The commands of the Explorer's own files, as in Microsoft's Quick Launch bar.
        _ if starts(first, "[Shell]") && value("Command=").is_some() => {
            let words = "Windows Explorer Shell Command File";
            return Some(kind(words, "text/x-ms-scf").extensions("scf").end(Bare));
        }
        _ if starts(first, "[InternetShortcut]") => {
            let mut out = b"MS Windows 95 Internet shortcut text".to_vec();
            if let Some(url) = value("URL=") {
                out.extend(b" (URL=<");
                out.extend(url);
                out.extend(b">)");
            }
            return Some(kind(out, "application/x-mswinurl").extensions("url"));
        }
        // "Command shell overview": commands that an at sign keeps quiet.
        _ if starts(first, "@rem")
            || ["@echo off", "@set "]
                .iter()
                .any(|word| starts(first, word)) =>
        {
            return Some(kind("DOS batch file", "text/x-msdos-batch").extensions("bat"));
        }
        _ => return None,
    };
    Some(kind(words, mime).extensions(extensions).end(Bare))
}

/// Intel, "Hexadecimal Object File Format Specification" (1988), and
/// Motorola's S-records in "M68000 Family Programmer's Reference", appendix C.
fn hexadecimal(first: &[u8]) -> Option<Kind> {
    let digits = |line: &[u8]| line.len() >= 6 && line.iter().all(u8::is_ascii_hexdigit);
    let byte = |line: &[u8], at: usize| {
        let digits = std::str::from_utf8(line.get(at..at + 2)?).ok()?;
        usize::from_str_radix(digits, 16).ok()
    };
    if let Some(record) = first.strip_prefix(b":").filter(|line| digits(line)) {
        let length = byte(record, 0)?;
        if record.len() != 2 * length + 10 {
            return None;
        }
        let part = |range| String::from_utf8_lossy(&record[range]).into_owned();
        let text = format!(
            "Intel hexadecimal object, 0x{} record length, 0x{} offset, '{}' type, \
             data+checksum {}",
            part(0..2),
            part(2..6),
            part(6..8),
            part(8..record.len()),
        );
        return Some(kind(text, "text/x-hex").extensions("hex").end(Bare));
    }
    let record = first.strip_prefix(b"S")?;
    let whole = matches!(record.first(), Some(b'0'..=b'9'))
        && digits(record.get(1..)?)
        && record.len() == 3 + 2 * byte(record, 1)?;
    whole.then(|| kind("Motorola S-Record; binary data in text format", PLAIN).end(Bare))
}

/// The value of an attribute in a tag, in either kind of quotes.
fn attribute<'a>(tag: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let at = tag.windows(name.len()).position(|w| w == name.as_bytes())?;
    let rest = &tag[at + name.len()..];
    let (&quote, rest) = rest.split_first()?;
    if !matches!(quote, b'"' | b'\'') {
        return None;
    }
    Some(&rest[..rest.iter().position(|&b| b == quote)?])
}

/// "Extensible Markup Language (XML) 1.0", section 2.8, "Prolog and Document
/// Type Declaration", "Scalable Vector Graphics (SVG) 2", "XHTML 1.0", the
/// sitemaps.org protocol, and the PHP manual, "PHP tags".
fn markup(text: &[u8]) -> Option<Kind> {
    const SVG: &str = "SVG Scalable Vector Graphics image";
    if starts(text, "<?php") || text.starts_with(b"<?\n") || text.starts_with(b"<?\r") {
        return Some(kind("PHP script", "text/x-php"));
    }
    let svg = || kind(SVG, "image/svg+xml").extensions("svg");
    if text.starts_with(b"<svg") {
        return Some(svg());
    }
    let drawing = || {
        let answer = kind("SVG XML document", "image/svg+xml");
        answer.extensions("svg").end(Bare)
    };
    if doctype(text)
        .flatten()
        .is_some_and(|name| starts(name, "svg"))
    {
        return Some(drawing());
    }
    if !starts(text, "<?xml") {
        return None;
    }
    let prolog = &text[..text.iter().position(|&b| b == b'>')?];
    let version = attribute(prolog, "version=");
    // The first element after comments and a document type.
    let mut public = false;
    let mut rest = &text[prolog.len() + 1..];
    let root: &[u8] = loop {
        match rest.iter().position(|&b| b == b'<') {
            Some(at) => rest = &rest[at..],
            None => break b"",
        }
        if let Some(Some(name)) = doctype(rest) {
            if starts(name, "svg") {
                return Some(drawing());
            }
            public |= starts(name, "html");
            let end = rest.iter().position(|&b| b == b'>').unwrap_or(rest.len());
            public |= has(&rest[..end], "DTD XHTML");
        }
        let end: &[u8] = if rest.starts_with(b"<!--") {
            b"-->"
        } else if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
            b">"
        } else {
            break &rest[1..];
        };
        match rest.windows(end.len()).position(|part| part == end) {
            Some(at) => rest = &rest[at + end.len()..],
            None => break b"",
        }
    };
    let element = name(root).map_or(&b""[..], |(name, _)| name);
    let prefixed = root.get(element.len()) == Some(&b':');
    let tag = &root[..root.iter().position(|&b| b == b'>').unwrap_or(0)];
    Some(match element {
        b"svg" if !prefixed => svg(),
        b"urlset" if !prefixed => kind("XML Sitemap document", "application/xml-sitemap"),
        _ if public || element == b"html" && has(tag, "xmlns=") => {
            let mut out = b"XHTML document text".to_vec();
            if let Some(version) = version {
                out.extend(b" (version ");
                out.extend(version);
                out.push(b')');
            }
            kind(out, "application/xhtml+xml")
        }
        _ => {
            let mut out = b"XML ".to_vec();
            if let Some(version) = version {
                out.extend(version);
                out.push(b' ');
            }
            out.extend(b"document");
            kind(out, "text/xml")
        }
    })
}

/// RFC 5322 section 3.6, RFC 2045 section 3, RFC 5536 section 3, and RFC 4155
/// for a mailbox, whose first line has an address and a date.
fn message(text: &[u8]) -> Option<Kind> {
    const MAIL: &str = "message/rfc822";
    const NEWS: &str = "message/news";
    let first = string(text, 256);
    let first = first.strip_suffix(b"\r").unwrap_or(first);
    if let Some(rest) = first.strip_prefix(b"From ") {
        let days = ["Mon ", "Tue ", "Wed ", "Thu ", "Fri ", "Sat ", "Sun "];
        if days.iter().any(|day| has(rest, day)) {
            let words = [b"Mailbox text, 1st line \"", first, b"\""].concat();
            let answer = kind(words, "application/mbox").end(Bare);
            return Some(answer.extensions("/mbox"));
        }
    }
    let field = &first[..first.iter().position(|&b| b == b':')?];
    let (words, mime) = match field {
        b"Received" => ("RFC 822 mail", MAIL),
        b"Return-Path" | b"Delivered-To" => ("SMTP mail", MAIL),
        b"From" | b"To" | b"Subject" | b"Date" => ("news or mail", MAIL),
        b"Path" | b"Xref" => ("news", NEWS),
        b"Relay-Version" => ("old news", MAIL),
        b"MIME-Version" => ("MIME entity", PLAIN),
        b"Content-Type" => {
            let value = first[field.len() + 1..].trim_ascii();
            return Some(kind(value, PLAIN));
        }
        _ => return None,
    };
    Some(kind(words, mime))
}

/// The first line of the files that file(1) reads its patterns from: magic(5).
fn patterns(text: &[u8]) -> Option<Kind> {
    let title = string(text.strip_prefix(b"# Magic ")?, 256);
    (has(title, "data") || has(title, "file(1)"))
        .then(|| kind("magic text file for file(1) cmd", "text/x-file"))
}

/// git-log(1) and git-cat-file(1): what a commit, or a tree in one, starts with.
/// A name has at least the four digits that git-rev-parse(1) can cut it to.
fn object(text: &[u8]) -> Option<Kind> {
    let what = [&b"commit "[..], b"tree ", b"blob "];
    let what = what.into_iter().find(|what| text.starts_with(what))?;
    let name = &text[what.len()..];
    let digit = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    let end = name.iter().position(|b| !digit(b)).unwrap_or(name.len());
    let ends = name.get(end).is_none_or(|&b| b <= b' ');
    let mime = changes(text).map_or(PLAIN, |found| found.mime);
    (end >= 4 && ends).then(|| kind([b"Git ", what, &name[..end]].concat(), mime).end(Bare))
}

pub const CHANGES: &[u8] = b"unified diff output text";
/// The unified form with other text in front, as from git-diff(1), git-show(1),
/// Subversion, Mercurial, and quilt: the names of the two files, and right after
/// them the first place that changes.
fn changes(text: &[u8]) -> Option<Kind> {
    let find = |from: usize, most: usize, word: &[u8]| {
        let part = &text[from..text.len().min(most.max(from))];
        part.windows(4).position(|w| w == word).map(|at| from + at)
    };
    let old = find(0, 11_058, b"--- ").filter(|&old| old > 0)?;
    let new = find(old + 4, 11_088, b"+++ ")?;
    let end = text[new..].iter().take(1029).position(|&b| b == b'\n')?;
    find(new + end, new + end + 7, b"@@ -")?;
    let mut out = CHANGES.to_vec();
    let mut rest = text;
    for place in ["1st", "2nd", "3rd"] {
        let line = rest
            .iter()
            .take(127)
            .position(|b| matches!(b, b'\r' | b'\n'));
        let (line, after) = rest.split_at(line.unwrap_or(rest.len().min(127)));
        say!(out, ", {place} line \"");
        out.extend(line);
        out.push(b'"');
        rest = after.get(1..).unwrap_or_default();
    }
    Some(kind(out, DIFF).extensions(DIFFS))
}
const DIFF: &str = "text/x-diff";
const DIFFS: &str = "diff/patch/dif/pch/rej";

/// POSIX diff, "Stdout", for the context and unified forms, git-diff(1), and
/// the lines that diff -r and CVS put in front.
fn difference(text: &[u8]) -> Option<Kind> {
    let mut all = lines(text);
    let lines = [(); 3].map(|()| all.next().unwrap_or_default());
    if lines[0].starts_with(b"--- ") && lines[1].starts_with(b"+++ ") && lines[2].starts_with(b"@@")
    {
        return Some(kind("unified diff output", DIFF).extensions(DIFFS));
    }
    let first = lines[0];
    let (words, extensions) = match () {
        () if first.starts_with(b"*** ") && lines[1].starts_with(b"--- ") => {
            ("context diff output", "diff/patch")
        }
        () if first.starts_with(b"diff ") => ("diff output", "diff/patch"),
        () if first.starts_with(b"Index: ") => ("RCS/CVS diff output", "diff/patch"),
        () if first.starts_with(b"Only in ") => ("diff output", "diff"),
        () if first.starts_with(b"Common subdirectories: ") => ("diff output", ""),
        () => return None,
    };
    Some(kind(words, DIFF).extensions(extensions))
}

/// The same after the control character that ends a job on a serial line, which
/// some printer drivers write first, or with pictures or fonts in binary.
pub fn print_job(head: &[u8], readable: bool) -> Option<Match> {
    let job = head.strip_prefix(b"\x04");
    let found = page(job.or((!readable).then_some(head))?)?;
    Some(Match::new(found.text, found.mime))
}

/// Adobe Technical Note 5001, "PostScript Language Document Structuring
/// Conventions Specification" 3.0, section 4.4.
fn page(text: &[u8]) -> Option<Kind> {
    const MIME: &str = "application/postscript";
    let first = lines(text).next()?;
    let rest = first.strip_prefix(b"%!PS")?;
    let mut out = b"PostScript document text".to_vec();
    if let Some(rest) = rest.strip_prefix(b"-Adobe-") {
        out.extend(b" conforming DSC level ");
        let mut words = rest.split(|&b| b == b' ');
        out.extend(words.next()?);
        match words.next() {
            Some(b"Query") => out.extend(b", type Query"),
            Some(b"ExitServer") => out.extend(b", type ExitServer"),
            Some(word) if word.starts_with(b"EPSF") => out.extend(b", type EPS"),
            _ => {}
        }
        let level = lines(text)
            .take_while(|line| *line != b"%%EndComments")
            .find_map(|line| line.strip_prefix(b"%%LanguageLevel:"));
        if let Some(level) = level {
            out.extend(b", Level ");
            out.extend(level.trim_ascii());
        }
    }
    Some(kind(out, MIME).end(Bare))
}

/// RFC 7468, RFC 5958, OpenSSH's PROTOCOL.key, RFC 4253 section 6.6 with the
/// PROTOCOL.u2f document, and RFC 9580 section 6, "Radix-64 Conversions".
fn key(text: &[u8]) -> Option<Kind> {
    const PEM: &str = "application/x-pem-file";
    const PUBLIC: &str = "text/x-ssh-public-key";
    let first = lines(text).next()?;
    let types = [
        ("ssh-rsa ", "RSA"),
        ("ssh-dss ", "DSA"),
        ("ssh-ed25519 ", "ED25519"),
        ("ecdsa-sha2-nistp", "ECDSA"),
        ("sk-ssh-ed25519@openssh.com ", "U2F ED25519"),
        ("sk-ecdsa-sha2-nistp256@openssh.com ", "U2F ECDSA"),
    ];
    let own = types
        .iter()
        .find(|(word, _)| first.starts_with(word.as_bytes()));
    if let Some((_, name)) = own.filter(|_| has(first, " AAAA")) {
        let words = format!("OpenSSH {name} public key");
        return Some(kind(words, PUBLIC).extensions("pub").end(Bare));
    }
    // The older name of a request, from the days of RFC 1421.
    if first == b"-----BEGIN NEW CERTIFICATE REQUEST-----" {
        return Some(kind("RFC1421 Security Certificate Signing Request", PLAIN));
    }
    let label = first.strip_prefix(b"-----BEGIN ")?.strip_suffix(b"-----")?;
    let (words, mime, extensions) = match label {
        b"CERTIFICATE" => ("PEM certificate", PEM, ""),
        b"CERTIFICATE REQUEST" => ("PEM certificate request", PEM, ""),
        b"RSA PRIVATE KEY" => ("PEM RSA private key", "text/x-ssl-private-key", "key/priv"),
        b"RSA PUBLIC KEY" => ("PEM RSA public key", "text/x-ssl-public-key", "pub"),
        b"DSA PRIVATE KEY" => ("PEM DSA private key", PEM, ""),
        b"EC PRIVATE KEY" => ("PEM EC private key", PEM, ""),
        b"OPENSSH PRIVATE KEY" => ("OpenSSH private key", PEM, ""),
        b"PRIVATE KEY" => (
            "OpenSSH private key (no password)",
            "text/x-ssh-private-key",
            "key",
        ),
        b"ENCRYPTED PRIVATE KEY" => ("OpenSSH private key (with password)", PLAIN, ""),
        b"PUBLIC KEY" => ("OpenSSH public key", PUBLIC, "pub"),
        b"AGE ENCRYPTED FILE" => ("age encrypted file, ASCII armored", PLAIN, ""),
        b"PGP SIGNED MESSAGE" => ("PGP signed message", "text/PGP", "asc"),
        b"PGP PUBLIC KEY BLOCK" => ("PGP public key block", "application/pgp-keys", "asc"),
        b"PGP PRIVATE KEY BLOCK" => ("PGP private key block", "application/pgp-keys", "asc"),
        b"PGP MESSAGE" => ("PGP message", "application/pgp-encrypted", "asc"),
        b"PGP SIGNATURE" => ("PGP signature", "application/pgp-signature", "asc"),
        _ => return None,
    };
    let mut out = words.as_bytes().to_vec();
    if label.starts_with(b"PGP ") && label != b"PGP SIGNED MESSAGE" {
        // The first packet comes after the headers and an empty line.
        let mut body = lines(text).skip_while(|line| !line.is_empty()).skip(1);
        if let Some(packet) = body.next().and_then(packet) {
            say!(out, " {packet}");
        }
    }
    Some(kind(out, mime).extensions(extensions).end(Bare))
}

/// RFC 9580 sections 4.2 and 5: the type of the packet whose first byte these
/// characters start with.
fn packet(line: &[u8]) -> Option<String> {
    let digit = |b: u8| {
        Some(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let first = digit(*line.first()?)? << 2 | digit(*line.get(1)?)? >> 4;
    let (tag, old) = match first {
        0xc0.. => (first & 0x3f, ""),
        0x80.. => (first >> 2 & 15, " (old)"),
        _ => return None,
    };
    let name = match tag {
        1 => "Public-Key Encrypted Session Key",
        2 => "Signature",
        3 => "Symmetric-Key Encrypted Session Key",
        4 => "One-Pass Signature",
        5 => "Secret-Key",
        6 => "Public-Key",
        7 => "Secret-Subkey",
        8 => "Compressed Data",
        9 => "Symmetrically Encrypted Data",
        11 => "Literal Data",
        18 => "Symmetrically Encrypted and Integrity Protected Data",
        _ => return None,
    };
    Some(format!("{name}{old}"))
}

/// Pictures and fonts that are text: the Netpbm manual pages pbm, pgm, and ppm,
/// "Plain" formats, the X11 "Xlib - C Language X Interface", section 16.9, the
/// XPM manual, Adobe Technical Notes 5005 (BDF) and 5004 (AFM), and FontForge's
/// "Spline Font Database".
fn image(text: &[u8]) -> Option<Kind> {
    let netpbm = [
        ("P1", "bitmap", "image/x-portable-bitmap", "pbm"),
        ("P2", "greymap", "image/x-portable-graymap", "pgm"),
        ("P3", "pixmap", "image/x-portable-pixmap", "ppm"),
    ];
    for (mark, name, mime, extensions) in netpbm {
        if text.starts_with(mark.as_bytes()) {
            let (width, height) = picture::netpbm_size(text)?;
            let words = format!("Netpbm image data, size = {width} x {height}, {name}");
            return Some(kind(words, mime).extensions(extensions));
        }
    }
    let first = lines(text).next()?;
    let number = |line: &[u8], word: &str| {
        let rest = after(line, "#define")?;
        let (name, value) = name(rest)?;
        let value = std::str::from_utf8(value.trim_ascii()).ok()?;
        name.ends_with(word.as_bytes())
            .then(|| value.parse::<u32>().ok())?
    };
    if let Some(width) = number(first, "_width") {
        let height = number(lines(text).nth(1)?, "_height")?;
        return Some(kind(format!("xbm image ({width}x{height})"), PLAIN));
    }
    if first == b"/* XPM */" {
        let values = lines(text)
            .find_map(|line| line.trim_ascii_start().strip_prefix(b"\""))
            .and_then(|line| std::str::from_utf8(line).ok())?;
        let mut values = values
            .split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .map_while(|part| part.parse::<u32>().ok());
        let [width, height, colors, chars] = [(); 4].map(|()| values.next());
        let (width, height, colors, chars) = (width?, height?, colors?, chars?);
        let words =
            format!("X pixmap image text, {width} x {height} x {colors}, {chars} chars/pixel");
        return Some(kind(words, "image/x-xpixmap").extensions("xpm").end(Bare));
    }
    if first.starts_with(b"STARTFONT ") {
        return Some(kind("X11 BDF font", PLAIN));
    }
    if first.starts_with(b"StartFontMetrics ") {
        return Some(kind("ASCII font metrics", PLAIN).end(Bare));
    }
    let version = first.strip_prefix(b"SplineFontDB: ")?;
    let words = [b"Spline Font Database version ", version].concat();
    Some(kind(words, "application/vnd.font-fontforge-sfd").end(Bare))
}

/// The languages, the clearest first: what one line can say of several.
const LANGUAGES: [(&str, &str, &str); 35] = [
    ("Perl script", "text/x-perl", ""),
    ("Autoconf macros", "text/x-m4", ""),
    ("GNU gettext message catalogue", "text/x-po", ""),
    ("Perl5 module source", PLAIN, ""),
    ("Ruby script", "text/x-ruby", ""),
    ("JavaScript source", "application/javascript", "js"),
    ("HTML document", "text/html", ""),
    ("Objective-C source", "text/x-objective-c", ""),
    ("Python script", "text/x-script.python", ""),
    ("LaTeX 2e document", "text/x-tex", ""),
    ("LaTeX table of contents", "text/x-tex", ""),
    ("LaTeX document", "text/x-tex", ""),
    ("C++ source", "text/x-c++", ""),
    ("makefile script", "text/x-makefile", ""),
    ("LaTeX auxiliary file", "text/x-tex", ""),
    ("TeX document", "text/x-tex", ""),
    ("troff or preprocessor input", "text/troff", ""),
    (
        "BinHex binary text, version 4.0",
        "application/mac-binhex40",
        "hqx",
    ),
    ("LaTeX raw index file", "text/x-tex", ""),
    ("Java source", "text/x-java", ""),
    ("libtool library file", PLAIN, ""),
    ("libtool object file", PLAIN, ""),
    ("C source", "text/x-c", ""),
    ("BSD makefile script", "text/x-makefile", "/mk"),
    ("M4 macro processor script", "text/x-m4", ""),
    ("Perl POD document", PLAIN, ""),
    ("uuencoded or xxencoded text", PLAIN, ""),
    ("awk or perl script", PLAIN, ""),
    ("C declarations", "text/x-c", ""),
    ("exported SGML document", PLAIN, ""),
    ("Lisp/Scheme program", "text/x-lisp", ""),
    ("assembler source", "text/x-asm", ""),
    ("automake makefile script", "text/x-makefile", ""),
    ("Tcl script", PLAIN, ""),
    ("BibTeX text file", PLAIN, ""),
];
const AUTOCONF: usize = 1;
const GETTEXT: usize = 2;
const PERL: usize = 3;
const RUBY: usize = 4;
const HTML: usize = 6;
const PYTHON: usize = 8;
const C: usize = 22;
const BSD_MAKE: usize = 23;
const M4: usize = 24;
const UUENCODED: usize = 26;
const DECLARATIONS: usize = 28;
const ASSEMBLER: usize = 31;
const BIBTEX: usize = 34;

fn program(text: &[u8]) -> Vec<Kind> {
    let first = lines(text).next().unwrap_or_default();
    // Python takes a text at its start as documentation of the file.
    if text.starts_with(b"\"\"\"") {
        return vec![kind("Python script", PLAIN).end(Executable)];
    }
    // ANSI X3.9-1978 (FORTRAN 77), section 3.2.1, "Comment Line".
    if matches!(first, [b'C' | b'c', b' ' | b'\t', ..]) {
        return vec![kind("FORTRAN program", "text/x-fortran")];
    }
    if first.starts_with(b"@") && bibtex(first) {
        return vec![kind(LANGUAGES[BIBTEX].0, PLAIN)];
    }
    // "Sendmail Installation and Operation Guide": what comes before the macros
    // is thrown away.
    if first == b"divert(-1)" {
        let macros = lines(text).any(|line| after(line, "dnl").is_some());
        let mime = if macros { "text/x-m4" } else { PLAIN };
        return vec![kind("sendmail m4 text file", mime).end(Bare)];
    }
    let mut known = [false; LANGUAGES.len()];
    // What only several lines together show.
    let (mut entry, mut block) = (false, false);
    let [mut opened, mut tried, mut guarded] = [None; 3];
    let mut at = 0;
    let mut encoded = &b""[..];
    let mut alphabet = None;
    for (number, line) in lines(text).enumerate() {
        let bare = line.trim_ascii_start();
        let early = at < REACH;
        let near = |from: Option<usize>| from.is_some_and(|from| at - from < REACH);
        let before = known[UUENCODED];
        if early {
            language(line, at, number, &mut known);
        }
        if known[UUENCODED] && !before {
            encoded = string(&line[10..], 256);
        }
        if alphabet.is_none() && at + line.len() + 1 < text.len() {
            alphabet = full_line(line);
        }
        // Ruby ends with a word what Python ends with a smaller margin.
        let word = line.trim_ascii();
        if opened.is_none() && early && ruby_opening(bare) {
            opened = Some(at);
        }
        if word == b"end" && near(opened) {
            known[RUBY] = true;
        }
        if word == b"try:" {
            tried = tried.or(Some(at).filter(|&at| at < 4096));
        } else if near(tried)
            && (word == b"finally:" || bare.starts_with(b"except") && word.ends_with(b":"))
        {
            known[PYTHON] = true;
        }
        // The preprocessor of C asks for a name, and does something about it.
        let directive = line.strip_prefix(b"#").map(<[u8]>::trim_ascii_start);
        let directive = |words: &[&[u8]]| {
            let word = directive.and_then(name).map(|(word, _)| word);
            word.is_some_and(|word| words.contains(&word))
        };
        if near(guarded) && directive(&[b"define", b"endif", b"include"]) {
            known[C] = true;
        }
        if guarded.is_none() && early && directive(&[b"ifdef", b"ifndef"]) {
            guarded = Some(at);
        }
        // A catalog of messages has pairs of them.
        entry &= line.starts_with(b"msgstr ") || line.starts_with(b"\"");
        if entry && line.starts_with(b"msgstr ") {
            known[GETTEXT] = true;
        }
        entry |= at > 0 && line.starts_with(b"msgid ");
        // The body of main can start on the next line.
        block &= bare.is_empty() || bare.starts_with(b"{");
        if block && bare.starts_with(b"{") {
            known[C] = true;
        }
        block |= main_function(line) == Some(false);
        at += line.len() + 1;
    }
    // What is clear in one way and less so in another has two places.
    known[M4] &= !known[AUTOCONF];
    known[DECLARATIONS] &= !known[C];
    // An assembler has .include too, and other directives that make does not have.
    known[BSD_MAKE] &= !known[ASSEMBLER];
    // A page comes before the languages in it. If only a tag is first, and not the
    // page itself, it can be a template around one of the clearest ones.
    let start = opening(text);
    known[HTML] |= start == Some(true);
    let page = known[HTML]
        && match start {
            Some(true) => true,
            Some(false) => !known[GETTEXT] && !known[PERL] && !lines(text).any(module),
            None => false,
        };
    let others = (0..LANGUAGES.len()).filter(|&i| known[i] && !(page && i == HTML));
    let found = page.then_some(HTML).into_iter().chain(others);
    let kinds = found.map(|index| {
        let (words, mime, extensions) = LANGUAGES[match index {
            AUTOCONF => M4,
            DECLARATIONS => C,
            _ => index,
        }];
        let mut words = words.as_bytes().to_vec();
        if index == UUENCODED {
            if let Some(name) = alphabet {
                words = format!("{name} text").into_bytes();
            }
            words.extend(b", file name \"");
            words.extend(encoded);
            words.push(b'"');
        }
        let end = if index == PYTHON {
            Executable
        } else {
            End::Text
        };
        kind(words, mime).extensions(extensions).end(end)
    });
    kinds.collect()
}

/// The alphabet of a line that holds 45 bytes: POSIX uuencode, "Stdout", counts
/// from the space, and xxencode has the letters and digits.
fn full_line(line: &[u8]) -> Option<&'static str> {
    let (&count, rest) = line.split_first().filter(|_| line.len() == 61)?;
    let letters = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-');
    match count {
        b'M' if rest.iter().all(|b| (b' '..=b'`').contains(b)) => Some("uuencoded"),
        b'h' if rest.iter().all(letters) => Some("xxencoded"),
        _ => None,
    }
}

/// Oren Patashnik, "BibTeXing", section 3.1, "Entry Types".
fn bibtex(line: &[u8]) -> bool {
    [
        "@article{",
        "@book{",
        "@inbook{",
        "@incollection{",
        "@inproceedings{",
        "@manual{",
        "@misc{",
        "@phdthesis{",
        "@preamble{",
        "@techreport{",
        "@unpublished{",
    ]
    .iter()
    .any(|word| starts(line, word))
}

/// What follows the words that name a document type, if blanks set it apart.
fn doctype(text: &[u8]) -> Option<Option<&[u8]>> {
    const WORDS: &str = "<!doctype";
    let rest = starts(text, WORDS).then(|| &text[WORDS.len()..])?;
    let blank = rest.first().is_some_and(u8::is_ascii_whitespace);
    Some(blank.then(|| rest.trim_ascii_start()))
}
/// Whether these words say that a page follows.
fn page_type(text: &[u8]) -> bool {
    doctype(text)
        .flatten()
        .is_some_and(|name| starts(name, "html"))
}

/// Whether a page starts here, after blanks and comments, or at least a tag.
fn opening(text: &[u8]) -> Option<bool> {
    let mut rest = text.trim_ascii_start();
    while let Some(comment) = rest.strip_prefix(b"<!--") {
        let end = comment.windows(3).position(|part| part == b"-->")?;
        rest = comment[end + 3..].trim_ascii_start();
    }
    let page = page_type(rest) || starts(rest, "<html");
    let tag = rest.first() == Some(&b'<') && rest.get(1).is_some_and(u8::is_ascii_alphabetic);
    (page || tag).then_some(page)
}

/// ECMA-262, "Modules", and those of Node.js: a line that takes or gives a name.
fn module(line: &[u8]) -> bool {
    let declared = ["const", "let", "var"]
        .iter()
        .find_map(|word| after(line, word));
    line.starts_with(b"module.exports ")
        || line.starts_with(b"module.exports=")
        || declared.is_some_and(|rest| has(rest, "= require('") || has(rest, "= require(\""))
        || after(line, "export").is_some_and(|rest| {
            let word = name(rest).map_or(&b""[..], |(word, _)| word);
            matches!(word, b"default" | b"const" | b"function" | b"class")
        })
        || after(line, "import").is_some_and(|rest| has(rest, " from '") || has(rest, " from \""))
}

/// The start of a class, a module, or a method.
fn ruby_opening(line: &[u8]) -> bool {
    let of = |word| after(line, word);
    of("def").is_some_and(|rest| name(rest).is_some())
        || of("class")
            .or_else(|| of("module"))
            .is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_uppercase))
}

/// `main` with its parameters in brackets, and whether its body follows.
fn main_function(line: &[u8]) -> Option<bool> {
    let at = line.windows(4).position(|word| word == b"main")?;
    let rest = line[at + 4..].trim_ascii_start().strip_prefix(b"(")?;
    let end = rest.iter().position(|&b| b == b')')?;
    let rest = rest[end + 1..].trim_ascii();
    (rest.is_empty() || rest.starts_with(b"{")).then_some(!rest.is_empty())
}

/// What one line says. Each group names the manual that has the words.
fn language(line: &[u8], at: usize, number: usize, known: &mut [bool]) {
    let bare = line.trim_ascii_start();
    let begins = |words: &[&str]| words.iter().any(|w| line.starts_with(w.as_bytes()));
    let mut say = |name: &str| {
        let index = LANGUAGES.iter().position(|(words, ..)| *words == name);
        known[index.expect("each name is in the list")] = true;
    };

    // The Ruby and Perl documentation.
    if let Some(rest) = bare.strip_prefix(b"require") {
        let path = |b: &u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'.' | b'/');
        let file = rest.get(1..).and_then(|rest| rest.strip_prefix(b"'"));
        let end = |file: &[u8]| {
            file.iter()
                .position(|b| !path(b))
                .map(|end| (end, file[end]))
        };
        if matches!(rest.first(), Some(b' ' | b'\t'))
            && file
                .and_then(end)
                .is_some_and(|(end, b)| end > 0 && b == b'\'')
        {
            say("Ruby script");
        }
    }
    if let Some(rest) = after(line, "package") {
        let part = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':');
        let digit = |b: &u8| b.is_ascii_digit() || matches!(b, b'.' | b'v');
        let end = rest.iter().position(|b| !part(b)).unwrap_or(rest.len());
        let version = rest[end..].trim_ascii_start();
        let version = &version[version.iter().take_while(|b| digit(b)).count()..];
        if end > 0 && version.trim_ascii_start().starts_with(b";") {
            say("Perl5 module source");
        }
    }
    // perlrun(1): the shell gives a script to perl with this, where a system does not know
    // the line that starts with #!.
    let exec = line
        .windows(5)
        .enumerate()
        .filter(|(_, word)| *word == b"eval ");
    let mut called = exec.filter_map(|(at, _)| {
        let rest = line[at + 5..].trim_ascii_start();
        let rest = rest.strip_prefix(b"'").or(rest.strip_prefix(b"\""))?;
        let words = rest.strip_prefix(b"exec ")?.trim_ascii_start();
        words.split(|&b| b == b' ').next()
    });
    if called.any(|name| {
        name.rsplit(|&b| b == b'/')
            .next()
            .is_some_and(|n| n.starts_with(b"perl"))
    }) {
        say("Perl script");
    }
    if at < 1024 && begins(&["=pod", "=head1", "=head2", "=encoding"]) {
        say("Perl POD document");
    }
    if at < 4096 && starts(bare, "BEGIN") && bare[5..].trim_ascii_start().starts_with(b"{") {
        say("awk or perl script");
    }

    // ECMA-262 for JavaScript, with the module system of Node.js.
    let strict = [b"\"use strict\"", b"'use strict'"];
    if strict.iter().any(|word| bare.starts_with(&word[..]))
        || has(line, "(function(")
        || has(line, "(function ")
        || has(line, "typeof ") && has(line, " === ")
        || module(line)
    {
        say("JavaScript source");
    }

    // The HTML Living Standard, section 4, and ISO 8879 (SGML).
    if at < 4096 && has(line, "<") {
        let tags = [
            "<html", "<head", "<title", "<script", "<style", "<table", "<a href=",
        ];
        let mut parts = (0..line.len()).filter(|&i| line[i] == b'<');
        let tag = |rest: &[u8]| {
            tags.iter().any(|tag| {
                let next = rest.get(tag.len());
                starts(rest, tag)
                    && (*tag == "<a href=" || matches!(next, None | Some(b' ' | b'\t' | b'>')))
            }) || page_type(rest)
        };
        if parts.any(|i| tag(&line[i..])) {
            say("HTML document");
        } else if has(line, "<!--") || (0..line.len()).any(|i| doctype(&line[i..]).is_some()) {
            say("exported SGML document");
        }
    }

    // The Python Language Reference, sections 7 and 8.
    let python = after(line, "from").is_some_and(|rest| {
        let end = rest.iter().position(|b| matches!(b, b' ' | b'\t'));
        end.is_some_and(|end| after(rest[end..].trim_ascii_start(), "import").is_some())
    }) || after(line, "import").is_some_and(|rest| {
        // A short name of one letter. English has longer words there.
        let short = name(rest).and_then(|(_, rest)| after(rest.trim_ascii_start(), "as"));
        short.is_some_and(|short| matches!(short.trim_ascii(), [b] if b.is_ascii_alphabetic()))
    }) || after(bare, "def").is_some_and(|rest| heading(rest, b",_*", false))
        || after(line, "class").is_some_and(|rest| heading(rest, b",_.", true))
        || bare.starts_with(b"if __name__") && has(line, "__main__");
    if python {
        say("Python script");
    }

    // The C standard, ISO/IEC 9899, and the C++ standard, ISO/IEC 14882.
    if begins(&["#import"]) {
        say("Objective-C source");
    }
    let follows = |word| after(bare, word);
    let brace = |rest: &[u8]| {
        name(rest).is_some_and(|(_, rest)| {
            let rest = rest.trim_ascii_start();
            rest.starts_with(b"{") && has(rest, "}")
        })
    };
    let label = bare.trim_ascii_end();
    if bare
        .strip_prefix(b"template")
        .is_some_and(|rest| rest.trim_ascii_start().starts_with(b"<"))
        || line.trim_ascii_end() == b"using namespace std;"
        || follows("class").is_some_and(brace)
        || follows("virtual").is_some_and(|rest| has(rest, ";"))
        || matches!(label, b"public:" | b"private:" | b"protected:")
        || after(line, "namespace").is_some_and(|rest| {
            name(rest).is_some_and(|(_, rest)| rest.trim_ascii_start().starts_with(b"{"))
        })
    {
        say("C++ source");
    }
    let pointer = |word: &str| {
        let rest = bare.strip_prefix(word.as_bytes())?.trim_ascii_start();
        name(rest.strip_prefix(b"*")?.trim_ascii_start())
    };
    if begins(&["#include"])
        || main_function(line) == Some(true)
        || after(line, "union").is_some_and(|rest| !rest.is_empty())
    {
        say("C source");
    }
    if begins(&["#pragma"])
        || follows("extern").is_some_and(|rest| !rest.is_empty())
        || after(line, "struct").is_some_and(|rest| !rest.is_empty())
        || ["char", "double", "float"]
            .iter()
            .any(|word| pointer(word).is_some())
            && has(line, ";")
    {
        say("C declarations");
    }

    // The Java Language Specification, sections 7.5 and 12.1.4.
    if after(line, "import").is_some_and(|rest| has(rest, ";"))
        || has(line, "public static void main(")
    {
        say("Java source");
    }

    // The GNU make and Automake manuals.
    if number < 100 {
        if begins(&["CFLAGS", "LDFLAGS", "VPATH", "all:", ".PRECIOUS"]) {
            say("makefile script");
        }
        // make(1) of BSD.
        if begins(&[".BEGIN", ".include"]) {
            say("BSD makefile script");
        }
        if after(line, "SUBDIRS").is_some_and(|rest| rest.starts_with(b"=")) {
            say("automake makefile script");
        }
    }
    // The GNU M4 and Autoconf manuals.
    if after(line, "dnl").is_some_and(|rest| !rest.is_empty()) {
        say("M4 macro processor script");
    }
    if begins(&["AC_DEFUN(["]) {
        say("Autoconf macros");
    }
    // The GNU Libtool manual, "Using libtool": the first lines of its files.
    if let Some(rest) = line.strip_prefix(b"# ") {
        for (words, name) in [
            (" - a libtool library file", "libtool library file"),
            (" - a libtool object file", "libtool object file"),
        ] {
            if has(rest, words) {
                say(name);
            }
        }
    }

    // Leslie Lamport, "LaTeX: A Document Preparation System", and "The TeXbook".
    if at < 4096 && has(line, "\\") {
        for (command, name) in [
            ("\\documentclass", "LaTeX 2e document"),
            ("\\contentsline", "LaTeX table of contents"),
            ("\\begin", "LaTeX document"),
            ("\\section", "LaTeX document"),
            ("\\chapter{", "LaTeX document"),
            ("\\setlength", "LaTeX document"),
            ("\\documentstyle", "LaTeX document"),
            ("\\relax", "LaTeX auxiliary file"),
            ("\\input", "TeX document"),
            ("\\indexentry", "LaTeX raw index file"),
        ] {
            if has(line, command) {
                say(name);
            }
        }
        // groff(7), "Request short reference", and the macros of man(7), mdoc(7),
        // and groff_ms(7).
        if begins(&[".\\\"", "'\\\""]) {
            say("troff or preprocessor input");
        }
    }
    if at < 4096 && line.first() == Some(&b'.') {
        let macros = [
            "TH", "SH", "PP", "so", "de", "ds", "nr", "if", "ie", "tr", "TL", "LP", "AB", "Dd",
            "Dt",
        ];
        let known = |m: &&str| {
            line[1..]
                .strip_prefix(m.as_bytes())
                .is_some_and(|rest| matches!(rest.first(), None | Some(b' ' | b'\t')))
        };
        if macros.iter().any(|m| known(m)) {
            say("troff or preprocessor input");
        }
    }

    // The GNU Emacs Lisp Reference Manual, and the GNU as manual, "Assembler
    // Directives".
    if at < 4096 && begins(&["(defun ", "(setq ", "(defvar ", "(autoload "]) {
        say("Lisp/Scheme program");
    }
    if bare.first() == Some(&b'.') {
        let directives = ["text", "file", "globl", "byte", "asciz", "ascii"];
        let known = name(&bare[1..]).is_some_and(|(name, rest)| {
            directives.iter().any(|d| d.as_bytes() == name)
                && matches!(rest.first(), None | Some(b' ' | b'\t'))
        });
        if known {
            say("assembler source");
        }
    }
    if after(line, "package").is_some_and(|rest| after(rest, "require").is_some()) {
        say("Tcl script");
    }

    // POSIX uuencode, "Stdout", and RFC 1741 section 1, "BinHex 4.0".
    if at < 1024 {
        let mode = line.strip_prefix(b"begin ").and_then(|rest| rest.get(..4));
        if mode.is_some_and(|m| m[3] == b' ' && m[..3].iter().all(|b| matches!(b, b'0'..=b'7')))
            && line.len() > 10
        {
            say("uuencoded or xxencoded text");
        }
        if has(line, "(This file must be converted with BinHex 4") {
            say("BinHex binary text, version 4.0");
        }
    }
}

/// A name, its parameters in brackets when it has any, and a colon that ends
/// the line. A class can do without the brackets.
fn heading(rest: &[u8], marks: &[u8], bare: bool) -> bool {
    let Some((_, rest)) = name(rest) else {
        return false;
    };
    let rest = rest.trim_ascii_end();
    if bare && rest == b":" {
        return true;
    }
    let inside = rest.strip_prefix(b"(").and_then(|r| r.strip_suffix(b"):"));
    inside.is_some_and(|inside| {
        inside
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b' ' || marks.contains(b))
    })
}
