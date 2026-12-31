//! Files that go with a message: how they are written into one, and how they are saved from one.
use crate::{
    mime::{to_base64, Part},
    text::harmless,
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The types of files by the ends of their names. The first name of a type is the one for a part without a name.
const KINDS: &[(&str, &str)] = &[
    ("txt", "text/plain"),
    ("log", "text/plain"),
    ("md", "text/markdown"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("css", "text/css"),
    ("csv", "text/csv"),
    ("ics", "text/calendar"),
    ("vcf", "text/vcard"),
    ("diff", "text/x-diff"),
    ("patch", "text/x-diff"),
    ("json", "application/json"),
    ("xml", "application/xml"),
    ("pdf", "application/pdf"),
    ("ps", "application/postscript"),
    ("rtf", "application/rtf"),
    ("zip", "application/zip"),
    ("gz", "application/gzip"),
    ("tgz", "application/gzip"),
    ("bz2", "application/x-bzip2"),
    ("xz", "application/x-xz"),
    ("zst", "application/zstd"),
    ("tar", "application/x-tar"),
    ("doc", "application/msword"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xls", "application/vnd.ms-excel"),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("ppt", "application/vnd.ms-powerpoint"),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("epub", "application/epub+zip"),
    ("asc", "application/pgp-signature"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("tiff", "image/tiff"),
    ("bmp", "image/bmp"),
    ("mp3", "audio/mpeg"),
    ("ogg", "audio/ogg"),
    ("flac", "audio/flac"),
    ("wav", "audio/wav"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("eml", "message/rfc822"),
];
pub fn ending(kind: &str) -> String {
    KINDS.iter().find(|(_, known)| *known == kind).map_or_else(String::new, |(end, _)| format!(".{end}"))
}

/// A file that is sent with a message.
#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    kind: &'static str,
    content: Vec<u8>,
}
impl Attachment {
    pub fn read(path: &Path) -> io::Result<Self> {
        let content = fs::read(path)?;
        let name = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let end = name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase()).unwrap_or_default();
        let known = KINDS.iter().find(|(known, _)| *known == end).map(|(_, kind)| *kind);
        let is_text = std::str::from_utf8(&content).is_ok_and(|text| !text.contains(|c: char| c.is_control() && !"\t\n\r\x0c".contains(c)));
        let kind = match known {
            // A message has to be in the message as it is, which a line that is too long does not allow.
            Some("message/rfc822") | None if is_text => "text/plain",
            Some("message/rfc822") | None => "application/octet-stream",
            Some(kind) => kind,
        };
        Ok(Self { name, kind, content })
    }
    pub fn told(&self) -> String {
        let size = self.content.len();
        format!("{} ({}, {size} byte{})", String::from_utf8_lossy(&harmless(self.name.as_bytes())), self.kind, if size == 1 { "" } else { "s" })
    }
    /// Write it as a part of a message.
    fn put(&self, out: &mut Vec<u8>) {
        let mut set = "";
        if self.kind.starts_with("text/") && !self.content.is_ascii() && std::str::from_utf8(&self.content).is_ok() {
            set = "; charset=\"UTF-8\"";
        }
        let name = if self.name.bytes().all(|c| matches!(c, b' '..=b'~')) {
            format!("filename=\"{}\"", self.name.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            // RFC 2231.
            let coded = self.name.bytes().map(|c| match c {
                c if c.is_ascii_alphanumeric() || b"-._~".contains(&c) => char::from(c).to_string(),
                c => format!("%{c:02X}"),
            });
            format!("filename*=UTF-8''{}", coded.collect::<String>())
        };
        let head = format!("Content-Type: {}{set}\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment; {name}\n\n", self.kind);
        out.extend(head.bytes());
        // A line of 76 characters has 57 bytes.
        for line in self.content.chunks(57) {
            out.extend(to_base64(line).bytes());
            out.push(b'\n');
        }
    }
}
/// The body of a message that has this text, with the header of its part, and these files.
pub fn joined(text: &[u8], files: &[Attachment], boundary: &str) -> Vec<u8> {
    let size: usize = files.iter().map(|file| file.content.len() / 56 * 78 + 1000).sum();
    let mut out = Vec::with_capacity(text.len() + size);
    out.extend(b"This is a message with several parts in MIME format.\n");
    let begin = |out: &mut Vec<u8>| out.extend(format!("\n--{boundary}\n").bytes());
    begin(&mut out);
    out.extend_from_slice(text);
    for file in files {
        begin(&mut out);
        file.put(&mut out);
    }
    out.extend(format!("\n--{boundary}--\n").bytes());
    out
}

/// Save a part in a folder, never over a file that is there. The answer is the name that it got.
pub fn save(part: &Part, folder: &Path) -> io::Result<PathBuf> {
    let name = part.file_name();
    let (stem, end) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (&name[..], ""),
    };
    let content = part.content();
    for number in 0..10_000 {
        let name = if number == 0 { name.clone() } else { format!("{stem}-{number}{end}") };
        let path = folder.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                return file.write_all(&content).map(|()| path.clone()).inspect_err(|_| {
                    let _ = fs::remove_file(&path);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
