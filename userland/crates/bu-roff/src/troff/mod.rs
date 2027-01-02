//! A formatter for the roff language of groff(7), for terminals, with the
//! macros of man(7). The behavior was settled by giving the reference small
//! documents and reading its output.
mod dit;
pub(crate) mod faces;
mod fallback;
mod files;
mod input;
mod layout;
mod locale;
mod look;
mod man;
mod mdoc;
mod names;
mod number;
mod page;
mod request;
mod table;
pub(crate) mod tty;
mod warning;
mod web;
mod www;

use crate::{glyphs::GLYPHS, quick::Table};
use input::{Item, Kind, Text, Tok};
use layout::{quantum, Env, Glyph, Node};
pub use locale::has_locale;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write,
    sync::OnceLock,
};
pub use warning::Warnings;

/// On a terminal, the unit of measure is 1/240 inch, of which a character takes
/// 24 across and 40 down.
const INCH: i64 = 240;
const HORIZONTAL: i64 = 24;
const VERTICAL: i64 = 40;

/// A point in the units of type sizes.
const POINT: i64 = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Device {
    #[default]
    Utf8,
    Latin1,
    Ascii,
    Ps,
    Pdf,
    Html,
}

impl Device {
    /// The name that -T gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Latin1 => "latin1",
            Self::Ascii => "ascii",
            Self::Ps => "ps",
            Self::Pdf => "pdf",
            Self::Html => "html",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Utf8 | Self::Latin1 | Self::Ascii)
    }

    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "utf8" => Self::Utf8,
            "latin1" => Self::Latin1,
            "ascii" => Self::Ascii,
            "ps" => Self::Ps,
            "pdf" => Self::Pdf,
            "html" | "xhtml" => Self::Html,
            _ => return None,
        })
    }

    /// It sets type in fonts and sizes, and not in columns.
    pub fn typesets(self) -> bool {
        matches!(self, Self::Ps | Self::Pdf | Self::Html)
    }

    fn machine(self) -> Machine {
        match self {
            Self::Ps | Self::Pdf => Machine {
                inch: 72000,
                hor: 1,
                vert: 1,
                tty: false,
            },
            _ => Machine {
                inch: INCH,
                hor: HORIZONTAL,
                vert: VERTICAL,
                tty: true,
            },
        }
    }
}

/// How finely a device measures.
#[derive(Clone, Copy, Debug)]
struct Machine {
    /// The basic units in an inch.
    inch: i64,
    /// The least motions across and down.
    hor: i64,
    vert: i64,
    /// Every character is as wide, whatever its size. A page for a browser is laid out
    /// like one for a terminal, and the browser makes the lines.
    tty: bool,
}

/// How to format, as nroff(1)'s options say.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub device: Device,
    /// Write the language of groff_out(5) and not a page.
    pub intermediate: bool,
    /// Allow the requests that run commands and write files.
    pub unsafer: bool,
    /// The files that the documents may read. A page that can be a stranger's also has to
    /// end some time.
    pub reach: crate::Reach,
    /// Write the pages' text without their layout, as troff's -a does.
    pub approximate: bool,
    /// Start without colors.
    pub colorless: bool,
    /// The family of fonts to begin with.
    pub family: Option<String>,
    /// Where to look for files before the current folder.
    pub folders: Vec<std::path::PathBuf>,
    /// Macro files to read before the documents, with their names.
    pub macros: Vec<(String, String)>,
    pub terminal: tty::Terminal,
    /// Leave out fonts, colors, and links.
    pub plain: bool,
    /// Load the man macros.
    pub man: bool,
    /// Load the mdoc macros. With `man`, load the ones or the others at a
    /// page's `.TH` or `.Dd`, so that they replace what the page defined
    /// before it, as `-mandoc` does.
    pub mandoc: bool,
    /// The languages whose macro files to load, if there are any.
    pub locales: Vec<String>,
    /// The language to divide words in, if it is not that of the files.
    pub hyphens: Option<String>,
    /// Set tables, as tbl(1) would have before.
    pub tables: bool,
    /// Registers and strings to set, with a register's value an expression.
    pub registers: Vec<(String, String)>,
    pub strings: Vec<(String, String)>,
    pub first_page: Option<i64>,
    /// The ranges of pages to print; none for all.
    pub pages: Vec<(i64, i64)>,
    /// The warnings to give.
    pub warnings: Warnings,
    /// Another document could not be read, so the last line stays unfinished.
    pub truncated: bool,
}

/// A font by its mounting position. The first four are a terminal's only ones, and
/// a typesetter's four styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Font(u16);

impl Default for Font {
    fn default() -> Self {
        Self::ROMAN
    }
}

impl Font {
    const ROMAN: Self = Self(1);
    const ITALIC: Self = Self(2);
    const BOLD: Self = Self(3);
    const BOTH: Self = Self(4);

    /// One of the four.
    const fn terminal(bold: bool, italic: bool) -> Self {
        Self(1 + italic as u16 + 2 * bold as u16)
    }

    fn bold(self) -> bool {
        matches!(self, Self::BOLD | Self::BOTH)
    }

    /// The name that a terminal has for it, and a browser for those that follow the four.
    fn name(self) -> &'static str {
        match self.0 {
            5..=8 => ["CR", "CI", "CB", "CBI"][self.0 as usize - 5],
            n => ["R", "I", "B", "BI"][(n as usize + 3) % 4],
        }
    }

    /// The same style with characters of one width, for a browser.
    fn constant(self) -> Self {
        Self(if self.0 <= 4 { self.0 + 4 } else { self.0 })
    }

    /// A browser's font for a name that a typesetter knows.
    fn of_browser(name: &str) -> Option<Self> {
        faces::find(name)?;
        let style = if name.ends_with("BI") {
            Self::BOTH
        } else if name.ends_with('B') {
            Self::BOLD
        } else if name.ends_with('I') {
            Self::ITALIC
        } else {
            Self::ROMAN
        };
        Some(if name.starts_with('C') {
            style.constant()
        } else {
            style
        })
    }

    fn italic(self) -> bool {
        matches!(self, Self::ITALIC | Self::BOTH)
    }
}

/// Why processing stopped before the end of the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Finished,
    Failed,
}

/// What a control line's name means.
#[derive(Clone, Copy, Debug)]
enum Name {
    /// A macro, string, or diversion, by its index.
    Object(usize),
    Request(&'static str),
    Man(&'static str),
    Mdoc(&'static str),
}

/// Messages, in which a document can put text of its own. A terminal must not
/// get control characters from it.
pub struct Messages<'a>(pub &'a mut dyn Write);

impl Write for Messages<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut out = String::new();
        for c in String::from_utf8_lossy(bytes).chars() {
            if c.is_control() && !matches!(c, '\t' | '\n') {
                out += &format!("\\[u{:04X}]", c as u32);
            } else {
                out.push(c);
            }
        }
        self.0.write_all(out.as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

struct Troff<'a> {
    settings: &'a Settings,
    clock: std::cell::OnceCell<[i64; 7]>,
    dev: Machine,
    err: &'a mut dyn Write,
    out: Vec<u8>,
    frames: Vec<input::Frame>,
    /// Frames below this one belong to what a trap interrupted.
    floor: usize,
    nested: usize,
    tok: Tok,
    /// `self.tok` is still to be processed.
    hold: bool,
    /// An escape such as `\f` was read, so what follows does not begin a line.
    touched: bool,
    /// How many frames there were when `self.tok` was read.
    level: usize,
    line: usize,
    fault: Option<Fault>,

    names: HashMap<String, Name>,
    objects: Vec<Text>,
    register_names: HashMap<String, usize>,
    registers: Vec<number::Register>,
    /// Where `|` in an expression counts from.
    origin: i64,

    escape: Option<char>,
    /// Whether the request being run may break the line.
    breaks: bool,
    conditions: Vec<bool>,
    translations: HashMap<String, Tok>,
    characters: HashMap<String, Vec<Item>>,
    /// `.cflags` settings.
    flags: HashMap<char, i64>,
    hyphen_words: HashMap<String, Vec<usize>>,
    unknown: HashSet<String>,
    colors: bool,
    in_title: bool,
    page_char: Option<char>,
    /// `.fc`: what encloses a field, and what pads it.
    field: Option<(char, char)>,
    characters_read: u64,

    env: Env,
    env_name: String,
    envs: HashMap<String, Env>,
    env_stack: Vec<String>,

    top: page::Top,
    diversions: Vec<page::Diversion>,
    page_number: i64,
    next_page: Option<i64>,
    /// How many pages have ended.
    pages: u64,
    mark: i64,
    saved_space: i64,
    done: bool,
    end_macro: Option<String>,
    blank_macro: Option<String>,
    space_macro: Option<String>,

    locale: &'static locale::Locale,
    man: Option<man::Man>,
    mdoc: Option<Box<mdoc::Mdoc>>,
    /// The macros a page uses are not known yet.
    choosing: bool,
    /// `.ftr`: the font to use for each name.
    font_names: HashMap<String, String>,
    /// What a typesetter has at each mounting position, from 0.
    mounts: Vec<Option<look::Mount>>,

    /// `\,` was read: the next glyph gets its left italic correction.
    lean: bool,
    /// `.uf`: the font of `.ul`.
    underline_font: String,
    palette: look::Palette,
    fallbacks: look::Fallbacks,
    ready: look::Ready,
    /// `.kern` and `.lg`.
    kerning: bool,
    ligatures: bool,
    page: dit::Page,
    www: www::Links,
    streams: files::Streams,
    /// Traps that wait for the end of the request that sprang them.
    deferred: Option<Vec<String>>,
    warnings: Warnings,
    /// `.vpt 0`: no trap is sprung.
    trapless: bool,
    /// `.linetabs`: tabs count from the start of the output line.
    line_tabs: bool,
    /// `.hcode`
    hyphen_codes: BTreeMap<char, char>,
}

/// The forms of a special character in UTF-8, Latin-1, and ASCII.
fn row_of(name: &str) -> Option<&'static [&'static str; 3]> {
    static TABLE: OnceLock<Table<&str, [&str; 3]>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        GLYPHS
            .iter()
            .map(|&(name, utf8, latin1, ascii)| (name, [utf8, latin1, ascii]))
            .collect()
    });
    table.get(name)
}

/// What a terminal shows for a character of the formatter's output.
pub(crate) fn printed(device: Device, name: &str) -> Option<String> {
    if name.len() == 1 && device != Device::Utf8 {
        return Some(name.to_owned());
    }
    let name = match name {
        // Typed characters that stand for others.
        "'" => "cq",
        "`" => "oq",
        "-" => "hy",
        "^" => return Some("ˆ".into()),
        "~" => return Some("˜".into()),
        r"\-" => "-",
        name if name.chars().count() == 1 => return Some(name.to_owned()),
        name => name,
    };
    Troff::lookup_in(device, name)
}

/// Format documents one after another. The result is the output and whether
/// nothing stopped the formatter early.
pub fn nroff(
    settings: &Settings,
    documents: &[(String, String)],
    err: &mut dyn Write,
) -> (Vec<u8>, bool) {
    let mut err = Messages(err);
    let mut troff = Troff::new(settings, &mut err);
    troff.define(".T", input::text(settings.device.name()));
    troff.open_output();
    for (name, value) in &settings.strings {
        troff.define(name, input::text(value));
    }
    for (name, value) in &settings.registers {
        if let Some(value) = troff.measure(value, 'u') {
            troff.set_register(name, value);
        }
    }
    if matches!(settings.device, Device::Ps | Device::Pdf) {
        troff.choose_paper();
    }
    if settings.man || settings.mandoc {
        troff.load_man();
    }
    if !settings.man && settings.mandoc {
        troff.load_mdoc();
    }
    for name in &settings.locales {
        if let Some(locale) = locale::named(name) {
            troff.set_locale(locale);
        }
    }
    if let Some(language) = &settings.hyphens {
        troff.env.hyphen_language = language.clone();
    }
    if let Some(family) = &settings.family {
        troff.set_family(family);
        troff.env.previous_family = troff.env.family.clone();
    }
    for (name, document) in settings.macros.iter().chain(documents) {
        troff.push_file(document, name);
        troff.run();
        if troff.fault.is_some() {
            break;
        }
    }
    troff.conclude()
}

/// Other names of a typesetter's fonts.
const FONT_NAMES: [(&str, &str); 7] = [
    ("C", "CR"),
    ("CW", "CR"),
    ("CO", "CI"),
    ("CX", "CBI"),
    ("H", "HR"),
    ("HO", "HI"),
    ("HX", "HBI"),
];

impl<'a> Troff<'a> {
    /// Set the page for the paper that the string `paper` names, on its side with an
    /// `l` after the name.
    fn choose_paper(&mut self) {
        let mut strings = self.settings.strings.iter().rev();
        let Some((_, name)) = strings.find(|(name, _)| name == "paper") else {
            return;
        };
        let size = crate::paper::standard(name).or_else(|| {
            let [high, wide] = crate::paper::standard(name.strip_suffix('l')?)?;
            Some([wide, high])
        });
        let Some([high, wide]) = size else {
            self.say(&format!("warning: there is no paper named '{name}'"));
            return;
        };
        self.top.length = (high * POINT as f64) as i64;
        self.env.length = (wide * POINT as f64) as i64 - 2 * self.dev.inch;
        self.env.previous_length = self.env.length;
    }

    fn new(settings: &'a Settings, err: &'a mut dyn Write) -> Self {
        let requests = request::REQUESTS.iter().map(|&r| (r, Name::Request(r)));
        let ignored = request::IGNORED.iter().map(|&r| (r, Name::Request("")));
        let macros = man::MACROS.iter().map(|&m| (m, Name::Man(m)));
        let dev = settings.device.machine();
        let mut troff = Self {
            settings,
            clock: std::cell::OnceCell::new(),
            dev,
            err,
            out: Vec::new(),
            frames: Vec::new(),
            floor: 0,
            nested: 0,
            tok: Tok::Eof,
            hold: false,
            touched: false,
            level: 0,
            line: 0,
            fault: None,
            names: requests
                .chain(ignored)
                .chain(macros.filter(|m| settings.man && (!settings.mandoc || m.0 == "TH")))
                .chain(
                    (settings.man && settings.mandoc)
                        .then_some((mdoc::FIRST, Name::Mdoc(mdoc::FIRST))),
                )
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
            objects: Vec::new(),
            register_names: HashMap::new(),
            registers: Vec::new(),
            origin: 0,
            escape: Some('\\'),
            breaks: true,
            conditions: Vec::new(),
            translations: HashMap::new(),
            characters: HashMap::new(),
            flags: HashMap::new(),
            hyphen_words: HashMap::new(),
            unknown: HashSet::new(),
            colors: !settings.colorless,
            in_title: false,
            page_char: Some('%'),
            field: None,
            characters_read: 0,
            env: Env::new(settings.device),
            env_name: "0".into(),
            envs: HashMap::new(),
            env_stack: Vec::new(),
            top: page::Top {
                length: match settings.device {
                    // One page without an end.
                    Device::Html => 23_999_760,
                    _ => 11 * dev.inch,
                },
                offset: match settings.device {
                    Device::Ps | Device::Pdf => dev.inch,
                    _ => 0,
                },
                ..page::Top::default()
            },
            diversions: Vec::new(),
            page_number: settings.first_page.unwrap_or(1),
            next_page: None,
            pages: 0,
            mark: 0,
            saved_space: 0,
            done: false,
            end_macro: None,
            blank_macro: None,
            space_macro: None,
            locale: &locale::ENGLISH,
            man: None,
            mdoc: None,
            choosing: settings.man && settings.mandoc,
            font_names: match dev.tty && settings.device != Device::Html {
                true => HashMap::new(),
                false => FONT_NAMES
                    .iter()
                    .map(|(n, f)| ((*n).into(), (*f).into()))
                    .collect(),
            },
            mounts: look::mounts(settings.device, settings.family.as_deref()),

            lean: false,
            underline_font: "I".into(),
            palette: look::Palette::new(settings.device),
            fallbacks: look::Fallbacks::default(),
            ready: look::Ready::default(),
            kerning: true,
            ligatures: true,
            page: dit::Page::default(),
            www: www::Links::default(),
            streams: files::Streams::default(),
            deferred: None,
            warnings: settings.warnings.clone(),
            trapless: false,
            line_tabs: false,
            hyphen_codes: BTreeMap::new(),
        };
        troff.settle();
        if troff.man_ready() && dev.tty {
            troff.manual_fonts();
        }
        troff.env.leader_glyph = troff.character('.');
        troff
    }

    /// The output is for a browser.
    pub(crate) fn is_web(&self) -> bool {
        self.settings.device == Device::Html
    }

    /// Report a problem at the current place in the input.
    fn say(&mut self, message: &str) {
        self.say_as("troff", message);
    }

    /// Report one of the kinds of warnings that -w and -W choose from.
    fn warn(&mut self, kind: &str, message: &str) {
        if self.warnings.has(kind) {
            self.say(&format!("warning: {message}"));
        }
    }

    /// The same for something without a definition, which is named once.
    fn warn_undefined(&mut self, kind: &str, what: &str, name: &str) {
        if self.warnings.has(kind) && self.unknown.insert(format!("{kind} {name}")) {
            self.warn(kind, &format!("{what} '{name}' not defined"));
        }
    }

    fn say_as(&mut self, who: &str, message: &str) {
        let _ = writeln!(self.err, "{who}:{}{message}", self.whereabouts());
    }

    /// The current place in the input, as a message shows it.
    fn whereabouts(&self) -> String {
        match self.file_name() {
            file if file.is_empty() => " ".into(),
            file => format!("{file}:{}: ", self.line),
        }
    }

    fn file_name(&self) -> String {
        self.frames
            .iter()
            .rev()
            .find(|f| f.kind == Kind::File)
            .map_or(String::new(), |f| f.name.clone())
    }

    fn push_file(&mut self, document: &str, name: &str) {
        // C0 controls other than these, which can be delimiters, are not valid input.
        let valid =
            |c: char| !c.is_ascii_control() || matches!(c, '\u{1}'..='\n' | '\u{c}' | '\u{7f}');
        let mut items = document.to_owned();
        if !items.chars().all(valid) {
            items.retain(valid);
        }
        if !items.is_empty() && !items.ends_with('\n') {
            items.push('\n');
        }
        self.push(items, Kind::File, name, None);
    }

    fn renumber(&mut self, line: usize, name: String) {
        if let Some(frame) = self.frames.iter_mut().rev().find(|f| f.kind == Kind::File) {
            frame.line = line;
            if !name.is_empty() {
                frame.name = name;
            }
        }
    }

    /// The value of a string, macro, or diversion.
    fn object(&self, name: &str) -> Option<Text> {
        match self.names.get(name) {
            Some(&Name::Object(index)) => Some(self.objects[index].clone()),
            _ => None,
        }
    }

    /// Run the end macro, print the last page, and give up the output.
    fn conclude(mut self) -> (Vec<u8>, bool) {
        let failed = self.fault == Some(Fault::Failed) || self.settings.truncated;
        self.fault = None;
        self.frames.clear();
        if !failed {
            if let Some(name) = self.end_macro.take() {
                self.spring(&name);
            }
            // No page begins after the last line, unless man's one long page goes on.
            self.done = !self.man.as_ref().is_some_and(|man| man.continuous);
            self.break_partial();
            if self.man.is_some() {
                self.end_man();
            }
            self.done = true;
            if self.top.started {
                self.eject();
            }
            if !self.pay(0) {
                return (Vec::new(), false);
            }
        } else if self.settings.reach.is_strict() {
            // Nobody sees what is there of a stranger's page.
            return (Vec::new(), false);
        } else if self.top.started {
            if self.man.is_some() && self.dev.tty {
                self.top.length = self.top.position.max(VERTICAL);
            }
            self.flush_page();
        }
        self.close_output();
        self.piped();
        (self.out, !failed)
    }

    fn break_partial(&mut self) {
        if !self.env.partial.nodes.is_empty() {
            self.break_line(false);
        }
    }

    /// The table's row for a special character.
    fn lookup(&self, name: &str) -> Option<String> {
        Self::lookup_in(self.settings.device, name)
    }

    fn lookup_in(device: Device, name: &str) -> Option<String> {
        let column = if device == Device::Html {
            0
        } else {
            device as usize
        };
        if name == "ru" {
            return Some("_".into());
        }
        if let Some(row) = row_of(name) {
            // Some have no form in ASCII.
            return Some(row[column].to_owned()).filter(|text| !text.is_empty());
        }

        if let Some(code) = name.strip_prefix("char") {
            let c = char::from_u32(code.parse().ok()?)?;
            return Self::plain_char(device, c);
        }
        if let Some(codes) = name.strip_prefix('u') {
            let codes: Option<Vec<char>> = codes
                .split('_')
                .map(|code| {
                    (code.len() >= 4)
                        .then(|| char::from_u32(u32::from_str_radix(code, 16).ok()?))
                        .flatten()
                })
                .collect();
            return Self::combined(device, &codes?);
        }
        if name.contains(' ') {
            let mut chars = Vec::new();
            for (i, part) in name.split_ascii_whitespace().enumerate() {
                let accent = match part {
                    "aa" => '\u{301}',
                    "ga" => '\u{300}',
                    "a^" | "^" | "ha" => '\u{302}',
                    "a~" | "~" | "ti" => '\u{303}',
                    "ad" => '\u{308}',
                    "ac" | "," => '\u{327}',
                    "ah" => '\u{30c}',
                    "ao" => '\u{30a}',
                    "a\"" => '\u{30b}',
                    "a-" => '\u{304}',
                    "a." => '\u{307}',
                    "ab" => '\u{306}',
                    "ho" => '\u{328}',
                    _ if i == 0 && part.chars().count() == 1 => part.chars().next()?,
                    _ => return None,
                };
                chars.push(accent);
            }
            return Self::combined(device, &chars);
        }
        None
    }

    /// A character with its accents, as the table has it or one by one.
    fn combined(device: Device, codes: &[char]) -> Option<String> {
        if let &[base, accent] = codes {
            let mark = match accent {
                '\u{300}' => "`",
                '\u{301}' => "'",
                '\u{302}' => "^",
                '\u{303}' => "~",
                '\u{308}' => ":",
                '\u{30a}' => "o",
                '\u{30c}' => "v",
                '\u{327}' => ",",
                _ => "",
            };
            if !mark.is_empty() {
                if let Some(found) = Self::lookup_in(device, &format!("{mark}{base}")) {
                    return Some(found);
                }
            }
        }
        codes.iter().map(|&c| Self::plain_char(device, c)).collect()
    }

    /// How the device shows a character, or `None` when it cannot.
    fn plain_char(device: Device, c: char) -> Option<String> {
        let direct = match device {
            _ if c.is_control() => return None,
            Device::Latin1 => (c as u32) < 256,
            Device::Ascii => c.is_ascii(),
            _ => true,
        };
        if direct {
            return Some(c.to_string());
        }
        let column = device as usize;
        GLYPHS
            .iter()
            .find(|row| row.1.chars().eq([c]))
            .map(|row| [row.1, row.2, row.3][column].to_owned())
    }

    fn glyph(&mut self, text: &str, code: char) -> Node {
        self.characters_read += 1;
        Node::Glyph(Glyph {
            text: text.into(),
            id: faces::NAMELESS,
            width: crate::glyph_columns(text) * HORIZONTAL,
            style: self.env.style(),
            code,
            linked: false,
            track: 0,
        })
    }

    /// The constant-width names that both sets of macros give a terminal's fonts.
    fn manual_fonts(&mut self) {
        if !self.dev.tty || self.is_web() {
            return;
        }
        for (name, font) in [
            ("CW", "R"),
            ("CR", "R"),
            ("CI", "I"),
            ("CB", "B"),
            ("CBI", "BI"),
        ] {
            self.font_names.insert(name.into(), font.into());
        }
    }

    fn man_ready(&self) -> bool {
        (self.settings.man || self.settings.mandoc) && !self.choosing
    }

    /// A terminal's glyph as groff_out(5) names it, or what is printed for it one by one.
    fn named_cell(&self, node: Node, name: &str) -> Node {
        let mut glyph = match node {
            Node::Glyph(glyph) if self.settings.intermediate => glyph,
            node => return node,
        };
        let device = self.settings.device;
        let whole = glyph.width <= HORIZONTAL || glyph.text.chars().nth(1).is_none();
        if whole && printed(device, name).as_deref() == Some(&*glyph.text) {
            let known = name.len() == 1 || row_of(name).is_some();
            glyph.text = match name {
                _ if known => name.into(),
                _ => self
                    .canonical(name)
                    .unwrap_or_else(|| name.to_owned())
                    .into(),
            };
            return Node::Glyph(glyph);
        }
        let single = |c: char| {
            let mut name = String::from(c);
            if printed(device, &name).as_ref() != Some(&name) {
                name = format!("\0{}", u32::from(c));
            }
            Node::Glyph(Glyph {
                text: name.into(),
                width: crate::glyph_columns(c.encode_utf8(&mut [0; 4])) * HORIZONTAL,
                ..glyph.clone()
            })
        };
        let mut nodes = Vec::new();
        let mut chars = glyph.text.chars().peekable();
        while let Some(c) = chars.next() {
            match chars.next_if_eq(&'\x08') {
                Some(_) => nodes.push(Node::Zero(vec![single(c)])),
                None => nodes.push(single(c)),
            }
        }
        Node::Group(nodes)
    }

    fn warn_unknown(&mut self, name: &str) {
        self.warn_undefined("char", "special character", name);
    }

    /// A special character by its groff_char(7) name.
    fn special(&mut self, name: &str) -> Option<Node> {
        if let Some(to) = self.translations.get(&format!("\\{name}")).cloned() {
            return self.translated(to);
        }
        if !self.dev.tty {
            return self.typeset(if name == "-" { "\\-" } else { name });
        }
        let node = self.special_cell(name)?;
        Some(self.named_cell(node, if name == "-" { r"\-" } else { name }))
    }

    /// A special character of a terminal.
    fn special_cell(&mut self, name: &str) -> Option<Node> {
        if name == "-" && self.man_ready() {
            return Some(self.glyph("-", '−'));
        }
        let Some(text) = self.lookup(name) else {
            self.warn_unknown(name);
            return None;
        };
        let code = match name {
            "hy" => '-',
            "em" => '—',
            // Unlike typed quotes, these can end a sentence's word.
            "aq" | "dq" => ' ',
            _ => {
                // The utf8 form tells what the character is on any device.
                let shown = row_of(name).map_or(text.as_str(), |row| row[0]);
                shown.chars().next().unwrap_or(' ')
            }
        };
        Some(self.glyph(&text, code))
    }

    /// An ordinary input character.
    fn character(&mut self, c: char) -> Option<Node> {
        if self.in_title && Some(c) == self.page_char {
            // The first page may begin with this title.
            let number = match !self.top.started && self.pages == 0 {
                true => self.page_number.to_string(),
                false => self.register_text("%"),
            };
            let page_char = self.page_char.take();
            let nodes = number.chars().filter_map(|c| self.character(c)).collect();
            self.page_char = page_char;
            return Some(Node::Group(nodes));
        }
        if !self.translations.is_empty() {
            if let Some(to) = self.translations.get(&c.to_string()).cloned() {
                return self.translated(to);
            }
        }
        if !self.dev.tty {
            return self.typeset_char(c);
        }
        let node = self.cell_of(c)?;
        Some(match c {
            c if c.is_ascii() => self.named_cell(node, c.encode_utf8(&mut [0; 4])),
            c => self.named_cell(node, &format!("u{:04X}", c as u32)),
        })
    }

    /// An ordinary character of a terminal.
    fn cell_of(&mut self, c: char) -> Option<Node> {
        if !self.man_ready() {
            // groff_char(7): these typed characters are typographic ones,
            // which the man macros undo for the sake of code.
            let name = match c {
                '\'' => "cq",
                '`' => "oq",
                '-' => "hy",
                _ => "",
            };
            if !name.is_empty() && self.settings.device == Device::Utf8 {
                let text = self.lookup(name)?;
                let code = if c == '-' { '-' } else { text.chars().next()? };
                return Some(self.glyph(&text, code));
            }
            if self.settings.device == Device::Utf8 && matches!(c, '^' | '~') {
                return Some(self.glyph(if c == '^' { "ˆ" } else { "˜" }, c));
            }
        }
        if c == '\x08' {
            return Some(Node::Motion(-HORIZONTAL));
        }
        // Whatever the device, no control character reaches the terminal.
        if c.is_ascii_control() {
            let code = c as u32;
            self.warn(
                "char",
                &format!("character with input code {code} not defined"),
            );
            return None;
        }
        // A soft hyphen has no form of its own in the smaller sets.
        if c == '\u{ad}' && matches!(self.settings.device, Device::Latin1 | Device::Ascii) {
            return None;
        }
        let Some(text) = Self::plain_char(self.settings.device, c) else {
            self.warn_unknown(&format!("u{:04X}", c as u32));
            return None;
        };
        Some(self.glyph(&text, c))
    }

    fn translated(&mut self, to: Tok) -> Option<Node> {
        match to {
            Tok::Char(c) | Tok::Quoted(c) => {
                let saved = std::mem::take(&mut self.translations);
                let node = self.character(c);
                self.translations = saved;
                node
            }
            Tok::Special(name) => {
                let saved = std::mem::take(&mut self.translations);
                let node = self.special(&name);
                self.translations = saved;
                node
            }
            _ => Some(Node::Motion(self.env.space)),
        }
    }
}
