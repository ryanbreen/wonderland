//! GNU tar 1.35 §§3.9 and 6.6. Keep display quoting separate from
//! archive names, matching, and the paths used for filesystem operations.
use super::*;
use bu_quote::Style;
use std::{borrow::Cow, collections::BTreeMap};

// tar(1), Informative output. Order and extra classes from the GNU
// 1.35 --warning=oops capture described in the suite notes.
const CLASSES: &[&str] = &[
    "all",
    "alone-zero-block",
    "bad-dumpdir",
    "cachedir",
    "contiguous-cast",
    "file-changed",
    "file-ignored",
    "file-removed",
    "file-shrank",
    "file-unchanged",
    "filename-with-nuls",
    "ignore-archive",
    "ignore-newer",
    "new-directory",
    "rename-directory",
    "symlink-cast",
    "timestamp",
    "unknown-cast",
    "unknown-keyword",
    "xdev",
    "decompress-program",
    "existing-file",
    "xattr-write",
    "record-size",
    "failed-read",
    "missing-zero-blocks",
    "verbose",
];
const VERBOSE: &[&str] = &[
    "cachedir",
    "file-unchanged",
    "xdev",
    "new-directory",
    "rename-directory",
    "decompress-program",
    "existing-file",
    "record-size",
];

#[derive(Default)]
pub(super) struct Warnings(BTreeMap<&'static str, bool>);

impl Warnings {
    pub fn set(&mut self, arg: &[u8]) -> Result<()> {
        let key = arg.strip_prefix(b"no-").unwrap_or(arg);
        let enable = key == arg && arg != b"none";
        let class = if arg == b"none" {
            "all"
        } else {
            CLASSES[tar::metadata::choice(key, "warning", CLASSES)?]
        };
        match class {
            "all" => self.0.extend(CLASSES.iter().map(|&k| (k, enable))),
            "verbose" => self.0.extend(VERBOSE.iter().map(|&k| (k, enable))),
            _ => {
                self.0.insert(class, enable);
            }
        }
        Ok(())
    }
}

impl Options {
    pub(super) fn warn(&self, key: &str, default: bool) -> bool {
        self.warnings.0.get(key).copied().unwrap_or(default)
    }
    pub(super) fn lone_zero(&self, n: u64) {
        if self.warn("alone-zero-block", true) {
            bu_sys::eprintln!("tar: A lone zero block at {n}");
        }
    }
    pub(super) fn quoted<'a>(&self, name: &'a [u8]) -> Cow<'a, [u8]> {
        let q = &self.display.quote;
        // Preserve the raw index stream unless the caller requested quoting.
        if !self.tar || self.display.has_index() && q.style.is_none() && q.force.is_empty() {
            return self.plain(name);
        }
        Cow::Owned(q.render(name))
    }
}

/// The quoting that the command line asks for, which messages use too.
static ASKED: std::sync::Mutex<Option<Quoting>> = std::sync::Mutex::new(None);

/// A name in one of tar's messages, with the original's escapes.
pub(super) fn tar_name(name: &[u8]) -> Vec<u8> {
    let mut quoting = ASKED.lock().ok().and_then(|q| q.clone()).unwrap_or_default();
    quoting.force.push(b':');
    quoting.render(name)
}

/// A name between the quotation marks of the locale.
pub(super) fn in_marks(name: &[u8]) -> Vec<u8> {
    let (open, close) = (bu_quote::marks("‘"), bu_quote::marks("’"));
    [open.as_bytes(), name, close.as_bytes()].concat()
}

/// The name of a member in a diagnostic.
pub(super) fn named(name: &[u8]) -> Cow<'_, [u8]> {
    use std::io::IsTerminal;
    bu_quote::shown(name, io::stderr().is_terminal())
}

#[derive(Clone)]
pub(super) struct Quoting {
    style: Option<Style>,
    maybe: bool,
    always: bool,
    /// The style is clocale, which has plain double quotes where there are no others.
    plain: bool,
    force: Vec<u8>,
    single_byte: bool,
}
impl Default for Quoting {
    fn default() -> Self {
        Self {
            style: None,
            maybe: false,
            always: false,
            plain: false,
            force: Vec::new(),
            single_byte: ["LC_ALL", "LC_CTYPE", "LANG"]
                .into_iter()
                .filter_map(std::env::var_os)
                .find(|v| !v.is_empty())
                .is_none_or(|v| v == "C" || v == "POSIX"),
        }
    }
}
impl Quoting {
    pub fn style(&mut self, key: &[u8]) -> Result<()> {
        self.maybe = key == b"c-maybe";
        self.always = key == b"shell-escape-always";
        self.plain = key == b"clocale";
        self.style = Some(match key {
            b"clocale" => Style::Locale,
            b"c-maybe" => Style::C,
            b"shell-escape-always" => Style::ShellEscape,
            _ => std::str::from_utf8(key)
                .ok()
                .and_then(Style::parse)
                .ok_or_else(|| {
                    let _ = io::stderr().write_all(
                        &[
                            b"tar: Unknown quoting style '",
                            key,
                            b"'. Try '",
                            tar::blocking::started_by().as_bytes(),
                            b" --quoting-style=help' to get a list.\n",
                        ]
                        .concat(),
                    );
                    bad("Error is not recoverable: exiting now")
                })?,
        });
        self.keep();
        Ok(())
    }
    fn keep(&self) {
        if let Ok(mut asked) = ASKED.lock() {
            *asked = Some(self.clone());
        }
    }
    pub fn chars(&mut self, bytes: &[u8], on: bool) {
        for &b in bytes {
            self.force.retain(|&x| x != b);
            if on {
                self.force.push(b);
            }
        }
        self.keep();
    }
    fn render(&self, name: &[u8]) -> Vec<u8> {
        let style = self.style.unwrap_or(Style::Escape);
        let plain = |b: &u8| b.is_ascii_graphic() && *b != b'\\';
        // Most names have nothing to escape.
        let same = style == Style::Escape && self.force.is_empty() && name.iter().all(plain);
        if same || style == Style::Literal {
            return name.to_vec();
        }
        if matches!(
            style,
            Style::Shell | Style::ShellAlways | Style::ShellEscape
        ) {
            let quoted = style.quote_bytes(name);
            if quoted == name && (self.always || name.iter().any(|b| self.force.contains(b))) {
                return Style::ShellAlways.quote_bytes(name);
            }
            return quoted;
        }
        use bu_bytes::ByteSlice;
        let (open, close) = match style {
            Style::C => ("\"".into(), "\"".into()),
            Style::Locale if self.plain && bu_quote::marks("‘") == "'" => {
                ("\"".into(), "\"".into())
            }
            Style::Locale => (bu_quote::marks("‘"), bu_quote::marks("’")),
            _ => Default::default(),
        };
        let close = close.as_bytes();
        let mut out = open.as_bytes().to_vec();
        for (i, u) in name.unit_indices() {
            let bytes = &name[i..i + u.width()];
            if bytes == close
                || bytes.len() == 1
                    && self.force.contains(&bytes[0])
                    && bytes[0].is_ascii_graphic()
                    && bytes != b"\\"
            {
                out.push(b'\\');
            }
            // Unlike ls, tar leaves a space alone in escape style.
            if bytes == b" " {
                if self.force.contains(&b' ') {
                    out.push(b'\\');
                }
                out.push(b' ');
            } else if self.single_byte && !bytes.is_ascii() {
                for b in bytes {
                    write!(out, "\\{b:03o}").expect("writing to a vector");
                }
            } else if bytes.len() == 1 && bytes[0].is_ascii_graphic() && bytes != b"\\" {
                out.push(bytes[0]);
            } else {
                out.extend(Style::Escape.quote_bytes(bytes));
            }
        }
        // A backslash alone needs no quotes.
        if self.maybe
            && !name.contains(&b'"')
            && out[open.len()..]
                .iter()
                .filter(|&&b| b != b'\\')
                .eq(name.iter().filter(|&&b| b != b'\\'))
        {
            return name.to_vec();
        }
        out.extend_from_slice(close);
        out
    }
}
