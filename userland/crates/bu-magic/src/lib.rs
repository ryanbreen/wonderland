//! Identify a listed set of file formats by their published layouts. Each rule
//! names its specification. They are listed in docs/file-formats.md. Other input
//! is text or `data`. Pattern files of the caller can take the place of the list.
#![forbid(unsafe_code)]
mod archive;
mod color;
mod compound;
mod data;
mod database;
mod disk;
mod elf;
mod font;
mod image;
mod key;
mod language;
mod macho;
mod office;
mod pack;
mod past;
pub mod patterns;
mod pdf;
mod pe;
mod picture;
mod program;
mod script;
mod sound;
mod system;
mod text;
mod video;
mod windows;

use patterns::{Options, Patterns};
use std::{borrow::Cow, io};

/// Writes formatted text at the end of a list of bytes.
macro_rules! say {
    ($text:expr, $($words:tt)+) => {{
        use std::io::Write as _;
        write!($text, $($words)+).expect("a list of bytes takes any text")
    }};
}
pub(crate) use say;

/// How much of an input the tests may look at.
#[derive(Clone, Debug)]
pub struct Limits {
    pub bytes: usize,
    pub encoding: usize,
    pub elf_notes: usize,
    pub elf_phnum: usize,
    pub elf_shnum: usize,
    pub elf_shsize: u64,
    pub patterns: patterns::Bounds,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 7 << 20,
            encoding: 1 << 16,
            elf_notes: 256,
            elf_phnum: 2048,
            elf_shnum: 32768,
            elf_shsize: 128 << 20,
            patterns: patterns::Bounds::default(),
        }
    }
}

/// The groups of tests that a caller can turn off.
#[derive(Clone, Copy, Debug)]
pub struct Tests {
    pub formats: bool,
    pub elf_details: bool,
    pub tar: bool,
    pub text: bool,
    pub json: bool,
    /// The records of a magnetic tape, in the form of SIMH.
    pub tapes: bool,
    pub csv: bool,
    /// The properties of an OLE 2 compound document. Without this, only the
    /// container is described.
    pub compound: bool,
    /// Every answer is wanted, and not only the best one.
    pub all: bool,
    /// Without this, a script is named but its text is not described, and no
    /// character set is.
    pub encoding: bool,
}
impl Default for Tests {
    fn default() -> Self {
        Self {
            formats: true,
            elf_details: true,
            tar: true,
            text: true,
            json: true,
            tapes: true,
            csv: true,
            compound: true,
            all: false,
            encoding: true,
        }
    }
}

/// The formats here and their MIME types, in the order they are tried. Groups are
/// spelled out in docs/file-formats.md.
pub const FORMATS: &[(&str, &str)] = &[
    ("tar", "application/x-tar"),
    ("JSON", "application/json"),
    ("SIMH tapes", "application/SIMH-tape-data"),
    ("CSV", "text/csv"),
    ("compound documents", "application/x-ole-storage"),
    ("ELF", "application/x-executable"),
    ("Mach-O", "application/x-mach-binary"),
    ("PNG", "image/png"),
    ("JPEG", "image/jpeg"),
    ("GIF", "image/gif"),
    ("PDF", "application/pdf"),
    ("ZIP, and documents and packages in it", "application/zip"),
    ("gzip", "application/gzip"),
    ("bzip2", "application/x-bzip2"),
    ("xz", "application/x-xz"),
    ("Zstandard", "application/zstd"),
    ("cpio", "application/x-cpio"),
    ("PE", "application/vnd.microsoft.portable-executable"),
    ("other office files", "application/*"),
    ("other pictures", "image/*"),
    ("video", "video/*"),
    ("sound", "audio/*"),
    ("other archives and packages", "application/*"),
    ("databases and tables", "application/*"),
    ("files of Windows and its programs", "application/*"),
    ("compiled programs without a processor", "application/*"),
    ("fonts", "font/*"),
    ("disk images and file systems", "application/octet-stream"),
    ("keys and certificates", "application/*"),
    ("files of old computers and consoles", "application/*"),
    ("COFF", "application/x-coff"),
    ("fax pages", "image/g3fax"),
    ("#! scripts", "text/x-shellscript"),
    ("languages", "text/*"),
    ("text", "text/plain"),
];

type ReadAt<'a> = dyn Fn(u64, &mut [u8]) -> io::Result<()> + 'a;

/// The start of a file, and a way to reach the rest when there is one.
pub struct Input<'a> {
    pub head: &'a [u8],
    /// The whole length, when it is known.
    pub size: Option<u64>,
    /// Fill the buffer from an offset. Streams have no such access.
    pub read_at: Option<&'a ReadAt<'a>>,
    /// The file may be run. This tells a program from a library if the tables
    /// of an ELF file are not read.
    pub executable: bool,
}
impl Input<'_> {
    /// Gives bytes only if the whole range is there and can be read.
    fn slice(&self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let end = offset.checked_add(len as u64)?;
        if end <= self.head.len() as u64 {
            return Some(self.head[offset as usize..end as usize].to_vec());
        }
        if self.size.is_none_or(|size| end > size) {
            return None;
        }
        let mut bytes = vec![0; len];
        (self.read_at?)(offset, &mut bytes).ok()?;
        Some(bytes)
    }
}

/// One thing that a file is. The description holds the file's own bytes, so
/// the caller escapes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub description: Vec<u8>,
    pub mime: Cow<'static, [u8]>,
    pub extensions: Cow<'static, [u8]>,
    /// The creator and type codes of classic Mac OS, or an empty string.
    pub apple: Cow<'static, [u8]>,
}
impl Match {
    fn new(description: impl Into<Vec<u8>>, mime: &'static str) -> Self {
        Self {
            description: description.into(),
            mime: match mime {
                "" => DATA,
                _ => mime,
            }
            .as_bytes()
            .into(),
            extensions: Cow::default(),
            apple: Cow::default(),
        }
    }
    fn extensions(mut self, extensions: &'static str) -> Self {
        self.extensions = extensions.as_bytes().into();
        self
    }
    fn apple(mut self, apple: &'static str) -> Self {
        self.apple = apple.as_bytes().into();
        self
    }
}

/// The MIME type of what has none.
const DATA: &str = "application/octet-stream";

/// A format that is told by bytes at one place: the offset, the bytes, the
/// description, the MIME type (or nothing), and the extensions.
type Sign = (
    usize,
    &'static [u8],
    &'static str,
    &'static str,
    &'static str,
);
fn signed(head: &[u8], signs: &[Sign]) -> Option<Match> {
    let found = signs.iter().find(|(offset, bytes, ..)| {
        head.get(*offset..)
            .is_some_and(|rest| rest.starts_with(bytes))
    });
    let &(_, _, text, mime, extensions) = found?;
    Some(Match::new(text, mime).extensions(extensions))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// The best answer, then the others that also hold.
    pub matches: Vec<Match>,
    pub charset: &'static str,
    /// Only the text test recognized the input.
    pub plain_text: bool,
}

/// Whether these bytes are text in a character set that the text test knows.
pub fn readable(head: &[u8]) -> bool {
    let most = Limits::default().encoding;
    text::classify(&head[..head.len().min(most)], head.len() >= most).is_some()
}

pub fn identify(input: &Input, tests: Tests, limits: &Limits) -> Report {
    let head = input.head;
    let sample = &head[..head.len().min(limits.encoding)];
    let cut = head.len() >= limits.bytes.min(limits.encoding);
    let text = text::classify(sample, cut);
    let mut report = Report {
        matches: Vec::new(),
        charset: text
            .as_ref()
            .filter(|_| tests.encoding)
            .map_or("binary", |text| text.charset()),
        plain_text: false,
    };
    if head.is_empty() {
        report.matches = vec![Match::new("empty", "application/x-empty")];
        return report;
    }
    if head.len() == 1 {
        report.charset = "binary";
        report.matches = vec![Match::new("very short file (no magic)", DATA)];
        return report;
    }
    let readable = text.as_ref();
    let found = &mut report.matches;
    if tests.tar {
        found.extend(pack::tar(head));
    }
    if tests.json && found.is_empty() {
        found.extend(readable.and_then(|text| language::objects(head, text)));
    }
    if tests.tapes && found.is_empty() {
        found.extend(past::reel(head));
    }
    if tests.csv && tests.encoding && found.is_empty() {
        found.extend(readable.and_then(|text| language::fields(head, text)));
    }
    if tests.compound && found.is_empty() {
        found.extend(compound::identify(input));
    }
    if tests.formats && found.is_empty() {
        found.extend(format(input, tests, limits, readable));
    }
    // Zeros fill up a file only where nothing else follows them.
    let ends = head[sample.len()..].iter().all(|&b| b == 0);
    // What has no type of its own is text when it can be read.
    if let Some(only) = found.first_mut() {
        let plain = || text.is_some() || ends && text::padded(sample, cut).is_some();
        if tests.text && only.mime == DATA.as_bytes() && plain() {
            only.mime = b"text/plain"[..].into();
        }
        if !tests.all {
            code(only);
            return report;
        }
        // A document is in a container, which has an answer too.
        if tests.compound && tests.formats {
            found.extend(compound::container(input));
        }
    }
    // The other answers are about readable text, and end with its characters.
    let words = text.as_ref().filter(|_| tests.encoding);
    let mut kinds = Vec::new();
    if tests.formats && (found.is_empty() || tests.text && text.is_some()) {
        kinds = script::identify(head, words.is_some());
        // An interpreter without a name of its own says less than the text.
        let general = kinds.pop();
        if let Some(text) = &text {
            kinds.extend(language::written(head, text));
        }
        kinds.extend(general);
        language::changes_first(&mut kinds);
        kinds.retain(|kind| match kind.end {
            language::Bare => true,
            _ if !tests.encoding && AFTER.iter().any(|word| kind.text.starts_with(word)) => false,
            _ => tests.text,
        });
    }
    if !tests.all {
        kinds.truncate(1);
    }
    let text = text.or_else(|| text::padded(sample, cut).filter(|_| ends));
    let text = text.filter(|_| tests.text);
    let last = kinds.len().wrapping_sub(1);
    let first = found.is_empty();
    for (i, kind) in kinds.into_iter().enumerate() {
        let mut words = kind.text;
        let executable = kind.end == language::Executable;
        match &text {
            _ if kind.end == language::Bare => {}
            Some(text) if i == last => say!(words, ", {}", text.describe(executable)),
            _ if executable => words.extend(b" text executable"),
            _ if words.starts_with(language::CHANGES) => {}
            _ => words.extend(b" text"),
        }
        let mut answer = Match::new(words, kind.mime).extensions(kind.extensions);
        // Of the types, only the best one is shown.
        if i > 0 || !first {
            answer.mime = Cow::default();
        }
        found.push(answer);
    }
    match text {
        Some(text) if first && last == usize::MAX => {
            report.plain_text = true;
            found.push(Match::new(text.describe(false), "text/plain"));
        }
        // The text by itself comes last, and here has a type but no more words.
        Some(text) if tests.all => {
            let words = match last {
                usize::MAX => format!(", {}", text.describe(false)),
                _ => String::new(),
            };
            found.push(Match::new(words, "text/plain"));
        }
        _ if found.is_empty() || tests.all && last == usize::MAX => {
            found.push(Match::new("data", DATA));
        }
        _ => {}
    }
    code(&mut found[0]);
    // The same type is said once.
    for i in (1..found.len()).rev() {
        if found[i].mime == found[i - 1].mime {
            found[i].mime = Cow::default();
        }
    }
    report
}

/// Fills in the codes of what has some.
fn code(found: &mut Match) {
    if !found.apple.is_empty() {
        return;
    }
    let of = |start: &str| {
        found.description.starts_with(start.as_bytes())
            || found.extensions.split(|&b| b == b'/').next() == Some(start.as_bytes())
    };
    let code = APPLE.iter().find(|(start, _)| of(start));
    found.apple = code.map_or("", |(_, code)| code).as_bytes().into();
}

/// The kinds of text that are told only after its characters are known.
const AFTER: [&[u8]; 12] = [
    b"MIME entity",
    b"text/",
    b"multipart/",
    b"news",
    b"old news",
    b"RFC 822 mail",
    b"SMTP mail",
    b"HTML document",
    b"exported SGML document",
    b"XHTML document",
    b"XML ",
    b"DOS batch file",
];

/// The creator and type of classic Mac OS for what has them, by the start of the
/// description or the first extension. "????" is any creator.
const APPLE: [(&str, &str); 20] = [
    ("StuffIt Archive", "SIT!SIT!"),
    ("compress'd data", "LZIVZIVU"),
    ("TrueType Font data", "????tfil"),
    ("Rich Text Format data", "????RTF"),
    ("PostScript document text", "ASPSTEXT"),
    ("PC bitmap, Windows 3.x", "????BMPp"),
    ("Adobe Photoshop Image", "????8BPS"),
    ("SGI image data", "????.SGI"),
    ("Targa image data", "????TPIC"),
    ("BinHex binary text", "BNHQTEXT"),
    ("Emacs", "EMAxTEXT"),
    ("vCard visiting card", "????vCrd"),
    ("iCalendar calendar file", "????iCal"),
    ("Adaptive Multi-Rate Codec (W", "????amrw"),
    ("Adaptive Multi-Rate Codec", "????amr "),
    ("doc", "MSWDWDBN"),
    ("xls", "????XLS9"),
    ("ppt", "????PPT3"),
    ("wps", "????AWWP"),
    ("cnt", "????TEXT"),
];

/// The formats with a place of their own in the bytes.
fn format(
    input: &Input,
    tests: Tests,
    limits: &Limits,
    text: Option<&text::Text>,
) -> Option<Match> {
    let head = input.head;
    // Only the parts of an ELF file, which have their own limits, the size at the
    // end of a gzip file, and the directory and properties of a compound document
    // are read from beyond the head.
    let start = &Input {
        read_at: None,
        ..*input
    };
    // Signatures come first. A COFF object lacks one, so it is tried last.
    pack::tar_magic(head)
        .or_else(|| {
            let order = match text::utf32_mark(head)? {
                true => "little",
                false => "big",
            };
            let words = format!("Unicode text, UTF-32, {order}-endian");
            Some(Match::new(words, DATA))
        })
        .or_else(|| elf::identify(input, tests.elf_details, limits))
        .or_else(|| macho::identify(start))
        .or_else(|| image::png(head))
        .or_else(|| image::jpeg(head))
        .or_else(|| image::gif(head))
        .or_else(|| pdf::identify(head))
        .or_else(|| pack::zip(start))
        .or_else(|| pack::gzip(input))
        .or_else(|| pack::bzip2(head))
        .or_else(|| pack::xz(head))
        .or_else(|| pack::zstd(head))
        .or_else(|| pack::cpio(head))
        .or_else(|| pe::image(start))
        .or_else(|| pe::bare(head))
        .or_else(|| compound::container(input))
        .or_else(|| office::identify(head))
        .or_else(|| picture::identify(head))
        .or_else(|| color::identify(head))
        .or_else(|| video::identify(head))
        .or_else(|| sound::identify(head))
        .or_else(|| archive::identify(head))
        .or_else(|| database::identify(head))
        .or_else(|| system::identify(head))
        .or_else(|| data::identify(start))
        .or_else(|| windows::identify(start))
        .or_else(|| program::identify(head))
        .or_else(|| font::identify(head))
        .or_else(|| disk::identify(head))
        .or_else(|| key::identify(head))
        .or_else(|| past::identify(start))
        .or_else(|| pe::object(start))
        .or_else(|| picture::guess(head))
        .or_else(|| past::fax(head))
        .or_else(|| language::print_job(head, text.is_some()))
        .or_else(|| pack::zip_behind(start, text.is_some()))
        .or_else(|| archive::zlib(head).filter(|_| text.is_none()))
        .or_else(|| language::marked(head, text?))
        .or_else(|| pe::command(head).filter(|_| text.is_none()))
}

/// The same with the caller's patterns in place of the formats here. An answer
/// is what `search` wants, so a match can lack the others. An error is a text to
/// show in place of an answer.
pub fn identify_with(
    sets: &[Patterns],
    search: &Options,
    input: &Input,
    tests: Tests,
    limits: &Limits,
) -> Result<Report, Vec<u8>> {
    if input.head.len() < 2 {
        return Ok(identify(input, tests, limits));
    }
    let sample = &input.head[..input.head.len().min(limits.encoding)];
    let cut = input.head.len() >= limits.bytes.min(limits.encoding);
    let text = text::classify(sample, cut);
    let mut matches = Vec::new();
    if tests.tar {
        matches.extend(pack::tar(input.head));
    }
    let search = &Options {
        readable: text.is_some(),
        ..*search
    };
    let find = |text: Option<&[u8]>| {
        let sets = if tests.formats { sets } else { &[] };
        let mut answers = patterns::search(sets, input, text, search)?;
        answers.retain(search.wanted);
        Ok::<_, Vec<u8>>(answers.into_iter().map(|found| Match {
            description: found.description,
            mime: found.mime.into(),
            extensions: found.extensions.into(),
            apple: found.apple.into(),
        }))
    };
    if matches.is_empty() || search.all {
        let start = matches.len();
        matches.extend(find(None)?);
        if let Some(first) = matches.get_mut(start).filter(|_| tests.elf_details) {
            let details = elf::details(input, limits).unwrap_or_default();
            first.description.extend(details);
        }
    }
    let mut plain_text = false;
    if matches.is_empty() || search.all {
        if let Some(text) = text.as_ref().filter(|_| tests.text) {
            let before = matches.len();
            matches.extend(find(Some(&text.decode(input.head)))?);
            plain_text = matches.is_empty();
            let words = text.describe(false);
            let mut own = Match::new(words.clone(), "text/plain");
            if let Some(last) = matches[before..].last_mut() {
                // "Foo script text executable" and "ASCII text" say it once.
                let said = &mut last.description;
                let executable = said.ends_with(b" text executable");
                let extra: &[u8] = if executable {
                    b" text executable"
                } else {
                    b" text"
                };
                let kept = said.strip_suffix(extra).unwrap_or(said).len();
                said.truncate(kept);
                said.extend(format!(", {}", text.describe(executable)).bytes());
            } else if before > 0 {
                own.description = format!(", {words}").into_bytes();
            }
            if matches.len() == before || search.kinds {
                matches.push(own);
            }
        } else {
            matches.push(Match::new("data", "application/octet-stream"));
        }
    }
    let encoding = text.as_ref().filter(|_| tests.encoding);
    Ok(Report {
        matches,
        charset: encoding.map_or("binary", |text| text.charset()),
        plain_text,
    })
}

// Integers at fixed offsets. A field has to end within the bytes.
fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..)?.first_chunk().copied()
}
fn le16(bytes: &[u8], offset: usize) -> Option<u16> {
    field(bytes, offset).map(u16::from_le_bytes)
}
fn le32(bytes: &[u8], offset: usize) -> Option<u32> {
    field(bytes, offset).map(u32::from_le_bytes)
}
fn le64(bytes: &[u8], offset: usize) -> Option<u64> {
    field(bytes, offset).map(u64::from_le_bytes)
}
fn be16(bytes: &[u8], offset: usize) -> Option<u16> {
    field(bytes, offset).map(u16::from_be_bytes)
}
fn be32(bytes: &[u8], offset: usize) -> Option<u32> {
    field(bytes, offset).map(u32::from_be_bytes)
}
fn be64(bytes: &[u8], offset: usize) -> Option<u64> {
    field(bytes, offset).map(u64::from_be_bytes)
}

/// The bytes up to a NUL or the end of the line, and at most `most` of them.
fn string(bytes: &[u8], most: usize) -> &[u8] {
    let end = bytes.iter().take(most).position(|&b| b == 0 || b == b'\n');
    &bytes[..end.unwrap_or(most.min(bytes.len()))]
}

/// A number as printf's `%#x` writes it, which leaves 0 bare.
fn hex(n: impl Into<u64>) -> String {
    match n.into() {
        0 => "0".into(),
        n => format!("{n:#x}"),
    }
}

/// Unix time in UTC, as in `Sun Sep 13 12:26:40 2020`.
fn date(seconds: u32) -> String {
    bu_time::Timestamp::new(seconds.into(), 0)
        .and_then(|time| bu_time::Zone::utc().format(time, "%a %b %e %H:%M:%S %Y"))
        .expect("a 32-bit time is within the calendar")
}
