//! What setfont does on every console: it reads its command line, and finds
//! and reads fonts.
use bu_confont::{Report, DATA, FONT, NO_INPUT};
use bu_keyboard::front::Front;
use bu_psf::Table;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};

// sysexits(3)'s EX_USAGE, EX_OSERR, and EX_CANTCREAT.
pub const USAGE: u8 = 64;
pub const REFUSED: u8 = 71;
pub const NOT_SAVED: u8 = 73;

/// The most that a font's file may hold. The largest font takes a quarter of
/// it, and what a table takes in memory is many times its size here.
const MOST: usize = 2 << 20;

/// What the command line asks for.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Work {
    pub console: Option<OsString>,
    pub fonts: Vec<OsString>,
    pub font_file: Option<OsString>,
    pub full_file: Option<OsString>,
    pub screen_file: Option<OsString>,
    pub unicode_file: Option<OsString>,
    pub screen_map: Option<OsString>,
    pub unicode_map: Option<OsString>,
    pub size: Option<u32>,
    pub height: Option<u32>,
    pub double: bool,
    pub force: bool,
    pub reset: bool,
    pub verbose: u8,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Stop {
    Help,
    Version,
    Usage(String),
}

/// Each option, and whether it has a value.
const OPTIONS: &[(&str, &str, bool)] = &[
    ("-o", "--output-font", true),
    ("-O", "--output-fullfont", true),
    ("-om", "--output-consolemap", true),
    ("-ou", "--output-unicodemap", true),
    ("-m", "--consolemap", true),
    ("-u", "--unicodemap", true),
    ("", "--default8x", true),
    ("", "--font-height", true),
    ("-C", "--console", true),
    ("-d", "--double", false),
    ("-f", "--force", false),
    ("-R", "--reset", false),
    ("-v", "--verbose", false),
    ("-h", "--help", false),
    ("-V", "--version", false),
];

/// The rows that an option names.
fn rows(text: &[u8]) -> Option<u32> {
    let number: u32 = std::str::from_utf8(text).ok()?.parse().ok()?;
    (1..=32).contains(&number).then_some(number)
}

/// Read the command line. A word is one option, as kbd reads it: -om is not -o
/// with the value m, and options are not joined.
pub fn parse(args: &[OsString]) -> Result<Work, Stop> {
    let mut work = Work::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        if bytes == b"--" {
            work.fonts.extend(words.by_ref().cloned());
            break;
        }
        if !bytes.starts_with(b"-") {
            work.fonts.push(word.clone());
            continue;
        }
        let shown = word.to_string_lossy();
        let height = |text: &[u8]| {
            rows(text).ok_or_else(|| {
                let text = String::from_utf8_lossy(text);
                Stop::Usage(format!("bad option '{shown}': not a number '{text}'"))
            })
        };
        if bytes[1..].starts_with(b"h") && bytes.len() > 2 {
            work.height = Some(height(&bytes[2..])?);
            continue;
        }
        if let Some(size) = rows(&bytes[1..]) {
            work.size = Some(size);
            continue;
        }
        let long = bytes.starts_with(b"--");
        let equals = bytes.iter().position(|b| *b == b'=').filter(|_| long);
        let name = &bytes[..equals.unwrap_or(bytes.len())];
        let option = OPTIONS
            .iter()
            .find(|(short, full, _)| [*short, *full].map(str::as_bytes).contains(&name));
        let known = if long || bytes == b"-" {
            "invalid"
        } else {
            "unrecognized"
        };
        let unknown = || Stop::Usage(format!("{known} option '{shown}'"));
        let &(_, name, valued) = option.ok_or_else(unknown)?;
        let value = match (valued, equals) {
            (true, Some(at)) if at + 1 < bytes.len() => {
                OsStr::from_bytes(&bytes[at + 1..]).to_owned()
            }
            (true, None) if words.len() > 0 => words.next().cloned().unwrap_or_default(),
            (true, _) => {
                let name = shown.trim_start_matches('-').trim_end_matches('=');
                let message = format!("option '{name}' requires an argument");
                return Err(Stop::Usage(message));
            }
            (false, Some(_)) => return Err(unknown()),
            (false, None) => OsString::new(),
        };
        match name {
            "--output-font" => work.font_file = Some(value),
            "--output-fullfont" => work.full_file = Some(value),
            "--output-consolemap" => work.screen_file = Some(value),
            "--output-unicodemap" => work.unicode_file = Some(value),
            "--consolemap" => work.screen_map = Some(value),
            "--unicodemap" => work.unicode_map = Some(value),
            "--default8x" => work.size = Some(height(value.as_bytes())?),
            "--font-height" => work.height = Some(height(value.as_bytes())?),
            "--console" => work.console = Some(value),
            "--double" => work.double = true,
            "--force" => work.force = true,
            "--reset" => work.reset = true,
            "--verbose" => work.verbose = work.verbose.saturating_add(1),
            "--help" => return Err(Stop::Help),
            _ => return Err(Stop::Version),
        }
    }
    if work.reset && !work.fonts.is_empty() {
        let both = "Cannot both restore from character ROM and from file. Font unchanged.";
        return Err(Stop::Usage(both.to_owned()));
    }
    Ok(work)
}

/// The value of an option that `none` turns off.
pub fn wanted(map: &Option<OsString>) -> Option<&OsStr> {
    map.as_deref().filter(|name| *name != "none")
}

impl Work {
    /// Whether there is nothing to do but to load the default font.
    pub fn default_font(&self) -> bool {
        let files = [
            &self.font_file,
            &self.full_file,
            &self.screen_file,
            &self.unicode_file,
        ];
        self.fonts.is_empty()
            && !self.reset
            && files.iter().all(|file| file.is_none())
            && wanted(&self.screen_map).is_none()
            && wanted(&self.unicode_map).is_none()
    }
}

/// Read the command line, or give the status to exit with when it asks for the
/// help or the version, or is wrong.
pub fn start(front: &Front, args: &[OsString]) -> Result<Work, ExitCode> {
    parse(args).map_err(|stop| match stop {
        Stop::Help => front.printed(bu_diag::stdout(|out| writeln!(out, "{}", front.help))),
        Stop::Version => front.printed(bu_diag::print_version(front.name, front.version)),
        Stop::Usage(message) => {
            front.error(message, USAGE);
            front.usage()
        }
    })
}

/// The characters of a font's table that a console can map, each with its
/// position. It has no sequences and nothing past U+ffff, and the last glyph
/// for a character is the one it shows.
pub fn pairs(table: &Table) -> Vec<[u16; 2]> {
    let mut pairs = BTreeMap::new();
    for (position, entries) in table.iter().enumerate() {
        for entry in entries.iter().filter(|entry| entry.len() == 1) {
            if let Ok(character) = u16::try_from(entry[0]) {
                pairs.insert(character, position as u16);
            }
        }
    }
    pairs.into_iter().map(|(c, p)| [c, p]).collect()
}

/// The file with the font `name`.
pub fn find(name: &OsStr, report: &mut Report<'_>) -> Result<PathBuf, u8> {
    FONT.find(name).ok_or_else(|| {
        let name = name.to_string_lossy();
        report.say(format_args!("Unable to find file: {name}"));
        NO_INPUT
    })
}

/// What the file that was found for `name` holds.
pub fn read(path: &Path, name: &OsStr, report: &mut Report<'_>) -> Result<Vec<u8>, u8> {
    let shown = path.to_string_lossy();
    let data = bu_confont::read(path, name).map_err(|e| {
        let reason = bu_diag::file_error(&e);
        report.say(format_args!("Unable to read file: {shown}: {reason}"));
        NO_INPUT
    })?;
    if data.len() > MOST {
        report.say(format_args!("{shown}: a font holds 2 MiB at most"));
        return Err(DATA);
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &str) -> Result<Work, Stop> {
        let words: Vec<OsString> = words.split(' ').map(OsString::from).collect();
        parse(&words)
    }

    #[test]
    fn a_word_is_one_option() {
        let work = line("-om a -o m x -16 -h8 -ou -v --font-height=9 -- -d").unwrap();
        assert_eq!(work.screen_file, Some("a".into()));
        assert_eq!(work.font_file, Some("m".into()));
        assert_eq!(work.unicode_file, Some("-v".into()));
        assert_eq!((work.size, work.height), (Some(16), Some(9)));
        assert_eq!(work.fonts, ["x", "-d"]);
        assert!(!work.double && work.verbose == 0);
        for refused in ["-fv", "-unone", "-", "--rese", "-0", "-33", "-h33", "-hx"] {
            assert!(matches!(line(refused), Err(Stop::Usage(_))), "{refused}");
        }
        for refused in ["-m", "--reset=x", "--default8x=x", "-R a"] {
            assert!(matches!(line(refused), Err(Stop::Usage(_))), "{refused}");
        }
        assert_eq!(line("-h --bogus"), Err(Stop::Help));
    }

    #[test]
    fn the_default_font_is_for_a_line_that_asks_for_nothing_else() {
        for words in ["-v", "-16", "-h8 -d", "-m none -u none"] {
            assert!(line(words).unwrap().default_font(), "{words}");
        }
        for words in ["a", "-R", "-16 -o a", "-ou a", "-m a", "-u a"] {
            assert!(!line(words).unwrap().default_font(), "{words}");
        }
    }
}
