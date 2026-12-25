//! The local names of files: what a URL or a reply gives, without anything
//! that --restrict-file-names keeps out.
use super::*;
use bu_locale::charset::Charset;
use std::cell::RefCell;

/// The longest name, which leaves room for a suffix such as `.1`.
const LONGEST: usize = 236;

#[derive(Clone, Copy, Default, PartialEq)]
enum System {
    #[default]
    Unix,
    Vms,
    Windows,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Case {
    #[default]
    Kept,
    Lower,
    Upper,
}
#[derive(Clone, Default)]
pub(super) struct Style {
    /// --default-page.
    pub page: Option<Vec<u8>>,
    /// --local-encoding.
    pub letters: Option<Charset>,
    system: System,
    case: Case,
    /// Control characters stay.
    control: bool,
    ascii: bool,
}
impl Style {
    /// Read a value of --restrict-file-names.
    pub fn read(&mut self, text: &[u8]) -> std::result::Result<(), ()> {
        *self = Self {
            page: self.page.take(),
            letters: self.letters,
            ..Self::default()
        };
        for word in text.split(|b| *b == b',') {
            match word {
                b"unix" => self.system = System::Unix,
                b"vms" => self.system = System::Vms,
                b"windows" => self.system = System::Windows,
                b"lowercase" => self.case = Case::Lower,
                b"uppercase" => self.case = Case::Upper,
                b"nocontrol" => self.control = true,
                b"ascii" => self.ascii = true,
                _ => return Err(()),
            }
        }
        Ok(())
    }
    /// A part of a name for a part of a URL that is decoded.
    fn escape(&self, part: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(part.len());
        for &byte in part {
            let quoted = match byte {
                0 | b'/' => true,
                1..32 if self.system == System::Vms => true,
                b'*' | b'?' if self.system == System::Vms => true,
                _ if byte.is_ascii_control() => !self.control,
                b'\\' | b'|' | b':' | b'*' | b'"' | b'<' | b'>' | b'?' => {
                    self.system == System::Windows
                }
                _ => self.ascii && !byte.is_ascii(),
            };
            match self.case {
                Case::Lower if quoted => out.extend(format!("%{byte:02x}").bytes()),
                _ if quoted => out.extend(format!("%{byte:02X}").bytes()),
                Case::Kept => out.push(byte),
                Case::Lower => out.push(byte.to_ascii_lowercase()),
                Case::Upper => out.push(byte.to_ascii_uppercase()),
            }
        }
        // The bytes of a character in another encoding are none of the above.
        letters::kept(out, self.letters)
    }
}
/// The parts of the path that the user asked for.
#[derive(Default)]
pub(super) struct Asked(RefCell<Vec<Vec<u8>>>);

/// A name that no program takes for its settings.
fn tame(name: &[u8]) -> OsString {
    let rest = name.strip_prefix(b".");
    let name = rest.map_or(name.to_vec(), |rest| [b"%2E", rest].concat());
    OsStr::from_bytes(&name).to_owned()
}

impl Options {
    /// Remember the path of a URL, or none for one that a server gave.
    pub fn ask(&self, url: Option<&Url>) {
        let parts = url
            .into_iter()
            .flat_map(|url| url.path().split(|b| *b == b'/'));
        let parts = parts.map(|part| self.names.escape(&url::decode(part)));
        self.asked.0.replace(parts.collect());
    }
    /// Whether the files go right into the home directory.
    fn at_home(&self) -> bool {
        let place = |path: &Path| {
            let about = std::fs::metadata(path).ok()?;
            Some((about.dev(), about.ino()))
        };
        let here = Path::new(self.prefix.as_deref().unwrap_or(OsStr::new(".")));
        let home = options::home("").and_then(|home| place(&home));
        home.is_some() && place(here) == home
    }
    /// A name right below the directory of -P. At home it could be the settings
    /// of a program, such as those of this one, so a server does not get to
    /// choose one that starts with a dot.
    fn first(&self, name: OsString) -> OsString {
        let bytes = name.as_bytes();
        let own = |part: &Vec<u8>| {
            part == bytes || part.starts_with(b".") && bu_walk::matches_bytes(part, bytes, false)
        };
        if bytes.starts_with(b".") && !self.asked.0.borrow().iter().any(own) && self.at_home() {
            return tame(bytes);
        }
        name
    }
    /// One name, short enough for a file system. Two dots would lead out of
    /// the directory.
    fn component(&self, name: Vec<u8>) -> OsString {
        let mut name = name;
        if name == b".." {
            name = b"%2E%2E".to_vec();
        }
        if name.len() > LONGEST {
            // With --content-disposition the server can still give another.
            if !self.given_name {
                self.note(format_args!(
                    "The destination name is too long ({}), reducing to {LONGEST}\n",
                    name.len()
                ));
            }
            name.truncate(LONGEST);
        }
        OsStr::from_bytes(&name).to_owned()
    }
    /// The directories for a URL below that of -P.
    pub fn folders(&self, url: &Url) -> Vec<OsString> {
        let mut out = Vec::new();
        if !self.tree() {
            return out;
        }
        if self.scheme_directory {
            out.push(scheme(url).into());
        }
        if !self.no_host {
            // A host is in lowercase already, and stays so with "uppercase" too.
            let own = Style {
                case: Case::Kept,
                ..self.names.clone()
            };
            let mut host = own.escape(&url.host);
            if url.port != standard(url.scheme) {
                let windows = self.names.system == System::Windows;
                host.push(if windows { b'+' } else { b':' });
                host.extend(url.port.to_string().bytes());
            }
            out.push(self.component(host));
        }
        let parts = url
            .dir()
            .split(|b| *b == b'/')
            .filter(|part| !part.is_empty());
        for part in parts.skip(self.cut) {
            let name = self.names.escape(&url::decode(part));
            if name != b"." {
                out.push(self.component(name));
            }
        }
        if let Some(name) = out.first_mut() {
            *name = self.first(std::mem::take(name));
        }
        out
    }
    /// The name of the file for a URL.
    pub fn file_name(&self, url: &Url) -> OsString {
        let mut raw = &url.path()[url.dir().len()..];
        // A proxy gets the type of a transfer, and the file does not.
        if let (true, Some((start, kind))) = (url.scheme.is_ftp(), raw.split_last_chunk::<7>()) {
            if kind[..6].eq_ignore_ascii_case(b";type=") {
                raw = start;
            }
        }
        let mut name = match raw {
            b"" => self.names.page.clone().unwrap_or(b"index.html".to_vec()),
            raw => self.names.escape(&url::decode(raw)),
        };
        if url.target.contains(&b'?') {
            let plain = self.names.system == System::Unix;
            name.push(if plain { b'?' } else { b'@' });
            name.extend(self.names.escape(&url::decode(split(&url.target, b'?').1)));
        }
        let name = self.component(name);
        if name.as_bytes().starts_with(b".") && self.folders(url).is_empty() {
            return self.first(name);
        }
        name
    }
    /// The name that a reply gives the file, for --content-disposition. It
    /// cannot be a hidden one.
    pub fn named(&self, reply: &bu_http::Response) -> Option<OsString> {
        let name = offered(reply.header(b"Content-Disposition")?)?;
        Some(tame(self.component(self.names.escape(&name)).as_bytes()))
    }
}
/// The file name of a Content-Disposition field (RFC 6266), without any directory.
/// It can come in an encoding that it names (RFC 8187), and in parts with numbers (RFC
/// 2231 section 3). None stands for names that no file can have too.
fn offered(field: &[u8]) -> Option<Vec<u8>> {
    let (mut plain, mut coded, mut parts) = (None, None, Vec::new());
    let mut rest = split(field, b';').1;
    while !rest.is_empty() {
        let (key, value);
        (key, rest) = split(rest, b'=');
        (value, rest) = parameter(rest)?;
        // A word without a value can come before the name.
        let key = key.rsplit(|b| *b == b';').next()?.trim_ascii();
        match &key.to_ascii_lowercase()[..] {
            b"filename" => plain = plain.or(Some(url::decode(&value))),
            b"filename*" => coded = coded.or(Some(decoded(&[(0, true, value)]))),
            key => {
                let Some(number) = key.strip_prefix(b"filename*") else {
                    continue;
                };
                let own = number.strip_suffix(b"*");
                let number = std::str::from_utf8(own.unwrap_or(number)).ok();
                if let Some(number) = number.and_then(|n| n.parse::<u16>().ok()) {
                    parts.push((number, own.is_some(), value));
                }
            }
        }
    }
    parts.sort_by_key(|(number, ..)| *number);
    let parts = Some(parts).filter(|parts| !parts.is_empty());
    let names = [coded, parts.map(|parts| decoded(&parts)), plain];
    names.into_iter().flatten().find_map(|name| {
        let name = name.rsplit(|b| matches!(b, b'/' | b'\\')).next()?;
        let usable = !matches!(name, b"" | b"." | b"..");
        usable.then(|| name.to_vec())
    })
}
/// The value at the start of a text, and what comes after it.
fn parameter(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let Some(mut quoted) = text.trim_ascii_start().strip_prefix(b"\"") else {
        let (word, rest) = split(text, b';');
        return Some((word.trim_ascii().to_vec(), rest));
    };
    let mut value = Vec::new();
    loop {
        match quoted {
            [] => return None,
            [b'"', rest @ ..] => return Some((value, split(rest, b';').1)),
            // Some servers send a path with plain backslashes.
            [b'\\', byte @ (b'"' | b'\\'), rest @ ..] | [byte, rest @ ..] => {
                value.push(*byte);
                quoted = rest;
            }
        }
    }
}
/// The parts of a name, each with a number and whether it has escapes, as one text.
/// The first one can have the encoding and a language before it.
fn decoded(parts: &[(u16, bool, Vec<u8>)]) -> Vec<u8> {
    let mut charset: &[u8] = b"";
    let mut name = Vec::new();
    for (at, (_, coded, value)) in parts.iter().enumerate() {
        let mut value = &value[..];
        if at == 0 && *coded && value.iter().filter(|b| **b == b'\'').count() > 1 {
            (charset, value) = split(value, b'\'');
            value = split(value, b'\'').1;
        }
        match coded {
            true => name.extend(url::decode(value)),
            false => name.extend(value),
        }
    }
    letters::Letters::named(charset).text(&name).into_owned()
}
#[test]
fn names_that_servers_offer() {
    for (field, name) in [
        ("filename=\"a \\\"b\\\".txt\"; x=y", "a \"b\".txt"),
        ("filename=\"C:\\d\\a;b.txt\"", "a;b.txt"),
        ("x; FileName = a%20b.txt", "a b.txt"),
        ("filename=x; filename*=utf-8'en'na%C3%AFve", "na\u{ef}ve"),
        ("filename*=ISO-8859-1''na%EFve; filename=x", "na\u{ef}ve"),
        ("filename*=GBK''%D6%D0", "\u{4e2d}"),
        ("filename*=\"UTF-8''a%20b\"", "a b"),
        ("filename*1=b.txt; filename*0=\"a \"", "a b.txt"),
        (
            "filename*0*=UTF-8''%E2%82; filename*1*=%AC; filename*2=%20",
            "\u{20ac}%20",
        ),
        ("filename*=UTF-8''..%2F..; filename=../x", "x"),
        ("filename*0=..; filename*1=/..; filename=..", ""),
        ("filename=\"a", ""),
        ("filename=%01", "\u{1}"),
        ("name=x", ""),
    ] {
        let found = offered(format!("attachment; {field}").as_bytes()).unwrap_or_default();
        assert_eq!(String::from_utf8(found).unwrap(), name, "{field}");
    }
}

#[test]
fn names_that_stay_in_their_directory() {
    let name = |restriction: &str, target: &str| {
        let mut opt = Options::default();
        opt.names.read(restriction.as_bytes()).unwrap();
        let url = Url::parse(format!("http://a.test:81/{target}").as_bytes()).unwrap();
        let folder = OsString::from_vec(opt.names.escape(&url::decode(url.dir().trim_ascii_end())));
        assert!(!folder.is_empty());
        opt.file_name(&url).into_string().unwrap()
    };
    use std::os::unix::ffi::OsStringExt;
    for (restriction, target, wanted) in [
        ("unix", "%2E%2E", "%2E%2E"),
        ("unix", "..%2Fq", "..%2Fq"),
        ("unix", "a%00b%01", "a%00b%01"),
        ("nocontrol", "a%00b%01", "a%00b\u{1}"),
        ("unix", "?a=../b%20c", "index.html?a=..%2Fb c"),
        ("windows", "x%5Cy:z*?a:b", "x%5Cy%3Az%2A@a%3Ab"),
        ("ascii,uppercase", "caf%C3%A9", "CAF%C3%A9"),
        ("vms", "a?b", "a@b"),
    ] {
        assert_eq!(name(restriction, target), wanted);
    }
    assert_eq!(name("unix", &"a".repeat(300)).len(), LONGEST);
}
