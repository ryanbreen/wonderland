#![forbid(unsafe_code)]
mod items;
pub mod translit;

use bu_collate::Collation;
use bu_locale::charset;
use bu_nls::find::{self, Locales, Missing};
use bu_nls::format::{Category, File, CATEGORIES};
use bu_nls::{archive, current};
use bu_opt::{Arg, Spec};
use items::{Item, Kind};
use std::collections::BTreeSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;
use translit::Translit;

const OPTIONS: &[Spec] = &[
    Spec::new("all-locales", Some('a'), Arg::Flag),
    Spec::new("charmaps", Some('m'), Arg::Flag),
    Spec::new("category-name", Some('c'), Arg::Flag),
    Spec::new("keyword-name", Some('k'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const USAGE: &str = "Usage: locale [-av] [-m] [-ck] [NAME ...]\n";
const HELP: &str = "Usage: locale [-av] [-m] [-ck] [NAME ...]
Read locale settings. NAME can be a category or one of its keywords.
  -a, --all-locales    list available locales
  -m, --charmaps       show character maps
  -v, --verbose        include identification details with -a
  -c, --category-name  label each request with its category
  -k, --keyword-name   label each value with its keyword
  -?, --help           describe the options
      --usage          show the synopsis
  -V, --version        print the release
";
const CHARMAPS: &str = "/usr/share/i18n/charmaps";

/// These three commands use the two-part diagnostic of the argp interface.
pub fn option_error(prog: &str, reason: &OsStr, status: u8) -> ExitCode {
    let mut err = io::stderr().lock();
    let _ = write!(err, "{prog}: ")
        .and_then(|_| err.write_all(reason.as_bytes()))
        .and_then(|_| {
            writeln!(
                err,
                "\nTry \x60{prog} --help' or \x60{prog} --usage' for more information."
            )
        });
    status.into()
}

fn variable(name: &str) -> OsString {
    env::var_os(name).unwrap_or_default()
}

/// The settings, in a form that the shell reads.
fn settings(out: &mut impl Write) -> io::Result<()> {
    let categories = CATEGORIES.iter().map(|c| c.name);
    for key in ["LANG", "LANGUAGE"]
        .into_iter()
        .chain(categories)
        .chain(["LC_ALL"])
    {
        let (value, explicit) = if Category::named(key.as_bytes()).is_some() {
            current(key)
        } else {
            (variable(key), true)
        };
        write!(out, "{key}=")?;
        if key == "LANGUAGE" {
            out.write_all(value.as_bytes())?;
            out.write_all(b"\n")?;
            continue;
        }
        if !explicit {
            out.write_all(b"\"")?
        }
        for &b in value.as_bytes() {
            if matches!(b, b'$' | b'\x60' | b'"' | b'\\')
                || (explicit && b" \t;|&()<>*?[]'".contains(&b))
            {
                out.write_all(b"\\")?
            }
            out.write_all(&[b])?;
        }
        if !explicit {
            out.write_all(b"\"")?
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// The locales of a run, after those that cannot be used were left out.
struct Setting {
    locales: Locales,
    /// The locale of each category.
    names: [OsString; 12],
}

/// The character set of a locale that is built in rather than installed:
/// C.UTF-8 is there on every system, and has the values of C.
fn builtin(name: &OsStr) -> Option<&'static str> {
    if find::is_builtin(name) {
        return Some("ANSI_X3.4-1968");
    }
    let is_utf8 = find::normalized(name) == "C.utf8";
    is_utf8.then_some("UTF-8")
}

impl Setting {
    /// Use the locales of the environment, and warn of those that are not
    /// there. `all` is what the third setting is for, if there is one.
    fn new(all: Option<&'static str>) -> Self {
        let mut setting = Self {
            locales: Locales::new(),
            names: Default::default(),
        };
        setting.names.fill("C".into());
        let mut failed = false;
        for key in ["LC_CTYPE", "LC_MESSAGES"].into_iter().chain(all) {
            let mut names = setting.names.clone();
            let wanted = CATEGORIES
                .iter()
                .enumerate()
                .filter(|(_, category)| key == "LC_ALL" || category.name == key);
            let mut problem = None;
            for (n, category) in wanted {
                let (name, _) = current(category.name);
                if builtin(&name).is_none()
                    && !bu_nls::is_built_in(&name, *category)
                    && !bu_nls::has_lines(&name, *category)
                {
                    if let Err(e) = setting.locales.load(&name, *category) {
                        problem = Some(e);
                        break;
                    }
                }
                names[n] = name;
            }
            match problem {
                None => setting.names = names,
                Some(missing) => {
                    failed = true;
                    let reason = match missing {
                        Missing::NotFound => "No such file or directory",
                        Missing::Invalid => "Invalid argument",
                    };
                    let _ = writeln!(
                        io::stderr(),
                        "locale: Cannot set {key} to default locale: {reason}"
                    );
                }
            }
        }
        if let Some(path) = env::var_os("LOCPATH").filter(|_| failed) {
            let _ = io::stderr().write_all(
                &[
                    b"warning: The LOCPATH variable is set to \"",
                    path.as_bytes(),
                    b"\"\n",
                ]
                .concat(),
            );
        }
        setting
    }

    fn values(&self, category: Category) -> Values {
        let at = CATEGORIES.iter().position(|&c| c == category);
        let name = at.map_or(OsStr::new("C"), |at| &self.names[at]);
        match self.locales.load(name, category) {
            Ok(file) if !find::is_builtin(name) => Values::File(file),
            _ if bu_nls::is_built_in(name, category) => Values::Default("UTF-8".into()),
            _ if bu_nls::has_lines(name, category) => Values::Lines {
                codeset: codeset_of_lines(name),
                category: category.name,
                lines: bu_nls::lines(name, category).unwrap_or_default(),
            },
            _ => Values::Default(builtin(name).unwrap_or("ANSI_X3.4-1968").into()),
        }
    }
}

/// The character set of a locale of macOS or FreeBSD, which is the end of its name. Without that,
/// it is UTF-8.
fn codeset_of_lines(name: &OsStr) -> String {
    let codeset = find::codeset_of_name(name).unwrap_or(b"UTF-8");
    String::from_utf8_lossy(codeset).into_owned()
}

/// The name of the character set of the locale that the environment selects,
/// that of C when a category names a locale that is not installed.
pub fn current_codeset() -> String {
    let locales = Locales::new();
    let mut codeset = "ANSI_X3.4-1968".to_owned();
    for category in CATEGORIES {
        let (name, _) = current(category.name);
        let of_category = match (builtin(&name), locales.load(&name, category)) {
            (Some(name), _) => name.to_owned(),
            (None, Ok(file)) => {
                String::from_utf8_lossy(find::codeset(&file, category)).into_owned()
            }
            (None, Err(_)) if bu_nls::is_built_in(&name, category) => "UTF-8".into(),
            (None, Err(_)) if bu_nls::has_lines(&name, category) => codeset_of_lines(&name),
            (None, Err(_)) => return "ANSI_X3.4-1968".into(),
        };
        if category.name == "LC_CTYPE" {
            codeset = of_category;
        }
    }
    codeset
}

/// The character set of LC_CTYPE in the environment. A locale that is not
/// installed has the character set in its name, or UTF-8. The replacements of
/// the locale come with it if they had to be read.
pub fn character_set() -> (Vec<u8>, Option<Translit>) {
    let ctype = CATEGORIES[0];
    let (name, _) = current(ctype.name);
    if find::is_builtin(&name) {
        return (b"ANSI_X3.4-1968".into(), None);
    }
    let codeset = find::codeset_of_name(&name);
    // This is the character set, whether the locale is installed or not.
    if codeset.is_some_and(|codeset| find::normalized_codeset(codeset) == b"utf8") {
        return (b"UTF-8".into(), None);
    }
    match Locales::new().load(&name, ctype) {
        Ok(file) => {
            let codeset = find::codeset(&file, ctype).to_vec();
            (codeset, Some(Translit::File(file)))
        }
        Err(_) => (codeset.unwrap_or(b"UTF-8").to_vec(), None),
    }
}

/// What stands for the characters that a set does not have, by LC_CTYPE in the
/// environment. A locale that is not installed has the replacements of C.UTF-8.
pub fn replacements() -> Translit {
    let ctype = CATEGORIES[0];
    let (name, _) = current(ctype.name);
    let c_locale = find::is_builtin(&name);
    if !c_locale {
        if let Ok(file) = Locales::new().load(&name, ctype) {
            return Translit::File(file);
        }
    }
    Translit::BuiltIn { c_locale }
}

/// Where the values of a category come from: a compiled file, or the C
/// locale with this character set.
enum Values {
    File(File),
    Default(String),
    /// The lines of text of macOS and FreeBSD. What they lack has the value of the C locale.
    Lines {
        codeset: String,
        category: &'static str,
        lines: Vec<Vec<u8>>,
    },
}

/// The lines that have the value of an element: the first of them, and how many.
fn lines_of(category: &str, item: &Item) -> Option<(usize, usize)> {
    Some(match (category, item.element) {
        ("LC_NUMERIC", at @ 0..=2) | ("LC_MONETARY", at @ 0..=14) => (at, 1),
        // The values for the international currency are those of the local one.
        ("LC_MONETARY", at @ 16..=21) => (at - 7, 1),
        ("LC_MESSAGES", at @ 0..=3) => (at, 1),
        ("LC_TIME", at) => match at {
            0 => (24, 7),
            7 => (31, 7),
            14 | 135 => (0, 12),
            26 => (12, 12),
            38 => (41, 2),
            40 => (40, 1),
            41 => (39, 1),
            42 => (38, 1),
            43 => (57, 1),
            108 => (43, 1),
            111 => (44, 12),
            _ => return None,
        },
        _ => return None,
    })
}

fn signed(byte: u8) -> String {
    (byte as i8).to_string()
}

impl Values {
    /// Write a value, in quotes if it is shown with its name.
    fn write(&self, out: &mut impl Write, item: &Item, named: bool) -> io::Result<()> {
        let quote: &[u8] = if named { b"\"" } else { b"" };
        // A list with quotes around each of its strings.
        let list = |strings: &[&[u8]]| -> Vec<u8> {
            if strings.is_empty() {
                return Vec::new();
            }
            let between = [quote, b";", quote].concat();
            [quote, &strings.join(&between[..]), quote].concat()
        };
        let file = match self {
            Self::File(file) => file,
            Self::Lines {
                codeset,
                category,
                lines,
            } => {
                let found = lines_of(category, item).and_then(|(at, n)| lines.get(at..at + n));
                let Some(found) = found else {
                    return Self::Default(codeset.clone()).write(out, item, named);
                };
                let bytes = match item.kind {
                    Kind::Text | Kind::Texts(_) => [quote, &found.join(&b';'), quote].concat(),
                    _ if found[0].is_empty() => item.default.into(),
                    _ => found[0].clone(),
                };
                return out.write_all(&bytes);
            }
            Self::Default(codeset) => {
                let text = match (item.name, codeset.as_str()) {
                    ("ctype-mb-cur-max", "UTF-8") => "6".into(),
                    // What the reference finds there in a locale without eras.
                    ("time-era-entries", "UTF-8") => "S".into(),
                    _ if item.default == "@" => codeset.to_owned(),
                    _ if item.name == "category" => item.default.replace('@', codeset),
                    _ => item.default.to_owned(),
                };
                let bytes = match item.kind {
                    Kind::Names => list(&text.split(';').map(str::as_bytes).collect::<Vec<_>>()),
                    Kind::Text | Kind::Texts(_) | Kind::Category => {
                        [quote, text.as_bytes(), quote].concat()
                    }
                    _ => text.into_bytes(),
                };
                return out.write_all(&bytes);
            }
        };
        let at = item.element;
        let bytes = match item.kind {
            Kind::Text => [quote, file.string(at), quote].concat(),
            Kind::Texts(n) => [quote, &file.strings(at, n).join(&b";"[..]), quote].concat(),
            Kind::Category => {
                // Only the first standard is shown, and a place for each
                // of twelve more, as the reference has it.
                let codeset = file.string(at + 1);
                [quote, file.string(at), b";", codeset, b";;;;;;;;;;;", quote].concat()
            }
            Kind::Names => {
                let strings = file.strings(at, 256);
                let count = strings.iter().take_while(|s| !s.is_empty()).count();
                list(&strings[..count])
            }
            Kind::Eras => list(&file.strings(at, file.word(items::ERAS).min(1000) as usize)),
            Kind::Digits => {
                let strings = file.strings(at, 100);
                let count = strings
                    .iter()
                    .rposition(|s| !s.is_empty())
                    .map_or(0, |last| last + 1);
                list(&strings[..count])
            }
            Kind::Byte => signed(file.byte(at)).into_bytes(),
            Kind::Word => file.word(at).to_string().into_bytes(),
            Kind::Words(n) => {
                let words: Vec<String> = file.words(at).take(n).map(|w| w.to_string()).collect();
                words.join(";").into_bytes()
            }
            Kind::Grouping => {
                let sizes: Vec<String> = file
                    .string(at)
                    .iter()
                    .map(|&b| if b == 0x7f { "-1".into() } else { signed(b) })
                    .collect();
                if sizes.is_empty() {
                    b"-1".to_vec()
                } else {
                    sizes.join(";").into_bytes()
                }
            }
        };
        out.write_all(&bytes)
    }
}

/// Write a category or the value of a keyword. The answer tells whether
/// there is one of that name.
fn query(
    out: &mut impl Write,
    setting: &Setting,
    name: &OsStr,
    show_category: bool,
    show_name: bool,
) -> io::Result<bool> {
    for category in CATEGORIES {
        let all = name == category.name;
        let items = items::items(category.name);
        let mut wanted = items.iter().filter(|i| all || name == i.name).peekable();
        if wanted.peek().is_none() {
            continue;
        }
        if show_category {
            writeln!(out, "{}", category.name)?;
        }
        let values = setting.values(category);
        for item in wanted {
            if show_name {
                write!(out, "{}=", item.name)?;
            }
            values.write(out, item, show_name)?;
            out.write_all(b"\n")?;
        }
        return Ok(true);
    }
    Ok(false)
}

/// What `locale -av` shows of a locale.
fn describe(out: &mut impl Write, file: &File) -> io::Result<()> {
    let items = items::items("LC_IDENTIFICATION");
    for item in items.iter().filter(|i| i.kind == Kind::Text) {
        let value = file.string(item.element);
        let name = match item.name {
            "identification-codeset" => "codeset",
            name => name,
        };
        if !value.is_empty() {
            write!(out, "{name:>9} | ")?;
            out.write_all(value)?;
            out.write_all(b"\n")?;
        }
    }
    Ok(())
}

fn installed(out: &mut impl Write, verbose: bool) -> io::Result<()> {
    let identification = CATEGORIES[11];
    let system = Path::new(find::SYSTEM);
    let path = system.join(archive::NAME);
    let archive = archive::Archive::open(&path).ok();
    let order = Collation::current();
    let mut found = Vec::new();
    if let Some(archive) = &archive {
        for (name, entry) in &archive.locales {
            let data = archive.data(entry.place(11)).ok();
            let file = data.and_then(|data| File::parse(identification, data).ok());
            let place = [b"archive: ", path.as_os_str().as_bytes()].concat();
            found.push((OsStr::from_bytes(name).to_owned(), place, file));
        }
    }
    let archived = found.len();
    let known: BTreeSet<_> = found.iter().map(|(name, ..)| name.clone()).collect();
    for dir in fs::read_dir(system).into_iter().flatten().flatten() {
        // A program finds the one in the archive first.
        if known.contains(&dir.file_name()) {
            continue;
        }
        let path = dir.path();
        if let Some(file) = find::read(&path.join(identification.file()), identification) {
            let place = [b"directory: ", path.as_os_str().as_bytes()].concat();
            found.push((dir.file_name(), place, Some(file)));
        }
    }
    // macOS and FreeBSD have them as text, and say nothing of them for -v.
    let text = bu_nls::text_directory(&|key| env::var_os(key));
    for dir in fs::read_dir(text).into_iter().flatten().flatten() {
        if !verbose && bu_nls::has_lines(&dir.file_name(), CATEGORIES[0]) {
            found.push((dir.file_name(), Vec::new(), None));
        }
    }
    if verbose {
        let (archive, directories) = found.split_at_mut(archived);
        for part in [archive, directories] {
            part.sort_by(|(a, ..), (b, ..)| order.compare(a.as_bytes(), b.as_bytes()));
        }
        for (n, (name, place, file)) in found.iter().enumerate() {
            if n != 0 {
                out.write_all(b"\n")?;
            }
            out.write_all(b"locale: ")?;
            let name = name.as_bytes();
            out.write_all(&name[..name.len().min(15)])?;
            write!(out, "{:1$}", "", 15usize.saturating_sub(name.len()))?;
            out.write_all(b" ")?;
            out.write_all(place)?;
            writeln!(out, "\n{:-<79}", "")?;
            if let Some(file) = file {
                describe(out, file)?;
            }
        }
        return Ok(());
    }
    let mut names = BTreeSet::from([OsString::from("C"), "C.utf8".into(), "POSIX".into()]);
    names.extend(found.into_iter().map(|(name, ..)| name));
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_by(|a, b| order.compare(a.as_bytes(), b.as_bytes()));
    for name in names {
        out.write_all(name.as_bytes())?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// The name that a character map file gives its character set.
fn code_set_name(path: &Path) -> Option<Vec<u8>> {
    /// The beginning of a file is enough, as the name comes first.
    struct Head(Vec<u8>);
    impl Write for Head {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0.len() >= 4096 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            self.0.extend(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut data = fs::read(path).ok()?;
    if data.starts_with(b"\x1f\x8b") {
        let mut head = Head(Vec::new());
        let mut work = bu_flate::Work::limited(1 << 24);
        let _ = bu_flate::decode(&mut &data[..], &mut head, bu_flate::Format::Gzip, &mut work);
        data = head.0;
    }
    data.split(|&b| b == b'\n').take(100).find_map(|line| {
        let name = line.strip_prefix(b"<code_set_name>")?.trim_ascii();
        Some(name.iter().copied().filter(|&b| b != b'"').collect())
    })
}

fn charmaps(out: &mut impl Write) -> io::Result<()> {
    let mut names = BTreeSet::new();
    for file in fs::read_dir(CHARMAPS).into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.as_bytes();
        names.insert(name.strip_suffix(b".gz").unwrap_or(name).to_vec());
        names.extend(code_set_name(&file.path()));
    }
    // Without files there are the character sets that are built in.
    if names.is_empty() {
        let known = charset::names().filter(|name| charset::fits_locale(name));
        names.extend(known.map(|name| name.as_bytes().to_vec()));
    }
    for name in names {
        out.write_all(&name)?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("locale");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return option_error("locale", &e, 64),
    };
    let has = |key| p.options.iter().any(|o| o.name == key);
    if has("help") {
        return diag.help(HELP, 0);
    }
    if has("usage") {
        return diag.help(USAGE, 0);
    }
    if has("version") {
        return diag.version(env!("CARGO_PKG_VERSION"), 0);
    }
    let setting = Setting::new(if has("all-locales") {
        Some("LC_COLLATE")
    } else if has("charmaps") {
        None
    } else {
        Some("LC_ALL")
    });
    let mut status = 0;
    let result = bu_diag::stdout(|out| {
        if has("all-locales") {
            return installed(out, has("verbose"));
        }
        if has("charmaps") {
            return charmaps(out);
        }
        let labels = has("category-name") || has("keyword-name");
        if p.operands.is_empty() && !labels {
            return settings(out);
        }
        for name in &p.operands {
            if !query(
                out,
                &setting,
                name,
                has("category-name"),
                has("keyword-name"),
            )? {
                status = 1;
                let text = [b"locale: unknown name \"", name.as_bytes(), b"\"\n"].concat();
                let _ = io::stderr().write_all(&text);
                break;
            }
        }
        Ok(())
    });
    if result.is_ok() {
        return status.into();
    }
    diag.finish(result, 1)
}
