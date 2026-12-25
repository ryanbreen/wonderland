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
    let problem = match (WORDS.contains(&word), near.next(), near.next()) {
        (true, ..) => return Ok(word.into()),
        (_, Some(one), None) => return Ok(one.into()),
        (_, None, _) => "invalid",
        _ => "ambiguous",
    };
    let mut message = format!(
        "{problem} argument {} for ‘time style’\nValid arguments are:",
        bu_quote::locale(raw)
    );
    for word in WORDS {
        message.push_str("\n  - [posix-]");
        message.push_str(word);
    }
    message.push_str("\n  - +FORMAT (e.g., +%H:%M) for a 'date'-style format");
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
fn initial_width(terminal: Option<u16>, columns: Option<&str>) -> usize {
    terminal
        .filter(|&w| w != 0)
        .map(usize::from)
        .or_else(|| columns.and_then(|w| w.parse().ok()))
        .unwrap_or(80)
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
fn terminal_width_precedes_environment() {
    assert_eq!(initial_width(Some(40), Some("120")), 40);
    assert_eq!(initial_width(Some(0), Some("120")), 120);
    assert_eq!(initial_width(None, None), 80);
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
            width: initial_width(
                bu_sys::terminal_columns(std::io::stdout().as_fd()),
                get("COLUMNS"),
            ),
            tab: 8,
            style: env::var_os("TIME_STYLE"),
            follow: None,
            ignore: vec![],
            hide: vec![],
        };
        if let Some(word) = env::var_os("QUOTING_STYLE") {
            match word.to_str().and_then(Style::parse) {
                Some(style) => o.quote = style,
                None => {
                    bu_diag::Diagnostics(name).error(
                        format_args!(
                            "ignoring invalid value of environment variable QUOTING_STYLE: {}",
                            bu_quote::locale(&word)
                        ),
                        0,
                    );
                }
            }
        }
        let names = Style::NAMES.map(|(name, _)| [name]);
        let quoting = names.each_ref().map(|name| &name[..]);
        let mut explicit = false;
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
            let invalid =
                |what: &str| Refusal::plain(format!("invalid {what}: {}", bu_quote::locale(raw)));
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
                "escape" => o.quote = Style::Escape,
                "literal" => o.quote = Style::Literal,
                "quote-name" => o.quote = Style::C,
                "quoting-style" => o.quote = Style::parse(v).unwrap_or(Style::Literal),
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
                    o.width = if let Some(hex) = v.strip_prefix("0x") {
                        usize::from_str_radix(hex, 16)
                    } else {
                        v.parse()
                    }
                    .or_else(|e| {
                        if e.kind() == &std::num::IntErrorKind::PosOverflow {
                            Ok(usize::MAX)
                        } else {
                            Err(invalid("line width"))
                        }
                    })?
                }
                "tabsize" => o.tab = v.parse().map_err(|_| invalid("tab size"))?,
                "zero" => {
                    o.zero = true;
                    o.quote = Style::Literal;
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
        if !explicit && o.format != Format::Long && o.time != Time::Modified {
            o.sort = Order::Time
        }
        o.dired &= o.format == Format::Long;
        if o.dired && o.zero {
            return Err(Refusal::plain("--dired and --zero are incompatible".into()));
        }
        if o.color {
            o.tab = 0
        }
        Ok(o)
    }
}
