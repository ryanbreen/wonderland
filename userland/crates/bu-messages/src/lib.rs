//! What a program says, in the language of its user.
//!
//! A message is a template and its parts: `tr!("cannot open %s: %s", name, reason)`. The template is
//! looked up, and is filled in after that. `begin` names the original's catalogs, and a program that
//! does not call it speaks English. docs/translations.md is the guide.
//!
//! For each language these are asked in turn: the original's own catalog, if the system has it
//! installed, and ours. Nothing is opened before the first message, and in C, POSIX, and English
//! nothing at all.
#![forbid(unsafe_code)]
pub mod catalog;
pub mod charset;
mod help;
pub mod names;
pub mod plural;
mod template;

use catalog::Catalog;
use charset::Charset;
use std::{
    borrow::Cow,
    env,
    ffi::OsString,
    fmt::{Display, Write as _},
    fs::File,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
pub use template::fits;
#[doc(hidden)]
pub use template::count;

/// Where a system keeps the catalogs of the original programs.
const ORIGINALS: &str = "/usr/share/locale";
/// The catalog of its C library, for the words of errors and of options.
const LIBRARY: &[&str] = &["libc"];
/// Where ours are, if they are not beside the program.
const FOLDERS: [&str; 2] = ["/usr/local/share/wonderland/languages", "/usr/share/wonderland/languages"];
/// The folder of ours beside the program.
const BESIDE: &str = "languages";
/// No message is this long. The text of --help is made of many.
const LONGEST: usize = 1 << 16;

static DOMAINS: OnceLock<&'static [&'static str]> = OnceLock::new();

/// To be called before the first message. `domains` are the names of the original's catalogs, such as
/// `coreutils`.
pub fn begin(domains: &'static [&'static str]) {
    let _ = DOMAINS.set(domains);
}

/// A message, with its parts. Without any, it is a `Cow<'static, str>`, and else a `String`.
#[macro_export]
macro_rules! tr {
    ($message:literal $(,)?) => {{
        const _: () = assert!($crate::count($message) == 0, "the message has parts that are not given");
        $crate::plain($message)
    }};
    ($message:literal, $($part:expr),+ $(,)?) => {{
        const _: () = assert!(
            $crate::count($message) == [$(stringify!($part)),+].len(),
            "the message has another number of parts"
        );
        $crate::filled($message, &[$(&$part as &dyn ::std::fmt::Display),+])
    }};
}

/// A message that is looked up later, by `known` or `system`. It stays as it is here.
#[macro_export]
macro_rules! words {
    ($message:literal) => {
        $message
    };
}

/// `tr!` with parts that are bytes, such as the names of files. It gives bytes.
#[macro_export]
macro_rules! tr_bytes {
    ($message:literal $(,)?) => {{
        const _: () = assert!($crate::count($message) == 0, "the message has parts that are not given");
        $crate::filled_bytes($message, &[])
    }};
    ($message:literal, $($part:expr),+ $(,)?) => {{
        const _: () = assert!(
            $crate::count($message) == [$(stringify!($part)),+].len(),
            "the message has another number of parts"
        );
        $crate::filled_bytes($message, &[$(::std::convert::AsRef::<[u8]>::as_ref(&$part)),+])
    }};
}

/// The form of a message for a count: `trn!(n, "%d file", "%d files", n)`. The first one can leave
/// parts out at its end.
#[macro_export]
macro_rules! trn {
    ($count:expr, $one:literal, $many:literal, $($part:expr),+ $(,)?) => {{
        const _: () = assert!(
            $crate::count($many) == [$(stringify!($part)),+].len() && $crate::count($one) <= $crate::count($many),
            "the message has another number of parts"
        );
        $crate::numbered($count as u64, $one, $many, &[$(&$part as &dyn ::std::fmt::Display),+])
    }};
}

/// A plural, for the forms after the first, and its count.
type Many<'a> = Option<(&'a str, u64)>;
/// Whether a translation has the parts of its message. The next catalog can have one that does.
type Fits<'a> = &'a dyn Fn(&str) -> bool;

struct Loaded {
    catalog: Catalog,
    charset: Charset,
}

/// What speaks another language than English.
struct Speaker {
    languages: Vec<OsString>,
    /// That of the locale.
    charset: Charset,
    folders: Vec<PathBuf>,
    /// The catalogs so far, and those that are not there.
    read: Vec<(PathBuf, Option<Loaded>)>,
}

/// The contents of a file, unless it is no file or is longer than `most`. A pipe in its place does not
/// block.
fn read(path: &Path, most: u64) -> Option<Vec<u8>> {
    let nonblock = bu_sys::OpenFlags::NONBLOCK as i32;
    let file = File::options().read(true).custom_flags(nonblock).open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > most {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(most).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// A program with more rights than its caller reads only what the system has, wherever it was started
/// from. Nothing in the environment names a folder.
fn folders() -> Vec<PathBuf> {
    let program = match bu_sys::rights::elevated() {
        true => None,
        false => env::current_exe().and_then(std::fs::canonicalize).ok(),
    };
    let beside = program.and_then(|program| Some(program.parent()?.join(BESIDE)));
    beside.into_iter().chain(FOLDERS.map(PathBuf::from)).collect()
}

fn charset(name: &[u8], folders: &[PathBuf]) -> Option<Charset> {
    match name {
        b"utf8" => return Some(Charset::Utf8),
        b"ascii" | b"usascii" | b"ansix341968" => return Some(Charset::ascii()),
        _ => {}
    }
    let file = format!("{}.set", std::str::from_utf8(name).ok()?);
    let table = folders.iter().find_map(|folder| read(&folder.join(&file), 1 << 20))?;
    Some(Charset::table(table))
}

impl Speaker {
    fn new() -> Option<Self> {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let languages = names::own(set);
        if languages.is_empty() {
            return None;
        }
        let folders = folders();
        let charset = charset(&names::codeset(set), &folders)?;
        Some(Self { languages, charset, folders, read: Vec::new() })
    }

    fn load(&mut self, path: PathBuf) -> Option<&Loaded> {
        let known = self.read.iter().position(|(known, _)| *known == path);
        let at = known.unwrap_or_else(|| {
            let loaded = Catalog::open(&path).and_then(|catalog| {
                let name = names::plain_codeset(catalog.charset().unwrap_or_default());
                let charset = charset(&name, &self.folders)?;
                Some(Loaded { catalog, charset })
            });
            self.read.push((path, loaded));
            self.read.len() - 1
        });
        self.read[at].1.as_ref()
    }

    /// The translation of a message, as a template in the character set of the locale.
    fn translate(&mut self, domains: &[&str], message: &str, many: Many, fits: Fits) -> Option<String> {
        for at in 0..self.languages.len() {
            let language = self.languages[at].clone();
            let is_german = language.as_encoded_bytes().starts_with(b"de");
            let encoded =
                |speaker: &Self, text: String| Some(speaker.charset.encode(&text, is_german)?.into_owned());
            let folder = Path::new(ORIGINALS).join(&language).join("LC_MESSAGES");
            for domain in domains {
                let found = self.load(folder.join(format!("{domain}.mo"))).and_then(|loaded| {
                    // Some of the originals' messages have the end of their line.
                    let line = || Some(loaded.look(&format!("{message}\n"), many)?.trim_end_matches('\n').to_owned());
                    loaded.look(message, many).or_else(line)
                });
                let text = found.filter(|text| fits(text)).and_then(|text| encoded(self, text));
                if text.is_some() {
                    return text;
                }
            }
            let mut file = language;
            file.push(".mo");
            for folder in 0..self.folders.len() {
                let path = self.folders[folder].join(&file);
                let Some(loaded) = self.load(path) else { continue };
                let found = loaded.look(message, many).filter(|text| fits(text));
                let text = found.and_then(|text| encoded(self, text));
                if text.is_some() {
                    return text;
                }
                break;
            }
        }
        None
    }
}

impl Loaded {
    fn look(&self, message: &str, many: Many) -> Option<String> {
        let forms = self.catalog.find(message.as_bytes()).filter(|forms| forms.len() <= LONGEST)?;
        let form = self.catalog.form(many.map(|(_, count)| count))?;
        let text = self.charset.decode(forms.split(|&b| b == 0).nth(form)?)?;
        (!text.is_empty() && is_clean(message, &text)).then(|| text.into_owned())
    }
}

/// Whether a translation has no control character that the message has not, and nothing that turns the
/// direction of the text after it.
pub fn is_clean(message: &str, text: &str) -> bool {
    text.chars().all(|c| match c {
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' => false,
        c => !c.is_control() || message.contains(c),
    })
}

/// None in English, and the same one afterwards.
fn speaker() -> Option<&'static Mutex<Speaker>> {
    static SPEAKER: OnceLock<Option<Mutex<Speaker>>> = OnceLock::new();
    DOMAINS.get()?;
    SPEAKER.get_or_init(|| Speaker::new().map(Mutex::new)).as_ref()
}

fn look(domains: &[&str], message: &str, many: Many, fits: Fits) -> Option<String> {
    speaker()?.lock().ok()?.translate(domains, message, many, fits)
}

/// The same for a message of this program, if it has the parts of that one.
fn template(message: &str, many: Many) -> Option<String> {
    let whole = many.map_or(message, |(many, _)| many);
    look(DOMAINS.get()?, message, many, &|text| fits(whole, text, many.is_some()))
}

/// A message without parts. `tr!` calls it.
pub fn plain(message: &'static str) -> Cow<'static, str> {
    match template(message, None) {
        None if !message.contains('%') => message.into(),
        text => fill(text.as_deref().unwrap_or(message), &[]).into(),
    }
}

/// The translation of a message that is no template, if there is one.
pub fn known(message: &str) -> Option<String> {
    look(DOMAINS.get()?, message, None, &|_| true)
}

/// A message with parts. `tr!` calls it.
pub fn filled(message: &str, parts: &[&dyn Display]) -> String {
    fill(template(message, None).as_deref().unwrap_or(message), parts)
}

/// A message with a count. `trn!` calls it.
pub fn numbered(count: u64, one: &str, many: &str, parts: &[&dyn Display]) -> String {
    let english = if count == 1 { one } else { many };
    fill(template(one, Some((many, count))).as_deref().unwrap_or(english), parts)
}

fn fill(template: &str, parts: &[&dyn Display]) -> String {
    let mut out = String::new();
    template::fill(template, &mut out, String::push_str, |n, out| {
        if let Some(part) = parts.get(n) {
            let _ = write!(out, "{part}");
        }
    });
    out
}

/// A message with parts of bytes. `tr_bytes!` calls it.
pub fn filled_bytes(message: &str, parts: &[&[u8]]) -> Vec<u8> {
    fill_bytes(template(message, None).as_deref().unwrap_or(message), parts)
}

fn fill_bytes(template: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    let add = |out: &mut Vec<u8>, text: &str| out.extend_from_slice(text.as_bytes());
    template::fill(template, &mut out, add, |n, out| out.extend_from_slice(parts.get(n).copied().unwrap_or_default()));
    out
}

/// The same for words that the program's own catalogs can have too, such as those of a mistake in a
/// regular expression.
pub fn system_or_known(words: &str) -> Cow<'_, str> {
    look(LIBRARY, words, None, &|_| true).or_else(|| known(words)).map_or(words.into(), Cow::Owned)
}

/// Words of the system, such as "No such file or directory". They are in the catalog of its C library.
pub fn system(words: &str) -> Cow<'_, str> {
    look(LIBRARY, words, None, &|_| true).map_or(words.into(), Cow::Owned)
}

/// What the C library says of an option. Its messages begin with the name of the program, as in
/// `%s: invalid option -- '%c'`, and the program writes that name before every message itself. So
/// the result lacks the name, which is not among `parts`.
pub fn library(message: &str, parts: &[&[u8]]) -> Vec<u8> {
    const NAME: &str = "%s: ";
    const NUMBERED: &str = "%1$s: ";
    let is_fit = |text: &str| {
        (text.starts_with(NAME) && !text.contains('$') || text.starts_with(NUMBERED)) && fits(message, text, false)
    };
    let found = look(LIBRARY, message, None, &is_fit);
    let text = found.as_deref().unwrap_or(message);
    match text.strip_prefix(NUMBERED) {
        // The numbers count the name.
        Some(text) => fill_bytes(text, &[&[&b""[..]], parts].concat()),
        None => fill_bytes(text.strip_prefix(NAME).unwrap_or(text), parts),
    }
}

/// The text of --help. The original has other words, so only our catalogs are asked.
pub fn help(text: &str) -> Cow<'_, str> {
    match speaker().and_then(|speaker| speaker.lock().ok()) {
        Some(mut speaker) => help::translated(text, |part| speaker.translate(&[], part, None, &|_| true)).into(),
        None => text.into(),
    }
}
