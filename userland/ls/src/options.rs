use bu_messages::tr;
use bu_human::{BlockSize, Display, Scale, Units};
use bu_opt::{Arg, OptionValue, Spec};
use bu_quote::Style;
use std::{collections::HashMap, env};

pub const SPECS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("almost-all", Some('A'), Arg::Flag),
    Spec::new("author", None, Arg::Flag),
    Spec::new("escape", Some('b'), Arg::Flag),
    Spec::new("block-size", None, Arg::Required),
    Spec::new("ignore-backups", Some('B'), Arg::Flag),
    Spec::new("-c", Some('c'), Arg::Flag),
    Spec::new("-C", Some('C'), Arg::Flag),
    Spec::new("color", None, Arg::Optional),
    Spec::new("dired", Some('D'), Arg::Flag),
    Spec::new("hyperlink", None, Arg::Optional),
    Spec::new("directory", Some('d'), Arg::Flag),
    Spec::new("-F", Some('F'), Arg::Flag),
    Spec::new("classify", None, Arg::Optional),
    Spec::new("-f", Some('f'), Arg::Flag),
    Spec::new("file-type", None, Arg::Flag),
    Spec::new("format", None, Arg::Required),
    Spec::new("full-time", None, Arg::Flag),
    Spec::new("-g", Some('g'), Arg::Flag),
    Spec::new("group-directories-first", None, Arg::Flag),
    Spec::new("no-group", Some('G'), Arg::Flag),
    Spec::new("human-readable", Some('h'), Arg::Flag),
    Spec::new("si", None, Arg::Flag),
    Spec::new("dereference-command-line", Some('H'), Arg::Flag),
    Spec::new("dereference-command-line-symlink-to-dir", None, Arg::Flag),
    Spec::new("hide", None, Arg::Required),
    Spec::new("indicator-style", None, Arg::Required),
    Spec::new("inode", Some('i'), Arg::Flag),
    Spec::new("ignore", Some('I'), Arg::Required),
    Spec::new("kibibytes", Some('k'), Arg::Flag),
    Spec::new("-l", Some('l'), Arg::Flag),
    Spec::new("dereference", Some('L'), Arg::Flag),
    Spec::new("-m", Some('m'), Arg::Flag),
    Spec::new("numeric-uid-gid", Some('n'), Arg::Flag),
    Spec::new("literal", Some('N'), Arg::Flag),
    Spec::new("-o", Some('o'), Arg::Flag),
    Spec::new("-p", Some('p'), Arg::Flag),
    Spec::new("hide-control-chars", Some('q'), Arg::Flag),
    Spec::new("show-control-chars", None, Arg::Flag),
    Spec::new("quote-name", Some('Q'), Arg::Flag),
    Spec::new("quoting-style", None, Arg::Required),
    Spec::new("reverse", Some('r'), Arg::Flag),
    Spec::new("recursive", Some('R'), Arg::Flag),
    Spec::new("size", Some('s'), Arg::Flag),
    Spec::new("-S", Some('S'), Arg::Flag),
    Spec::new("sort", None, Arg::Required),
    Spec::new("time", None, Arg::Required),
    Spec::new("time-style", None, Arg::Required),
    Spec::new("-t", Some('t'), Arg::Flag),
    Spec::new("tabsize", Some('T'), Arg::Required),
    Spec::new("-u", Some('u'), Arg::Flag),
    Spec::new("-U", Some('U'), Arg::Flag),
    Spec::new("-v", Some('v'), Arg::Flag),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("-x", Some('x'), Arg::Flag),
    Spec::new("-X", Some('X'), Arg::Flag),
    Spec::new("context", Some('Z'), Arg::Flag),
    Spec::new("zero", None, Arg::Flag),
    Spec::new("-1", Some('1'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

pub const HELP: &str = "Usage: NAME [OPTION]... [FILE]...
List files or the contents of directories. The default operand is .
  -a, -A        Include hidden entries, with or without . and ..
  -d, -R        Show directory names only, or recurse into directories
  -B, -I GLOB   Omit backup names or names matching GLOB
  -H, -L        Follow operand links or all links
  -1 -C -x -m   Choose lines, columns, rows or a comma list
  -l -n -g -o   Show details, numeric IDs, omit owner or omit group
  -s -i -h -k   Show blocks, inode numbers, binary units or KiB blocks
  --block-size=UNIT, --si   Select display units
  -t -S -v -X -U   Order by time, size, version, extension or disk order
  -r, --group-directories-first   Reverse order or put directories first
  -u -c --time-style=STYLE    Select access or change time and date format
  -F -p --color[=WHEN]   Mark types, directories or use LS_COLORS
  -b -N -Q -q   Escape, print literally, quote, or mask control characters
  -D, --hyperlink[=WHEN]   Emit editor offsets or terminal file links
  -w COLS -T COLS   Set line width or tab spacing
  --help, --version   Show usage or release information
";

#[derive(PartialEq, Copy, Clone)]
pub enum Format {
    One,
    Long,
    Columns,
    Across,
    Comma,
}
#[derive(PartialEq, Copy, Clone)]
pub enum Order {
    Name,
    Time,
    Size,
    Version,
    Extension,
    Width,
    None,
}
#[derive(PartialEq, Copy, Clone)]
pub enum Time {
    Modified,
    Access,
    Change,
    Birth,
}
#[derive(PartialEq, Copy, Clone)]
pub enum Indicator {
    None,
    Slash,
    Type,
    Classify,
}

/// Why the options cannot be used. The words of a choice end ls with status 1.
pub struct Refusal {
    pub message: String,
    pub status: u8,
    pub hint: bool,
}
impl Refusal {
    fn usage(message: String, status: u8) -> Self {
        Self {
            message,
            status,
            hint: true,
        }
    }
    fn plain(message: String) -> Self {
        Self {
            message,
            status: 2,
            hint: false,
        }
    }
}

/// How the user's language writes the time of an old file and of a recent one, as a time style.
pub fn own_time_style() -> Option<Vec<u8>> {
    let old = bu_messages::known("%b %e  %Y")?;
    let recent = bu_messages::known("%b %e %H:%M")?;
    Some(bu_sys::carried(format!("+{old}\n{recent}").as_bytes()).into_owned())
}

/// The time style of -l, whose word may be abbreviated.
pub fn time_style(raw: &std::ffi::OsStr) -> Result<std::ffi::OsString, Refusal> {
    if raw.as_encoded_bytes().starts_with(b"+") {
        return Ok(raw.to_owned());
    }
    const WORDS: [&str; 4] = ["full-iso", "long-iso", "iso", "locale"];
    let word = raw.to_str().unwrap_or("?");
    let word = match word.strip_prefix("posix-") {
        // In the POSIX locale these stand for its own format.
        Some(_) if bu_nls::find::is_builtin(&bu_nls::current("LC_TIME").0) => "locale",
        Some(word) => word,
        None => word,
    };
    let mut near = WORDS.into_iter().filter(|w| w.starts_with(word));
    let is_unknown = match (WORDS.contains(&word), near.next(), near.next()) {
        (true, ..) => return Ok(word.into()),
        (_, Some(one), None) => return Ok(one.into()),
        (_, None, _) => true,
        _ => false,
    };
    let mut message = bu_choice::refusal(is_unknown, raw, "time style");
    for word in WORDS {
        message.push_str("\n  - [posix-]");
        message.push_str(word);
    }
    // The original has this as plain text and not as a template.
    let format = bu_messages::known("  - +FORMAT (e.g., +%H:%M) for a 'date'-style format");
    message.push('\n');
    message.push_str(format.as_deref().unwrap_or("  - +FORMAT (e.g., +%H:%M) for a 'date'-style format"));
    Err(Refusal::usage(message, 2))
}

pub struct Options {
    pub format: Format,
    pub sort: Order,
    pub time: Time,
    pub mark: Indicator,
    pub all: bool,
    pub almost: bool,
    pub directory: bool,
    pub recurse: bool,
    pub reverse: bool,
    pub group_dirs: bool,
    pub owner: bool,
    pub group: bool,
    pub numeric: bool,
    pub author: bool,
    pub context: bool,
    pub blocks: Units,
    pub size: Units,
    pub show_blocks: bool,
    pub inode: bool,
    pub quote: Style,
    pub mask: bool,
    pub color: bool,
    pub dired: bool,
    pub hyperlink: bool,
    pub zero: bool,
    pub width: usize,
    pub tab: usize,
    pub style: Option<std::ffi::OsString>,
    pub follow: Option<bu_walk::Follow>,
    ignore: Vec<std::ffi::OsString>,
    hide: Vec<std::ffi::OsString>,
}

#[derive(Debug, PartialEq)]
enum NotANumber {
    Invalid,
    TooLarge,
}
/// A width as the original reads one: after blanks and a plus sign, and in octal or
/// hexadecimal after 0 or 0x.
fn columns(text: &[u8]) -> Result<usize, NotANumber> {
    let blanks = text.iter().take_while(|b| matches!(b, b' ' | b'\t'..=b'\r'));
    let text = &text[blanks.count()..];
    let text = text.strip_prefix(b"+").unwrap_or(text);
    let (radix, digits) = match text {
        [b'0', b'x' | b'X', digits @ ..] => (16, digits),
        [b'0', ..] => (8, text),
        _ => (10, text),
    };
    if digits.first().is_none_or(|b| !b.is_ascii_hexdigit()) {
        return Err(NotANumber::Invalid);
    }
    let digits = std::str::from_utf8(digits).map_err(|_| NotANumber::Invalid)?;
    usize::from_str_radix(digits, radix).map_err(|e| match e.kind() {
        std::num::IntErrorKind::PosOverflow => NotANumber::TooLarge,
        _ => NotANumber::Invalid,
    })
}
/// The width of a line, where one that is too large is no limit, as 0 is.
fn line_width(text: &[u8]) -> Option<usize> {
    match columns(text) {
        Ok(columns) if isize::try_from(columns).is_ok() => Some(columns),
        Ok(_) | Err(NotANumber::TooLarge) => Some(0),
        Err(NotANumber::Invalid) => None,
    }
}

#[test]
fn a_pattern_needs_a_period_for_a_hidden_name() {
    let ignored = |pattern: &str, name: &str| {
        let ignore = |name, value| OptionValue { name, value };
        let options = [
            ignore("almost-all", None),
            ignore("ignore", Some(pattern.as_ref())),
        ];
        let o = Options::parse("ls", &options).unwrap_or_else(|_| panic!());
        !o.visible(name.as_ref())
    };
    // ls -A -I PATTERN of Debian 13.
    for (pattern, name, expected) in [
        ("*", "x", true),
        ("*", ".x", false),
        ("?x", ".x", false),
        ("[.]x", ".x", false),
        (".*", ".x", true),
        (r"\.x", ".x", true),
        ("*~", ".x~", false),
    ] {
        assert_eq!(ignored(pattern, name), expected, "{pattern} {name}");
    }
}

#[test]
fn a_width_has_a_base_and_no_unit() {
    // COLUMNS=TEXT ls -C of Debian 13.
    for (text, expected) in [
        ("20", Some(20)),
        (" +20", Some(20)),
        ("020", Some(16)),
        ("0x20", Some(32)),
        ("00", Some(0)),
        ("99999999999999999999999", Some(0)),
        ("20 ", None),
        ("20k", None),
        ("08", None),
        ("0x", None),
        ("0x+4", None),
        ("+-4", None),
        ("-0", None),
        ("", None),
    ] {
        assert_eq!(line_width(text.as_bytes()), expected, "{text:?}");
    }
    let huge = b"99999999999999999999999";
    assert_eq!(columns(huge), Err(NotANumber::TooLarge));
}

impl Options {
    /// Whether names without quotes have a space where others have a quote.
    pub fn aligns(&self) -> bool {
        use bu_quote::Style::*;
        let in_lines = matches!(self.format, Format::Columns | Format::Across);
        (self.format == Format::Long || in_lines && self.width != 0)
            && matches!(self.quote, Shell | ShellEscape | CMaybe)
    }
    pub fn visible(&self, name: &std::ffi::OsStr) -> bool {
        let is_hidden = name.as_encoded_bytes().starts_with(b".");
        let is_match = |pattern: &[u8]| {
            let name = name.as_encoded_bytes();
            bu_walk::matches_in_locale(pattern, name, false, bu_nls::own_places)
        };
        // As in the shell, only a period stands for one at the front.
        let is_in = |patterns: &[std::ffi::OsString]| {
            patterns.iter().any(|p| {
                let start = p.as_encoded_bytes();
                let has_period = start.starts_with(b".") || start.starts_with(b"\\.");
                (!is_hidden || has_period) && is_match(start)
            })
        };
        (self.all || self.almost || !is_hidden && !is_in(&self.hide)) && !is_in(&self.ignore)
    }
    pub fn parse(name: &str, opts: &[OptionValue<'_>]) -> Result<Self, Refusal> {
        use std::os::fd::AsFd;
        let tty = bu_sys::isatty_fd(1);
        let vars: HashMap<_, _> = env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        let get = |key: &str| vars.get(key).map(String::as_str);
        let mut o = Self {
            format: match name {
                "vdir" => Format::Long,
                "dir" => Format::Columns,
                _ if tty => Format::Columns,
                _ => Format::One,
            },
            sort: Order::Name,
            time: Time::Modified,
            mark: Indicator::None,
            all: false,
            almost: false,
            directory: false,
            recurse: false,
            reverse: false,
            group_dirs: false,
            owner: true,
            group: true,
            numeric: false,
            author: false,
            context: false,
            blocks: Display::LsBlocks.resolve(get),
            size: Display::FileSize.resolve(get),
            show_blocks: false,
            inode: false,
            quote: Style::for_ls(None, (name != "ls").then_some("escape"), tty)
                .unwrap_or(Style::Literal),
            mask: tty && name == "ls",
            color: false,
            dired: false,
            hyperlink: false,
            zero: false,
            width: 80,
            tab: 8,
            style: env::var_os("TIME_STYLE"),
            follow: None,
            ignore: vec![],
            hide: vec![],
        };
        // What options choose comes before what the environment says.
        let (mut quote, mut width, mut tab) = (None, None, None);
        let names = Style::NAMES.map(|(name, _)| [name]);
        let quoting = names.each_ref().map(|name| &name[..]);
        let (mut explicit, mut timed) = (false, false);
        // Whether an option asked for the long format, which vdir has without one. Only
        // then does -1 leave it.
        let mut long = false;
        let (mut kibibytes, mut has_unit) = (false, false);
        for opt in opts {
            let raw = opt.value.unwrap_or_default();
            let choices: bu_choice::Choices = match opt.name {
                "sort" => &[
                    &["none"],
                    &["size"],
                    &["time"],
                    &["version"],
                    &["extension"],
                    &["name"],
                    &["width"],
                ],
                "time" => &[
                    &["atime", "access", "use"],
                    &["ctime", "status"],
                    &["mtime", "modification"],
                    &["birth", "creation"],
                ],
                "format" => &[
                    &["verbose", "long"],
                    &["commas"],
                    &["horizontal", "across"],
                    &["vertical"],
                    &["single-column"],
                ],
                "color" | "hyperlink" | "classify" if opt.value.is_some() => &[
                    &["always", "yes", "force"],
                    &["never", "no", "none"],
                    &["auto", "tty", "if-tty"],
                ],
                "indicator-style" => &[&["none"], &["slash"], &["file-type"], &["classify"]],
                "quoting-style" => &quoting,
                _ => &[],
            };
            let v = if choices.is_empty() {
                raw.to_str().unwrap_or_default()
            } else {
                bu_choice::choose(&format!("--{}", opt.name), raw, choices)
                    .map_err(|message| Refusal::usage(message, 1))?
            };
            let shown = || bu_quote::locale(raw);
            let when = match v {
                "never" => false,
                "auto" => tty,
                _ => true,
            };
            let sort = match opt.name {
                "-S" => Some(Order::Size),
                "-t" => Some(Order::Time),
                "-v" => Some(Order::Version),
                "-U" | "-f" => Some(Order::None),
                "-X" => Some(Order::Extension),
                "sort" => Some(match v {
                    "size" => Order::Size,
                    "time" => Order::Time,
                    "version" => Order::Version,
                    "none" => Order::None,
                    "extension" => Order::Extension,
                    "width" => Order::Width,
                    _ => Order::Name,
                }),
                _ => None,
            };
            if let Some(order) = sort {
                o.sort = order;
                explicit = true;
                if opt.name != "-f" {
                    continue;
                }
            }
            match opt.name {
                "all" | "-f" => o.all = true,
                "almost-all" => {
                    o.almost = true;
                    o.all = false
                }
                "ignore" => o.ignore.push(opt.value.unwrap_or_default().to_owned()),
                "hide" => o.hide.push(opt.value.unwrap_or_default().to_owned()),
                "ignore-backups" => o.ignore.extend(["*~".into(), ".*~".into()]),
                "reverse" => o.reverse = true,
                "directory" => o.directory = true,
                "recursive" => o.recurse = true,
                "group-directories-first" => o.group_dirs = true,
                "author" => o.author = true,
                "no-group" => o.group = false,
                "context" => o.context = true,
                "-g" | "-o" | "-l" | "full-time" | "numeric-uid-gid" => {
                    long = true;
                    o.format = Format::Long;
                    match opt.name {
                        "-g" => o.owner = false,
                        "-o" => o.group = false,
                        "numeric-uid-gid" => o.numeric = true,
                        "full-time" => o.style = Some("full-iso".into()),
                        _ => {}
                    }
                }
                "-C" => o.format = Format::Columns,
                "-m" => o.format = Format::Comma,
                "-x" => o.format = Format::Across,
                "-1" => {
                    if o.format != Format::Long || !long {
                        o.format = Format::One
                    }
                }
                "format" => {
                    long = v == "verbose";
                    o.format = match v {
                        "horizontal" => Format::Across,
                        "commas" => Format::Comma,
                        "verbose" => Format::Long,
                        "single-column" => Format::One,
                        _ => Format::Columns,
                    }
                }
                "time-style" => o.style = Some(raw.to_owned()),
                "-u" => o.time = Time::Access,
                "-c" => o.time = Time::Change,
                "time" => {
                    timed = true;
                    o.time = match v {
                        "atime" => Time::Access,
                        "ctime" => Time::Change,
                        "birth" => Time::Birth,
                        _ => Time::Modified,
                    }
                }
                "size" => o.show_blocks = true,
                "inode" => o.inode = true,
                "kibibytes" => kibibytes = true,
                "human-readable" | "si" | "block-size" => {
                    o.size = match opt.name {
                        "si" => BlockSize::Human(Scale::Si).into(),
                        "human-readable" => BlockSize::Human(Scale::Iec).into(),
                        _ => bu_human::size("--block-size", raw).map_err(Refusal::plain)?,
                    };
                    has_unit = true;
                }
                "escape" => quote = Some(Style::Escape),
                "literal" => quote = Some(Style::Literal),
                "quote-name" => quote = Some(Style::C),
                "quoting-style" => quote = Style::parse(v),
                "hide-control-chars" => o.mask = true,
                "show-control-chars" => o.mask = false,
                "dired" => {
                    o.dired = true;
                    long = true;
                    o.format = Format::Long;
                    o.hyperlink = false
                }
                "hyperlink" => {
                    o.hyperlink = when;
                    if o.hyperlink {
                        o.dired = false
                    }
                }
                "color" => o.color = when,
                "-F" | "classify" => {
                    o.mark = if when {
                        Indicator::Classify
                    } else {
                        Indicator::None
                    }
                }
                "-p" => o.mark = Indicator::Slash,
                "file-type" => o.mark = Indicator::Type,
                "indicator-style" => {
                    o.mark = match v {
                        "none" => Indicator::None,
                        "slash" => Indicator::Slash,
                        "file-type" => Indicator::Type,
                        _ => Indicator::Classify,
                    }
                }
                "width" => {
                    let columns = line_width(raw.as_encoded_bytes());
                    width = Some(columns.ok_or_else(|| Refusal::plain(format!("{}: {}", tr!("invalid line width"), shown())))?);
                }
                "tabsize" => {
                    let columns = columns(raw.as_encoded_bytes()).map_err(|e| {
                        let mut message = format!("{}: {}", tr!("invalid tab size"), shown());
                        if e == NotANumber::TooLarge {
                            message += ": ";
                            message += &bu_messages::system("Value too large for defined data type");
                        }
                        Refusal::plain(message)
                    });
                    tab = Some(columns?);
                }
                "zero" => {
                    o.zero = true;
                    quote = Some(Style::Literal);
                    o.mask = false;
                    o.color = false;
                    if o.format != Format::Long || !long {
                        o.format = Format::One
                    }
                }
                "dereference" => o.follow = Some(bu_walk::Follow::Logical),
                "dereference-command-line" => o.follow = Some(bu_walk::Follow::Arguments),
                "dereference-command-line-symlink-to-dir" => {
                    o.follow = Some(bu_walk::Follow::Physical)
                }
                _ => {}
            }
        }
        if has_unit {
            o.blocks = o.size.clone()
        } else if kibibytes {
            o.blocks = bu_human::parse("1024").unwrap().into()
        }
        // To name the modification time sorts by it too.
        if !explicit && o.format != Format::Long && (timed || o.time != Time::Modified) {
            o.sort = Order::Time
        }
        let warn = |message: String| _ = bu_diag::Diagnostics(name).error(message, 0);
        // Only a listing with a use for the widths warns of a variable that says none.
        let is_filled = matches!(o.format, Format::Columns | Format::Across | Format::Comma);
        let terminal = bu_sys::terminal_columns(std::io::stdout().as_fd());
        let terminal = terminal.filter(|&columns| columns != 0).map(usize::from);
        if let Some(columns) = width.or(terminal) {
            o.width = columns;
        } else if let Some(value) = env::var_os("COLUMNS").filter(|value| !value.is_empty()) {
            match line_width(value.as_encoded_bytes()) {
                Some(columns) => o.width = columns,
                None if is_filled || o.color => {
                    let value = bu_quote::locale(&value);
                    warn(tr!("ignoring invalid width in environment variable COLUMNS: %s", value));
                }
                None => {}
            }
        }
        if let Some(columns) = tab {
            o.tab = columns;
        } else if let Some(value) = env::var_os("TABSIZE") {
            match columns(value.as_encoded_bytes()) {
                Ok(columns) => o.tab = columns,
                Err(_) if is_filled => {
                    let value = bu_quote::locale(&value);
                    warn(tr!("ignoring invalid tab size in environment variable TABSIZE: %s", value));
                }
                Err(_) => {}
            }
        }
        if let Some(style) = quote {
            o.quote = style;
        } else if let Some(value) = env::var_os("QUOTING_STYLE") {
            match value.to_str().and_then(Style::parse) {
                Some(style) => o.quote = style,
                None => {
                    let value = bu_quote::locale(&value);
                    warn(tr!("ignoring invalid value of environment variable QUOTING_STYLE: %s", value));
                }
            }
        }
        o.dired &= o.format == Format::Long;
        if o.dired && o.zero {
            return Err(Refusal::plain(tr!("--dired and --zero are incompatible").into()));
        }
        Ok(o)
    }
}
