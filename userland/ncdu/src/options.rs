//! The command line, and the files with options that ncdu(1) has.
use crate::{
    scan::{Options, Pattern},
    tree::{Column, Sort},
};
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, BufReader, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub const HELP: &str = "\
Usage: ncdu [OPTION]... [FOLDER]
Show what takes the space in a folder, from the largest to the smallest.

What to do:
  -h, --help                  show this help and leave
  -v, -V, --version           show the version and leave
  -f FILE                     show what is in an export, - for standard input
  -o FILE                     write an export instead, - for standard output
  -e, --extended              keep owners, permissions, and times too
      --ignore-config         read no file with options

What to count:
  -x, --one-file-system       leave out other file systems
      --exclude PATTERN       leave out what fits the pattern
  -X, --exclude-from FILE     leave out what fits a line of the file
      --exclude-caches        leave out folders with a CACHEDIR.TAG
  -L, --follow-symlinks       count the file that a link leads to
      --exclude-kernfs        leave out the file systems of the kernel

While it reads:
  -0, -1, -2                  show nothing, one line, or a window
  -q, --slow-ui-updates       show it every two seconds

What the screen allows and shows; each of these also has an opposite:
      --enable-shell          key b opens a shell
      --enable-delete         key d deletes
      --enable-refresh        key r reads the folder again
  -r                          delete nothing; twice, open no shell either
      --si                    units of 1000 instead of 1024
      --apparent-size         the length of files, not their space on the disk
      --hide-hidden           hide what starts with a dot or is left out
      --show-itemcount        a column with the number of items
      --show-mtime            a column with the last change, with -e
      --show-graph            a column with a bar
      --show-percent          a column with the share of the folder
      --graph-style STYLE     hash, half-block, or eighth-block
      --sort COLUMN[-asc|-desc]
                              disk-usage, name, apparent-size, itemcount, or
                              mtime
      --enable-natsort        compare the numbers in names as numbers
      --group-directories-first
                              folders come before files
      --confirm-quit          ask before leaving
      --confirm-delete        ask before deleting
      --color SCHEME          off, dark, or dark-bg
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Graph {
    Hash,
    Half,
    Eighth,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scheme {
    Off,
    Dark,
    DarkBackground,
}

/// What the browser shows and allows.
#[derive(Clone, Debug)]
pub struct View {
    /// None is what is usual: yes for a folder, and no for an export.
    pub shell: Option<bool>,
    pub delete: Option<bool>,
    pub refresh: Option<bool>,
    pub si: bool,
    pub apparent: bool,
    pub hidden: bool,
    pub items: bool,
    pub changed: bool,
    pub graph: bool,
    pub percent: bool,
    pub style: Graph,
    pub sort: Sort,
    pub ask_quit: bool,
    pub ask_delete: bool,
    pub scheme: Scheme,
}

#[derive(Clone)]
pub struct Settings {
    pub scan: Options,
    pub view: View,
    pub import: Option<OsString>,
    pub export: Option<OsString>,
    pub folder: Option<OsString>,
    /// `-0`, `-1`, and `-2`
    pub progress: Option<u8>,
    pub slow: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            scan: Options::default(),
            view: View {
                shell: None,
                delete: None,
                refresh: None,
                si: false,
                apparent: false,
                hidden: true,
                items: false,
                changed: false,
                graph: true,
                percent: false,
                style: Graph::Hash,
                sort: Sort {
                    column: Column::Disk,
                    descending: true,
                    folders_first: false,
                    natural: true,
                },
                ask_quit: false,
                ask_delete: true,
                scheme: Scheme::Off,
            },
            import: None,
            export: None,
            folder: None,
            progress: None,
            slow: false,
        }
    }
}

pub enum Run {
    Help,
    Version,
    Go(Box<Settings>),
}

/// The words of a command line, or of one line of a file.
struct Words {
    left: VecDeque<Vec<u8>>,
    /// The other letters of `-xe`.
    letters: Vec<u8>,
    /// What `--name=` had behind it.
    value: Option<Vec<u8>>,
    ended: bool,
}
enum Word {
    Option(Vec<u8>),
    Other(Vec<u8>),
}

fn text(bytes: &[u8]) -> String {
    crate::text::visible(bytes, 0)
}

impl Words {
    fn new(words: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self {
            left: words.into_iter().collect(),
            letters: Vec::new(),
            value: None,
            ended: false,
        }
    }
    fn next(&mut self) -> Result<Option<Word>, String> {
        if !self.letters.is_empty() {
            return Ok(Some(Word::Option(vec![b'-', self.letters.remove(0)])));
        }
        let Some(word) = self.left.pop_front() else {
            return Ok(None);
        };
        if self.ended || !word.starts_with(b"-") {
            return Ok(Some(Word::Other(word)));
        }
        if word == b"--" {
            self.ended = true;
            return self.next();
        }
        if word == b"-" {
            return Err("Invalid option '-'.".into());
        }
        if !word.starts_with(b"--") {
            self.letters = word[1..].to_vec();
            return self.next();
        }
        let end = word.iter().position(|&b| b == b'=');
        self.value = end.map(|end| word[end + 1..].to_vec());
        Ok(Some(Word::Option(
            word[..end.unwrap_or(word.len())].to_vec(),
        )))
    }
    fn value(&mut self, option: &[u8]) -> Result<Vec<u8>, String> {
        if !self.letters.is_empty() {
            return Ok(std::mem::take(&mut self.letters));
        }
        let value = self.value.take().or_else(|| self.left.pop_front());
        value.ok_or_else(|| format!("Option '{}' requires an argument.", text(option)))
    }
}

/// Where an option stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    File,
    Line,
    /// On the command line, which is read a second time after the files.
    Look,
}

/// What kept a line from its effect.
enum Bad {
    Unknown(Vec<u8>),
    Said(String),
}
impl std::convert::From<String> for Bad {
    fn from(text: String) -> Self {
        Self::Said(text)
    }
}

impl Settings {
    /// An option that a file can have too. True if there is one with this name.
    fn option(&mut self, name: &[u8], words: &mut Words, from: From) -> Result<bool, String> {
        let view = &mut self.view;
        let value = |words: &mut Words| {
            let value = words.value(name)?;
            // A shell does this for the command line.
            let home = std::env::var_os("HOME").filter(|_| from == From::File);
            Ok::<_, String>(match (home, value.strip_prefix(b"~/")) {
                (Some(home), Some(rest)) => [home.as_bytes(), b"/", rest].concat(),
                _ => value,
            })
        };
        match name {
            b"-e" | b"--extended" => self.scan.extended = true,
            b"--no-extended" => self.scan.extended = false,
            b"-x" | b"--one-file-system" => self.scan.one_file_system = true,
            b"--cross-file-system" => self.scan.one_file_system = false,
            b"--exclude" => self.scan.patterns.push(Pattern::new(&value(words)?)),
            b"-X" | b"--exclude-from" => {
                let path = value(words)?;
                if from == From::Look {
                    return Ok(true);
                }
                let failed = |e| cannot_open(&path, &e);
                let file = File::open(OsStr::from_bytes(&path)).map_err(failed)?;
                for line in BufReader::new(file).split(b'\n') {
                    let line = line.map_err(|e| {
                        format!(
                            "Error reading from {}: {}",
                            text(&path),
                            bu_diag::file_error(&e)
                        )
                    })?;
                    let line = line.strip_suffix(b"\r").unwrap_or(&line);
                    if !line.is_empty() {
                        self.scan.patterns.push(Pattern::new(line));
                    }
                }
            }
            b"--include-caches" => self.scan.exclude_caches = false,
            b"--exclude-caches" => self.scan.exclude_caches = true,
            b"-L" | b"--follow-symlinks" => self.scan.follow = true,
            b"--no-follow-symlinks" => self.scan.follow = false,
            b"--include-kernfs" => self.scan.exclude_kernfs = false,
            b"--exclude-kernfs" => self.scan.exclude_kernfs = true,
            b"--exclude-firmlinks" if cfg!(target_os = "macos") => {
                return Err("Option '--exclude-firmlinks' is not supported on this system.".into());
            }
            b"--exclude-firmlinks" | b"--follow-firmlinks" => (),
            b"-0" => self.progress = Some(0),
            b"-1" => self.progress = Some(1),
            b"-2" => self.progress = Some(2),
            b"-q" | b"--slow-ui-updates" => self.slow = true,
            b"--fast-ui-updates" => self.slow = false,
            b"--enable-shell" => view.shell = Some(true),
            b"--disable-shell" => view.shell = Some(false),
            b"--enable-delete" => view.delete = Some(true),
            b"--disable-delete" => view.delete = Some(false),
            b"--enable-refresh" => view.refresh = Some(true),
            b"--disable-refresh" => view.refresh = Some(false),
            b"-r" if view.delete == Some(false) => view.shell = Some(false),
            b"-r" => view.delete = Some(false),
            b"--si" => view.si = true,
            b"--no-si" => view.si = false,
            b"--disk-usage" => view.apparent = false,
            b"--apparent-size" => view.apparent = true,
            b"--show-hidden" => view.hidden = true,
            b"--hide-hidden" => view.hidden = false,
            b"--show-itemcount" => view.items = true,
            b"--hide-itemcount" => view.items = false,
            b"--show-mtime" => view.changed = true,
            b"--hide-mtime" => view.changed = false,
            b"--show-graph" => view.graph = true,
            b"--hide-graph" => view.graph = false,
            b"--show-percent" => view.percent = true,
            b"--hide-percent" => view.percent = false,
            b"--graph-style" => {
                let style = value(words)?;
                view.style = match &style[..] {
                    b"hash" => Graph::Hash,
                    b"half-block" => Graph::Half,
                    b"eighth-block" => Graph::Eighth,
                    _ => return Err(format!("Unknown --graph-style option: {}.", text(&style))),
                }
            }
            b"--sort" => {
                let given = value(words)?;
                let (name, order) = [(&b"-asc"[..], false), (b"-desc", true)]
                    .into_iter()
                    .find_map(|(end, down)| Some((given.strip_suffix(end)?, Some(down))))
                    .unwrap_or((&given, None));
                let (column, down) = match name {
                    b"name" => (Column::Name, false),
                    b"mtime" => (Column::Changed, false),
                    b"disk-usage" => (Column::Disk, true),
                    b"apparent-size" => (Column::Size, true),
                    b"itemcount" => (Column::Items, true),
                    _ => {
                        return Err(format!("Invalid argument to --sort: '{}'.", text(&given)));
                    }
                };
                (view.sort.column, view.sort.descending) = (column, order.unwrap_or(down));
            }
            b"--enable-natsort" => view.sort.natural = true,
            b"--disable-natsort" => view.sort.natural = false,
            b"--group-directories-first" => view.sort.folders_first = true,
            b"--no-group-directories-first" => view.sort.folders_first = false,
            b"--confirm-quit" => view.ask_quit = true,
            b"--no-confirm-quit" => view.ask_quit = false,
            b"--confirm-delete" => view.ask_delete = true,
            b"--no-confirm-delete" => view.ask_delete = false,
            b"--color" => {
                let scheme = value(words)?;
                view.scheme = match &scheme[..] {
                    b"off" => Scheme::Off,
                    b"dark" => Scheme::Dark,
                    b"dark-bg" => Scheme::DarkBackground,
                    _ => return Err(format!("Unknown --color option: {}", text(&scheme))),
                }
            }
            _ => return Ok(false),
        }
        no_value(name, words)?;
        Ok(true)
    }

    fn line(&mut self, line: &[u8]) -> Result<(), Bad> {
        // The option ends at the first blank, or at a = before that.
        let end = line.iter().position(|b| matches!(b, b' ' | b'\t' | b'='));
        let (first, rest) = line.split_at(end.unwrap_or(line.len()));
        let mut words = vec![first.to_vec()];
        match rest.first() {
            Some(b'=') => words[0] = line.to_vec(),
            Some(_) => words.push(rest.trim_ascii_start().to_vec()),
            None => (),
        }
        let mut words = Words::new(words);
        while let Some(word) = words.next()? {
            let (Word::Option(name) | Word::Other(name)) = word;
            if !name.starts_with(b"-") || !self.option(&name, &mut words, From::File)? {
                return Err(Bad::Unknown(name));
            }
        }
        Ok(())
    }

    fn file(&mut self, path: &Path) -> Result<(), String> {
        let name = text(path.as_os_str().as_bytes());
        let hint = "Run with --ignore-config to skip reading config files.";
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(());
            }
            Err(e) => {
                return Err(format!(
                    "Error opening {name}: {}.\n{hint}",
                    bu_diag::file_error(&e)
                ));
            }
        };
        for line in BufReader::new(file).split(b'\n') {
            let line = line.map_err(|e| {
                format!(
                    "Error reading from {name}: {}\n{hint}",
                    bu_diag::file_error(&e)
                )
            })?;
            let line = line.trim_ascii();
            let (line, quiet) = match line.strip_prefix(b"@") {
                Some(line) => (line, true),
                None => (line, false),
            };
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            // A line with a mistake changes nothing, also in the part before it.
            let before = self.clone();
            let result = self.line(line);
            if result.is_err() {
                *self = before;
            }
            match result {
                Err(Bad::Unknown(option)) if !quiet => {
                    let option = text(&option);
                    return Err(format!(
                        "Unknown option in config file '{name}': {option}.\n{hint}"
                    ));
                }
                Err(Bad::Said(text)) if !quiet => return Err(text),
                _ => (),
            }
        }
        Ok(())
    }
}

fn no_value(name: &[u8], words: &mut Words) -> Result<(), String> {
    match words.value.take() {
        Some(_) => Err(format!(
            "Option '{}' does not expect an argument.",
            text(name)
        )),
        None => Ok(()),
    }
}

pub fn cannot_open(path: &[u8], e: &io::Error) -> String {
    format!("Can't open {}: {}", text(path), bu_diag::file_error(e))
}

/// Read the files, and then the command line, whose options come after theirs.
pub fn read(words: impl Iterator<Item = OsString>, system: &Path) -> Result<Run, String> {
    let words: Vec<Vec<u8>> = words.map(OsString::into_vec).collect();
    let mut settings = Settings::default();
    // What the command line says about the files comes first, and so do its errors.
    match Settings::default().command_line(words.clone(), From::Look)? {
        Some(Run::Go(_)) => (),
        Some(run) => return Ok(run),
        None => {
            settings.file(system)?;
            if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
                settings.file(&PathBuf::from(home).join(".config/ncdu/config"))?;
            }
        }
    }
    settings.command_line(words, From::Line)?;
    Ok(Run::Go(Box::new(settings)))
}

impl Settings {
    /// None if the files count, and all else is in the settings.
    fn command_line(&mut self, words: Vec<Vec<u8>>, from: From) -> Result<Option<Run>, String> {
        let mut words = Words::new(words);
        let mut plain = false;
        while let Some(word) = words.next()? {
            let name = match word {
                Word::Option(name) => name,
                Word::Other(folder) => {
                    self.folder = Some(OsString::from_vec(folder));
                    continue;
                }
            };
            match &name[..] {
                b"-h" | b"--help" => return Ok(Some(Run::Help)),
                b"-v" | b"-V" | b"--version" => return Ok(Some(Run::Version)),
                b"-f" => self.import = Some(OsString::from_vec(words.value(&name)?)),
                b"-o" => self.export = Some(OsString::from_vec(words.value(&name)?)),
                b"--ignore-config" => {
                    no_value(&name, &mut words)?;
                    plain = true;
                }
                _ if self.option(&name, &mut words, from)? => (),
                _ => return Err(format!("Unknown option '{}'.", text(&name))),
            }
        }
        Ok(plain.then(|| Run::Go(Box::default())))
    }
}

pub fn complain(message: &str) {
    let _ = writeln!(io::stderr(), "{message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Result<Settings, String> {
        let mut settings = Settings::default();
        match settings.line(text.as_bytes()) {
            Ok(()) => Ok(settings),
            Err(Bad::Unknown(name)) => Err(String::from_utf8(name).unwrap()),
            Err(Bad::Said(text)) => Err(text),
        }
    }

    #[test]
    fn a_line_with_a_mistake_changes_nothing() {
        let path = std::env::temp_dir().join(format!("ncdu-settings-{}", std::process::id()));
        let text = "@--no-confirm-delete=false\n@-xZ\n@--exclude-from=/nowhere\n--si\n";
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.file(&path).unwrap();
        assert!(settings.view.ask_delete && settings.view.si);
        assert!(!settings.scan.one_file_system && settings.scan.patterns.is_empty());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn lines_of_a_file() {
        for text in [
            "--color dark",
            "--color=dark",
            "--color   dark",
            "--color\tdark",
        ] {
            assert_eq!(line(text).unwrap().view.scheme, Scheme::Dark, "{text}");
        }
        let both = line("-ex").unwrap();
        assert!(both.scan.extended && both.scan.one_file_system);
        // The rest of the line is one argument.
        assert_eq!(line("--exclude a b").unwrap().scan.patterns.len(), 1);
        for (text, error) in [
            ("-o file", "-o"),
            ("--one-file-system x", "x"),
            ("folder", "folder"),
            ("--exclude", "Option '--exclude' requires an argument."),
            ("--si=1", "Option '--si' does not expect an argument."),
        ] {
            assert_eq!(line(text).err().as_deref(), Some(error));
        }
    }
}
