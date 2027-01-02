//! What a program says, in the language of its user.
//!
//! A message is a template and its parts: `tr!("cannot open %s: %s", name, error)`. The template is
//! looked up, and is filled in after that. The result is a [`Message`]: bytes to write as they are. `begin` names the original's catalogs, and a program that
//! does not call it speaks English. docs/translations.md is the guide.
//!
//! For each language these are asked in turn: the original's own catalog, if the system has it
//! installed, and ours. Nothing is opened before the first message, and in C, POSIX, and English
//! nothing at all.
#![forbid(unsafe_code)]
pub mod catalog;
pub mod charset;
mod help;
mod message;
pub mod names;
pub mod plural;
mod template;

use catalog::Catalog;
use charset::Charset;
pub use message::{raw, Message, Part, Say};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
pub use template::{fits, Form};
use template::Piece;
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

static UTF8: Charset = Charset::Utf8;
static DOMAINS: OnceLock<&'static [&'static str]> = OnceLock::new();

/// To be called before the first message. `domains` are the names of the original's catalogs, such as
/// `coreutils`.
pub fn begin(domains: &'static [&'static str]) {
    let _ = DOMAINS.set(domains);
}

/// A [`Message`] and its parts, each of them a [`Part`]: a number, which is written as its place says, an error, another
/// message, as `bu_quote::marked` makes one of a name, or words of the program itself.
#[macro_export]
macro_rules! tr {
    ($message:literal $(, $part:expr)* $(,)?) => {{
        const _: () = assert!(
            $crate::count($message) == <[&str]>::len(&[$(stringify!($part)),*]),
            "the message has another number of parts"
        );
        $crate::filled($message, &[$(&$part as &dyn $crate::Part),*])
    }};
}

/// `tr!` without a translation, for what has no words of its own: `text!("%s: %s", message, error)`.
#[macro_export]
macro_rules! text {
    ($message:literal $(, $part:expr)* $(,)?) => {{
        const _: () = assert!(
            $crate::count($message) == <[&str]>::len(&[$(stringify!($part)),*]),
            "the message has another number of parts"
        );
        $crate::english($message, &[$(&$part as &dyn $crate::Part),*])
    }};
}

/// A message that is looked up later, by `known` or `system`. It stays as it is here.
#[macro_export]
macro_rules! words {
    ($message:literal) => {
        $message
    };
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
        $crate::numbered($count as u64, $one, $many, &[$(&$part as &dyn $crate::Part),+])
    }};
}

/// A plural, for the forms after the first, and its count.
type Many<'a> = Option<(&'a str, u64)>;
/// Whether a translation has the parts of its message. The next catalog can have one that does.
type Fits<'a> = &'a dyn Fn(&str) -> bool;
/// A translation as a template, whose characters the set of the locale has.
type Found = (String, &'static Charset);

struct Loaded {
    catalog: Catalog,
    charset: Charset,
}

/// What speaks another language than English.
struct Speaker {
    /// The variable that chooses the language, and the folder of the originals' catalogs for it.
    category: &'static str,
    languages: Vec<OsString>,
    /// That of the locale.
    charset: Charset,
    folders: Vec<PathBuf>,
    /// The catalogs so far, and those that are not there.
    read: Mutex<Catalogs>,
}
type Catalogs = Vec<(PathBuf, Option<Loaded>)>;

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
    fn new(category: &'static str) -> Option<Self> {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let languages = names::own(category, set);
        if languages.is_empty() {
            return None;
        }
        let folders = folders();
        let charset = charset(&names::codeset(set), &folders)?;
        Some(Self { category, languages, charset, folders, read: Mutex::default() })
    }

    fn load<'a>(&self, read: &'a mut Catalogs, path: PathBuf) -> Option<&'a Loaded> {
        let known = read.iter().position(|(known, _)| *known == path);
        let at = known.unwrap_or_else(|| {
            let loaded = Catalog::open(&path).and_then(|catalog| {
                let name = names::plain_codeset(catalog.charset().unwrap_or_default());
                let charset = charset(&name, &self.folders)?;
                Some(Loaded { catalog, charset })
            });
            read.push((path, loaded));
            read.len() - 1
        });
        read[at].1.as_ref()
    }

    /// The translation of a message, as a template.
    fn translate(&self, domains: &[&str], message: &str, many: Many, fits: Fits) -> Option<String> {
        let mut read = self.read.lock().ok()?;
        for language in &self.languages {
            let is_german = language.as_encoded_bytes().starts_with(b"de");
            let usable = |text: String| Some(self.charset.fitted(&text, is_german)?.into_owned());
            let folder = Path::new(ORIGINALS).join(language).join(self.category);
            for domain in domains {
                let found = self.load(&mut read, folder.join(format!("{domain}.mo"))).and_then(|loaded| {
                    // Some of the originals' messages have the end of their line.
                    let line = || Some(loaded.look(&format!("{message}\n"), many)?.trim_end_matches('\n').to_owned());
                    loaded.look(message, many).or_else(line)
                });
                let text = found.filter(|text| fits(text)).and_then(usable);
                if text.is_some() {
                    return text;
                }
            }
            let mut file = language.clone();
            file.push(".mo");
            for folder in &self.folders {
                let Some(loaded) = self.load(&mut read, folder.join(&file)) else { continue };
                let found = loaded.look(message, many).filter(|text| fits(text));
                let text = found.and_then(usable);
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
fn speaker() -> Option<&'static Speaker> {
    static SPEAKER: OnceLock<Option<Speaker>> = OnceLock::new();
    DOMAINS.get()?;
    SPEAKER.get_or_init(|| Speaker::new("LC_MESSAGES")).as_ref()
}

fn look(domains: &[&str], message: &str, many: Many, fits: Fits) -> Option<Found> {
    let speaker = speaker()?;
    Some((speaker.translate(domains, message, many, fits)?, &speaker.charset))
}

/// The same for a message of this program, if it has the parts of that one.
fn template(message: &str, many: Many) -> Option<Found> {
    let whole = many.map_or(message, |(many, _)| many);
    look(DOMAINS.get()?, message, many, &|text| fits(whole, text, many.is_some()))
}

/// Codes of a translation as text again.
fn decoded(codes: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    speaker()?.charset.decode(codes)
}

/// Words that are no template.
fn said((words, set): Found) -> Message {
    let mut out = Message::default();
    out.translated(&words, set);
    out
}

/// The translation of a message that is no template, if there is one.
pub fn known(message: &str) -> Option<Message> {
    look(DOMAINS.get()?, message, None, &|_| true).map(said)
}

/// Formats of dates in the language of LC_TIME, or in that of LANGUAGE if it names another one. Nothing where
/// LC_TIME is C, and where a variable names a locale that is not installed, because the months are English
/// then. LC_MESSAGES has no say. All of this is as in the original.
pub fn dates<const N: usize>(formats: [&str; N]) -> Option<[Message; N]> {
    let domains = DOMAINS.get()?;
    if !bu_nls::times::Times::are_own() {
        return None;
    }
    let speaker = Speaker::new("LC_TIME")?;
    Some(formats.map(|format| {
        let mut out = Message::default();
        let found = speaker.translate(domains, format, None, &|_| true);
        out.translated(found.as_deref().unwrap_or(format), &speaker.charset);
        out
    }))
}

/// A message with its parts. `tr!` calls it.
pub fn filled(message: &str, parts: &[&dyn Part]) -> Message {
    fill(template(message, None), message, message, parts)
}

/// The same without a translation. `text!` calls it.
pub fn english(message: &str, parts: &[&dyn Part]) -> Message {
    fill(None, message, message, parts)
}

/// A message with a count. `trn!` calls it.
pub fn numbered(count: u64, one: &str, many: &str, parts: &[&dyn Part]) -> Message {
    match template(one, Some((many, count))) {
        // It can have all the parts where our first form has not.
        Some(found) => fill(Some(found), many, many, parts),
        None => english(if count == 1 { one } else { many }, parts),
    }
}

/// `whole` is the English message that says how the parts are written.
fn fill(found: Option<Found>, english: &str, whole: &str, parts: &[&dyn Part]) -> Message {
    let mut out = Message::default();
    let forms = template::forms(whole);
    let (template, set) = found.as_ref().map_or((english, &UTF8), |(text, set)| (text, *set));
    template::fill(template, |piece| match piece {
        Piece::Text(words) => out.translated(words, set),
        Piece::Part(n, _) => _ = parts.get(n).zip(forms.get(n)).map(|(part, &form)| part.put(&mut out, form)),
    });
    out
}

/// Words of the system, such as "No such file or directory". They are in the catalog of its C library.
pub fn system(words: &str) -> Message {
    // Without a translation, the words of a constant.
    look(LIBRARY, words, None, &|_| true).map_or_else(|| raw(words), said)
}

/// The same for words that the program's own catalogs can have too, such as those of a mistake in a
/// regular expression.
pub fn system_or_known(words: &str) -> Message {
    let found = look(LIBRARY, words, None, &|_| true).map(said);
    // The same.
    found.or_else(|| known(words)).unwrap_or_else(|| raw(words))
}

/// The message that an error was made of, as by `io::Error::other(tr!(..))`.
fn carried(error: &io::Error) -> Option<&Message> {
    Some(&error.get_ref()?.downcast_ref::<message::Said>()?.0)
}

/// Why an operation failed, as [`bu_sys::errno::reason`] says it. An error that has a message of its own
/// says that.
pub fn reason(error: &io::Error) -> Message {
    match carried(error) {
        Some(message) => message.clone(),
        // The words of a crate that speaks English.
        None if error.get_ref().is_some() => raw(bu_sys::errno::reason(error)),
        None => system(&bu_sys::errno::reason(error)),
    }
}

/// What the C library says of an option. Its messages begin with the name of the program, as in
/// `%s: invalid option -- '%c'`, and the program writes that name before every message itself. So
/// the result lacks the name, which is not among `parts`.
pub fn library(message: &str, parts: &[&dyn Part]) -> Message {
    const NAME: &str = "%s: ";
    const NUMBERED: &str = "%1$s: ";
    let is_fit = |text: &str| {
        (text.starts_with(NAME) && !text.contains('$') || text.starts_with(NUMBERED)) && fits(message, text, false)
    };
    let found = look(LIBRARY, message, None, &is_fit);
    // The numbers count the name.
    let is_numbered = found.as_ref().is_some_and(|(text, _)| text.starts_with(NUMBERED));
    let parts = match is_numbered {
        true => &[&[&"" as &dyn Part], parts].concat()[..],
        false => parts,
    };
    let bare = |text: &str| text[if is_numbered { NUMBERED } else { NAME }.len()..].to_owned();
    let english = &message[NAME.len()..];
    fill(found.map(|(text, set)| (bare(&text), set)), english, if is_numbered { message } else { english }, parts)
}

/// The text of --help. The original has other words, so only our catalogs are asked.
pub fn help(text: &str) -> Message {
    match speaker() {
        Some(speaker) => {
            let text = help::translated(text, |part| speaker.translate(&[], part, None, &|_| true));
            said((text, &speaker.charset))
        }
        // The program's own text.
        None => raw(text),
    }
}
