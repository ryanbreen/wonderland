//! Command-line options, and the settings and syntaxes of a nanorc file.
use super::*;
use syntax::{Syntax, Told};
use view::Style;

#[derive(Clone, Default)]
pub(super) struct Config {
    pub restricted: bool,
    /// Turn OPOST on at the next wait for a key.
    pub post: bool,
    pub backup: bool,
    pub backup_dir: Option<PathBuf>,
    pub view: bool,
    pub indent: bool,
    pub spaces: bool,
    pub numbers: bool,
    pub constant: bool,
    pub tab: usize,
    pub noeol: bool,
    pub raw: bool,
    pub unix: bool,
    pub cut: bool,
    pub save: bool,
    pub smart: bool,
    pub hide: bool,
    pub wrap: bool,
    pub empty: bool,
    /// Bold in place of reverse video.
    pub bold: bool,
    pub multi: bool,
    pub lock: bool,
    pub history: bool,
    pub positions: bool,
    pub guide: usize,
    pub raw_keys: bool,
    pub trim: bool,
    pub quote: Option<Vec<u8>>,
    pub quick: bool,
    pub bookstyle: bool,
    pub word_bounds: bool,
    pub word_chars: Vec<u8>,
    pub syntax: Option<Vec<u8>>,
    pub zap: bool,
    pub at_blanks: bool,
    pub hard_wrap: bool,
    pub rebind: bool,
    pub show_cursor: bool,
    pub jumpy: bool,
    pub mouse: bool,
    pub no_read: bool,
    pub confine: Option<PathBuf>,
    pub preserve: bool,
    pub indicator: bool,
    pub fill: isize,
    pub speller: Option<Vec<u8>>,
    pub after_ends: bool,
    pub colons: bool,
    pub flags: bool,
    pub minibar: bool,
    pub zero: bool,
    pub modern: bool,
    // Settings that only a nanorc file has.
    pub case: bool,
    pub regex: bool,
    pub whitespace: Option<[String; 2]>,
    pub punct: Option<Vec<u8>>,
    pub brackets: Option<Vec<u8>>,
    pub pairs: Option<Vec<u8>>,
    pub plain: bool,
    pub show_blanks: bool,
    pub syntaxes: Vec<Syntax>,
    pub keys: keymap::Keymap,
    /// The colors that a nanorc file gives the parts of the screen.
    pub colors: [Option<Style>; COLORS.len()],
    /// The nanorc file with a mistake in it.
    pub search: Option<Search>,
    pub mistakes: Option<PathBuf>,
    /// What is wrong in those files, each with its place.
    pub complaints: Vec<Vec<u8>>,
    pub version: String,
}
/// The parts of the screen that have a color of their own, in the order of `COLORS`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Title,
    Status,
    Prompt,
    Mini,
    Key,
    Function,
    Number,
    Selected,
    Spotlight,
    Stripe,
    Scroller,
    Error,
}
const COLORS: [&[u8]; 12] = [
    b"titlecolor",
    b"statuscolor",
    b"promptcolor",
    b"minicolor",
    b"keycolor",
    b"functioncolor",
    b"numbercolor",
    b"selectedcolor",
    b"spotlightcolor",
    b"stripecolor",
    b"scrollercolor",
    b"errorcolor",
];
impl Config {
    /// The style of the bars, the line numbers, and marked text, when a part has no color.
    pub fn bar_style(&self) -> Style {
        if self.bold {
            Style::BOLD
        } else {
            Style::REVERSE
        }
    }
    /// The color that a nanorc file gives a part. The prompt and the minibar take the one of
    /// the title bar when they have none, as nanorc(5) says.
    pub fn color(&self, part: Part) -> Option<Style> {
        let own = self.colors[part as usize];
        match part {
            Part::Prompt | Part::Mini => own.or(self.colors[Part::Title as usize]),
            _ => own,
        }
    }
    pub fn style(&self, part: Part) -> Style {
        self.color(part).unwrap_or(match part {
            Part::Function => Style::PLAIN,
            _ => self.bar_style(),
        })
    }
    /// The width that justified and hard-wrapped lines keep to.
    pub fn fill_width(&self, cols: usize) -> usize {
        if self.fill > 0 {
            self.fill as usize
        } else {
            cols.saturating_add_signed(self.fill)
        }
    }
    fn flag(&mut self, name: &[u8]) -> Option<&mut bool> {
        Some(match name {
            b"afterends" => &mut self.after_ends,
            b"atblanks" => &mut self.at_blanks,
            b"autoindent" => &mut self.indent,
            b"backup" => &mut self.backup,
            b"boldtext" => &mut self.bold,
            b"bookstyle" => &mut self.bookstyle,
            b"breaklonglines" => &mut self.hard_wrap,
            b"casesensitive" => &mut self.case,
            b"colonparsing" => &mut self.colons,
            b"constantshow" => &mut self.constant,
            b"cutfromcursor" => &mut self.cut,
            b"emptyline" => &mut self.empty,
            b"historylog" => &mut self.history,
            b"indicator" => &mut self.indicator,
            b"jumpyscrolling" => &mut self.jumpy,
            b"linenumbers" => &mut self.numbers,
            b"locking" => &mut self.lock,
            b"minibar" => &mut self.minibar,
            b"mouse" => &mut self.mouse,
            b"multibuffer" => &mut self.multi,
            b"noconvert" => &mut self.raw,
            b"nohelp" => &mut self.hide,
            b"nonewlines" => &mut self.noeol,
            b"positionlog" => &mut self.positions,
            b"preserve" => &mut self.preserve,
            b"quickblank" => &mut self.quick,
            b"rawsequences" => &mut self.raw_keys,
            b"rebinddelete" => &mut self.rebind,
            b"regexp" => &mut self.regex,
            b"saveonexit" => &mut self.save,
            b"showcursor" => &mut self.show_cursor,
            b"smarthome" => &mut self.smart,
            b"softwrap" => &mut self.wrap,
            b"stateflags" => &mut self.flags,
            b"tabstospaces" => &mut self.spaces,
            b"trimblanks" => &mut self.trim,
            b"unix" => &mut self.unix,
            b"wordbounds" => &mut self.word_bounds,
            b"zap" => &mut self.zap,
            b"zero" => &mut self.zero,
            _ => return None,
        })
    }
}
/// A bad value of an option, in its own bytes.
#[derive(Debug)]
pub(super) struct Complaint {
    pub before: &'static str,
    pub value: Vec<u8>,
    pub after: String,
}
impl std::fmt::Display for Complaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}{}{}",
            self.before,
            self.value.diagnostic(),
            self.after
        )
    }
}
impl std::error::Error for Complaint {}
pub(super) fn complain(before: &'static str, value: &[u8], after: impl Into<String>) -> io::Error {
    io::Error::other(Complaint {
        before,
        value: value.to_vec(),
        after: after.into(),
    })
}
fn number<T: std::str::FromStr>(value: &[u8]) -> Option<T> {
    std::str::from_utf8(value).ok()?.parse().ok()
}
fn tab_size(value: &[u8]) -> Option<usize> {
    number(value).filter(|n| (1..=10000).contains(n))
}

const HELP: &str = "Usage: nano [options] [[+line[,column]] file]...
A plus sign can also be followed by a search: +/text, or +?text to search
backward, with c (case), and r (regular expression) before the slash.

  -A, --smarthome            Home goes to the first character that is not blank
  -B, --backup               back up a file before it is saved over
  -C, --backupdir=DIR        keep numbered backups in a directory
  -D, --boldtext             use bold in place of reverse video
  -E, --tabstospaces         insert spaces for Tab
  -F, --multibuffer          read files into new buffers
  -G, --locking              make and heed vim-style lock files
  -H, --historylog           keep a log of searches and commands
  -I, --ignorercfiles        ignore the nanorc files
  -J, --guidestripe=N        draw a stripe at column N
  -K, --rawsequences         read key sequences as they come
  -L, --nonewlines           do not add a newline at the end of a file
  -M, --trimblanks           drop trailing blanks when wrapping
  -N, --noconvert            do not convert DOS and Mac files
  -O, --bookstyle            let an indented line start a paragraph
  -P, --positionlog          keep a log of cursor positions
  -Q, --quotestr=REGEX       the text that marks a quoted line
  -R, --restricted           restrict file access
  -S, --softwrap             wrap long lines on the screen
  -T, --tabsize=N            set the tab width
  -U, --quickblank           clear a message at the next key
  -V, --version              show the version
  -W, --wordbounds           treat punctuation as part of words
  -X, --wordchars=TEXT       more characters that are part of words
  -Y, --syntax=NAME          use this syntax for colors
  -Z, --zap                  let Backspace and Delete erase a marked region
  -a, --atblanks             wrap long lines on the screen at blanks
  -b, --breaklonglines       break long lines while typing
  -c, --constantshow         show the cursor position
  -d, --rebinddelete         swap the meaning of Backspace and Delete
  -e, --emptyline            leave the row below the title bar empty
  -f, --rcfile=FILE          read only this nanorc file
  -g, --showcursor           show the cursor in the help text and file browser
  -h, --help                 show this help
  -i, --autoindent           inherit indentation
  -j, --jumpyscrolling       scroll by half a screen
  -k, --cutfromcursor        cut from the cursor to the line end
  -l, --linenumbers          number lines
  -m, --mouse                use the mouse
  -n, --noread               do not read files, only write them
  -o, --operatingdir=DIR     keep to the files in a directory
  -p, --preserve             leave ^S and ^Q to the terminal
  -q, --indicator            show the place in the text at the right edge
  -r, --fill=N               set the width for wrapping and justifying
  -s, --speller=PROGRAM      check spelling with this program
  -t, --saveonexit           save on exit without a question
  -u, --unix                 save files in Unix format
  -v, --view                 open for viewing
  -w, --nowrap               do not break long lines
  -x, --nohelp               hide the help lines
  -y, --afterends            let Ctrl+Right stop at word ends
  -z, --listsyntaxes         list the names of the syntaxes
  -@, --colonparsing         accept a line number after a colon
  -%, --stateflags           show state flags in the title bar
  -_, --minibar              show one bar at the bottom
  -0, --zero                 hide all bars
  -/, --modernbindings       use the key bindings of other editors

Ctrl+O writes, Ctrl+F searches, and Ctrl+X closes the buffer.";

/// The help text, wrapped names of all syntaxes, or nothing to edit: `None`.
pub(super) fn config(
    args: &[OsString],
    restricted: bool,
    version: &str,
) -> io::Result<Option<(Config, Vec<Buffer>)>> {
    let Some((mut o, operands)) = options(args, restricted, version)? else {
        return Ok(None);
    };
    if let Some(dir) = &o.confine {
        let bad = || {
            complain(
                "Invalid operating directory: ",
                dir.as_os_str().as_bytes(),
                "",
            )
        };
        let real = fs::canonicalize(dir).map_err(|_| bad())?;
        env::set_current_dir(&real).map_err(|_| bad())?;
        o.confine = Some(real);
    }
    if let Some(dir) = &o.backup_dir {
        let real = fs::canonicalize(dir).ok().filter(|d| d.is_dir());
        o.backup_dir = Some(real.ok_or_else(|| {
            complain("Invalid backup directory: ", dir.as_os_str().as_bytes(), "")
        })?);
    }
    let buffers = open_all(&mut o, operands)?;
    Ok(Some((o, buffers)))
}
fn options(
    args: &[OsString],
    restricted: bool,
    version: &str,
) -> io::Result<Option<(Config, Vec<OsString>)>> {
    use bu_opt::{Arg::*, Spec};
    let specs = [
        Spec::new("smarthome", Some('A'), Flag),
        Spec::new("backup", Some('B'), Flag),
        Spec::new("backupdir", Some('C'), Required),
        Spec::new("boldtext", Some('D'), Flag),
        Spec::new("tabstospaces", Some('E'), Flag),
        Spec::new("multibuffer", Some('F'), Flag),
        Spec::new("locking", Some('G'), Flag),
        Spec::new("historylog", Some('H'), Flag),
        Spec::new("ignorercfiles", Some('I'), Flag),
        Spec::new("guidestripe", Some('J'), Required),
        Spec::new("rawsequences", Some('K'), Flag),
        Spec::new("nonewlines", Some('L'), Flag),
        Spec::new("trimblanks", Some('M'), Flag),
        Spec::new("noconvert", Some('N'), Flag),
        Spec::new("bookstyle", Some('O'), Flag),
        Spec::new("positionlog", Some('P'), Flag),
        Spec::new("quotestr", Some('Q'), Required),
        Spec::new("restricted", Some('R'), Flag),
        Spec::new("softwrap", Some('S'), Flag),
        Spec::new("tabsize", Some('T'), Required),
        Spec::new("quickblank", Some('U'), Flag),
        Spec::new("version", Some('V'), Flag),
        Spec::new("wordbounds", Some('W'), Flag),
        Spec::new("wordchars", Some('X'), Required),
        Spec::new("syntax", Some('Y'), Required),
        Spec::new("zap", Some('Z'), Flag),
        Spec::new("atblanks", Some('a'), Flag),
        Spec::new("breaklonglines", Some('b'), Flag),
        Spec::new("constantshow", Some('c'), Flag),
        Spec::new("rebinddelete", Some('d'), Flag),
        Spec::new("emptyline", Some('e'), Flag),
        Spec::new("rcfile", Some('f'), Required),
        Spec::new("showcursor", Some('g'), Flag),
        Spec::new("help", Some('h'), Flag),
        Spec::new("autoindent", Some('i'), Flag),
        Spec::new("jumpyscrolling", Some('j'), Flag),
        Spec::new("cutfromcursor", Some('k'), Flag),
        Spec::new("linenumbers", Some('l'), Flag),
        Spec::new("mouse", Some('m'), Flag),
        Spec::new("noread", Some('n'), Flag),
        Spec::new("operatingdir", Some('o'), Required),
        Spec::new("preserve", Some('p'), Flag),
        Spec::new("indicator", Some('q'), Flag),
        Spec::new("fill", Some('r'), Required),
        Spec::new("speller", Some('s'), Required),
        Spec::new("saveonexit", Some('t'), Flag),
        Spec::new("unix", Some('u'), Flag),
        Spec::new("view", Some('v'), Flag),
        Spec::new("nowrap", Some('w'), Flag),
        Spec::new("nohelp", Some('x'), Flag),
        Spec::new("afterends", Some('y'), Flag),
        Spec::new("listsyntaxes", Some('z'), Flag),
        Spec::new("colonparsing", Some('@'), Flag),
        Spec::new("stateflags", Some('%'), Flag),
        Spec::new("minibar", Some('_'), Flag),
        Spec::new("zero", Some('0'), Flag),
        Spec::new("modernbindings", Some('/'), Flag),
    ];
    let (before, name) = if restricted {
        ("rnano: ", "rnano")
    } else {
        ("nano: ", "nano")
    };
    let p = bu_opt::getopt_native(&specs, args).map_err(|e| {
        // The reference sends the hint to standard output.
        let _ = writeln!(
            io::stdout(),
            "Type '{name} -h' for a list of available options."
        );
        complain(before, e.as_bytes(), "")
    })?;
    let mut o = Config {
        restricted,
        tab: 8,
        fill: -8,
        version: version.into(),
        ..Config::default()
    };
    let last = |name: &str| p.options.iter().rev().find(|a| a.name == name);
    if last("version").is_some() {
        writeln!(bu_sys::stdout(), "{}", bu_diag::version_line(name, version))?;
        return Ok(None);
    }
    if last("help").is_some() {
        writeln!(bu_sys::stdout(), "{HELP}")?;
        return Ok(None);
    }
    if last("ignorercfiles").is_none() {
        match last("rcfile").and_then(|a| a.value) {
            Some(path) => {
                let path = fs::canonicalize(path).map_err(|_| {
                    complain("Specified rcfile does not exist: ", path.as_bytes(), "")
                })?;
                read_settings(&mut o, &path, true);
            }
            None => settings(&mut o),
        }
    }
    for line in std::mem::take(&mut o.complaints) {
        let _ = io::stderr().write_all(&[&view::visible(&line)[..], b"\n"].concat());
    }
    if let Some(quote) = &o.quote {
        if let Err(e) = syntax::regex(quote, false) {
            return Err(complain("Bad quoting regex \"", quote, format!("\": {e}")));
        }
    }
    for a in &p.options {
        let value = a.value.unwrap_or_default();
        let bytes = value.as_bytes();
        match a.name {
            "backupdir" => o.backup_dir = Some(PathBuf::from(&value)),
            "guidestripe" => {
                o.guide = number(bytes)
                    .filter(|&n| n > 0)
                    .ok_or_else(|| complain("Guide column \"", bytes, "\" is invalid"))?
            }
            "quotestr" => {
                if let Err(e) = syntax::regex(bytes, false) {
                    return Err(complain("Bad quoting regex \"", bytes, format!("\": {e}")));
                }
                o.quote = Some(bytes.to_vec())
            }
            "tabsize" => {
                o.tab = tab_size(bytes)
                    .ok_or_else(|| complain("Requested tab size \"", bytes, "\" is invalid"))?
            }
            "wordchars" => o.word_chars = bytes.to_vec(),
            "syntax" => o.syntax = Some(bytes.to_vec()),
            "operatingdir" => o.confine = Some(PathBuf::from(&value)),
            "fill" => {
                o.fill = number(bytes)
                    .ok_or_else(|| complain("Requested fill size \"", bytes, "\" is invalid"))?
            }
            "speller" => o.speller = Some(bytes.to_vec()),
            "restricted" => o.restricted = true,
            "view" => o.view = true,
            "noread" => o.no_read = true,
            "nowrap" => o.hard_wrap = false,
            "modernbindings" => o.modern = true,
            name => {
                if let Some(flag) = o.flag(name.as_bytes()) {
                    *flag = true
                }
            }
        }
    }
    if last("listsyntaxes").is_some() {
        if !o.syntaxes.is_empty() {
            bu_sys::stdout().write_all(&syntax::list(&o.syntaxes))?;
        }
        return Ok(None);
    }
    if o.zero {
        o.hide = true
    }
    if o.preserve && o.modern {
        o.preserve = false
    }
    if o.restricted {
        o.backup = false;
        o.history = false;
        o.positions = false;
        o.speller = None;
    }
    if let Some(gone) = o.keys.locked_in(o.modern) {
        let advice = "\n\nIf needed, use nano with the -I option to adjust your nanorc settings.";
        return Err(complain(gone, b"", advice));
    }
    if let Some(name) = &o.syntax {
        if name != b"none" && !o.syntaxes.is_empty() && !o.syntaxes.iter().any(|s| s.name == *name)
        {
            o.plain = true
        }
    }
    Ok(Some((
        o,
        p.operands.into_iter().map(OsString::from).collect(),
    )))
}
/// A search from the command line, and what it found in the first file.
#[derive(Clone, Debug)]
pub(super) struct Search {
    pub pattern: Vec<u8>,
    pub case: bool,
    pub regex: bool,
    pub found: Option<std::ops::Range<usize>>,
}
/// Where `+...` puts the cursor of the file named after it.
enum Start {
    At(isize, isize),
    Find {
        text: Vec<u8>,
        backward: bool,
        case: bool,
        regex: bool,
    },
    Bad(u8),
    /// Neither a place nor a search.
    Nowhere,
}
fn start(arg: &[u8]) -> Option<Start> {
    let arg = arg.strip_prefix(b"+")?;
    let (mut case, mut regex) = (false, false);
    for (i, &c) in arg.iter().enumerate() {
        match c {
            b'c' | b'C' => case = c == b'c',
            b'r' | b'R' => regex = c == b'r',
            b'/' | b'?' if i + 1 < arg.len() => {
                return Some(Start::Find {
                    text: arg[i + 1..].to_vec(),
                    backward: c == b'?',
                    case,
                    regex,
                })
            }
            _ if i > 0 || c.is_ascii_alphabetic() => return Some(Start::Bad(c)),
            _ => break,
        }
    }
    if arg.is_empty() {
        return Some(Start::At(-1, 1));
    }
    let place = std::str::from_utf8(arg).ok().and_then(location);
    Some(place.map_or(Start::Nowhere, |(l, c)| Start::At(l, c.unwrap_or(1))))
}
/// A line, a column, or both, as given: from 1, or from the end when negative. The line is 0
/// when it is not given.
pub(super) fn location(s: &str) -> Option<(isize, Option<isize>)> {
    let s = s.trim();
    let number = |s: &str| s.trim().parse::<isize>().ok();
    let line = |s: &str| number(s).map(|n| if n == 0 { 1 } else { n });
    match s.split_once([',', '.', ':']) {
        Some(("", col)) => Some((0, Some(number(col)?))),
        Some((row, col)) => Some((line(row)?, Some(number(col)?))),
        None => Some((line(s)?, None)),
    }
}
fn open_all(o: &mut Config, operands: Vec<OsString>) -> io::Result<Vec<Buffer>> {
    let mut buffers: Vec<Buffer> = Vec::new();
    let mut place = None;
    for (i, path) in operands.iter().enumerate() {
        if i + 1 < operands.len() {
            if let Some(s) = start(path.as_bytes()) {
                place = Some(s);
                continue;
            }
        }
        let mut path = path.clone();
        if o.colons && place.is_none() && !Path::new(&path).exists() {
            if let Some((name, line, col)) = colon_place(path.as_bytes()) {
                place = Some(Start::At(line, col));
                path = name;
            }
        }
        let mut b = match Buffer::open(files::real(path.as_bytes()), o) {
            Ok(b) => b,
            Err(e) => {
                let mut b = Buffer::empty();
                b.greeting = Some(files::read_failure(&e));
                b
            }
        };
        if place.is_none() && o.positions {
            place = files::position(&b.path).map(|(l, c)| Start::At(l, c))
        }
        match place.take() {
            Some(Start::At(line, col)) => {
                b.go_to_column(line, col, o);
                b.aim = Aim::Start
            }
            Some(Start::Find {
                text,
                backward,
                case,
                regex,
            }) => {
                o.post = true;
                let from = if backward { b.data.len() } else { b.pos };
                let found = b.seek(&text, regex, case, from, backward);
                let shown = found.clone().ok().flatten();
                o.search = Some(Search {
                    pattern: text.clone(),
                    case,
                    regex,
                    found: shown.filter(|_| buffers.is_empty()),
                });
                match found {
                    Ok(Some(r)) => {
                        b.pos = r.start;
                        b.greeting = Some(vec![]);
                        b.aim = Aim::Reveal;
                    }
                    Ok(None) => b.greeting = Some([b"\"", &text[..], b"\" not found"].concat()),
                    Err(e) => b.greeting = Some(e),
                }
            }
            Some(Start::Bad(c)) => {
                b.greeting = Some(format!("Invalid search modifier '{}'", c as char).into())
            }
            Some(Start::Nowhere) => b.greeting = Some("Invalid line or column number".into()),
            None => (),
        }
        buffers.push(b)
    }
    if buffers.is_empty() {
        let mut b = Buffer::empty();
        if operands.is_empty() {
            b.greeting = Some(welcome(o));
        }
        buffers.push(b)
    }
    if let ([b], [path]) = (&mut buffers[..], &operands[..]) {
        if path == "-" && b.data.is_empty() {
            b.greeting = Some(welcome(o));
        }
    }
    Ok(buffers)
}
fn welcome(o: &Config) -> Vec<u8> {
    let key = if o.modern { 'H' } else { 'G' };
    format!("Welcome to nano.  For basic help, type Ctrl+{key}.").into()
}
/// Split `name:line` or `name:line:column` when a file has the short name.
fn colon_place(arg: &[u8]) -> Option<(OsString, isize, isize)> {
    let split = |s: &[u8]| {
        let at = s.iter().rposition(|&c| c == b':')?;
        let digits = &s[at + 1..];
        (at > 0 && !digits.is_empty() && digits.iter().all(u8::is_ascii_digit))
            .then(|| number::<isize>(digits).map(|n| (s[..at].to_vec(), n)))?
    };
    let named = |s: &[u8]| Path::new(OsStr::from_bytes(s)).exists();
    let (name, last) = split(arg)?;
    if named(&name) {
        return Some((OsStr::from_bytes(&name).into(), last, 1));
    }
    let (name, line) = split(&name)?;
    named(&name).then(|| (OsStr::from_bytes(&name).into(), line, last))
}

/// Read the system file, and the first of the user's files.
fn settings(o: &mut Config) {
    let system = Path::new("/etc/nanorc");
    if system.is_file() {
        read_settings(o, system, true)
    }
    let home = files::home();
    let places = [
        home.as_ref().map(|h| h.join(".nanorc")),
        env::var_os("XDG_CONFIG_HOME").map(|d| PathBuf::from(d).join("nano/nanorc")),
        home.as_ref().map(|h| h.join(".config/nano/nanorc")),
    ];
    if let Some(path) = places.into_iter().flatten().find(|p| p.is_file()) {
        read_settings(o, &path, true)
    }
}
/// The next word of a line; the rest starts at the word after it.
pub(super) fn word<'a>(line: &mut &'a [u8]) -> &'a [u8] {
    let end = line
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(line.len());
    let (word, rest) = line.split_at(end);
    *line = rest.trim_ascii_start();
    word
}
/// A value that may be in double quotes, up to the last one of the line.
fn value(rest: &[u8]) -> Told<Vec<u8>> {
    let rest = rest.trim_ascii();
    match rest.strip_prefix(b"\"") {
        Some(body) => match body.iter().rposition(|&c| c == b'"') {
            Some(end) => Ok(body[..end].to_vec()),
            None => Err(told("Argument '", rest, "' has an unterminated \"")),
        },
        None => Ok(rest.to_vec()),
    }
}
fn told(before: &str, value: &[u8], after: &str) -> Vec<u8> {
    [before.as_bytes(), value, after.as_bytes()].concat()
}
fn read_settings(o: &mut Config, path: &Path, outer: bool) {
    let wrong = |o: &mut Config, line: usize, what: &[u8]| {
        o.mistakes.get_or_insert_with(|| path.into());
        let place = format!(" on line {line}: ");
        o.complaints.push(
            [
                &told("Error in ", path.as_os_str().as_bytes(), &place)[..],
                what,
            ]
            .concat(),
        )
    };
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(e) => {
            o.mistakes = Some(path.into());
            let why = format!(": {}", files::plain(&e));
            let line = told("Error reading ", path.as_os_str().as_bytes(), &why);
            o.complaints.push(line);
            return;
        }
    };
    // The syntax that the lines are for, and the line that began it until it has a color.
    let mut current = None;
    let mut bare = None;
    let empty = |o: &mut Config, bare: &mut Option<usize>| {
        if let (Some(line), Some(s)) = (bare.take(), o.syntaxes.last()) {
            let what = told("Syntax \"", &s.name, "\" has no color commands");
            wrong(o, line, &what)
        }
    };
    for (i, line) in text.split(|&c| c == 10).enumerate() {
        let mut rest = line.trim_ascii();
        if rest.is_empty() || rest.starts_with(b"#") {
            continue;
        }
        let command = word(&mut rest);
        if command == b"syntax" {
            empty(o, &mut bare);
            current = None
        }
        if let Err(what) = setting(o, command, rest, &mut current, outer) {
            wrong(o, i + 1, &what)
        }
        match command {
            b"syntax" if current.is_some() => bare = Some(i + 1),
            b"color" | b"icolor" => bare = None,
            _ => (),
        }
    }
    empty(o, &mut bare)
}
fn setting(
    o: &mut Config,
    command: &[u8],
    mut rest: &[u8],
    current: &mut Option<usize>,
    outer: bool,
) -> Told<()> {
    let rest = &mut rest;
    match command {
        b"set" | b"unset" | b"bind" | b"unbind" | b"include" if !outer => {
            return Err(told(
                "Command \"",
                command,
                "\" not allowed in included file",
            ))
        }
        b"bind" | b"unbind" => return o.keys.change(command == b"bind", rest),
        b"set" | b"unset" => {
            let on = command == b"set";
            let name = word(rest);
            if name.is_empty() {
                return Err("Missing option".into());
            }
            if name == b"nowrap" {
                o.hard_wrap = !on;
                return Ok(());
            }
            if name == b"magic" || name == b"allow_insecure_backup" {
                return Ok(());
            }
            if let Some(flag) = o.flag(name) {
                *flag = on;
                return Ok(());
            }
            return valued(o, name, on, rest);
        }
        b"syntax" => {
            if rest.is_empty() || rest == b"\"\"" {
                return Err("Missing syntax name".into());
            }
            let name = value(word(rest))?;
            if name == b"none" {
                return Err("The \"none\" syntax is reserved".into());
            }
            *current = Some(o.syntaxes.len());
            o.syntaxes.push(Syntax::new(name, vec![]));
            let files = syntax::regexes(rest, false)?;
            if let Some(s) = o.syntaxes.last_mut() {
                s.files = files
            }
        }
        b"extendsyntax" => {
            let name = value(word(rest))?;
            let Some(at) = o.syntaxes.iter().position(|s| s.name == name) else {
                return Err(told("Could not find syntax \"", &name, "\" to extend"));
            };
            return o.syntaxes[at].rule(rest);
        }
        b"include" => {
            let pattern = value(rest)?;
            let found = files::expand(&pattern);
            if found.is_empty() {
                if files::real(&pattern).is_dir() {
                    return Err(told("\"", &pattern, "\" is a directory"));
                }
                let why = ": No such file or directory";
                return Err(told("Error reading ", &pattern, why));
            }
            for path in found {
                read_settings(o, &path, false)
            }
        }
        _ => match current {
            Some(i) => return o.syntaxes[*i].rule(&[command, b" ", rest].concat()),
            None => {
                let rule = [
                    &b"color"[..],
                    b"icolor",
                    b"header",
                    b"magic",
                    b"comment",
                    b"tabgives",
                    b"formatter",
                    b"linter",
                ];
                return Err(if rule.contains(&command) {
                    told(
                        "A '",
                        command,
                        "' command requires a preceding 'syntax' command",
                    )
                } else {
                    told("Command \"", command, "\" not understood")
                });
            }
        },
    }
    Ok(())
}
/// An option that takes a value.
fn valued(o: &mut Config, name: &[u8], on: bool, rest: &[u8]) -> Told<()> {
    const VALUED: [&[u8]; 11] = [
        b"tabsize",
        b"fill",
        b"guidestripe",
        b"backupdir",
        b"operatingdir",
        b"speller",
        b"wordchars",
        b"punct",
        b"brackets",
        b"matchbrackets",
        b"quotestr",
    ];
    let color = COLORS.iter().position(|color| *color == name);
    if color.is_none() && !VALUED.contains(&name) && name != b"whitespace" {
        return Err(told("Unknown option: ", name, ""));
    }
    if !on {
        return Err(told("Cannot unset option \"", name, "\""));
    }
    let given = value(rest)?;
    if given.is_empty() {
        return Err(told("Option \"", name, "\" requires an argument"));
    }
    let solid = |text: Vec<u8>| {
        if text.iter().any(|c| matches!(c, b' ' | b'\t')) {
            Err("Non-blank characters required")
        } else {
            Ok(text)
        }
    };
    match name {
        b"tabsize" => {
            let bad = || told("Requested tab size \"", &given, "\" is invalid");
            o.tab = tab_size(&given).ok_or_else(bad)?
        }
        b"fill" => {
            let bad = || told("Requested fill size \"", &given, "\" is invalid");
            o.fill = number(&given).ok_or_else(bad)?
        }
        b"guidestripe" => {
            let bad = || told("Guide column \"", &given, "\" is invalid");
            o.guide = number(&given).filter(|&n| n > 0).ok_or_else(bad)?
        }
        b"backupdir" => o.backup_dir = Some(OsString::from_vec(given).into()),
        b"operatingdir" => o.confine = Some(OsString::from_vec(given).into()),
        b"speller" => o.speller = Some(given),
        b"wordchars" => o.word_chars = given,
        b"punct" => o.punct = Some(solid(given)?),
        b"brackets" => o.brackets = Some(solid(given)?),
        b"matchbrackets" => {
            let given = solid(given)?;
            if String::from_utf8_lossy(&given).chars().count() % 2 > 0 {
                return Err("Even number of characters required".into());
            }
            o.pairs = Some(given)
        }
        b"quotestr" => o.quote = Some(given),
        b"whitespace" => {
            let text = String::from_utf8_lossy(&given);
            let two: Vec<String> = text.chars().map(String::from).collect();
            match <[String; 2]>::try_from(two) {
                Ok(two) if two.iter().all(|s| view::width(s.as_bytes()) == 1) => {
                    o.whitespace = Some(two)
                }
                _ => return Err("Two single-column characters required".into()),
            }
        }
        _ => {
            let style = syntax::checked_color(&given)?;
            if let Some(part) = color {
                o.colors[part] = Some(style)
            }
        }
    }
    Ok(())
}
