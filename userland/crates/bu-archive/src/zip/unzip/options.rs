//! The command line of unzip, which has rules of its own: a dash inside an
//! argument turns the next letter off, the environment comes first, and after
//! the archive's name only -x and -d are options.
use super::*;
use std::iter::Peekable;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Extract,
    List,
    Verbose,
    Test,
    Pipe,
    /// Like a pipe, with the names.
    Show,
    Comment,
    Stamp,
    /// zipinfo
    Info,
}

/// What to do about a file that is already there.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Existing {
    #[default]
    Ask,
    Keep,
    Replace,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Text {
    #[default]
    AsIs,
    /// The members that the archive marks as text.
    Marked,
    All,
}

#[derive(Default)]
pub(super) struct Options {
    pub archive: Vec<u8>,
    pub dir: Option<Vec<u8>>,
    pub patterns: Vec<Vec<u8>>,
    pub excluded: Vec<Vec<u8>>,
    pub mode: Mode,
    pub quiet: usize,
    pub existing: Existing,
    pub password: Option<Vec<u8>>,
    pub text: Text,
    /// -u and -f: only files that are older than their members.
    pub update: bool,
    /// -f: create nothing.
    pub freshen: bool,
    pub backup: bool,
    pub fold: bool,
    pub junk: bool,
    /// 1 for the names of systems without lowercase, 2 for all.
    pub lower: usize,
    pub special_bits: bool,
    pub owner: bool,
    pub versions: bool,
    pub whole_paths: bool,
    pub controls: bool,
    /// 1 leaves the times of directories alone, 2 those of files too.
    pub no_times: usize,
    /// 1 escapes characters outside ASCII, 2 ignores the Unicode names.
    pub unicode: usize,
    pub info: info::Info,
}

pub(super) const HELP: &str = "\
Usage: unzip [OPTION]... ARCHIVE [PATTERN]... [-x PATTERN...] [-d DIR]
Extract the members of a ZIP archive, or list or test them. Quote patterns.
ARCHIVE gets .zip added if there is no such file, and can be a pattern too.

  -l  list sizes, dates, and names       -t  test the data
  -v  list methods and checksums too     -z  show the archive's comment
  -p  write the data to standard output  -c  the same, with the names
  -f  replace older files, add none      -u  replace older files, add new ones
  -T  give the archive its newest time   -Z  list like zipinfo(1)
  -x  leave out the PATTERNs behind it   -d  extract into DIR

  -n  never replace a file               -o  replace files without a question
  -B  keep a replaced file as FILE~      -j  leave out the directories
  -q  say less, -qq nothing              -P  PASSWORD for encrypted members
  -a  convert the line ends of text      -aa  of all files, -b of none
  -C  ignore case in patterns            -W  * and ? do not match a slash
  -L  lowercase names from old systems   -LL  lowercase all names
  -K  keep the set-ID and sticky bits    -X  restore the owner and group
  -D  no times for directories           -DD  nor for files
  -U  escape Unicode names               -UU  ignore them
  -V  keep version numbers such as ;1    -^  keep control characters in names

A dash in front of a letter turns the option off, as in -q-q. The variable
UNZIP, or else UNZIPOPT, can hold options that go first.";

/// The command line can't be used. Its reason is on stderr already.
pub(super) fn refuse(program: &str, reason: &[&[u8]]) -> io::Error {
    let mut text = format!("{program}: ").into_bytes();
    text.extend(reason.concat());
    let more = format!("\nTry '{program} --help' for more information.\n");
    text.extend_from_slice(more.as_bytes());
    fail(io::stderr(), &[&text], 10)
}

/// The words of UNZIP, or else of the other variable. Quotes hold a word
/// together, and a backslash protects a quote.
pub(super) fn environment(first: &str, second: &str) -> Vec<Vec<u8>> {
    let value = [first, second]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(OsString::into_vec)
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    words(&value)
}

fn words(value: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quoted = false;
    let mut rest = value.iter().copied().peekable();
    while let Some(b) = rest.next() {
        match b {
            b'"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            b'\\' if rest.peek() == Some(&b'"') => {
                rest.next();
                word.get_or_insert_default().push(b'"');
            }
            _ if b.is_ascii_whitespace() && !quoted => words.extend(word.take()),
            _ => word.get_or_insert_default().push(b),
        }
    }
    words.extend(word);
    words
}

impl Options {
    /// None if the answer is out already.
    pub fn parse(version: &str, args: Vec<Vec<u8>>) -> Result<Option<Self>> {
        let mut o = Self::default();
        if args.is_empty() {
            bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
            return Ok(None);
        }
        let mut args = environment("UNZIP", "UNZIPOPT")
            .into_iter()
            .chain(args)
            .peekable();
        let mut letters = Letters::default();
        while let Some(arg) = args.next_if(|a| a.starts_with(b"-") && a.len() > 1) {
            match &arg[1..] {
                b"-" => break,
                b"-help" => letters.help = true,
                b"-version" => {
                    bu_diag::print_version("unzip", version)?;
                    return Ok(None);
                }
                [b'-', b'a'..=b'z', _, ..] => {
                    return Err(refuse("unzip", &[b"unrecognized option '", &arg, b"'"]))
                }
                rest => o.cluster(rest, &mut args, &mut letters)?,
            }
            if letters.help {
                bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
                return Ok(None);
            }
        }
        let Some(archive) = args.next() else {
            if letters.verbose {
                bu_diag::stdout(|out| writeln!(out, "unzip {version}"))?;
                return Ok(None);
            }
            return Err(refuse("unzip", &[b"the name of the archive is missing"]));
        };
        o.archive = archive;
        o.names(args)?;
        o.settle(&letters)?;
        Ok(Some(o))
    }

    /// The letters of one argument.
    fn cluster(
        &mut self,
        letters: &[u8],
        args: &mut Peekable<impl Iterator<Item = Vec<u8>>>,
        seen: &mut Letters,
    ) -> Result<()> {
        for (i, &b) in letters.iter().enumerate() {
            if b == b'-' {
                seen.off += 1;
                continue;
            }
            let rest = &letters[i + 1..];
            let off = std::mem::take(&mut seen.off);
            let on = off == 0;
            let count = |n: usize| if on { n + 1 } else { n.saturating_sub(off) };
            match b {
                b'l' => seen.list = count(seen.list),
                b'v' => seen.verbose = on,
                b't' => seen.test = on,
                b'p' => seen.pipe = on,
                b'c' => seen.show = on,
                b'z' => seen.comment = on,
                b'T' => seen.stamp = on,
                b'u' => self.update = on,
                b'f' => (self.freshen, self.update) = (on, on),
                b'n' => seen.keep = on,
                b'o' => seen.replace = on,
                b'q' => self.quiet = count(self.quiet),
                b'a' => {
                    self.text = match (on, self.text) {
                        (false, _) => Text::AsIs,
                        (_, Text::AsIs) => Text::Marked,
                        _ => Text::All,
                    }
                }
                b'b' => self.text = Text::AsIs,
                // It was once needed to extract, and scripts have it.
                b'e' => (),
                b'B' => self.backup = on,
                b'C' => self.fold = on,
                b'j' => self.junk = on,
                b'L' => self.lower = count(self.lower),
                b'K' => self.special_bits = on,
                b'X' => self.owner = on,
                b'V' => self.versions = on,
                b'W' => self.whole_paths = on,
                b'^' => self.controls = on,
                b'D' => self.no_times = count(self.no_times),
                b'U' => self.unicode = count(self.unicode),
                b'x' if rest.is_empty() => (),
                b'h' => seen.help = true,
                b'P' => {
                    let value = match rest {
                        [] => args.next(),
                        _ => Some(rest.to_vec()),
                    };
                    self.password = Some(
                        value
                            .ok_or_else(|| refuse("unzip", &[b"-P needs a password behind it"]))?,
                    );
                    return Ok(());
                }
                b'd' => {
                    self.directory(rest, args)?;
                    return Ok(());
                }
                b'Z' => return Err(refuse("unzip", &[b"-Z has to be the first option"])),
                b'M' => {
                    return Err(refuse(
                        "unzip",
                        &[b"-M is not supported; use a pipe to more(1)"],
                    ))
                }
                b':' => {
                    return Err(refuse(
                        "unzip",
                        &[b"-: is not supported; no member leaves the directory it goes into"],
                    ))
                }
                _ => {
                    return Err(refuse(
                        "unzip",
                        &[b"invalid option -- '", &shown(&[b], true), b"'"],
                    ))
                }
            }
        }
        Ok(())
    }

    fn directory(&mut self, rest: &[u8], args: &mut impl Iterator<Item = Vec<u8>>) -> Result<()> {
        self.dir = match rest {
            [] => args.next(),
            _ => Some(rest.to_vec()),
        };
        if self.dir.is_none() {
            return Err(refuse("unzip", &[b"-d needs a directory behind it"]));
        }
        Ok(())
    }

    /// What follows the archive. Only the first -d is one; the reference takes
    /// another for a name, and so is every other word with a dash.
    fn names(&mut self, mut args: impl Iterator<Item = Vec<u8>>) -> Result<()> {
        let mut excluding = false;
        let mut options = true;
        while let Some(arg) = args.next() {
            if options && arg == b"--" {
                (options, excluding) = (false, false);
            } else if options && arg == b"-x" {
                excluding = true;
            } else if options && self.dir.is_none() && arg.starts_with(b"-d") {
                self.directory(&arg[2..], &mut args)?;
                excluding = false;
            } else if excluding {
                self.excluded.push(arg);
            } else {
                self.patterns.push(arg);
            }
        }
        Ok(())
    }

    fn settle(&mut self, seen: &Letters) -> Result<()> {
        // Which mode wins, and what can't go together, from captures of all
        // pairs of these letters.
        self.mode = match seen {
            Letters { comment: true, .. } => Mode::Comment,
            Letters { stamp: true, .. } => Mode::Stamp,
            Letters { test: true, .. } => Mode::Test,
            Letters { pipe: true, .. } => Mode::Pipe,
            Letters { show: true, .. } => Mode::Show,
            // Two of them are the long listing, too.
            Letters { verbose: true, .. } | Letters { list: 2.., .. } => Mode::Verbose,
            Letters { list: 1, .. } => Mode::List,
            _ => Mode::Extract,
        };
        let output = seen.show || seen.pipe;
        let first = match (self.freshen, self.update) {
            (true, _) => "-f",
            (_, true) => "-u",
            _ => "-t",
        };
        let second = match seen {
            Letters { keep: true, .. } if self.freshen => Some("-n"),
            _ if self.update && seen.test => Some("-t"),
            _ if !self.update && !seen.test || !output => None,
            Letters { show: true, .. } => Some("-c"),
            _ => Some("-p"),
        };
        if let Some(second) = second {
            let text = format!("{first} and {second} do not go together");
            return Err(refuse("unzip", &[text.as_bytes()]));
        }
        if seen.keep && seen.replace {
            eprintln!("caution:  both -n and -o specified; ignoring -o");
        }
        if self.mode != Mode::Extract && self.dir.is_some() {
            let text = "caution:  not extracting; -d ignored";
            match self.mode {
                Mode::Test => bu_diag::stdout(|out| writeln!(out, "{text}"))?,
                _ => eprintln!("{text}"),
            }
        }
        self.existing = match (seen.keep, seen.replace) {
            (true, _) => Existing::Keep,
            (_, true) => Existing::Replace,
            _ => Existing::Ask,
        };
        Ok(())
    }
}

/// The letters whose meaning depends on the others.
#[derive(Default)]
struct Letters {
    /// Dashes that turn the next letter off, in the next argument too.
    off: usize,
    list: usize,
    verbose: bool,
    test: bool,
    pipe: bool,
    show: bool,
    comment: bool,
    stamp: bool,
    keep: bool,
    replace: bool,
    help: bool,
}

#[test]
fn quotes_in_the_variable_hold_words_together() {
    let found = words(br#" -q  -d "a b"c \"d\" \e "" "#);
    let wanted: [&[u8]; 6] = [b"-q", b"-d", b"a bc", b"\"d\"", b"\\e", b""];
    assert_eq!(found, wanted);
}
