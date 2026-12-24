//! less(1) 668 OPTIONS as one table: the letters, the long names, and how to
//! read and change each one. The command line, LESS, and the `-` and `_`
//! commands all use it. Messages and prompts follow the captured screens.
use super::{
    keys,
    layout::printable,
    options::{Amount, Options, Processing},
};
use bu_bytes::ByteSlice;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

type Text = Vec<u8>;

pub(crate) enum Kind {
    /// States 0, 1, and 2, with what each one means. The first letter turns
    /// on state 1 and a second letter state 2.
    Switch {
        initial: u8,
        say: [&'static str; 3],
        get: fn(&Options) -> u8,
        set: fn(&mut Options, u8),
    },
    Number {
        ask: &'static str,
        initial: isize,
        say: [&'static str; 2],
        get: fn(&Options) -> isize,
        set: fn(&mut Options, isize) -> Result<(), &'static str>,
    },
    /// An empty question means that the option cannot change while less runs.
    /// `say` is absent where there is nothing to report.
    Text {
        ask: &'static str,
        say: Option<fn(&Options) -> Text>,
        set: fn(&mut Options, &[u8]) -> Result<(), Text>,
    },
    /// --no-search-headers and its parts: lines 1, columns 2.
    Headers(u8),
    Version,
    Help,
    /// Options of the original that this pager does not have.
    Absent {
        value: bool,
    },
}

pub(crate) struct Setting {
    pub letters: &'static [u8],
    /// A name in capitals stands for the second letter.
    names: &'static [&'static str],
    /// Only the command line can change it.
    fixed: bool,
    pub kind: Kind,
}

macro_rules! switch {
    ($letters:expr, $names:expr, $initial:expr, $say:expr, $get:expr, $set:expr) => {
        Setting {
            letters: $letters,
            names: $names,
            fixed: false,
            kind: Kind::Switch {
                initial: $initial,
                say: $say,
                get: $get,
                set: $set,
            },
        }
    };
}
/// A switch that is one field, with what it says when it is off and on.
macro_rules! flag {
    ($letters:expr, $name:expr, $off:expr, $on:expr, $field:ident) => {
        switch!(
            $letters,
            &[$name],
            0,
            [$off, $on, ""],
            |o| o.$field.into(),
            |o, v| o.$field = v != 0
        )
    };
}
macro_rules! number {
    ($letters:expr, $name:expr, $ask:expr, $initial:expr, $say:expr, $get:expr, $set:expr) => {
        Setting {
            letters: $letters,
            names: &[$name],
            fixed: false,
            kind: Kind::Number {
                ask: $ask,
                initial: $initial,
                say: $say,
                get: $get,
                set: $set,
            },
        }
    };
}
macro_rules! text {
    ($letters:expr, $names:expr, $ask:expr, $say:expr, $set:expr) => {
        Setting {
            letters: $letters,
            names: $names,
            fixed: $ask.is_empty(),
            kind: Kind::Text {
                ask: $ask,
                say: $say,
                set: $set,
            },
        }
    };
}
macro_rules! absent {
    ($letters:expr, $name:expr, $value:expr) => {
        Setting {
            letters: $letters,
            names: &[$name],
            fixed: false,
            kind: Kind::Absent { value: $value },
        }
    };
}
const fn fixed(mut setting: Setting) -> Setting {
    setting.fixed = true;
    setting
}

fn limit(n: isize) -> Option<usize> {
    usize::try_from(n).ok()
}
fn processing(state: u8) -> Option<Processing> {
    [None, Some(Processing::Normal), Some(Processing::Control)][usize::from(state)]
}
fn processed(state: Option<Processing>) -> u8 {
    match state {
        None => 0,
        Some(Processing::Control) => 2,
        Some(_) => 1,
    }
}

static SETTINGS: &[Setting] = &[
    switch!(
        b"aA",
        &["search-skip-screen", "SEARCH-SKIP-SCREEN"],
        2,
        [
            "Search includes displayed screen",
            "Search skips displayed screen",
            "Search includes all of displayed screen"
        ],
        |o| if o.skip_target {
            0
        } else if o.skip_screen {
            1
        } else {
            2
        },
        |o, v| {
            o.skip_target = v == 0;
            o.skip_screen = v == 1;
        }
    ),
    number!(
        b"b",
        "buffers",
        "Max buffer space per file (K): ",
        64,
        ["Max buffer space per file: ", "K"],
        |o| o.buffers,
        |o, n| {
            o.buffers = n;
            Ok(())
        }
    ),
    switch!(
        b"B",
        &["auto-buffers"],
        1,
        [
            "Don't automatically allocate buffers",
            "Automatically allocate buffers when needed",
            ""
        ],
        |o| (!o.bounded).into(),
        |o, v| o.bounded = v == 0
    ),
    switch!(
        b"cC",
        &["clear-screen", "CLEAR-SCREEN"],
        0,
        [
            "Repaint by scrolling from bottom of screen",
            "Repaint by painting from top of screen",
            "Repaint by painting from top of screen"
        ],
        |o| o.paint,
        |o, v| {
            o.paint = v;
            o.clear = v != 0;
        }
    ),
    fixed(flag!(
        b"d",
        "dumb",
        "Assume intelligent terminal",
        "Assume dumb terminal",
        dumb
    )),
    text!(b"D", &["color"], "color desc: ", None, |o, v| o.color(v)),
    switch!(
        b"eE",
        &["quit-at-eof", "QUIT-AT-EOF"],
        0,
        [
            "Don't quit at end-of-file",
            "Quit at end-of-file",
            "Quit immediately at end-of-file"
        ],
        |o| u8::from(o.quit_again) + 2 * u8::from(o.quit_eof),
        |o, v| {
            o.quit_again = v == 1;
            o.quit_eof = v == 2;
        }
    ),
    flag!(
        b"f",
        "force",
        "Open only regular files",
        "Open even non-regular files",
        force
    ),
    flag!(
        b"F",
        "quit-if-one-screen",
        "Don't quit if end-of-file on first screen",
        "Quit if end-of-file on first screen",
        quit
    ),
    switch!(
        b"gG",
        &["hilite-search", "HILITE-SEARCH"],
        2,
        [
            "Don't highlight search matches",
            "Highlight matches for previous search only",
            "Highlight all matches for previous search pattern"
        ],
        |o| if o.no_highlight {
            0
        } else if o.one_match {
            1
        } else {
            2
        },
        |o, v| {
            o.no_highlight = v == 0;
            o.one_match = v == 1;
        }
    ),
    number!(
        b"h",
        "max-back-scroll",
        "Backwards scroll limit: ",
        -1,
        ["Backwards scroll limit is ", " lines"],
        |o| o.back_limit,
        |o, n| {
            o.back_limit = n;
            Ok(())
        }
    ),
    switch!(
        b"iI",
        &["ignore-case", "IGNORE-CASE"],
        0,
        [
            "Case is significant in searches",
            "Ignore case in searches",
            "Ignore case in searches and in patterns"
        ],
        |o| u8::from(o.smart) + 2 * u8::from(o.ignore),
        |o, v| {
            o.smart = v == 1;
            o.ignore = v == 2;
        }
    ),
    text!(
        b"j",
        &["jump-target"],
        "Target line: ",
        Some(|o| match o.jump {
            Amount::Default => "Position target at screen line 1".into(),
            Amount::Fraction(_) => format!("Position target at screen position {}", o.jump),
            _ => format!("Position target at screen line {}", o.jump),
        }
        .into()),
        |o, v| {
            o.jump = Amount::parse(v)?;
            Ok(())
        }
    ),
    flag!(
        b"J",
        "status-column",
        "Don't display a status column",
        "Display a status column",
        status
    ),
    text!(b"k", &["lesskey-file", "lesskey"], "", None, |o, v| o
        .key_file(v)),
    flag!(
        b"K",
        "quit-on-intr",
        "Interrupt (ctrl-C) returns to prompt",
        "Interrupt (ctrl-C) exits less",
        quit_intr
    ),
    flag!(
        b"L",
        "no-lessopen",
        "Use the LESSOPEN filter",
        "Don't use the LESSOPEN filter",
        no_open
    ),
    switch!(
        b"mM",
        &["long-prompt", "LONG-PROMPT"],
        0,
        ["Short prompt", "Medium prompt", "Long prompt"],
        |o| match o.style {
            b'm' => 1,
            b'M' => 2,
            _ => 0,
        },
        |o, v| o.style = b"smM"[usize::from(v)]
    ),
    switch!(
        b"nN",
        &["line-numbers", "LINE-NUMBERS"],
        1,
        [
            "Don't use line numbers",
            "Use line numbers",
            "Constantly display line numbers"
        ],
        |o| if o.number { 2 } else { (!o.no_lines).into() },
        |o, v| {
            o.no_lines = v == 0;
            o.number = v == 2;
        }
    ),
    absent!(b"o", "log-file", true),
    absent!(b"O", "LOG-FILE", true),
    text!(b"p", &["pattern"], "", None, |o, v| {
        o.pattern = Some(v.to_vec());
        Ok(())
    }),
    text!(
        b"P",
        &["prompt"],
        "prompt: ",
        Some(|o| o.prompt(b's').to_vec()),
        |o, v| {
            let (kind, form) = match v {
                [c @ (b's' | b'm' | b'M' | b'=' | b'w' | b'h'), rest @ ..] => (*c, rest),
                _ => (b's', v),
            };
            o.prompts.insert(kind, form.to_vec());
            Ok(())
        }
    ),
    switch!(
        b"qQ",
        &["quiet", "QUIET", "silent", "SILENT"],
        0,
        [
            "Ring the bell for errors AND at eof/bof",
            "Ring the bell for errors but not at eof/bof",
            "Never ring the bell"
        ],
        |o| u8::from(o.quiet) + u8::from(o.silent),
        |o, v| {
            o.quiet = v != 0;
            o.silent = v == 2;
        }
    ),
    switch!(
        b"rR",
        &["raw-control-chars", "RAW-CONTROL-CHARS"],
        0,
        [
            "Display control characters as ^X",
            "Display control characters directly (not recommended)",
            "Display ANSI sequences directly, other control characters as ^X"
        ],
        |o| u8::from(o.raw) + 2 * u8::from(o.ansi),
        |o, v| {
            o.raw = v == 1;
            o.ansi = v == 2;
        }
    ),
    flag!(
        b"s",
        "squeeze-blank-lines",
        "Display all blank lines",
        "Squeeze multiple blank lines",
        squeeze
    ),
    flag!(
        b"S",
        "chop-long-lines",
        "Fold long lines",
        "Chop long lines",
        chop
    ),
    text!(b"t", &["tag"], "tag: ", None, |o, v| {
        o.tag = Some(v.to_vec());
        Ok(())
    }),
    text!(
        b"T",
        &["tag-file"],
        "tags file: ",
        Some(|o| [b"Tags file \"", o.tags.as_bytes(), b"\""].concat()),
        |o, v| {
            o.tags = OsString::from_vec(v.to_vec());
            Ok(())
        }
    ),
    switch!(
        b"uU",
        &["underline-special", "UNDERLINE-SPECIAL"],
        0,
        [
            "Display underlined text in underline mode",
            "Backspaces cause overstrike",
            "Print backspace as ^H"
        ],
        |o| match o.special {
            Processing::Normal => 0,
            Processing::Raw => 1,
            Processing::Control => 2,
        },
        |o, v| {
            o.special = [Processing::Normal, Processing::Raw, Processing::Control][usize::from(v)]
        }
    ),
    Setting {
        letters: b"V",
        names: &["version"],
        fixed: false,
        kind: Kind::Version,
    },
    Setting {
        letters: b"?",
        names: &["help"],
        fixed: false,
        kind: Kind::Help,
    },
    switch!(
        b"wW",
        &["hilite-unread", "HILITE-UNREAD"],
        0,
        [
            "Don't highlight first unread line",
            "Highlight first unread line after forward-screen",
            "Highlight first unread line after any forward movement"
        ],
        |o| u8::from(o.unread) + u8::from(o.any_unread),
        |o, v| {
            o.unread = v != 0;
            o.any_unread = v == 2;
        }
    ),
    text!(
        b"x",
        &["tabs"],
        "Tab stops: ",
        Some(|o| {
            let stops = &o.tabs;
            let last = stops.last().copied().unwrap_or(8);
            let every = last - stops.iter().rev().nth(1).copied().unwrap_or(0);
            let list: Vec<_> = stops.iter().map(usize::to_string).collect();
            if stops.len() < 2 {
                format!("Tab stops every {every} spaces")
            } else {
                format!("Tab stops {} and then every {every} spaces", list.join(","))
            }
            .into()
        }),
        |o, v| {
            let mut stops = Vec::new();
            for part in v.split(|&c| c == b',') {
                match Amount::leading(part) {
                    Some((n, _)) if n > stops.last().map_or(0, |&s| s as isize) => {
                        stops.push(n as usize)
                    }
                    _ => break,
                }
            }
            if !stops.is_empty() {
                o.tabs = stops;
            }
            Ok(())
        }
    ),
    fixed(flag!(
        b"X",
        "no-init",
        "Send init/deinit strings to terminal",
        "Don't use init/deinit strings",
        primary
    )),
    number!(
        b"y",
        "max-forw-scroll",
        "Forward scroll limit: ",
        -1,
        ["Forward scroll limit is ", " lines"],
        |o| o.forward_limit,
        |o, n| {
            o.forward_limit = n;
            Ok(())
        }
    ),
    number!(
        b"z",
        "window",
        "Scroll window size: ",
        -1,
        ["Scroll window size is ", " lines"],
        |o| o.window,
        |o, n| {
            o.window = n;
            Ok(())
        }
    ),
    text!(
        b"\"",
        &["quotes"],
        "quotes: ",
        Some(|o| [b"quotes ".as_slice(), &[o.quotes.0, o.quotes.1]].concat()),
        |o, v| {
            o.quotes = match v {
                [a] => (*a, *a),
                [a, b] => (*a, *b),
                _ => return Err(b"-\" must be followed by 1 or 2 chars".to_vec()),
            };
            Ok(())
        }
    ),
    flag!(
        b"~",
        "tilde",
        "Show tildes after end of file",
        "Don't show tildes after end of file",
        blank
    ),
    text!(
        b"#",
        &["shift"],
        "Horizontal shift: ",
        Some(|o| match o.shift {
            Amount::Default => "Horizontal shift 0 columns".into(),
            Amount::Fraction(_) => format!("Horizontal shift {} of screen width", o.shift),
            _ => format!("Horizontal shift {} columns", o.shift),
        }
        .into()),
        |o, v| {
            o.shift = Amount::parse(v)?;
            Ok(())
        }
    ),
    flag!(
        b"",
        "exit-follow-on-close",
        "Don't exit F command when input closes",
        "Exit F command when input closes",
        close
    ),
    flag!(
        b"",
        "file-size",
        "Don't get size of each file",
        "Get size of each file",
        file_size
    ),
    flag!(
        b"",
        "follow-name",
        "F command follows file descriptor",
        "F command follows file name",
        follow_name
    ),
    text!(
        b"",
        &["header"],
        "Header lines: ",
        Some(|o| {
            let start = if o.header == 0 { 0 } else { o.header_start + 1 };
            format!(
                "Header (lines,columns,line-number) is {},{},{start}",
                o.header, o.columns
            )
            .into()
        }),
        |o, v| {
            let mut nums = [o.header, o.columns, o.header_start + 1];
            if v == b"-" {
                nums = [0, 0, 1]
            } else {
                for (n, part) in nums.iter_mut().zip(v.split(|&c| c == b',')) {
                    if !part.is_empty() {
                        let (value, _) = Amount::leading(part)
                            .filter(|&(n, _)| n >= 0)
                            .ok_or("invalid number of lines")?;
                        *n = value as usize;
                    }
                }
            }
            o.header = nums[0];
            o.columns = nums[1];
            o.header_start = nums[2].saturating_sub(1);
            o.chop |= o.header != 0 || o.columns != 0;
            Ok(())
        }
    ),
    flag!(
        b"",
        "incsearch",
        "Incremental search is off",
        "Incremental search is on",
        incremental
    ),
    text!(
        b"",
        &["intr"],
        "interrupt character: ",
        Some(|o| [b"interrupt character is ".as_slice(), &printable(&[o.intr])].concat()),
        |o, v| {
            o.intr = match v {
                [b'^', b'?', ..] => 127,
                [b'^', c, ..] if c & 31 != 0 => c & 31,
                [c @ 1..=127, ..] => *c,
                _ => return Err(b"Invalid interrupt character".to_vec()),
            };
            Ok(())
        }
    ),
    text!(b"", &["lesskey-content"], "", None, |o, v| o.key_content(v)),
    text!(b"", &["lesskey-src"], "", None, |o, v| o.key_source(v)),
    number!(
        b"",
        "line-num-width",
        "Line number width: ",
        7,
        ["Line number width is ", " chars"],
        |o| o.number_width as isize,
        |o, n| {
            if n > 16 {
                return Err("Line number width must not be larger than 16");
            }
            o.number_width = limit(n).ok_or("Line number width must not be negative")?;
            Ok(())
        }
    ),
    text!(
        b"",
        &["match-shift"],
        "Search match shift: ",
        Some(|o| match o.match_shift {
            Amount::Default => "Search match shift is .5 of screen width".into(),
            Amount::Fraction(_) =>
                format!("Search match shift is {} of screen width", o.match_shift),
            _ => format!("Search match shift is {}", o.match_shift),
        }
        .into()),
        |o, v| {
            o.match_shift = Amount::parse(v)?;
            Ok(())
        }
    ),
    number!(
        b"",
        "modelines",
        "Lines to read looking for modelines: ",
        0,
        ["Read ", " lines looking for modelines"],
        |o| o.modelines,
        |o, n| {
            o.modelines = n;
            Ok(())
        }
    ),
    absent!(b"", "mouse", false),
    absent!(b"", "MOUSE", false),
    flag!(
        b"",
        "no-histdups",
        "Allow duplicates in history list",
        "Remove duplicates from history list",
        no_duplicates
    ),
    fixed(flag!(
        b"",
        "no-keypad",
        "Use keypad mode",
        "Don't use keypad mode",
        no_keypad
    )),
    flag!(
        b"",
        "no-number-headers",
        "Number header lines",
        "Don't number header lines",
        unnumbered
    ),
    Setting {
        letters: b"",
        names: &["no-search-headers"],
        fixed: false,
        kind: Kind::Headers(3),
    },
    Setting {
        letters: b"",
        names: &["no-search-header-lines"],
        fixed: false,
        kind: Kind::Headers(1),
    },
    Setting {
        letters: b"",
        names: &["no-search-header-columns"],
        fixed: false,
        kind: Kind::Headers(2),
    },
    flag!(
        b"",
        "no-vbell",
        "Display visual bell",
        "Don't display visual bell",
        no_vbell
    ),
    switch!(
        b"",
        &["proc-backspace", "PROC-BACKSPACE"],
        0,
        [
            "Backspace handling is specified by the -U option",
            "Display underline text in underline mode",
            "Print backspaces as ^H"
        ],
        |o| processed(o.bs),
        |o, v| o.bs = processing(v)
    ),
    switch!(
        b"",
        &["proc-return", "PROC-RETURN"],
        0,
        [
            "Carriage return handling is specified by the -U option",
            "Delete carriage return before newline",
            "Print carriage return as ^M"
        ],
        |o| processed(o.cr),
        |o, v| o.cr = processing(v)
    ),
    switch!(
        b"",
        &["proc-tab", "PROC-TAB"],
        0,
        [
            "Tab handling is specified by the -U option",
            "Expand tabs to spaces",
            "Print tabs as ^I"
        ],
        |o| processed(o.tab),
        |o, v| o.tab = processing(v)
    ),
    flag!(
        b"",
        "redraw-on-quit",
        "Don't redraw screen when quitting",
        "Redraw last screen when quitting",
        redraw
    ),
    text!(
        b"",
        &["rscroll"],
        "rscroll character: ",
        Some(|o| {
            let mark = match o.marker.as_slice() {
                [] => b"-",
                [b'*', _, mark @ ..] if !mark.is_empty() => mark,
                mark => mark,
            };
            [b"rscroll character is ", mark].concat()
        }),
        |o, v| {
            // `*` and the letter of a color can stand before the character.
            let from = if v.len() > 2 && v[0] == b'*' { 2 } else { 0 };
            let len = from + v[from..].units().next().map_or(0, |u| u.width());
            o.marker = if v == b"-" {
                Vec::new()
            } else {
                v[..len].to_vec()
            };
            Ok(())
        }
    ),
    absent!(b"", "save-marks", false),
    text!(
        b"",
        &["search-options"],
        "Search options: ",
        Some(|o| {
            let flags: &[u8] = if o.modifiers.is_empty() {
                b"-"
            } else {
                &o.modifiers
            };
            [b"search options: ", flags].concat()
        }),
        |o, v| {
            if v == b"-" {
                o.modifiers.clear();
                return Ok(());
            }
            if let Some(&c) = v.iter().find(|c| !b"EFKNRW12345".contains(c)) {
                return Err(
                    [b"invalid search option '", printable(&[c]).as_slice(), b"'"].concat(),
                );
            }
            o.modifiers = v.to_vec();
            Ok(())
        }
    ),
    absent!(b"", "show-preproc-errors", false),
    number!(
        b"",
        "status-col-width",
        "Status column width: ",
        2,
        ["Status column width is ", " chars"],
        |o| o.status_width as isize,
        |o, n| {
            if n > 4 {
                return Err("Status column width must not be larger than 4");
            }
            o.status_width = limit(n).ok_or("Status column width must not be negative")?;
            Ok(())
        }
    ),
    flag!(
        b"",
        "status-line",
        "Don't color each line with its status column color",
        "Color each line with its status column color",
        status_line
    ),
    flag!(
        b"",
        "use-backslash",
        "Don't use backslash escaping in command line parameters",
        "Use backslash escaping in command line parameters",
        backslash
    ),
    flag!(b"", "use-color", "Don't use color", "Use color", use_color),
    absent!(b"", "wheel-lines", true),
    flag!(
        b"",
        "wordwrap",
        "Wrap lines at any character",
        "Wrap lines at spaces",
        wrap
    ),
];

/// An option as someone named it: the setting, and the state it turns on.
#[derive(Clone, Copy)]
pub(crate) struct Named {
    pub setting: &'static Setting,
    pub state: u8,
}

pub(crate) fn letter(c: u8) -> Option<Named> {
    SETTINGS.iter().find_map(|setting| {
        let at = setting.letters.iter().position(|&l| l == c)?;
        Some(Named {
            setting,
            state: at as u8 + 1,
        })
    })
}

/// The settings whose names begin with `name`.
fn names(name: &[u8]) -> Vec<(&'static str, Named)> {
    let mut found = Vec::new();
    for setting in SETTINGS {
        let twin = setting.names[0].as_bytes()[0].is_ascii_lowercase();
        for &full in setting.names {
            if full.as_bytes().starts_with(name) {
                let capital = twin && full.as_bytes()[0].is_ascii_uppercase();
                let state = 1 + u8::from(capital);
                found.push((full, Named { setting, state }));
            }
        }
    }
    found
}

/// A long name or the beginning of just one. The error tells whether several
/// names begin that way. Capitals do where no name has them.
pub(crate) fn long(name: &[u8]) -> Result<Named, bool> {
    let mut found = names(name);
    if found.is_empty() {
        found = names(&name.to_ascii_lowercase());
    }
    let exact = found.iter().find(|(full, _)| full.len() == name.len());
    match (exact, found.as_slice()) {
        (Some((_, named)), _) | (None, [(_, named)]) => Ok(*named),
        _ => Err(!found.is_empty()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sign {
    None,
    /// `-+`: back to the option's initial state.
    Plus,
    /// `-!`: to the state that is not the initial one.
    Bang,
}

impl Setting {
    /// `-d (--dumb)`, or the long name alone.
    pub fn title(&self) -> String {
        match self.letters.first() {
            Some(&c) => format!("-{} (--{})", char::from(c), self.names[0]),
            None => format!("--{}", self.names[0]),
        }
    }
    pub fn takes_value(&self) -> bool {
        matches!(
            self.kind,
            Kind::Number { .. } | Kind::Text { .. } | Kind::Absent { value: true }
        )
    }
    fn absent(&self) -> Text {
        format!("The {} option is not supported", self.title()).into()
    }
}

impl Named {
    /// What the setting is now, as `_` shows it.
    pub fn query(self, opt: &Options) -> Text {
        let title = self.setting.title();
        match &self.setting.kind {
            Kind::Switch { say, get, .. } => say[usize::from(get(opt))].into(),
            Kind::Number { say, get, .. } => format!("{}{}{}", say[0], get(opt), say[1]).into(),
            Kind::Text { say: Some(say), .. } => say(opt),
            Kind::Text { .. } => format!("Cannot query the {title} option").into(),
            Kind::Headers(_) => match (opt.skip_lines, opt.skip_columns) {
                (false, false) => "Search includes header lines and columns",
                (true, false) => "Search includes header columns but not header lines",
                (false, true) => "Search includes header lines but not header columns",
                (true, true) => "Search does not include header lines or columns",
            }
            .into(),
            Kind::Version => opt.version.clone(),
            Kind::Help => b"Use \"h\" for help".to_vec(),
            Kind::Absent { .. } => self.setting.absent(),
        }
    }

    /// Turn a switch on from the command line, or put a setting back with `-+`.
    pub fn start(self, opt: &mut Options, sign: Sign) {
        match self.setting.kind {
            Kind::Switch { initial, set, .. } => {
                let other = if initial == self.state { 0 } else { self.state };
                set(opt, if sign == Sign::Plus { initial } else { other });
            }
            Kind::Number { initial, set, .. } => {
                // The initial value is always one the setting takes.
                let _ = set(opt, initial);
            }
            Kind::Headers(parts) => {
                let on = sign != Sign::Plus;
                if parts & 1 != 0 {
                    opt.skip_lines = on
                }
                if parts & 2 != 0 {
                    opt.skip_columns = on
                }
            }
            _ => (),
        }
    }

    /// The `-` command, up to a value.
    pub fn change(self, opt: &mut Options, sign: Sign) -> Step {
        let title = self.setting.title();
        match self.setting.kind {
            Kind::Absent { .. } => return Step::Say(self.setting.absent()),
            Kind::Number { .. } if sign == Sign::Bang => {
                return Step::Say(b"Can't use \"-!\" for a numeric option".to_vec())
            }
            Kind::Text { .. } if sign != Sign::None => {
                return Step::Say(b"Cannot use \"-+\" or \"--\" for a string option".to_vec())
            }
            _ if self.setting.fixed && sign == Sign::None => {
                return Step::Say(format!("Cannot change the {title} option").into())
            }
            Kind::Number { ask, .. } | Kind::Text { ask, .. } if sign == Sign::None => {
                return Step::Ask(self, ask)
            }
            Kind::Headers(_) => {
                self.start(opt, sign);
                return Step::Done;
            }
            Kind::Switch { get, set, .. } if sign == Sign::None && get(opt) == self.state => {
                set(opt, 0)
            }
            Kind::Switch { set, .. } if sign == Sign::None => set(opt, self.state),
            _ => self.start(opt, sign),
        }
        Step::Say(self.query(opt))
    }

    /// Give the setting a value while less runs. A number reports the new
    /// value, and so does an empty answer.
    pub fn assign(self, opt: &mut Options, value: &[u8]) -> Step {
        match self.setting.kind {
            Kind::Number { set, .. } => {
                if let Some((n, _)) = Amount::leading(value) {
                    if let Err(e) = set(opt, n) {
                        return Step::Say(e.into());
                    }
                }
                Step::Say(self.query(opt))
            }
            Kind::Text { say, set, .. } => match value {
                [] if say.is_some() => Step::Say(self.query(opt)),
                [] => Step::Done,
                _ => set(opt, value).map_or_else(Step::Say, |()| Step::Done),
            },
            _ => Step::Done,
        }
    }
}

/// What a key did to the `-` or `_` command.
pub(crate) enum Step {
    More,
    Bell,
    Leave,
    Done,
    Say(Text),
    Ask(Named, &'static str),
}

/// The `-` and `_` commands while someone types the option.
pub(crate) struct Dialog {
    query: bool,
    long: bool,
    sign: Sign,
    name: Text,
    named: Option<Named>,
}
impl Dialog {
    pub fn new(query: bool) -> Self {
        Self {
            query,
            long: false,
            sign: Sign::None,
            name: Vec::new(),
            named: None,
        }
    }
    pub fn label(&self) -> Text {
        let mark: &[u8] = if self.query { b"_" } else { b"-" };
        let mut label = if self.long {
            mark.repeat(2)
        } else {
            mark.to_vec()
        };
        match self.sign {
            Sign::None => (),
            Sign::Plus => label.push(b'+'),
            Sign::Bang => label.push(b'!'),
        }
        label.extend_from_slice(&self.name);
        label
    }
    fn act(&self, opt: &mut Options, named: Named) -> Step {
        if self.query {
            Step::Say(named.query(opt))
        } else {
            named.change(opt, self.sign)
        }
    }
    fn unknown(name: &[u8]) -> Step {
        Step::Say([b"There is no ", printable(name).as_slice(), b" option"].concat())
    }
    fn finish(&self, opt: &mut Options) -> Step {
        match self.named.map_or_else(|| long(&self.name), Ok) {
            Ok(named) => self.act(opt, named),
            Err(_) => Self::unknown(&[b"--", self.name.as_slice()].concat()),
        }
    }
    pub fn key(&mut self, opt: &mut Options, key: &bu_screen::Key) -> Step {
        let c = match *key {
            bu_screen::Key::Backspace => {
                if self.name.is_empty() || self.named.is_some() {
                    return Step::Leave;
                }
                self.name.pop();
                return Step::More;
            }
            bu_screen::Key::Enter if self.long => return self.finish(opt),
            bu_screen::Key::Enter => b'\n',
            bu_screen::Key::Escape => return Step::More,
            bu_screen::Key::Byte(c) => c,
            _ => return Step::Bell,
        };
        if self.name.is_empty() {
            let sign = match c {
                b'+' if !self.query => Some(Sign::Plus),
                b'!' if !self.query => Some(Sign::Bang),
                _ => None,
            };
            if let Some(sign) = sign {
                self.sign = if self.sign == sign { Sign::None } else { sign };
                return Step::More;
            }
            if c == if self.query { b'_' } else { b'-' } {
                self.long = !self.long;
                return Step::More;
            }
            if !self.long {
                return match letter(c) {
                    Some(named) => self.act(opt, named),
                    None => Self::unknown(&[b'-', c]),
                };
            }
        }
        if c == b'=' {
            return self.finish(opt);
        }
        // What follows a finished name is left out.
        if self.named.is_some() {
            return Step::More;
        }
        self.name.push(c);
        match names(&self.name).as_slice() {
            [] => Step::Bell,
            // A name in capitals waits for Enter.
            [(full, named)] if c.is_ascii_lowercase() => {
                self.name = full.as_bytes().to_vec();
                self.named = Some(*named);
                Step::More
            }
            _ => Step::More,
        }
    }
}

impl Options {
    fn color(&mut self, v: &[u8]) -> Result<(), Text> {
        let (&kind, spec) = v.split_first().ok_or("Invalid color string \"\"")?;
        if !b"BCEHMNPRSW12345dksu".contains(&kind) {
            return Err([
                b"Invalid color specifier '",
                printable(&[kind]).as_slice(),
                b"'",
            ]
            .concat());
        }
        if !self.use_color && !b"dksu".contains(&kind) {
            return Err(b"Set --use-color before changing colors".to_vec());
        }
        let color = super::style::color(spec).map_err(|_| {
            [
                b"Invalid color string \"",
                printable(spec).as_slice(),
                b"\"",
            ]
            .concat()
        })?;
        self.colors.insert(kind, color);
        Ok(())
    }

    fn load_keys(&mut self, name: &[u8], text: &[u8], inline: bool) -> Result<(), Text> {
        // A file with an error in it changes no key.
        let mut keys: keys::Bindings = self.keys.clone();
        let faults = keys.load(text, inline);
        if faults.is_empty() {
            self.keys = keys;
            return Ok(());
        }
        let name = printable(name);
        let lines = faults.iter().map(|(line, what)| {
            let place = format!(": line {line}: ");
            [
                name.as_slice(),
                place.as_bytes(),
                printable(what).as_slice(),
            ]
            .concat()
        });
        Err(lines.collect::<Vec<_>>().join(b"\n".as_slice()))
    }
    fn key_file(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = || {
            [
                b"Cannot use lesskey file \"",
                printable(v).as_slice(),
                b"\"",
            ]
            .concat()
        };
        if self.secure {
            return Err(refused());
        }
        let bytes = std::fs::read(OsStr::from_bytes(v)).map_err(|_| refused())?;
        let text = lesskey::decode(&bytes).map_err(|_| refused())?;
        self.load_keys(v, &text, false).map_err(|_| refused())
    }
    fn key_source(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = || {
            [
                b"Cannot use lesskey source file \"",
                printable(v).as_slice(),
                b"\"",
            ]
            .concat()
        };
        if self.secure {
            return Err(refused());
        }
        let text = std::fs::read(OsStr::from_bytes(v)).map_err(|_| refused())?;
        self.load_keys(v, &text, false)
            .map_err(|e| [e.as_slice(), b"\n", &refused()].concat())
    }
    fn key_content(&mut self, v: &[u8]) -> Result<(), Text> {
        let refused = b"Error in lesskey content".as_slice();
        if self.secure {
            return Err(refused.to_vec());
        }
        self.load_keys(b"lesskey-content", v, true)
            .map_err(|e| [e.as_slice(), b"\n", refused].concat())
    }
}
