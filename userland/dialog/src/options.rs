//! The command line of dialog(1): common options and boxes, one after the other.
use crate::config::Config;
use bu_boxes::feed;
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

pub const HELP: &str = "\
Usage: dialog [OPTION]... BOX ARGUMENT... [[--and-widget] [OPTION]... BOX ARGUMENT...]...
Show boxes on the terminal. The answer is the exit status, and a text on standard error.

Boxes:
  --msgbox TEXT HEIGHT WIDTH            a message, until OK
  --infobox TEXT HEIGHT WIDTH           a message, without waiting
  --yesno TEXT HEIGHT WIDTH             a question for Yes or No
  --inputbox TEXT HEIGHT WIDTH [INIT]   a line of text
  --passwordbox TEXT HEIGHT WIDTH [INIT]
                                        a line of text that is not shown
  --textbox FILE HEIGHT WIDTH           what a file says
  --menu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...
                                        one of several items
  --inputmenu TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM]...
                                        the same, and an item can be renamed
  --checklist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...
                                        any of several items. STATUS is on or off
  --radiolist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...
                                        one of several items that has a mark
  --buildlist TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS]...
                                        items that move between two lists
  --treeview TEXT HEIGHT WIDTH LIST-HEIGHT [TAG ITEM STATUS DEPTH]...
                                        one item of a tree
  --form TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN]...
                                        several lines of text
  --passwordform TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN]...
                                        several lines that are not shown
  --mixedform TEXT HEIGHT WIDTH FORM-HEIGHT [LABEL Y X ITEM Y X FLEN ILEN TYPE]...
                                        both. TYPE 1 is not shown, and 2 is read only
  --gauge TEXT HEIGHT WIDTH [PERCENT]   how far a job is, from standard input
  --mixedgauge TEXT HEIGHT WIDTH PERCENT [TAG STATE]...
                                        how far a job and its parts are
  --pause TEXT HEIGHT WIDTH SECONDS     a message for some seconds
  --rangebox TEXT HEIGHT WIDTH LEAST MOST START
                                        a number
  --calendar TEXT HEIGHT WIDTH [DAY MONTH YEAR]
                                        a date
  --timebox TEXT HEIGHT [WIDTH HOUR MINUTE SECOND]
                                        a time
  --fselect PATH HEIGHT WIDTH           a file
  --dselect PATH HEIGHT WIDTH           a directory
  --editbox FILE HEIGHT WIDTH           a text that starts as a copy of the file
  --tailbox FILE HEIGHT WIDTH           the end of a file that grows
  --tailboxbg FILE HEIGHT WIDTH         the same, behind the boxes that follow
  --progressbox [TEXT] HEIGHT WIDTH     standard input, as it comes
  --programbox [TEXT] HEIGHT WIDTH      the same, with OK at its end
  --prgbox [TEXT] COMMAND HEIGHT WIDTH  the output of a command

A height or a width of 0 is chosen so that the text fits, and -1 is the size of the screen.

Options for the next box:
  --backtitle TEXT        show a text in the first row of the screen
  --title TEXT            show a text in the frame of the box
  --hline TEXT            show a text in the lower line of the frame
  --begin Y X             the place of the box, counted from 0
  --aspect N              columns for each row, when both sizes are 0 (default: 9)
  --ok-label TEXT, --cancel-label TEXT, --yes-label TEXT, --no-label TEXT,
  --extra-label TEXT, --help-label TEXT, --exit-label TEXT
                          the texts of the buttons
  --extra-button, --help-button
                          show one more button
  --no-ok, --no-cancel    leave a button out
  --defaultno             start on No or Cancel
  --default-button NAME   start on ok, yes, cancel, no, help, or extra
  --default-item TAG      start a list or a form on this item
  --visit-items           let Tab stop at the list too
  --no-tags, --no-items   do not show the tags, or have no items
  --no-hot-list           letters do not choose items
  --item-help             each item has one more argument, which the last row shows
  --help-status           write the answer of the box with Help too
  --help-tags             write the tag with Help, and not the help of the item
  --column-separator S    the items have columns, with S between them
  --reorder               write a build list as it was built
  --scrollbar             show how far a list is scrolled
  --colors                \\Z and one of 0-7bBrRuUn change the text
  --color-mode 2          the same in a text box and in the output of programs
  --cr-wrap, --no-collapse, --no-nl-expand, --trim
                          what happens to the blanks of a text
  --tab-correct, --tab-len N
                          the columns of a tab in a text box
  --max-input N           the most bytes of a line that is typed (default: 2048)
  --insecure              show a star for each character of a password
  --quoted, --single-quoted
                          quote an answer for a shell
  --separate-output       write each tag on its own line
  --output-separator S    write S between the parts of an answer
  --date-format F, --time-format F
                          the date or time of the answer, as in strftime(3)
  --week-start DAY, --iso-week
                          how a calendar counts weeks
  --hfile FILE            show this file with F1
  --timeout SECONDS       end a box that nobody answers
  --sleep SECONDS         wait after the box
  --clear                 remove the box before the next one
  --keep-window           repaint the box at the end
  --last-key              write the number of the last key
  --print-size            write the size of the box
  --no-shadow, --no-lines, --ascii-lines, --no-mouse, --cursor-off-label
                          how the box looks and listens

Options for the program:
  --stdout, --stderr, --output-fd FD
                          where the answer goes (default: standard error)
  --input-fd FD           where the keys come from
  --separate-widget S     write S between the answers of two boxes (default: a tab)
  --erase-on-exit         clear the screen at the end
  --file FILE             read more arguments from a file
  --args                  write the arguments to standard error
  --ignore                do not mind options that are not known
  --create-rc FILE        write a file for DIALOGRC with the colors
  --print-maxsize, --print-version, --print-text-size TEXT [HEIGHT [WIDTH]],
  --print-text-only TEXT [HEIGHT [WIDTH]]
                          write this, and show no box
  --help                  show this help and exit
  --version               show the version and exit

Most options about yes or no also exist without and with 'no-', to turn them off again.

Exit status: 0 for OK and Yes, 1 for Cancel and No, 2 for Help, 3 for Extra, and 255 for Escape
and an error. DIALOG_OK, DIALOG_CANCEL, DIALOG_HELP, DIALOG_EXTRA, DIALOG_ITEM_HELP,
DIALOG_TIMEOUT, DIALOG_ESC, and DIALOG_ERROR in the environment change these numbers.
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Message,
    Info,
    YesNo,
    Input,
    Password,
    File,
    Menu,
    InputMenu,
    Checklist,
    Radiolist,
    BuildList,
    TreeView,
    Form,
    PasswordForm,
    MixedForm,
    Gauge,
    MixedGauge,
    Pause,
    Range,
    Calendar,
    Time,
    SelectFile,
    SelectDirectory,
    Edit,
    Tail,
    TailBehind,
    Progress,
    Program,
    Command,
}

/// What stands behind the option of a box: how many arguments at least and at most, and how
/// many each item has.
struct Shape(&'static str, Kind, usize, usize, usize);

const SHAPES: [Shape; 30] = [
    Shape("msgbox", Kind::Message, 3, 3, 0),
    Shape("infobox", Kind::Info, 3, 3, 0),
    Shape("yesno", Kind::YesNo, 3, 3, 0),
    Shape("inputbox", Kind::Input, 3, 4, 0),
    Shape("passwordbox", Kind::Password, 3, 4, 0),
    Shape("textbox", Kind::File, 3, 3, 0),
    Shape("menu", Kind::Menu, 4, 4, 2),
    Shape("inputmenu", Kind::InputMenu, 4, 4, 2),
    Shape("checklist", Kind::Checklist, 4, 4, 3),
    Shape("radiolist", Kind::Radiolist, 4, 4, 3),
    Shape("buildlist", Kind::BuildList, 4, 4, 3),
    Shape("treeview", Kind::TreeView, 4, 4, 4),
    Shape("form", Kind::Form, 4, 4, 8),
    Shape("passwordform", Kind::PasswordForm, 4, 4, 8),
    Shape("mixedform", Kind::MixedForm, 4, 4, 9),
    Shape("gauge", Kind::Gauge, 3, 4, 0),
    Shape("guage", Kind::Gauge, 3, 4, 0),
    Shape("mixedgauge", Kind::MixedGauge, 4, 4, 2),
    Shape("pause", Kind::Pause, 4, 4, 0),
    Shape("rangebox", Kind::Range, 6, 6, 0),
    Shape("calendar", Kind::Calendar, 3, 6, 0),
    Shape("timebox", Kind::Time, 2, 6, 0),
    Shape("fselect", Kind::SelectFile, 3, 3, 0),
    Shape("dselect", Kind::SelectDirectory, 3, 3, 0),
    Shape("editbox", Kind::Edit, 3, 3, 0),
    Shape("tailbox", Kind::Tail, 3, 3, 0),
    Shape("tailboxbg", Kind::TailBehind, 3, 3, 0),
    Shape("progressbox", Kind::Progress, 2, 3, 0),
    Shape("programbox", Kind::Program, 2, 3, 0),
    Shape("prgbox", Kind::Command, 3, 4, 0),
];

/// The options that hold until a box is over.
#[derive(Clone, Debug, PartialEq)]
pub struct Common {
    pub backtitle: Vec<u8>,
    pub title: Vec<u8>,
    pub hline: Vec<u8>,
    pub begin: Option<(usize, usize)>,
    pub aspect: usize,
    pub ok: Option<Vec<u8>>,
    pub yes: Option<Vec<u8>>,
    pub no: Option<Vec<u8>>,
    pub cancel: Option<Vec<u8>>,
    pub extra: Option<Vec<u8>>,
    pub help: Option<Vec<u8>>,
    pub exit: Option<Vec<u8>>,
    pub default_button: Option<Code>,
    pub default_item: Vec<u8>,
    pub column_separator: Vec<u8>,
    pub separator: Option<Vec<u8>>,
    pub date_format: Option<OsString>,
    pub time_format: Option<OsString>,
    pub week_start: Vec<u8>,
    pub hfile: Option<OsString>,
    pub max_input: usize,
    pub tab_len: usize,
    pub timeout: u64,
    pub sleep: u64,
    pub color_mode: i64,
    on: u64,
}

/// What an option turns on or off. The number is its bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flag {
    AsciiLines,
    BeepAfter,
    Clear,
    Colors,
    CrWrap,
    CursorOffLabel,
    DefaultNo,
    ExtraButton,
    HelpButton,
    HelpStatus,
    HelpTags,
    Insecure,
    IsoWeek,
    ItemHelp,
    KeepTite,
    KeepWindow,
    LastKey,
    NoCancel,
    NoCollapse,
    NoHotList,
    NoItems,
    NoLines,
    NoMouse,
    NoNlExpand,
    NoOk,
    NoShadow,
    NoTags,
    PrintSize,
    Quoted,
    Reorder,
    Scrollbar,
    SeparateOutput,
    SingleQuoted,
    TabCorrect,
    Trim,
    VisitItems,
    /// These change nothing here.
    Ignored,
}

const FLAGS: [(&str, Flag); 41] = [
    ("ascii-lines", Flag::AsciiLines),
    ("clear", Flag::Clear),
    ("colors", Flag::Colors),
    ("cr-wrap", Flag::CrWrap),
    ("cursor-off-label", Flag::CursorOffLabel),
    ("defaultno", Flag::DefaultNo),
    ("default-no", Flag::DefaultNo),
    ("extra-button", Flag::ExtraButton),
    ("help-button", Flag::HelpButton),
    ("help-status", Flag::HelpStatus),
    ("help-tags", Flag::HelpTags),
    ("insecure", Flag::Insecure),
    ("iso-week", Flag::IsoWeek),
    ("item-help", Flag::ItemHelp),
    ("keep-window", Flag::KeepWindow),
    ("last-key", Flag::LastKey),
    ("no-cancel", Flag::NoCancel),
    ("nocancel", Flag::NoCancel),
    ("no-collapse", Flag::NoCollapse),
    ("no-hot-list", Flag::NoHotList),
    ("no-items", Flag::NoItems),
    ("no-lines", Flag::NoLines),
    ("no-mouse", Flag::NoMouse),
    ("no-nl-expand", Flag::NoNlExpand),
    ("no-ok", Flag::NoOk),
    ("nook", Flag::NoOk),
    ("no-shadow", Flag::NoShadow),
    ("no-tags", Flag::NoTags),
    ("print-size", Flag::PrintSize),
    ("quoted", Flag::Quoted),
    ("reorder", Flag::Reorder),
    ("scrollbar", Flag::Scrollbar),
    ("separate-output", Flag::SeparateOutput),
    ("single-quoted", Flag::SingleQuoted),
    ("tab-correct", Flag::TabCorrect),
    ("trim", Flag::Trim),
    ("visit-items", Flag::VisitItems),
    ("keep-tite", Flag::KeepTite),
    ("beep-after", Flag::BeepAfter),
    // Every size is checked, and nothing runs behind the boxes that could paint over them.
    ("size-err", Flag::Ignored),
    ("beep", Flag::Ignored),
];

/// Options of Xdialog that dialog(1) lists as ignored. The second kind has a value.
const OF_XDIALOG: [&str; 9] = [
    "allow-close",
    "auto-placement",
    "fixed-font",
    "keep-colors",
    "no-close",
    "no-cr-wrap",
    "screen-center",
    "smooth",
    "under-mouse",
];
const OF_XDIALOG_WITH_VALUE: [&str; 2] = ["icon", "wmclass"];

/// What is documented and not done here.
const MISSING: [(&str, &str); 2] = [
    (
        "trace",
        "it would write each key, and with it passwords, into a file",
    ),
    ("no-kill", "no box stays behind when dialog ends"),
];

impl Common {
    pub fn new(config: &Config) -> Self {
        let mut common = Self {
            backtitle: Vec::new(),
            title: Vec::new(),
            hline: Vec::new(),
            begin: None,
            aspect: if config.aspect == 0 { 9 } else { config.aspect },
            ok: None,
            yes: None,
            no: None,
            cancel: None,
            extra: None,
            help: None,
            exit: None,
            default_button: None,
            default_item: Vec::new(),
            column_separator: Vec::new(),
            separator: None,
            date_format: None,
            time_format: None,
            week_start: Vec::new(),
            hfile: None,
            max_input: 2048,
            tab_len: if config.tab_len == 0 {
                8
            } else {
                config.tab_len
            },
            timeout: 0,
            sleep: 0,
            color_mode: 0,
            on: 0,
        };
        common.set(Flag::VisitItems, config.visit_items);
        common.set(Flag::Scrollbar, config.scrollbar);
        common.set(Flag::NoShadow, !config.shadow);
        common
    }

    pub fn is(&self, flag: Flag) -> bool {
        self.on & 1 << flag as u32 != 0
    }

    pub fn set(&mut self, flag: Flag, on: bool) {
        self.on &= !(1 << flag as u32);
        self.on |= u64::from(on) << flag as u32;
        // This is `--default-button no`, and the later one of the two counts.
        if flag == Flag::DefaultNo {
            self.default_button = on.then_some(Code::Cancel);
        }
    }

    /// `--NAME`, or the same with `no-` before it or without that.
    fn switch(&mut self, name: &str) -> bool {
        let find = |name: &str| FLAGS.iter().find(|f| f.0 == name).map(|f| f.1);
        if let Some(flag) = find(name) {
            self.set(flag, true);
            return true;
        }
        let opposite = match name.strip_prefix("no-") {
            Some(rest) => find(rest),
            None => find(&format!("no-{name}")),
        };
        if let Some(flag) = opposite {
            self.set(flag, false);
        }
        opposite.is_some()
    }
}

/// How a box can end by itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    Ok,
    Extra,
    Cancel,
    Help,
}

/// One argument of a box, and whether it was protected by `--` before it.
type Token = (Vec<u8>, bool);

pub struct Wanted {
    pub kind: Kind,
    pub common: Common,
    pub arguments: Vec<Vec<u8>>,
    /// The arguments that each item has.
    pub group: usize,
    /// How many arguments stand before the items.
    pub fixed: usize,
    /// Whether Cancel leads to the next box too.
    pub go_on: bool,
}

/// What to write when no box is wanted.
#[derive(Clone, Debug, PartialEq)]
pub enum Print {
    MaxSize,
    Version,
    /// The text with a height and a width, and whether only its size is wanted.
    Text(Vec<u8>, i64, i64, bool, Box<Common>),
}

#[derive(Default)]
pub struct Whole {
    pub boxes: Vec<Wanted>,
    pub prints: Vec<Print>,
    pub output: Option<i32>,
    pub input: Option<i32>,
    pub separate_widget: Option<Vec<u8>>,
    pub erase: bool,
}

pub enum Run {
    Help,
    Version,
    CreateRc(OsString),
    Boxes(Whole),
}

pub fn number(text: &[u8], of: &str) -> Result<i64, String> {
    let read = std::str::from_utf8(text).ok().and_then(|t| t.parse().ok());
    read.ok_or_else(|| {
        format!(
            "invalid number '{}' for {of}",
            String::from_utf8_lossy(text)
        )
    })
}

struct Reader<'a> {
    left: VecDeque<Token>,
    config: &'a Config,
    whole: Whole,
    ignore: bool,
}

pub fn read(arguments: impl Iterator<Item = OsString>, config: &Config) -> Result<Run, String> {
    let left = expand(arguments.map(OsStringExt::into_vec).collect())?;
    let is_empty = left.is_empty();
    let mut reader = Reader {
        left,
        config,
        whole: Whole::default(),
        ignore: false,
    };
    if is_empty {
        return Ok(Run::Help);
    }
    if let Some(run) = reader.all()? {
        return Ok(run);
    }
    let whole = reader.whole;
    if whole.boxes.is_empty() && whole.prints.is_empty() && !whole.erase {
        return Err("no box is given".to_owned());
    }
    Ok(Run::Boxes(whole))
}

/// Take `--` and `--file` away.
fn expand(arguments: Vec<Vec<u8>>) -> Result<VecDeque<Token>, String> {
    let mut from: VecDeque<Vec<u8>> = arguments.into();
    let mut to = VecDeque::new();
    let mut files = 0;
    while let Some(argument) = from.pop_front() {
        match &argument[..] {
            b"--" => match from.pop_front() {
                Some(next) => to.push_back((next, true)),
                None => break,
            },
            b"--file" => {
                files += 1;
                let name = from
                    .pop_front()
                    .ok_or("option '--file' requires an argument")?;
                if files > 100 {
                    return Err("too many files of options".to_owned());
                }
                for word in words(&contents(&name)?).into_iter().rev() {
                    from.push_front(word);
                }
            }
            b"--args" => {
                for (i, argument) in from.iter().enumerate() {
                    let shown = bu_boxes::text::visible(argument);
                    bu_sys::eprintln!("dialog: argument {}: {shown}", i + 1);
                }
            }
            _ => to.push_back((argument, false)),
        }
    }
    Ok(to)
}

/// What a file says, or the descriptor behind an `&`.
fn contents(name: &[u8]) -> Result<Vec<u8>, String> {
    let shown = String::from_utf8_lossy(name);
    let read = match name.strip_prefix(b"&") {
        Some(fd) => {
            let fd = i32::try_from(number(fd, "'--file'")?)
                .map_err(|_| "invalid descriptor for '--file'")?;
            bu_sys::shell::duplicate_number(fd).and_then(|fd| feed::whole(std::fs::File::from(fd)))
        }
        None => std::fs::File::open(OsStr::from_bytes(name)).and_then(feed::whole),
    };
    read.map_err(|e| format!("{shown}: {}", bu_diag::file_error(&e)))
}

/// The words of a file of options, or of DIALOGOPTS: double quotes and backslashes protect.
pub fn words(text: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let (mut quoted, mut bytes) = (false, text.iter().copied());
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            // At the end of a line, it joins the next one.
            b'\\' => match bytes.next() {
                Some(b'\n') => {}
                // In quotes, what is no quote keeps it, so that \n and \Zb reach the box.
                Some(next) if quoted && !matches!(next, b'"' | b'\\') => {
                    word.get_or_insert_default().extend([b'\\', next]);
                }
                Some(next) => word.get_or_insert_default().push(next),
                None => {}
            },
            byte if byte.is_ascii_whitespace() && !quoted => words.extend(word.take()),
            byte => word.get_or_insert_default().push(byte),
        }
    }
    words.extend(word);
    words
}

/// Whether an argument is an option that a box ends at.
fn is_known(token: &Token) -> bool {
    let Some(name) = name_of(token) else {
        return false;
    };
    SHAPES.iter().any(|s| s.0 == name)
        || Common::new(&Config::default()).switch(&name)
        || VALUES.contains(&&*name)
        || PROGRAM.contains(&&*name)
        || OF_XDIALOG.contains(&&*name)
        || OF_XDIALOG_WITH_VALUE.contains(&&*name)
        || MISSING.iter().any(|m| m.0 == name)
}

fn name_of((text, protected): &Token) -> Option<String> {
    let name = text.strip_prefix(b"--").filter(|_| !protected)?;
    Some(String::from_utf8_lossy(name).into_owned())
}

const VALUES: [&str; 27] = [
    "aspect",
    "backtitle",
    "begin",
    "cancel-label",
    "color-mode",
    "column-separator",
    "date-format",
    "default-button",
    "default-item",
    "exit-label",
    "extra-label",
    "help-label",
    "hfile",
    "hline",
    "max-input",
    "no-label",
    "ok-label",
    "output-separator",
    "separator",
    "sleep",
    "tab-len",
    "time-format",
    "timeout",
    "title",
    "week-start",
    "yes-label",
    "separate-widget",
];

const PROGRAM: [&str; 15] = [
    "and-widget",
    "create-rc",
    "erase-on-exit",
    "help",
    "ignore",
    "input-fd",
    "no-erase-on-exit",
    "output-fd",
    "print-maxsize",
    "print-text-only",
    "print-text-size",
    "print-version",
    "stderr",
    "stdout",
    "version",
];

impl Reader<'_> {
    fn common(&mut self) -> Result<Common, String> {
        let mut common = Common::new(self.config);
        if let Some(options) = std::env::var_os("DIALOGOPTS") {
            let left = std::mem::take(&mut self.left);
            self.left = words(options.as_bytes())
                .into_iter()
                .map(|w| (w, false))
                .collect();
            while let Some(token) = self.left.pop_front() {
                let name = name_of(&token).unwrap_or_default();
                if !common.switch(&name) && !self.value(&name, &mut common)? {
                    let shown = String::from_utf8_lossy(&token.0);
                    return Err(format!("'{shown}' is no common option (DIALOGOPTS)"));
                }
            }
            self.left = left;
        }
        Ok(common)
    }

    fn all(&mut self) -> Result<Option<Run>, String> {
        let mut common = self.common()?;
        while let Some(token) = self.left.pop_front() {
            let shown = String::from_utf8_lossy(&token.0).into_owned();
            let name = match name_of(&token) {
                Some(name) => name,
                None if shown == "-h" => return Ok(Some(Run::Help)),
                None => return Err(format!("unexpected argument '{shown}'")),
            };
            if let Some(shape) = SHAPES.iter().find(|s| s.0 == name) {
                let next = self.common()?;
                let common = std::mem::replace(&mut common, next);
                self.a_box(shape, common)?;
                continue;
            }
            if common.switch(&name) || self.value(&name, &mut common)? {
                continue;
            }
            match &*name {
                "help" => return Ok(Some(Run::Help)),
                "version" => return Ok(Some(Run::Version)),
                "create-rc" => return Ok(Some(Run::CreateRc(self.next(&name)?))),
                "and-widget" => match self.whole.boxes.last_mut() {
                    Some(last) => last.go_on = true,
                    None => return Err("no box stands before '--and-widget'".to_owned()),
                },
                "erase-on-exit" => self.whole.erase = true,
                "no-erase-on-exit" => self.whole.erase = false,
                "ignore" => self.ignore = true,
                "stdout" => self.whole.output = Some(1),
                "stderr" => self.whole.output = Some(2),
                "output-fd" => self.whole.output = Some(self.descriptor(&name)?),
                "input-fd" => self.whole.input = Some(self.descriptor(&name)?),
                "print-maxsize" => self.whole.prints.push(Print::MaxSize),
                "print-version" => self.whole.prints.push(Print::Version),
                "print-text-only" | "print-text-size" => {
                    let text = self.next(&name)?.into_vec();
                    let mut size = [0, 0];
                    for size in &mut size {
                        let is_number = |t: &&Token| number(&t.0, "").is_ok();
                        if let Some(token) = self.left.front().filter(is_number) {
                            *size = number(&token.0, &name)?;
                            self.left.pop_front();
                        }
                    }
                    self.whole.prints.push(Print::Text(
                        text,
                        size[0],
                        size[1],
                        name == "print-text-size",
                        Box::new(common.clone()),
                    ));
                }
                name if OF_XDIALOG.contains(&name) => {}
                name if OF_XDIALOG_WITH_VALUE.contains(&name) => {
                    if self.left.front().is_some_and(|t| name_of(t).is_none()) {
                        self.left.pop_front();
                    }
                }
                _ if self.ignore => {}
                _ => {
                    return Err(match MISSING.iter().find(|m| m.0 == name) {
                        Some((_, why)) => format!("option '{shown}' is not supported: {why}"),
                        None => format!("unrecognized option '{shown}'"),
                    });
                }
            }
        }
        // `dialog --clear` clears the screen.
        self.whole.erase |= self.whole.boxes.is_empty() && common.is(Flag::Clear);
        Ok(None)
    }

    fn next(&mut self, name: &str) -> Result<OsString, String> {
        let next = self.left.pop_front();
        next.map(|t| OsString::from_vec(t.0))
            .ok_or_else(|| format!("option '--{name}' requires an argument"))
    }

    fn descriptor(&mut self, name: &str) -> Result<i32, String> {
        let text = self.next(name)?;
        let fd = i32::try_from(number(text.as_bytes(), &format!("'--{name}'"))?).ok();
        fd.filter(|fd| *fd >= 0)
            .ok_or_else(|| format!("invalid descriptor for '--{name}'"))
    }

    /// An option with a value. False if there is none of this name.
    fn value(&mut self, name: &str, common: &mut Common) -> Result<bool, String> {
        if !VALUES.contains(&name) {
            return Ok(false);
        }
        let value = self.next(name)?;
        let count = |least: i64| {
            let n = number(value.as_bytes(), &format!("'--{name}'"))?;
            match n >= least {
                true => usize::try_from(n).map_err(|e| e.to_string()),
                false => Err(format!("invalid number '{n}' for '--{name}'")),
            }
        };
        let label = || Some(value.as_bytes().to_vec());
        match name {
            "aspect" => common.aspect = count(0)?.max(1),
            "backtitle" => common.backtitle = value.into_vec(),
            "begin" => {
                let row = count(0)?;
                let column = self.next(name)?;
                let column = number(column.as_bytes(), "'--begin'")?;
                let column = usize::try_from(column)
                    .map_err(|_| format!("invalid number '{column}' for '--begin'"))?;
                common.begin = Some((row, column));
            }
            "cancel-label" => common.cancel = label(),
            "exit-label" => common.exit = label(),
            "extra-label" => common.extra = label(),
            "help-label" => common.help = label(),
            "no-label" => common.no = label(),
            "ok-label" => common.ok = label(),
            "yes-label" => common.yes = label(),
            "color-mode" => common.color_mode = number(value.as_bytes(), "'--color-mode'")?,
            "column-separator" => common.column_separator = value.into_vec(),
            "date-format" => common.date_format = Some(value),
            "time-format" => common.time_format = Some(value),
            "default-button" => {
                common.default_button = Some(match value.as_bytes() {
                    b"ok" | b"yes" => Code::Ok,
                    b"cancel" | b"no" => Code::Cancel,
                    b"help" => Code::Help,
                    b"extra" => Code::Extra,
                    _ => {
                        let shown = value.to_string_lossy();
                        return Err(format!("no button has the name '{shown}'"));
                    }
                });
            }
            "default-item" => common.default_item = value.into_vec(),
            "hfile" => common.hfile = Some(value),
            "hline" => common.hline = value.into_vec(),
            // What is no size stands for the default.
            "max-input" => {
                let n = number(value.as_bytes(), "'--max-input'")?;
                common.max_input = usize::try_from(n).ok().filter(|n| *n > 0).unwrap_or(2048);
            }
            "output-separator" | "separator" => common.separator = Some(value.into_vec()),
            "sleep" => common.sleep = count(0)? as u64,
            "tab-len" => common.tab_len = count(1)?.min(1000),
            "timeout" => common.timeout = count(0)? as u64,
            "title" => common.title = value.into_vec(),
            "week-start" => common.week_start = value.into_vec(),
            // The last one holds for all boxes.
            "separate-widget" => self.whole.separate_widget = Some(value.into_vec()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn a_box(&mut self, shape: &Shape, common: Common) -> Result<(), String> {
        let &Shape(name, kind, least, most, group) = shape;
        let is_list = matches!(
            kind,
            Kind::Menu | Kind::InputMenu | Kind::Checklist | Kind::Radiolist
        );
        let mut group = group;
        if group > 0 {
            group -= usize::from(is_list && common.is(Flag::NoItems) && !common.is(Flag::NoTags));
            let is_mixed = kind == Kind::MixedGauge;
            group += usize::from(common.is(Flag::ItemHelp) && !is_mixed);
        }
        let mut arguments = Vec::new();
        while let Some(token) = self.left.front() {
            if is_known(token) {
                break;
            }
            // Where a box takes no more, this can only be a mistake.
            let is_option = name_of(token).is_some();
            if is_option && (group == 0 || arguments.len() < least) {
                break;
            }
            arguments.extend(self.left.pop_front().map(|t| t.0));
        }
        let given = arguments.len();
        if given < least {
            return Err(format!(
                "option '--{name}' requires at least {least} arguments"
            ));
        }
        if group == 0 && given > most {
            let extra = String::from_utf8_lossy(&arguments[most]).into_owned();
            return Err(format!("extra argument '{extra}' for '--{name}'"));
        }
        if group > 0 && (given - least) % group != 0 {
            return Err(format!("each item of '--{name}' has {group} arguments"));
        }
        self.whole.boxes.push(Wanted {
            kind,
            common,
            arguments,
            group,
            fixed: least,
            go_on: false,
        });
        Ok(())
    }
}

impl Wanted {
    pub fn text(&self, at: usize) -> &[u8] {
        self.arguments.get(at).map_or(&[], Vec::as_slice)
    }

    /// A number of the box, or what stands for one that is not there.
    pub fn number(&self, at: usize, otherwise: i64) -> Result<i64, String> {
        match self.arguments.get(at) {
            Some(text) => number(text, &format!("'--{}'", self.name())),
            None => Ok(otherwise),
        }
    }

    pub fn name(&self) -> &'static str {
        let shape = SHAPES.iter().find(|s| s.1 == self.kind);
        shape.map_or("", |s| s.0)
    }

    pub fn groups(&self) -> impl Iterator<Item = &[Vec<u8>]> {
        self.arguments[self.fixed..].chunks(self.group.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(arguments: &[&str]) -> Result<Whole, String> {
        match read(arguments.iter().map(OsString::from), &Config::default())? {
            Run::Boxes(whole) => Ok(whole),
            _ => Err("no box".to_owned()),
        }
    }

    #[test]
    fn options_hold_for_one_box() {
        let whole = boxes(&[
            "--title",
            "--",
            "--colors",
            "--no-shadow",
            "--msgbox",
            "a",
            "5",
            "20",
            "--and-widget",
            "--shadow",
            "--menu",
            "b",
            "0",
            "0",
            "0",
            "--unknown",
            "x",
        ])
        .expect("two boxes");
        let [first, second] = &whole.boxes[..] else {
            panic!("two boxes");
        };
        assert_eq!(first.common.title, b"--colors");
        assert!(first.common.is(Flag::NoShadow) && first.go_on);
        assert!(second.common.title.is_empty() && !second.common.is(Flag::NoShadow));
        assert_eq!(
            second.groups().next().map(|g| &g[0][..]),
            Some(&b"--unknown"[..])
        );
    }

    #[test]
    fn what_is_not_known_is_named() {
        for (arguments, message) in [
            (&["--nosuch"][..], "unrecognized option '--nosuch'"),
            (
                &["--msgbox", "a", "0", "0", "--nosuch"],
                "unrecognized option '--nosuch'",
            ),
            (
                &["--msgbox", "a", "0", "0", "x"],
                "extra argument 'x' for '--msgbox'",
            ),
            (&["--title"], "option '--title' requires an argument"),
        ] {
            assert_eq!(boxes(arguments).err().as_deref(), Some(message));
        }
        let trace = boxes(&["--trace", "x", "--msgbox", "a", "0", "0"]);
        assert!(trace.is_err_and(|e| e.starts_with("option '--trace' is not supported")));
    }

    #[test]
    fn a_file_of_options_has_quotes() {
        let words = words(b"--title \"a \\\" \\n\" \\\n  b\\ c \"\"");
        assert_eq!(words, [&b"--title"[..], b"a \" \\n", b"b c", b""]);
    }
}
