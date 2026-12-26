//! The command line. A word such as -La takes its values from the words that
//! follow, so this reads the words itself rather than through bu-opt.
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Text,
    Html,
    Json,
    Xml,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Disk,
    Paths,
    Tabs,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Names {
    #[default]
    Escaped,
    Question,
    Raw,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Version,
    Size,
    Modified,
    Changed,
    None,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Lines {
    #[default]
    Charset,
    Ansi,
    Console,
}

#[derive(Default)]
pub struct Options {
    pub all: bool,
    pub directories: bool,
    pub full: bool,
    pub follow: bool,
    pub one_file_system: bool,
    pub level: Option<usize>,
    pub patterns: Vec<Vec<u8>>,
    pub ignore: Vec<Vec<u8>>,
    pub fold: bool,
    pub match_directories: bool,
    pub git_ignore: bool,
    pub git_files: Vec<PathBuf>,
    pub prune: bool,
    pub file_limit: usize,
    pub source: Source,
    pub file_links: bool,

    pub names: Names,
    pub quote: bool,
    pub mode: bool,
    pub user: bool,
    pub group: bool,
    pub size: bool,
    /// The base of a scaled size, 1000 or 1024.
    pub scale: Option<u64>,
    pub usage: bool,
    pub date: bool,
    pub changed: bool,
    pub time_format: Option<Vec<u8>>,
    pub classify: bool,
    pub inode: bool,
    pub device: bool,
    pub meta_first: bool,

    pub sort: Sort,
    pub reverse: bool,
    pub directories_first: bool,
    pub files_first: bool,

    pub no_indent: bool,
    pub no_report: bool,
    pub lines: Lines,
    pub color: bool,
    pub no_color: bool,
    pub charset: Option<OsString>,
    pub format: Format,
    pub base: Vec<u8>,
    pub title: Option<OsString>,
    pub no_links: bool,
    pub intro: Option<PathBuf>,
    pub outro: Option<PathBuf>,
    pub hyperlink: bool,
    pub scheme: Option<OsString>,
    pub authority: Option<OsString>,
    pub output: Option<PathBuf>,
    /// -R, which only means something at a level.
    pub again: bool,
}

pub enum Request {
    List(Box<Options>, Vec<OsString>),
    Help,
    Version,
}

pub fn parse(words: Vec<OsString>) -> Result<Request, String> {
    let mut o = Options::default();
    let mut operands = Vec::new();
    let mut toggle = false;
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        if bytes == b"--" {
            operands.extend(words);
            break;
        } else if let Some(name) = bytes.strip_prefix(b"--") {
            let (name, value) = match name.iter().position(|&b| b == b'=') {
                Some(at) => (&name[..at], Some(OsStr::from_bytes(&name[at + 1..]).into())),
                None => (name, None),
            };
            let Ok(name) = std::str::from_utf8(name) else {
                return Err(invalid(&word));
            };
            if value.is_none() {
                match name {
                    "help" => return Ok(Request::Help),
                    "version" => return Ok(Request::Version),
                    "opt-toggle" => {
                        toggle = true;
                        continue;
                    }
                    "fromfile" => {
                        o.source = Source::Paths;
                        continue;
                    }
                    "fromtabfile" => {
                        o.source = Source::Tabs;
                        continue;
                    }
                    _ => {}
                }
                if let Some(flag) = o.long_flag(name) {
                    *flag = !toggle || !*flag;
                    continue;
                }
            }
            if !takes_value(name) {
                return Err(invalid(&word));
            }
            let value = value
                .or_else(|| words.next())
                .ok_or_else(|| format!("Missing argument to --{name}"))?;
            o.long_value(name, value)?;
        } else if bytes.len() > 1 && bytes[0] == b'-' {
            let mut at = 1;
            while let Some(&letter) = bytes.get(at) {
                at += 1;
                if let Some(flag) = o.short_flag(letter) {
                    *flag = !toggle || !*flag;
                    continue;
                }
                match letter {
                    b'v' => o.sort = Sort::Version,
                    b't' => o.sort = Sort::Modified,
                    b'U' => o.sort = Sort::None,
                    b'c' => (o.sort, o.changed) = (Sort::Changed, true),
                    b'h' => (o.size, o.scale) = (true, o.scale.or(Some(1024))),
                    b'q' => o.names = Names::Question,
                    b'N' => o.names = Names::Raw,
                    b'A' => o.lines = Lines::Ansi,
                    b'S' => o.lines = Lines::Console,
                    b'X' => o.format = Format::Xml,
                    b'J' => o.format = Format::Json,
                    b'L' if bytes.get(at).is_some_and(u8::is_ascii_digit) => {
                        let digits = bytes[at..].iter().take_while(|b| b.is_ascii_digit());
                        let end = at + digits.count();
                        o.level = Some(level(&bytes[at..end])?);
                        at = end;
                    }
                    b'L' | b'P' | b'I' | b'H' | b'T' | b'o' => {
                        let value = words.next().ok_or_else(|| {
                            format!("Missing argument to -{} option.", letter as char)
                        })?;
                        match letter {
                            b'L' => o.level = Some(level(value.as_bytes())?),
                            b'P' => o.patterns.push(value.into_vec()),
                            b'I' => o.ignore.push(value.into_vec()),
                            b'H' => (o.format, o.base) = (Format::Html, value.into_vec()),
                            b'T' => o.title = Some(value),
                            _ => o.output = Some(value.into()),
                        }
                    }
                    _ => {
                        let letter = String::from_utf8_lossy(&[letter]).into_owned();
                        return Err(format!("Invalid argument -`{letter}'."));
                    }
                }
            }
        } else {
            operands.push(word);
        }
    }
    if o.again && o.level.is_some() {
        return Err("-R with -L is not supported: it would write into each directory".into());
    }
    // With only directories to show, there is no kind to tell.
    o.classify &= !o.directories;
    Ok(Request::List(Box::new(o), operands))
}

fn invalid(word: &OsStr) -> String {
    format!("Invalid argument `{}'.", word.to_string_lossy())
}

/// The number that starts the text, however the text goes on.
fn number(text: &[u8]) -> usize {
    text.iter()
        .take_while(|b| b.is_ascii_digit())
        .fold(0usize, |n, b| {
            n.saturating_mul(10).saturating_add(usize::from(b - b'0'))
        })
}
fn level(text: &[u8]) -> Result<usize, String> {
    match number(text) {
        0 => Err("Invalid level, must be greater than 0.".into()),
        n => Ok(n),
    }
}

fn takes_value(name: &str) -> bool {
    const VALUES: &[&str] = &[
        "charset",
        "filelimit",
        "timefmt",
        "sort",
        "gitfile",
        "hintro",
        "houtro",
        "scheme",
        "authority",
    ];
    VALUES.contains(&name)
}

impl Options {
    fn short_flag(&mut self, letter: u8) -> Option<&mut bool> {
        Some(match letter {
            b'a' => &mut self.all,
            b'd' => &mut self.directories,
            b'f' => &mut self.full,
            b'l' => &mut self.follow,
            b'x' => &mut self.one_file_system,
            b'Q' => &mut self.quote,
            b'p' => &mut self.mode,
            b'u' => &mut self.user,
            b'g' => &mut self.group,
            b's' => &mut self.size,
            b'D' => &mut self.date,
            b'F' => &mut self.classify,
            b'r' => &mut self.reverse,
            b'i' => &mut self.no_indent,
            b'C' => &mut self.color,
            b'n' => &mut self.no_color,
            b'R' => &mut self.again,
            _ => return None,
        })
    }

    fn long_flag(&mut self, name: &str) -> Option<&mut bool> {
        Some(match name {
            "gitignore" => &mut self.git_ignore,
            "ignore-case" => &mut self.fold,
            "matchdirs" => &mut self.match_directories,
            "metafirst" => &mut self.meta_first,
            "prune" => &mut self.prune,
            "noreport" => &mut self.no_report,
            "du" => {
                self.size = true;
                &mut self.usage
            }
            "si" => {
                self.scale = Some(1000);
                &mut self.size
            }
            "inodes" => &mut self.inode,
            "device" => &mut self.device,
            "dirsfirst" => &mut self.directories_first,
            "filesfirst" => &mut self.files_first,
            "nolinks" => &mut self.no_links,
            "hyperlink" => &mut self.hyperlink,
            "fflinks" => &mut self.file_links,
            _ => return None,
        })
    }

    fn long_value(&mut self, name: &str, value: OsString) -> Result<(), String> {
        match name {
            "charset" => self.charset = Some(value),
            "filelimit" => self.file_limit = number(value.as_bytes()),
            "timefmt" => {
                self.date = true;
                self.time_format = Some(value.into_vec());
            }
            "sort" => {
                self.sort = match value.to_str() {
                    Some("name") => Sort::Name,
                    Some("version") => Sort::Version,
                    Some("size") => Sort::Size,
                    Some("mtime") => Sort::Modified,
                    Some("ctime") => Sort::Changed,
                    Some("none") => Sort::None,
                    _ => {
                        return Err(format!(
                            "Sort type '{}' not valid, should be one of: \
                             name,version,size,mtime,ctime,none",
                            value.to_string_lossy()
                        ))
                    }
                }
            }
            "gitfile" => {
                self.git_ignore = true;
                self.git_files.push(value.into());
            }
            "hintro" => self.intro = Some(value.into()),
            "houtro" => self.outro = Some(value.into()),
            "scheme" => self.scheme = Some(value),
            _ => self.authority = Some(value),
        }
        Ok(())
    }
}
