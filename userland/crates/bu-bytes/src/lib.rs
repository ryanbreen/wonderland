//! Lossless text in the characters of the locale. In UTF-8, a malformed byte
//! occupies one position and is distinct from every Unicode scalar, including
//! U+FFFD. In the C locale each byte is a character.
#![forbid(unsafe_code)]
mod search;
pub use search::{
    copy, count_byte, find_byte, find_last_byte, nth_byte, nth_last_byte, replace, same,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    ops::{Deref, DerefMut},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    Scalar(char),
    Invalid(u8),
}
impl Unit {
    pub fn width(self) -> usize {
        match self {
            Self::Scalar(c) => c.len_utf8(),
            Self::Invalid(_) => 1,
        }
    }
    pub fn scalar(self) -> Option<char> {
        match self {
            Self::Scalar(c) => Some(c),
            Self::Invalid(_) => None,
        }
    }
    pub fn equal(self, other: Self, compare: impl FnOnce(char, char) -> bool) -> bool {
        match (self, other) {
            (Self::Scalar(a), Self::Scalar(b)) => compare(a, b),
            _ => self == other,
        }
    }
}

/// The characters of a locale. Every locale but C and POSIX is read as UTF-8.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Charset {
    #[default]
    Utf8,
    /// Each byte is a character, and those outside ASCII are in no class.
    Bytes,
}

impl Charset {
    /// The characters that the environment asks for.
    pub fn of_locale() -> Self {
        static CHARSET: OnceLock<Charset> = OnceLock::new();
        *CHARSET.get_or_init(|| Self::named(|name| env::var_os(name).map(OsString::into_vec)))
    }

    /// LC_ALL, LC_CTYPE, and LANG name the locale, in this order. An empty
    /// value counts as none, and without a name the locale is C.
    pub fn named<V: AsRef<[u8]>>(variable: impl Fn(&'static str) -> Option<V>) -> Self {
        let name = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .filter_map(variable)
            .find(|value| !value.as_ref().is_empty());
        match name {
            Some(name) if !matches!(name.as_ref(), b"C" | b"POSIX") => Self::Utf8,
            _ => Self::Bytes,
        }
    }

    pub fn units(self, text: &[u8]) -> Units<'_> {
        Units(text, self)
    }

    pub fn unit_indices(self, text: &[u8]) -> impl Iterator<Item = (usize, Unit)> + '_ {
        self.units(text).scan(0, |next, unit| {
            let start = *next;
            *next += unit.width();
            Some((start, unit))
        })
    }

    /// The width of the first character, or 0 without one.
    pub fn first(self, text: &[u8]) -> usize {
        self.units(text).next().map_or(0, Unit::width)
    }

    /// Whether no character of TEXT goes on across POS.
    pub fn is_boundary(self, text: &[u8], pos: usize) -> bool {
        match self {
            Self::Utf8 => text.is_boundary(pos),
            Self::Bytes => pos <= text.len(),
        }
    }
}

#[test]
fn the_first_variable_with_a_value_names_the_locale() {
    let charset = |set: &[(&str, &'static str)]| {
        Charset::named(|name| set.iter().find(|v| v.0 == name).map(|v| v.1))
    };
    for (set, bytes) in [
        (&[][..], true),
        (&[("LC_ALL", ""), ("LANG", "")], true),
        (&[("LC_ALL", "C"), ("LANG", "C.UTF-8")], true),
        (&[("LC_CTYPE", "POSIX"), ("LANG", "C.UTF-8")], true),
        (
            &[("LC_ALL", ""), ("LC_CTYPE", "C.UTF-8"), ("LANG", "C")],
            false,
        ),
        (&[("LC_MESSAGES", "C"), ("LANG", "fr_FR.UTF-8")], false),
    ] {
        assert_eq!(charset(set) == Charset::Bytes, bytes, "{set:?}");
    }
}

// Validate only the prospective scalar. Validating the remaining suffix
// on every step would make repeated searches quadratic.
fn first(s: &[u8]) -> Unit {
    let n = match s[0] {
        0..=127 => return Unit::Scalar(s[0] as char),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        b => return Unit::Invalid(b),
    };
    s.get(..n)
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|v| v.chars().next())
        .map_or(Unit::Invalid(s[0]), Unit::Scalar)
}

#[derive(Clone)]
pub struct Units<'a>(&'a [u8], Charset);
impl Iterator for Units<'_> {
    type Item = Unit;
    fn next(&mut self) -> Option<Unit> {
        if self.0.is_empty() {
            return None;
        }
        let u = match self.0[0] {
            b if !b.is_ascii() && self.1 == Charset::Bytes => Unit::Invalid(b),
            _ => first(self.0),
        };
        self.0 = &self.0[u.width()..];
        Some(u)
    }
}
impl DoubleEndedIterator for Units<'_> {
    fn next_back(&mut self) -> Option<Unit> {
        let b = *self.0.last()?;
        let end = self.0.len();
        if !b.is_ascii() && self.1 == Charset::Bytes {
            self.0 = &self.0[..end - 1];
            return Some(Unit::Invalid(b));
        }
        let mut start = end - 1;
        while start > 0 && end - start < 4 && self.0[start] & 0xc0 == 0x80 {
            start -= 1
        }
        let u = first(&self.0[start..]);
        let u = if start + u.width() == end {
            u
        } else {
            Unit::Invalid(b)
        };
        self.0 = &self.0[..end - u.width()];
        Some(u)
    }
}

pub trait ByteSlice {
    fn units(&self) -> Units<'_>;
    fn unit_indices(&self) -> impl Iterator<Item = (usize, Unit)> {
        self.units().scan(0, |i, u| {
            let pos = *i;
            *i += u.width();
            Some((pos, u))
        })
    }
    fn is_boundary(&self, pos: usize) -> bool;
    fn diagnostic(&self) -> DisplayBytes<'_>;
}
impl ByteSlice for [u8] {
    fn units(&self) -> Units<'_> {
        Units(self, Charset::Utf8)
    }
    fn is_boundary(&self, pos: usize) -> bool {
        if pos > self.len() {
            return false;
        }
        if self.get(pos).is_none_or(|b| b & 0xc0 != 0x80) {
            return true;
        }
        !(pos.saturating_sub(3)..pos).any(|i| i + first(&self[i..]).width() > pos)
    }
    fn diagnostic(&self) -> DisplayBytes<'_> {
        DisplayBytes(self)
    }
}

pub struct DisplayBytes<'a>(&'a [u8]);
impl fmt::Display for DisplayBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            f.write_str(chunk.valid())?;
            for b in chunk.invalid() {
                write!(f, "\\{b:03o}")?
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ByteString(pub Vec<u8>);
impl ByteString {
    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(self)
    }
    pub fn push_unit(&mut self, u: Unit) {
        match u {
            Unit::Scalar(c) => self.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Unit::Invalid(b) => self.push(b),
        }
    }
}
impl FromIterator<Unit> for ByteString {
    fn from_iter<I: IntoIterator<Item = Unit>>(iter: I) -> Self {
        let mut s = Self::default();
        for u in iter {
            s.push_unit(u)
        }
        s
    }
}
impl From<&OsStr> for ByteString {
    fn from(s: &OsStr) -> Self {
        Self(s.as_bytes().to_vec())
    }
}
impl From<OsString> for ByteString {
    fn from(s: OsString) -> Self {
        Self(s.into_vec())
    }
}
impl AsRef<Path> for ByteString {
    fn as_ref(&self) -> &Path {
        Path::new(self.as_os_str())
    }
}
impl Deref for ByteString {
    type Target = Vec<u8>;
    fn deref(&self) -> &Vec<u8> {
        &self.0
    }
}
impl DerefMut for ByteString {
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        &mut self.0
    }
}
impl fmt::Display for ByteString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.diagnostic().fmt(f)
    }
}
pub fn args() -> impl Iterator<Item = ByteString> {
    env::args_os().map(ByteString::from)
}
pub fn var(key: impl AsRef<OsStr>) -> Option<ByteString> {
    env::var_os(key).map(ByteString::from)
}

/// The first line a Wonderland command prints for its version option,
/// without the newline. Commands whose reference prints more lines (license,
/// features) print them after this one. It lives here, below bu-diag, so the
/// toolchain's bar can share it without bu-diag's system dependencies.
pub fn version_line(name: &str, version: &str) -> String {
    format!("{name} (Wonderland) {version}")
}

/// What a command prints for its version option, without the last newline. Configure scripts look
/// for the name of the GNU program, and leave out what they know of it when they do not find it:
/// libtool strips no library then. Others take its version from behind the name. So the second
/// line has both, as the original writes them.
pub fn version_text(name: &str, version: &str) -> String {
    let line = version_line(name, version);
    match original(name) {
        Some(original) => format!("{line}\nIt works like {original}, and is no part of GNU."),
        None => line,
    }
}

/// The GNU program that a command was compared with, in the words of that program's own version line.
fn original(name: &str) -> Option<String> {
    Some(match name {
        "sed" => "sed (GNU sed) 4.9".into(),
        "grep" | "egrep" | "fgrep" => "grep (GNU grep) 3.11".into(),
        "awk" | "gawk" => "GNU Awk 5.2.1".into(),
        "tar" => "tar (GNU tar) 1.35".into(),
        "cpio" => "cpio (GNU cpio) 2.15".into(),
        "m4" => "m4 (GNU M4) 1.4.19".into(),
        "patch" => "GNU patch 2.8".into(),
        "wget" => "GNU Wget 1.25.0".into(),
        "find" | "xargs" | "locate" | "updatedb" => format!("{name} (GNU findutils) 4.10.0"),
        "cmp" | "diff" | "diff3" | "sdiff" => format!("{name} (GNU diffutils) 3.10"),
        "addr2line" | "ar" | "c++filt" | "elfedit" | "nm" | "objcopy" | "objdump" | "ranlib" | "readelf" | "size"
        | "strings" | "strip" => format!("GNU {name} (GNU Binutils) 2.44"),
        "[" | "arch" | "b2sum" | "base32" | "base64" | "basename" | "basenc" | "cat" | "chcon" | "chgrp" | "chmod"
        | "chown" | "chroot" | "cksum" | "comm" | "cp" | "csplit" | "cut" | "date" | "dd" | "df" | "dir"
        | "dircolors" | "dirname" | "du" | "echo" | "env" | "expand" | "expr" | "factor" | "false" | "fmt" | "fold"
        | "groups" | "head" | "hostid" | "id" | "install" | "join" | "link" | "ln" | "logname" | "ls" | "md5sum"
        | "mkdir" | "mkfifo" | "mknod" | "mktemp" | "mv" | "nice" | "nl" | "nohup" | "nproc" | "numfmt" | "od"
        | "paste" | "pathchk" | "pinky" | "pr" | "printenv" | "printf" | "ptx" | "pwd" | "readlink" | "realpath"
        | "rm" | "rmdir" | "runcon" | "seq" | "sha1sum" | "sha224sum" | "sha256sum" | "sha384sum" | "sha512sum"
        | "shred" | "shuf" | "sleep" | "sort" | "split" | "stat" | "stdbuf" | "stty" | "sum" | "sync" | "tac"
        | "tail" | "tee" | "timeout" | "touch" | "tr" | "true" | "truncate" | "tsort" | "tty" | "uname" | "unexpand"
        | "uniq" | "unlink" | "users" | "vdir" | "wc" | "who" | "whoami" | "yes" => {
            format!("{name} (GNU coreutils) 9.7")
        }
        _ => return None,
    })
}

/// docs/compatibility.tsv says what each command was compared with. When Debian's version moves, the line does too.
#[test]
fn the_version_names_what_was_compared() {
    let table = include_str!("../../../../docs/compatibility.tsv");
    let mut found = 0;
    for row in table.lines().skip(1) {
        let fields: Vec<_> = row.split('\t').collect();
        let [name, project, version] = fields[..3] else { panic!("{row}") };
        // The second is [, and the first has no version option.
        if matches!(name, "test" | "bracket") {
            continue;
        }
        let named = original(if name == "cxxfilt" { "c++filt" } else { name });
        if let Some(project) = project.split(';').next().unwrap().strip_prefix("GNU ") {
            let same = ["Coreutils", "Binutils", "Findutils", "Diffutils", "Grep", "sed", "Awk", "tar", "cpio", "M4", "patch", "Wget"]
                .contains(&project);
            assert_eq!(named.is_some(), same, "{row}");
            if let Some(named) = named {
                found += 1;
                let version = version.split(';').next().unwrap();
                assert!(named.ends_with(version), "{name}: {named}, and compared with {version}");
                assert!(named.to_lowercase().contains(&format!("gnu {}", project.to_lowercase())), "{named}");
            }
        } else {
            assert_eq!(named, None, "{row}");
        }
    }
    assert!(found > 130, "{found}");
}

#[test]
fn malformed_sequences_have_symmetric_boundaries() {
    let bytes = b"\xe2\x82\xf0\x9f\x90\x88\x80\xed\xa0\x80\xff\xef\xbf\xbd";
    let forward: Vec<_> = bytes.units().collect();
    assert!(forward.iter().copied().rev().eq(bytes.units().rev()));
    assert_eq!(
        (0..=bytes.len())
            .filter(|&i| bytes.is_boundary(i))
            .collect::<Vec<_>>(),
        [0, 1, 2, 6, 7, 8, 9, 10, 11, 14]
    );
    assert_eq!(forward.into_iter().collect::<ByteString>().0, bytes);
    let each: Vec<_> = Charset::Bytes.units("aé".as_bytes()).collect();
    assert_eq!(
        each,
        [Unit::Scalar('a'), Unit::Invalid(0xc3), Unit::Invalid(0xa9)]
    );
    assert!(Charset::Bytes
        .units("aé".as_bytes())
        .rev()
        .eq(each.into_iter().rev()));
    assert_eq!(bytes[..2].diagnostic().to_string(), "\\342\\202");
}
