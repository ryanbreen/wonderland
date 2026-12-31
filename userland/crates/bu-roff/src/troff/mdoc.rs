//! The macros of mdoc(7) and groff_mdoc(7).
//!
//! A macro's line becomes one line of text with font escapes, which is then
//! read like any other. Macros that divide the page act on the formatter
//! directly.
use super::{
    input::{text, Item, Text},
    layout::{width, Tabs},
    locale::ENGLISH,
    man::strip_spaces,
    names,
    request::plain,
    Font, Name, Node, Tok, Troff,
};

/// Macros that can also follow another macro on its line.
const INLINE: &[&str] = &[
    "Ac", "Ad", "An", "Ao", "Ap", "Aq", "Ar", "At", "Bc", "Bo", "Bq", "Brc", "Bro", "Brq", "Bsx",
    "Bt", "Bx", "Cd", "Cm", "Dc", "Do", "Dq", "Dv", "Dx", "Ec", "Em", "En", "Eo", "Eq", "Er", "Es",
    "Ev", "Fa", "Fc", "Fd", "Fl", "Fn", "Fo", "Fr", "Ft", "Fx", "Ic", "In", "Lb", "Li", "Lk", "Me",
    "Ms", "Mt", "Nd", "Nm", "No", "Ns", "Nx", "Oc", "Oo", "Op", "Ot", "Ox", "Pa", "Pc", "Pf", "Po",
    "Pq", "Qc", "Ql", "Qo", "Qq", "Sc", "Sm", "So", "Sq", "St", "Sx", "Sy", "Ta", "Tn", "Ud", "Ux",
    "Va", "Vt", "Xc", "Xo", "Xr",
];

/// Macros that are the first on their line, and what the text of one asks to
/// have done after it.
const BLOCK: &[&str] = &[
    "Dt",
    "Os",
    "Sh",
    "Ss",
    "Pp",
    "Lp",
    "Bl",
    "It",
    "El",
    "Bd",
    "Ed",
    "D1",
    "Dl",
    "Bf",
    "Ef",
    "Bk",
    "Ek",
    "Rs",
    "Re",
    "Ex",
    "Rv",
    "%A",
    "%B",
    "%C",
    "%D",
    "%I",
    "%J",
    "%N",
    "%O",
    "%P",
    "%Q",
    "%R",
    "%T",
    "%U",
    "%V",
    "doc-tag",
    "doc-gap",
    "doc-break",
    "doc-back",
    "doc-parse-args",
    "doc-print-recursive",
];

/// How many columns in the rest of a long `.Cd` stands.
const HARDWARE: i64 = 6;

/// The dots after what may come again, a little apart on a typesetter.
const DOTS: &str = "\\|.\\|.\\|.";

/// The macros a page may start with.
pub(crate) const FIRST: &str = "Dd";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    Name,
    Library,
    Synopsis,
    SeeAlso,
    Authors,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bullet,
    Dash,
    Enum,
    Item,
    Tag,
    Hang,
    Inset,
    Ohang,
    Diag,
    Column,
}

fn list_kind(word: &str) -> Option<Kind> {
    Some(match word {
        "-bullet" => Kind::Bullet,
        "-dash" | "-hyphen" => Kind::Dash,
        "-enum" => Kind::Enum,
        "-item" => Kind::Item,
        "-tag" => Kind::Tag,
        "-hang" => Kind::Hang,
        "-inset" => Kind::Inset,
        "-ohang" => Kind::Ohang,
        "-diag" => Kind::Diag,
        "-column" => Kind::Column,
        _ => return None,
    })
}

#[derive(Debug)]
struct List {
    kind: Kind,
    compact: bool,
    /// Where tags stand, and the text beside them.
    from: i64,
    body: i64,
    /// The indentation around the list.
    outer: i64,
    /// Whether the text is filled that a -column list's first item starts.
    filled: Option<bool>,
    /// The numbers of the lists around this one, and how many items it has.
    prefix: String,
    count: usize,
}

/// What `.Bd` changes until `.Ed`.
#[derive(Debug)]
struct Display {
    indent: i64,
    hung: bool,
    fill: bool,
    adjust: bool,
    alignment: char,
    fonts: (Font, Font),
}

/// Which kind of declaration the synopsis had last: some have a blank line
/// between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Declaration {
    Include,
    Variable,
    Type,
    Function,
}

#[derive(Debug, Default)]
pub(crate) struct Mdoc {
    date: Vec<Item>,
    title: Vec<Text>,
    started: bool,
    /// The first name that `.Nm` was given.
    name: Option<Text>,
    section: Section,
    /// `.Sm off` leaves out the spaces between words.
    tight: bool,
    keep: bool,
    /// How many enclosures of more than one line are open, and the
    /// hyphenation around them: they have none.
    depth: usize,
    hyphenation: i64,
    /// The last line closed them, so the hyphenation comes back after it.
    closed: bool,
    /// The last line ends with a space that keeps the next one with it.
    bound: bool,
    lists: Vec<List>,
    displays: Vec<Display>,
    fonts: Vec<(Font, Font)>,
    /// How far lines after the first stand in from `.Nm`, `.Cd`, or a
    /// function in the synopsis: what the first of them asks for. Then,
    /// whether they do now.
    hang: i64,
    hung: bool,
    /// The synopsis has had `.Nm` or a function.
    named: bool,
    /// It was `.Cd` that asked last.
    hardware: bool,
    declared: Option<Declaration>,
    /// Filling outside the tag that is being read.
    tag: Option<bool>,
    /// How many `.Xo` are open.
    extended: usize,
    /// `.Es` and `.Eo`'s delimiters.
    enclosure: [Vec<Item>; 2],
    /// How many arguments `.Fa` has given `.Fo`'s function.
    function: Option<usize>,
    /// `.An -split` and `-nosplit`.
    split: Option<bool>,
    /// `.An` was used in this section.
    author: bool,
    reference: Option<Vec<(char, Vec<Item>)>>,
}

/// The line that a macro's arguments become.
#[derive(Debug, Default)]
struct Line {
    items: Vec<Item>,
    base: String,
    heading: bool,
    /// Set for a typesetter, which has more fonts than a terminal has, and whether
    /// the last word has letters of one width: the space after it is such a one.
    typeset: bool,
    typed: bool,
    begun: bool,
    /// The line before asked for no space after it.
    joined: bool,
    /// No space goes before the next word.
    glue: bool,
    /// The line continues the one before it without a space.
    attached: bool,
    /// `.Sm off`
    tight: bool,
    /// The line is not to be divided, as with `.Bk`, for which its spaces
    /// are `\~`. These are the places of those.
    keep: bool,
    kept: Vec<usize>,
    /// Neither are its spaces to be widened.
    rigid: bool,
}

impl Line {
    /// Add a word, or several, that hyphens do not divide, set in `font` or
    /// as the text around it is.
    fn word(&mut self, items: &[Item], font: &str) {
        self.add(items, font, true);
    }

    fn text(&mut self, items: &[Item], font: &str) {
        self.add(items, font, false);
    }

    fn add(&mut self, items: &[Item], font: &str, whole: bool) {
        let first = !self.begun && !self.joined;
        if !first && !self.glue {
            if self.keep && !self.rigid {
                self.kept.push(self.items.len());
            }
            let space = match (self.keep, self.rigid) {
                (true, true) => "\\ ",
                (true, false) => "\\~",
                _ => " ",
            };
            match self.typed {
                true => {
                    let line = format!("\\f[CR]{space}\\f[{}]", self.base);
                    self.items.extend(text(&line));
                }
                false => self.items.extend(text(space)),
            }
        }
        self.typed = self.typeset && font.starts_with('C');
        let font = match (self.typeset, font) {
            (true, "C") => "CR",
            (true, _) => font,
            (false, "C") => "",
            (false, "CB" | "CR") => "B",
            (false, "CI") => "I",
            _ => font,
        };
        self.attached |= !self.begun && self.glue;
        if whole && (first || !self.glue) {
            self.items.extend(text("\\%"));
        } else if first {
            // What ends a sentence still does if a mark follows it.
            self.items
                .extend(text(if self.glue { "\\)" } else { "\\&" }));
        }
        let items = &if whole {
            divided(items)
        } else {
            items.to_vec()
        };
        // Only punctuation of its own ends a sentence.
        let ends = |item: &Item| matches!(item, Item::Char('.' | '?' | '!'));
        let guard = whole && items.iter().rev().take(2).any(ends);
        self.begun = true;
        self.glue = self.tight;
        if font.is_empty() {
            self.items.extend(items.iter().cloned());
            if guard {
                self.items.extend(text("\\&"));
            }
            return;
        }
        // A heading is bold throughout.
        let font = match font {
            "I" if self.heading => "BI",
            "CR" if self.heading => "CB",
            "CI" if self.heading => "CBI",
            _ => font,
        };
        self.items.extend(text(&format!("\\f[{font}]")));
        self.items.extend(items.iter().cloned());
        self.items.extend(text(&format!("\\f[{}]", self.base)));
        if guard {
            self.items.extend(text("\\&"));
        }
    }

    fn say(&mut self, words: &str) {
        self.text(&text(words), "");
    }

    fn open(&mut self, mark: &[Item]) {
        self.word(mark, "");
        self.glue = true;
    }

    fn close(&mut self, mark: &[Item]) {
        self.glue = true;
        self.text(mark, "");
    }

    /// Add punctuation, which belongs to the word before it on the line.
    fn point(&mut self, mark: &[Item]) {
        self.glue |= self.begun;
        self.text(mark, "");
    }
}

/// The words between spaces, except that `\ ` is a part of one.
fn divided_words(items: &[Item]) -> Vec<Text> {
    let mut words = vec![vec![]];
    let mut escaped = false;
    for item in items {
        if *item == Item::Char(' ') && !escaped {
            words.push(vec![]);
        } else if let Some(word) = words.last_mut() {
            word.push(item.clone());
        }
        escaped = *item == Item::Char('\\') && !escaped;
    }
    words.retain(|word| !word.is_empty());
    words.into_iter().map(Text::from).collect()
}

/// Let a line end after each hyphen between letters.
fn parted(items: &[Item]) -> Vec<Item> {
    let letter = |item: &Item| matches!(item, Item::Char(c) if c.is_alphabetic());
    let mut parts = Vec::new();
    for (i, item) in items.iter().enumerate() {
        parts.push(item.clone());
        if let ([.., before, Item::Char('-')], Some(after)) = (&items[..=i], items.get(i + 1)) {
            if letter(before) && letter(after) {
                parts.extend(text("\\:"));
            }
        }
    }
    parts
}

/// Keep hyphens out of each word after the first.
fn divided(items: &[Item]) -> Vec<Item> {
    let mut words = Vec::new();
    for item in items {
        words.push(item.clone());
        if *item == Item::Char(' ') {
            words.extend(text("\\%"));
        }
    }
    words
}

fn closing(word: &str) -> bool {
    matches!(word, "." | "," | ":" | ";" | ")" | "]" | "?" | "!")
}

fn opening(word: &str) -> bool {
    matches!(word, "(" | "[")
}

fn callable(word: &str) -> Option<&'static str> {
    INLINE.iter().copied().find(|name| *name == word)
}

/// The font of a macro's arguments on a typesetter. A terminal has bold for `CB` and
/// `CR`, italic for `CI`, and nothing for `C`.
fn font_of(name: &str) -> &'static str {
    match name {
        "Ic" | "Cd" | "Fd" | "Me" | "Nm" => "CB",
        "Fl" | "Cm" | "Li" | "Dl" => "CR",
        "Sy" | "Ms" => "B",
        "Ar" | "Vt" | "Fa" | "Ft" | "Fr" | "Ot" => "CI",
        "Pa" | "Va" | "Em" | "Ad" | "Mt" => "I",
        "Ev" | "Dv" | "Er" => "C",
        _ => "",
    }
}

/// The marks around an enclosure, by the macros for one line and for more.
fn marks(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "Aq" | "Ao" | "Ac" => ("\\[la]", "\\[ra]"),
        "Bq" | "Bo" | "Bc" | "Op" | "Oo" | "Oc" => ("[", "]"),
        "Brq" | "Bro" | "Brc" => ("{", "}"),
        "Dq" | "Do" | "Dc" => ("\\[lq]", "\\[rq]"),
        "Pq" | "Po" | "Pc" => ("(", ")"),
        "Ql" | "Sq" | "So" | "Sc" => ("\\[oq]", "\\[cq]"),
        "Qq" | "Qo" | "Qc" => ("\\[dq]", "\\[dq]"),
        _ => return None,
    })
}

/// How wide a tag is whose width names a macro (groff_mdoc(7), "Tagged
/// lists").
fn usual_width(name: &str) -> Option<i64> {
    Some(match name {
        "Pa" => 32,
        "Er" => 17,
        "Fn" | "Fo" | "Li" | "Ql" | "Sx" => 16,
        "Ev" => 15,
        "Op" => 14,
        "Ad" | "An" | "Ao" | "Aq" | "Ar" | "Bo" | "Bq" | "Cd" | "Do" | "Dq" | "Dv" | "En"
        | "Eo" | "Eq" | "Es" | "Fa" | "Fd" | "Fr" | "In" | "No" | "Pf" | "Po" | "Pq" | "Qo"
        | "Qq" | "So" | "Sq" | "Va" => 12,
        "Lb" => 11,
        "Cm" | "Em" | "Fl" | "Ic" | "Nm" | "Oo" | "Tn" | "Xr" => 10,
        "Bf" | "Bk" | "Bt" | "D1" | "Dl" | "Dt" | "Ef" | "Ek" | "Ft" | "It" | "Lp" | "Nd"
        | "Pp" | "Sh" | "Sm" | "Ss" | "St" | "Ud" | "Vt" => 8,
        "Ds" | "indent" | "Lk" | "Me" | "Ms" | "Mt" | "Os" | "Sy" => 6,
        "Brc" | "Bro" | "Brq" | "Bsx" => 3,
        "Bd" | "Dd" | "Ed" | "Hf" | "Ot" | "Re" | "Rs" => 2,
        "Ac" | "Ap" | "At" | "Bc" | "Bl" | "Bx" | "Dc" | "Dx" | "Ec" | "El" | "Ex" | "Fc"
        | "Fx" | "Ns" | "Nx" | "Oc" | "Ox" | "Pc" | "Qc" | "Rv" | "Sc" | "Ta" | "Ux" | "Xc"
        | "Xo" => 0,
        _ => return None,
    })
}

fn volume(name: &str) -> Option<&'static str> {
    Some(match name {
        "USD" => "User's Supplementary Documents",
        "PS1" => "Programmer's Supplementary Documents",
        "AMD" => "Ancestral Manual Documents",
        "SMM" => "System Manager's Manual",
        "URM" => "User's Reference Manual",
        "PRM" => "Programmer's Manual",
        "KM" => "Kernel Manual",
        "IND" | "MMI" => "Manual Master Index",
        "LOCAL" | "LOC" => "Local Manual",
        "CON" => "Contributed Software Manual",
        _ => return None,
    })
}

fn listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|known| known == word)
}

/// Words joined by spaces, as one text.
fn words(args: &[Text]) -> Vec<Item> {
    args.join(&Item::Char(' '))
}

/// Have `space` for each space, or several, that an argument has.
fn unbroken(arg: &[Item], space: &str) -> Vec<Item> {
    divided_words(arg).join(&text(space)[..])
}

/// The words for a system and its version.
fn system(name: &str, version: Option<&str>) -> String {
    let Some(version) = version else {
        return name.into();
    };
    format!("{name}\\~{version}")
}

impl Troff<'_> {
    /// The page starts with `.Dd`, so its macros are mdoc's.
    pub(crate) fn load_mdoc(&mut self) {
        for name in INLINE.iter().chain(BLOCK).chain(&[FIRST]) {
            self.names.insert((*name).into(), Name::Mdoc(name));
        }
        for name in ["R", "S", "Tm"] {
            self.names.remove(name);
        }
        for name in ["an-head", "an-top", "an-foot"] {
            self.names.insert(name.into(), Name::Man(name));
        }
        for (name, value) in [
            ("Ba", "|"),
            ("Ne", "\\[!=]"),
            ("Ge", "\\[>=]"),
            ("Le", "\\[<=]"),
            ("Lt", "<"),
            ("Gt", ">"),
            ("Pm", "\\[+-]"),
            ("Na", "\\fINaN\\fP"),
            ("If", "\\[if]"),
            ("Pi", "\\[*p]"),
            ("Am", "&"),
            ("q", "\\[dq]"),
            ("Lq", "\\[lq]"),
            ("Rq", "\\[rq]"),
            ("aa", "\\[aa]"),
            ("ga", "\\[ga]"),
            ("ua", "\\[ua]"),
            ("va", ""),
            ("lq", ""),
            ("rq", ""),
            ("lp", "("),
            ("rp", ")"),
            ("<=", "\\[<=]"),
            (">=", "\\[>=]"),
            ("Px", "POSIX"),
            ("Ai", "ANSI"),
            ("doc-default-operating-system", "Debian"),
        ] {
            self.define(name, text(value));
        }
        if !self.dev.tty {
            self.define("Ba", text("\\fR|\\fP"));
            // The asterisk of an expression stands lower than that of a note.
            self.translations
                .insert("*".into(), Tok::Special("**".into()));
        }
        // groff_mdoc(7) itself shows these.
        for name in ["1", "2", "3", "4", "5", "6", "7", "8", "9"] {
            let title = ENGLISH.manual(name);
            self.define(&format!("doc-volume-ds-{name}"), text(title));
        }
        for name in [
            "USD", "PS1", "AMD", "SMM", "URM", "PRM", "KM", "IND", "LOCAL", "CON",
        ] {
            let title = volume(name).unwrap_or("");
            self.define(&format!("doc-volume-ds-{name}"), text(title));
        }
        self.doc_tabs(5);
        self.mdoc = Some(Box::default());
    }

    fn doc(&mut self) -> &mut Mdoc {
        self.mdoc.as_mut().expect("the mdoc macros are loaded")
    }

    pub(crate) fn mdoc_macro(&mut self, name: &'static str, args: &[Text]) {
        if name == FIRST {
            if std::mem::take(&mut self.choosing) || self.mdoc.is_none() {
                self.manual_fonts();
                self.load_mdoc();
            }
            let date = words(args);
            let source = plain(&date);
            let doc = self.doc();
            doc.started = false;
            doc.name = None;
            doc.date = match source.strip_prefix("$Mdocdate: ").map(str::trim_end) {
                Some(rest) => match rest
                    .trim_end_matches('$')
                    .split_whitespace()
                    .collect::<Vec<_>>()[..]
                {
                    [month, day, year] => text(&format!("{month} {day}, {year}")),
                    _ => date,
                },
                None if date.is_empty() => text("UNDATED"),
                None => date,
            };
            return;
        }
        match name {
            "Dt" if self.doc().started => {
                // Only the page's last line has the name still to come.
                self.break_line(false);
                let part = |i: usize| args.get(i).map(|a| a.to_vec()).unwrap_or_default();
                let name = self.nodes_of(&[&text("\\f[I]"), &part(0)[..]].concat());
                let section = self.nodes_of(&[&text("("), &part(1)[..], &text(")")].concat());
                self.rename(name, section);
            }
            "Dt" => self.doc().title = args.to_vec(),
            "Os" => self.doc_start(args),
            _ => {
                if !self.doc().started {
                    self.doc_start(&[]);
                }
                if INLINE.contains(&name) {
                    self.doc_line(name, args);
                } else {
                    self.doc_block(name, args);
                }
            }
        }
    }

    /// Print the page's header.
    fn doc_start(&mut self, args: &[Text]) {
        let doc = self.doc();
        if std::mem::replace(&mut doc.started, true) {
            return;
        }
        let date = std::mem::take(&mut doc.date);
        let title = std::mem::take(&mut doc.title);
        doc.reference = None;
        self.doc_reset();
        let part = |i: usize| title.get(i).map(|a| plain(a)).unwrap_or_default();
        let name = title.first().cloned();
        let name = name.unwrap_or_else(|| text("UNTITLED").into());
        let (section, extra) = (part(1), part(2));
        let known = ENGLISH.manual(&section);
        let mut manual = match known {
            "" if extra.is_empty() => "LOCAL".into(),
            "" => extra.clone(),
            // The reference has a machine's name before the space.
            known => format!("\\ {known}"),
        };
        if let Some(volume) = volume(&extra) {
            manual = volume.into();
        } else if !known.is_empty() && listed(names::MACHINES, &extra) {
            manual = format!("{extra} {known}");
        }
        let source = self.doc_system(args);
        self.break_partial();
        self.title_page([
            [&text("\\f[I]"), &name[..]].concat(),
            text(&format!("({section})")),
            date,
            source,
            text(&manual),
        ]);
    }

    /// `.Os`'s words for the system.
    fn doc_system(&mut self, args: &[Text]) -> Vec<Item> {
        let name = args.first().map(|a| plain(a)).unwrap_or_default();
        let version = args.get(1).map(|a| plain(a)).unwrap_or_default();
        let known = names::VERSIONS.iter().find(|(system, _)| *system == name);
        let distribution = |n: &str| format!("{n} Berkeley Distribution");
        text(&match (name.as_str(), version.as_str()) {
            ("", _) => "Debian".into(),
            ("ATT", version) => match version {
                "7" | "7th" => "AT&T 7th Edition".into(),
                "3" | "III" => "AT&T System III".into(),
                "V" => "AT&T System V".into(),
                "V.2" | "V.3" | "V.4" => format!("AT&T System V Release {}", &version[2..]),
                _ => "AT&T Unix".into(),
            },
            ("BSD", version) => match version {
                "3" => distribution("3rd"),
                "4" => distribution("4th"),
                "4.3t" | "4.3T" => distribution("4.3 Tahoe"),
                "4.3r" | "4.3R" => distribution("4.3 Reno"),
                "4.1" | "4.2" | "4.3" | "4.4" => distribution(version),
                _ => "BSD".into(),
            },
            (_, version) if !version.is_empty() && known.is_some_and(|k| !listed(k.1, version)) => {
                self.doc_warn(&format!(".Os: Unknown {name} version '{version}'"));
                name
            }
            _ => return words(args),
        })
    }

    /// Report a version of a system that groff_mdoc(7) does not list.
    fn doc_version(&mut self, name: &str, version: &str, used: bool) {
        let system = match name {
            "At" => "AT&T UNIX",
            "Dx" => "DragonFly",
            "Fx" => "FreeBSD",
            "Nx" => "NetBSD",
            _ => return,
        };
        let versions = names::VERSIONS.iter().find(|(s, _)| *s == system);
        if !versions.map_or(used, |(_, versions)| listed(versions, version)) {
            self.doc_warn(&format!(".{name}: Unknown {system} version '{version}'"));
        }
    }

    fn doc_warn(&mut self, message: &str) {
        let line = self.line;
        let _ = writeln!(self.err, "mdoc warning: {message} (#{line})");
    }

    /// End everything that a section heading ends.
    fn doc_reset(&mut self) {
        let doc = self.doc();
        if std::mem::take(&mut doc.depth) > 0 {
            let mode = doc.hyphenation;
            self.env.hyphenation = mode;
        }
        let doc = self.doc();
        doc.lists.clear();
        doc.displays.clear();
        doc.fonts.clear();
        doc.hang = 0;
        doc.hung = false;
        doc.named = false;
        doc.declared = None;
        doc.tag = None;
        doc.extended = 0;
        doc.function = None;
        doc.split = None;
        doc.author = false;
        doc.keep = false;
        doc.tight = false;
    }

    /// Open or close an enclosure of more than one line.
    fn enclose(&mut self, open: bool) {
        let mode = self.env.hyphenation;
        let doc = self.doc();
        if open {
            doc.depth += 1;
            if doc.depth == 1 && !std::mem::take(&mut doc.closed) {
                doc.hyphenation = mode;
                self.env.hyphenation = 0;
            }
        } else if doc.depth > 0 {
            doc.depth -= 1;
            doc.closed = doc.depth == 0;
        }
    }

    /// Start a line in the synopsis whose rest stands further in.
    fn hang(&mut self, columns: i64) {
        self.break_line(false);
        self.unhang();
        let doc = self.doc();
        if doc.hang == 0 {
            doc.hang = columns;
        }
        doc.hung = true;
        doc.hardware = false;
        let hang = doc.hang;
        self.env.temporary = Some(self.env.indent);
        self.env.indent += hang;
    }

    fn unhang(&mut self) {
        let doc = self.doc();
        if std::mem::take(&mut doc.hung) {
            self.env.indent -= doc.hang;
        }
    }

    fn new_line(&mut self) -> Line {
        let typeset = !self.dev.tty;
        let mount = self.mounts.get(usize::from(self.env.font.0));
        let base = match mount.and_then(|m| m.as_ref()).filter(|_| typeset) {
            Some(mount) => mount.name().to_string(),
            None => self.env.font.name().to_owned(),
        };
        let heading = self.in_heading();
        // Whether the text so far goes on without a space.
        let last = self.env.partial.nodes.last();
        let joined = last.is_some_and(|n| !matches!(n, Node::Space { .. } | Node::Motion(_)));
        let doc = self.doc();
        Line {
            base,
            heading,
            typeset,
            joined,
            glue: joined,
            rigid: doc.keep && doc.depth > 0,
            tight: doc.tight,
            keep: doc.keep,
            ..Line::default()
        }
    }

    /// Have a finished line read next, and then `then` run.
    fn read_line(&mut self, mut line: Line, then: &str) {
        let doc = self.doc();
        doc.tight = line.tight;
        // Lines of what is open and kept together are, too.
        let bound = doc.keep && doc.depth > 0 && line.begun && !line.glue;
        if !line.begun && !doc.closed && (!line.joined || line.glue) {
            if !then.is_empty() {
                self.insert(&[&text("\\c")], then);
            }
            return;
        }
        let was_bound = std::mem::replace(&mut doc.bound, bound);
        if line.attached && was_bound {
            self.env.partial.width -= self.env.space;
            self.env.partial.nodes.pop();
        } else if line.attached && !line.joined {
            self.env.partial.pending = 0;
            strip_spaces(&mut self.env);
        }
        if !line.begun {
            line.items = text("\\)");
        }
        if bound {
            line.items.extend(text("\\ \\c"));
        }
        if line.glue {
            line.items.extend(text("\\c"));
        }
        if std::mem::take(&mut self.doc().closed) {
            let mode = self.doc().hyphenation;
            line.items.extend(text(&format!("\n.hy {mode}")));
        }
        self.insert(&[&line.items], then);
    }

    /// Run a macro that is part of a line of text.
    fn doc_line(&mut self, name: &'static str, args: &[Text]) {
        let doc = self.doc();
        let synopsis = doc.section == Section::Synopsis && doc.lists.is_empty();
        let mut then = "";
        match name {
            "An" => match args.first().map(|a| plain(a)).as_deref() {
                Some("-split") => return self.doc().split = Some(true),
                Some("-nosplit") => return self.doc().split = Some(false),
                _ => {
                    let authors = doc.section == Section::Authors;
                    let again = std::mem::replace(&mut doc.author, true);
                    if doc.split.unwrap_or(authors && again) {
                        self.break_line(false);
                    }
                }
            },
            "Lb" if doc.section == Section::Library => {
                self.break_line(false);
                then = "doc-break";
            }
            // With no name before another macro it goes on where it is.
            "Nm" if synopsis && !args.first().is_some_and(|a| callable(&plain(a)).is_some()) => {
                let first = args.first().filter(|a| !closing(&plain(a)));
                if let Some(name) = first.cloned().or_else(|| doc.name.clone()) {
                    let font = if self.dev.tty { "\\f[B]" } else { "\\f[CB]" };
                    let wide =
                        width(&self.nodes_of(&[&text(font), &name[..], &text("\\ ")].concat()));
                    self.doc().named = true;
                    self.hang(wide);
                }
            }
            "Cd" if synopsis => {
                // Text goes on after it only if something else came first.
                if !doc.named {
                    then = "doc-back";
                }
                self.hang(self.ens(HARDWARE));
                self.doc().hardware = true;
            }
            "In" | "Fd" | "Vt" | "Ft" | "Fn" | "Fo" if synopsis => {
                self.break_line(false);
                then = self.declare(name, name == "Fn" && args.len() < 2);
            }
            "Fd" => then = "doc-break",
            "Fc" if synopsis && doc.function.is_some() => then = "doc-back",
            _ => (),
        }
        let mut line = self.new_line();
        // One enclosure in the synopsis stays on one line.
        let enclosed = marks(name).is_some() && !name.ends_with(['o', 'c']);
        if enclosed && self.doc().section == Section::Synopsis {
            // `.Bk` has no effect on what follows it.
            line.keep = true;
            self.doc().keep = false;
        }
        self.walk(&mut line, Some(name), args);
        // A long line is divided all the same.
        let room = self.env.length - self.env.indent;
        if !line.kept.is_empty() && width(&self.nodes_of(&line.items)) > room {
            for at in line.kept.drain(..).rev() {
                line.items.splice(at..at + 2, text(" "));
            }
        }
        let doc = self.doc();
        if doc.tag.is_some() && doc.extended == 0 {
            then = "doc-tag";
        }
        self.read_line(line, then);
    }

    /// Set the space before a declaration in the synopsis, and say what
    /// follows it.
    fn declare(&mut self, name: &str, bare: bool) -> &'static str {
        use Declaration::{Function, Include, Type, Variable};
        let (kind, then) = match name {
            "In" | "Fd" => (Include, "doc-break"),
            "Vt" => (Variable, "doc-break"),
            "Ft" => (Type, ""),
            _ => (Function, "doc-back"),
        };
        let doc = self.doc();
        doc.named |= kind == Function;
        let last = doc.declared.replace(kind);
        if std::mem::take(&mut doc.hardware) {
            self.unhang();
        }
        let apart = match (kind, last) {
            (_, None) => false,
            (Function, Some(last)) if bare => last == Function,
            (Function, Some(last)) => last != Type,
            (Type, Some(_)) => true,
            (_, Some(last)) => last != kind,
        };
        if apart {
            self.paragraph_space();
        }
        if kind == Function {
            self.hang(self.ens(4));
        }
        then
    }

    /// Turn a macro and its arguments into text. Without a macro, the
    /// arguments are text until one names a macro.
    fn walk(&mut self, line: &mut Line, first: Option<&'static str>, args: &[Text]) {
        let source: Vec<String> = args.iter().map(|a| plain(a)).collect();
        let mut end = args.len();
        // Marks that an enclosure is to have are not the line's punctuation.
        let least = match first {
            Some("Eq" | "Es") => 2,
            Some("Eo" | "Ec" | "Pf") => 1,
            _ => 0,
        };
        while end > least && closing(&source[end - 1]) {
            end -= 1;
        }
        let opening = |i: usize| source.get(i).is_some_and(|w| opening(w));
        let mut open: Vec<Vec<Item>> = Vec::new();
        let mut next = first;
        let mut at = 0;
        let author = first == Some("An");
        let mut last;
        // A macro without words of its own leaves none for punctuation to
        // follow.
        let mut loose = false;
        loop {
            let name = next.unwrap_or("No");
            next = None;
            let stop = (at..end)
                .find(|&i| callable(&source[i]).is_some())
                .unwrap_or(end);
            let mut own = &args[at.min(stop)..stop];
            if let Some(&found) = INLINE.iter().find(|n| stop < end && **n == source[stop]) {
                next = Some(found);
            }
            let spared = matches!(
                name,
                "Pf" | "Eq" | "Es" | "Eo" | "Ec" | "Ns" | "Ta" | "At" | "Bx" | "Fx" | "Nx" | "Ox"
            );
            if !spared {
                // Openers right after a macro stand before what it adds.
                while own.first().is_some_and(|_| opening(stop - own.len())) {
                    line.open(&own[0]);
                    own = &own[1..];
                }
            }
            let start = at;
            at = stop + 1;
            let follow = |own: &[Text]| own.first().map(|a| plain(a));
            match name {
                "Fn" | "Fo" if own.is_empty() && at <= end => {
                    // Its name is text even if it names a macro.
                    let after = (at..end).find(|&i| callable(&source[i]).is_some());
                    let own = &args[stop..after.unwrap_or(end)];
                    next = after.and_then(|i| callable(&source[i]));
                    at = after.unwrap_or(end) + 1;
                    self.phrase(line, name, own, next);
                }
                "Pf" => {
                    // The next word is text even if it names a macro.
                    if let Some(word) = args.get(start) {
                        line.open(word);
                        if start >= stop {
                            at = start + 1;
                            next = Some("Ns");
                            end = end.max(at);
                        } else {
                            own = &own[1..];
                        }
                    }
                    self.spell(line, "", own);
                }
                "Ns" => {
                    // Alone at the start of a line it has no effect.
                    line.glue |= line.begun;
                    self.spell(line, "", own);
                }
                "Ap" => {
                    line.close(&text("\\[aq]"));
                    line.glue = true;
                    self.spell(line, "", own);
                }
                "Sm" => {
                    let set = follow(own);
                    line.tight = match set.as_deref() {
                        Some("on") => false,
                        Some("off") => true,
                        _ => !line.tight,
                    };
                    if !line.tight {
                        line.glue = false;
                    }
                    own = &own[usize::from(matches!(set.as_deref(), Some("on" | "off")))..];
                    self.spell(line, "", own);
                }
                "Ta" => {
                    line.close(&text("\t"));
                    line.glue = true;
                    self.spell(line, "", own);
                }
                "Xo" => {
                    self.doc().extended += 1;
                    self.spell(line, "", own);
                }
                "Xc" => {
                    let doc = self.doc();
                    doc.extended = doc.extended.saturating_sub(1);
                    self.spell(line, "", own);
                }
                "Eq" | "Es" => {
                    let mark = |i: usize| own.get(i).map_or(vec![], |a: &Text| a.to_vec());
                    let marks = [mark(0), mark(1)];
                    own = &own[own.len().min(2)..];
                    if name == "Es" {
                        self.doc().enclosure = marks;
                    } else {
                        let [start, stop] = marks;
                        line.open(&start);
                        open.push(stop);
                    }
                    self.spell(line, "", own);
                }
                "En" => {
                    let [start, stop] = self.doc().enclosure.clone();
                    line.open(&start);
                    open.push(stop);
                    self.spell(line, "", own);
                }
                "Eo" => {
                    line.open(own.first().map_or(&[], |a| a));
                    self.enclose(true);
                    self.spell(line, "", &own[own.len().min(1)..]);
                }
                "Ec" => {
                    line.close(own.first().map_or(&[], |a| a));
                    self.enclose(false);
                    self.spell(line, "", &own[own.len().min(1)..]);
                }
                "Aq" if author => {
                    line.open(&text("<"));
                    open.push(text(">"));
                    self.spell(line, "", own);
                }
                // A typesetter's own font shows what more than two characters are.
                "Ql" if line.typeset
                    && (next.is_some()
                        || self.nodes_of(&words(&args[start.min(stop)..stop])).len() > 2) =>
                {
                    match next {
                        Some(_) => self.spell(line, "", own),
                        None => line.word(&words(own), "C"),
                    }
                }
                _ if marks(name).is_some() => {
                    let (start, stop) = marks(name).unwrap_or_default();
                    // `Oo` and its like are rigid in what is kept together,
                    // as is one enclosure in another.
                    if name.ends_with('c') {
                        line.close(&text(stop));
                        self.enclose(false);
                        line.rigid = self.doc().depth > 0 || open.len() > 1;
                    } else {
                        line.open(&text(start));
                        if name.ends_with('o') {
                            self.enclose(true);
                        }
                        line.rigid = self.doc().depth > 0 || !open.is_empty();
                        if !name.ends_with('o') {
                            open.push(text(stop));
                        }
                    }
                    self.spell(line, if name == "Ql" { "C" } else { "" }, own);
                }
                _ => {
                    loose = own.is_empty()
                        && matches!(
                            name,
                            "Ad" | "Cd"
                                | "Cm"
                                | "Dv"
                                | "Em"
                                | "Er"
                                | "Ev"
                                | "Fa"
                                | "Fr"
                                | "Ft"
                                | "Ic"
                                | "Li"
                                | "Me"
                                | "Ms"
                                | "No"
                                | "Ot"
                                | "Sy"
                                | "Tn"
                                | "Va"
                                | "Vt"
                        );
                    self.phrase(line, name, own, next);
                }
            }
            last = name;
            if next.is_none() {
                break;
            }
        }
        let glue = line.glue && last == "Ns" && end == args.len();
        let apart = loose && end < args.len() && open.is_empty() && !line.glue;
        while let Some(mark) = open.pop() {
            line.close(&mark);
        }
        line.rigid = false;
        if last == "Xo" && line.typed {
            // The next line goes on with a space of the same type.
            let more = format!("\\f[CR] \\f[{}]\\c", line.base);
            line.items.extend(text(&more));
        }
        for (i, mark) in args.iter().skip(end).enumerate() {
            if apart && i == 0 {
                line.text(mark, "");
            } else {
                line.point(mark);
            }
        }
        line.glue |= glue;
    }

    /// Add words in one font. Punctuation between them is set as text.
    fn spell(&mut self, line: &mut Line, font: &str, args: &[Text]) {
        for arg in args {
            match plain(arg).as_str() {
                word if closing(word) => {
                    let typed = line.typeset && font.starts_with('C');
                    line.point(arg);
                    line.typed = typed;
                }
                word if opening(word) => line.open(arg),
                "|" => {
                    let typed = line.typeset && font.starts_with('C');
                    line.word(arg, "");
                    line.typed = typed;
                }
                "..." if line.typeset => line.word(&text(DOTS), font),
                _ => line.word(arg, font),
            }
        }
    }

    /// Add a macro whose words are not an enclosure's.
    fn phrase(&mut self, line: &mut Line, name: &str, own: &[Text], next: Option<&str>) {
        let font = font_of(name);
        let word = own.first().map(|a| plain(a));
        let word = word.as_deref();
        let rest = &own[own.len().min(1)..];
        let doc = self.doc();
        let synopsis = doc.section == Section::Synopsis && doc.lists.is_empty() && !line.begun;
        match name {
            "Fl" => {
                if word.is_some_and(|w| closing(w) || w == "|") {
                    line.word(&text("\\|\\-"), font);
                }
                for arg in own {
                    match plain(arg).as_str() {
                        word if closing(word) || opening(word) || word == "|" => {
                            self.spell(line, "", std::slice::from_ref(arg));
                            line.typed = line.typeset;
                        }
                        _ => line.word(&[&text("\\|\\-"), &arg[..]].concat(), font),
                    }
                }
                if own.is_empty() {
                    line.word(&text("\\|\\-"), font);
                    line.glue |= next.is_some();
                }
            }
            "Ar" if own.is_empty() || word.is_some_and(closing) => {
                let dots = if line.typeset { &DOTS[2..] } else { "..." };
                line.word(&text(&format!("file\\ {dots}")), font);
                self.spell(line, font, own);
            }
            "Pa" | "Mt" if own.is_empty() || word.is_some_and(closing) => {
                line.word(&text(if line.typeset { "\\[ti]" } else { "~" }), font);
                self.spell(line, font, own);
            }
            "Nm" => {
                let font = if doc.section == Section::Name {
                    ""
                } else {
                    font
                };
                if own.is_empty() || word.is_some_and(closing) {
                    if let Some(name) = doc.name.clone() {
                        line.word(&name, font);
                        line.typed = false;
                    }
                    return self.spell(line, "", own);
                }
                if doc.name.is_none() && doc.section != Section::Synopsis {
                    doc.name = own.first().cloned();
                }
                self.spell(line, font, own);
            }
            "Nd" => {
                line.say("\\[em]");
                for arg in own {
                    line.text(arg, "");
                }
            }
            "Xr" => {
                self.spell(line, "I", &own[..own.len().min(1)]);
                let numbered = own.get(1).filter(|a| !closing(&plain(a)));
                if let Some(section) = numbered {
                    line.close(&[&text("("), &section[..], &text(")")].concat());
                }
                self.spell(line, "", &rest[usize::from(numbered.is_some())..]);
            }
            "Sx" => {
                line.open(&text("\\[lq]"));
                self.spell(line, "", own);
                line.close(&text("\\[rq]"));
            }
            "Lk" => {
                let Some(address) = own.first() else { return };
                if !rest.is_empty() {
                    for arg in rest {
                        line.word(arg, "I");
                    }
                    line.close(&text(":"));
                }
                line.word(&parted(address), "");
            }
            "In" => {
                let Some(file) = own.first() else { return };
                if synopsis {
                    line.word(&[&text("#include <"), &file[..], &text(">")].concat(), "CB");
                } else {
                    line.open(&text("<"));
                    line.word(file, "I");
                    line.close(&text(">"));
                }
                self.spell(line, "", rest);
            }
            "Fn" | "Fo" => {
                let Some(function) = own.first() else { return };
                line.word(&parted(function), "CB");
                line.close(&text("("));
                let stop = rest.iter().position(|a| closing(&plain(a)));
                let (given, after) = rest.split_at(stop.unwrap_or(rest.len()));
                line.glue = true;
                if name == "Fo" {
                    self.doc().function = Some(0);
                    return;
                }
                for (i, arg) in given.iter().enumerate() {
                    if i > 0 {
                        line.close(&text("\\|,"));
                        line.glue = false;
                    }
                    let arg = unbroken(arg, if synopsis { "\\~" } else { " " });
                    match i {
                        0 => line.word(&arg, "CI"),
                        _ => line.word(&[&text("\\|"), &arg[..]].concat(), "CI"),
                    }
                }
                line.close(&text(")"));
                if synopsis {
                    line.close(&text(";"));
                }
                self.spell(line, "", after);
            }
            "Fa" => {
                let Some(mut count) = doc.function else {
                    return self.spell(line, font, own);
                };
                for arg in own.iter().filter(|a| !closing(&plain(a))) {
                    if count > 0 {
                        line.point(&text("\\|,"));
                        line.glue = false;
                    }
                    line.word(&parted(&unbroken(arg, "\\ ")), "CI");
                    count += 1;
                }
                line.glue = true;
                self.doc().function = Some(count);
            }
            "Fc" if doc.function.is_none() => (),
            "Fc" => {
                let synopsis = doc.section == Section::Synopsis && doc.lists.is_empty();
                let given = doc.function.take() > Some(0);
                line.point(&text(if given { "\\|)" } else { ")" }));
                if synopsis {
                    line.close(&text(";"));
                }
                self.spell(line, "", own);
            }
            "At" | "Bx" | "Bsx" | "Nx" | "Fx" | "Ox" | "Dx" | "Ux" => {
                let (said, used) = version(name, own);
                if let Some(word) = word.filter(|word| !closing(word)) {
                    self.doc_version(name, word, used > 0);
                }
                match name {
                    "Bx" if line.typeset => {
                        line.word(&text(&said.replace("BSD", "\\^BSD")), "");
                    }
                    _ => line.word(&text(&said), ""),
                }
                self.spell(line, "", &own[used..]);
            }
            "Bt" => line.say("is currently in beta test."),
            "Ud" => line.say("currently under development."),
            "St" => {
                let Some(wanted) = word else { return };
                let known = names::STANDARDS.iter();
                match known
                    .clone()
                    .find(|(short, _)| wanted.strip_prefix('-') == Some(short))
                {
                    Some((_, full)) if line.typeset => {
                        let full = full.replace(" X3", " X\\^3").replace("\\[lq]", "\\[lq]\\&");
                        line.word(&text(&full), "");
                    }
                    Some((_, full)) => line.word(&text(full), ""),
                    None => {
                        self.doc_warn(&format!(".St: Unknown standard abbreviation '{wanted}'"));
                        let _ = writeln!(
                            self.err,
                            "              Please refer to the groff_mdoc(7) manpage for a\n              \
                             list of available standard abbreviations."
                        );
                    }
                }
                self.spell(line, "", rest);
            }
            "Lb" => {
                let Some(wanted) = word else { return };
                let short = wanted.strip_prefix("lib");
                match names::LIBRARIES
                    .iter()
                    .find(|(name, _)| short == Some(name))
                {
                    Some((name, full)) => {
                        let named = format!("{full} (lib{name}, \\-l{name})");
                        line.word(&text(&named), "");
                    }
                    None => {
                        self.doc_warn(&format!(
                            ".Lb: no description for library '{wanted}' available"
                        ));
                        line.say(&format!("library \\[lq]{wanted}\\[rq]"));
                    }
                }
                self.spell(line, "", rest);
            }
            _ if word.is_some_and(closing) => {
                line.text(&own[0], "");
                self.spell(line, font, rest);
            }
            _ => self.spell(line, font, own),
        }
    }

    fn doc_block(&mut self, name: &'static str, args: &[Text]) {
        if !name.starts_with('%') && !name.starts_with("doc-") {
            self.end_doc_tag();
        }
        match name {
            "Sh" | "Ss" => {
                self.break_line(false);
                let indent = self.man_indent();
                if name == "Sh" {
                    self.doc_reset();
                    self.env.hyphenation = self.title_hyphenation();
                    self.doc().section = match plain(&words(args)).as_str() {
                        "NAME" => Section::Name,
                        "LIBRARY" => Section::Library,
                        "SYNOPSIS" => Section::Synopsis,
                        "SEE ALSO" => Section::SeeAlso,
                        "AUTHORS" => Section::Authors,
                        _ => Section::Other,
                    };
                }
                self.roman();
                self.env.fill = true;
                self.realign();
                let even = !matches!(self.doc().section, Section::Synopsis | Section::SeeAlso);
                if !self.dev.tty && !even {
                    self.env.adjust = false;
                }
                if self.has_outline() {
                    self.start_page();
                }
                self.paragraph_space();
                self.lines_needed(3);
                self.env.indent = if name == "Sh" { 0 } else { indent.1 };
                self.env.temporary = None;
                self.doc().hung = false;
                if !self.dev.tty {
                    self.env.word_space = if name == "Sh" { 20 } else { 15 };
                }
                self.bookmark(&words(args), if name == "Sh" { 2 } else { 3 });
                self.start_heading();
                self.web_tag(if name == "Sh" { "NH 1" } else { "NH 2" });
                let mut line = self.new_line();
                self.walk(&mut line, None, args);
                self.read_line(line, "an-head");
            }
            "Pp" | "Lp" => {
                self.break_line(false);
                self.paragraph_space();
                self.lines_needed(2);
            }
            "D1" | "Dl" => {
                self.break_line(false);
                self.save_display();
                self.doc_tabs(5);
                self.env.indent += self.ens(6);
                let mut line = self.new_line();
                self.walk(&mut line, (name == "Dl").then_some("Dl"), args);
                self.read_line(line, "Ed");
            }
            "Bl" => self.begin_list(args),
            "It" => self.item(args),
            "El" => {
                self.break_line(false);
                if let Some(list) = self.doc().lists.pop() {
                    self.env.indent = list.outer;
                    self.env.temporary = None;
                    if let Some(fill) = list.filled {
                        self.env.fill = fill;
                    }
                    if list.kind == Kind::Column {
                        self.doc_tabs(5);
                    }
                }
            }
            "Bd" => self.begin_display(args),
            "Ed" => {
                self.break_line(false);
                if let Some(display) = self.doc().displays.pop() {
                    self.env.indent = display.indent;
                    self.doc().hung = display.hung;
                    self.env.fill = display.fill;
                    self.env.adjust = display.adjust;
                    self.env.alignment = display.alignment;
                    (self.env.font, self.env.previous_font) = display.fonts;
                    self.settle();
                }
            }
            "Bf" => {
                let old = (self.env.font, self.env.previous_font);
                self.doc().fonts.push(old);
                match args.first().map(|a| plain(a)).as_deref() {
                    Some("-emphasis" | "Em") => self.env.font = Font::ITALIC,
                    Some("-literal" | "Li") if !self.dev.tty => self.select_face("CR"),
                    Some("-literal" | "Li" | "-symbolic" | "Sy") => self.env.font = Font::BOLD,
                    _ => (),
                }
                self.settle();
            }
            "Ef" => {
                if let Some((font, previous)) = self.doc().fonts.pop() {
                    self.env.font = font;
                    self.env.previous_font = previous;
                    self.settle();
                }
            }
            "Bk" => self.doc().keep = true,
            "Ek" => self.doc().keep = false,
            "Rs" => {
                if self.doc().section == Section::SeeAlso {
                    self.break_line(false);
                    self.paragraph_space();
                }
                self.doc().reference = Some(vec![]);
            }
            "Re" => {
                if let Some(parts) = self.doc().reference.take() {
                    let mut line = self.new_line();
                    cite(&mut line, &parts);
                    self.read_line(line, "");
                }
            }
            "Ex" | "Rv" => self.standard(name, args),
            "doc-tag" => self.end_doc_tag(),
            // Some pages (mksh's) define a system's macro in groff's own
            // terms: it parses its arguments, puts its text in place of the
            // first, and has them printed.
            "doc-parse-args" => {
                for (i, arg) in args.iter().enumerate() {
                    self.define(&format!("doc-arg{}", i + 1), arg.to_vec());
                    self.set_register(&format!("doc-type{}", i + 1), 0);
                }
                self.set_register("doc-arg-limit", args.len() as i64);
            }
            "doc-print-recursive" => {
                let from = self.number_of("doc-arg-ptr");
                let to = from + self.number_of("doc-num-args").clamp(0, 99);
                let args: Vec<Text> = (from..=to)
                    .filter_map(|i| self.object(&format!("doc-arg{i}")))
                    .collect();
                self.set_register("doc-arg-ptr", 0);
                self.set_register("doc-arg-limit", 0);
                let mut line = self.new_line();
                self.walk(&mut line, None, &args);
                self.read_line(line, "");
            }
            "doc-gap" => {
                self.env.partial.pending = 1;
                self.flush_spaces();
            }
            "doc-break" => self.break_line(false),
            "doc-back" => {
                if self.doc().function.is_none() {
                    // What the first line had no room for stays in place.
                    if !self.doc().named {
                        self.break_line(false);
                    }
                    if !self.env.partial.nodes.is_empty() {
                        self.env.temporary.get_or_insert(self.env.indent);
                    }
                    self.unhang();
                }
            }
            _ => {
                let part = name.chars().nth(1).unwrap_or(' ');
                let value = words(args);
                match &mut self.doc().reference {
                    Some(parts) => parts.push((part, value)),
                    None => {
                        let mut line = self.new_line();
                        let font = if "BIJT".contains(part) { "I" } else { "" };
                        self.spell(&mut line, font, args);
                        self.read_line(line, "");
                    }
                }
            }
        }
    }

    /// `.Ex -std` and `.Rv -std`: what most pages say about a result.
    fn standard(&mut self, name: &str, args: &[Text]) {
        if args.first().map(|a| plain(a)).as_deref() != Some("-std") {
            return;
        }
        self.break_line(false);
        let named = &args[1..];
        let own = self.doc().name.clone();
        let named = match (named, &own) {
            ([], Some(own)) if name == "Ex" => std::slice::from_ref(own),
            (named, _) => named,
        };
        let mut line = self.new_line();
        let last = named.len().saturating_sub(1);
        if name == "Ex" || !named.is_empty() {
            line.say("The");
        }
        for (i, item) in named.iter().enumerate() {
            if i > 0 && i == last {
                line.say("and");
            }
            line.word(item, "CB");
            line.typed = false;
            if name == "Rv" {
                line.close(&text("()"));
            }
            if named.len() > 2 && i < last {
                line.close(&text(","));
            }
        }
        let many = named.len() > 1;
        if name == "Ex" {
            line.say(if many {
                "utilities exit\\~0"
            } else {
                "utility exits\\~0"
            });
            line.say("on success, and\\~>0 if an error occurs.");
        } else {
            line.say(match named.len() {
                0 => "Upon successful completion, the value\\~0 is returned; otherwise the",
                1 => "function returns the value\\~0 if successful; otherwise the",
                _ => "functions return the value\\~0 if successful; otherwise the",
            });
            line.say("value\\~\\-1 is returned and the global variable");
            line.text(&text("errno"), "I");
            line.say("is set to indicate the error.");
        }
        self.read_line(line, "");
    }

    /// The columns for `-width` or `-offset`.
    fn doc_width(&mut self, arg: &Text) -> i64 {
        let source = plain(arg);
        let tty = self.dev.tty;
        if let Some(columns) = usual_width(&source) {
            // These are as wide as their names, and others as the usual text.
            let named = source == "indent" || matches!(columns, 2 | 3);
            return match named && !tty {
                true => width(&self.nodes_of(&[&text("\\f[CR]"), &arg[..]].concat())),
                false => self.ens(columns),
            };
        }
        // A whole number of two or more digits is as wide as its text.
        let number = source.strip_suffix(|c| "cfimnpPsuvz".contains(c));
        let digits = |c: char| c.is_ascii_digit();
        let small = source.parse() == Ok(0) || source.len() == 1;
        if (number.is_some() || source.contains('.') || small)
            && number
                .unwrap_or(&source)
                .chars()
                .all(|c| digits(c) || c == '.')
            && source.contains(digits)
        {
            return self.measure(&source, 'u').unwrap_or(0);
        }
        let args = divided_words(arg);
        let name = args.first().map(|a| plain(a)).unwrap_or_default();
        if let Some(found) = name
            .strip_prefix('.')
            .filter(|n| *n != "It" && BLOCK.contains(n))
        {
            // Only text has a width.
            return self.ens(if found.starts_with('%') { 8 } else { 0 });
        }
        let found = name.strip_prefix('.').and_then(callable);
        if found.is_some() || name == ".It" {
            let mut line = self.new_line();
            line.tight = false;
            self.walk(&mut line, found, &args[1..]);
            let nodes = self.nodes_of(&line.items);
            if tty {
                return width(&nodes);
            }
            // On a typesetter it is as wide as whole characters of a listing.
            let one = width(&self.nodes_of(&text("\\f[CR]m"))).max(1);
            return (width(&nodes) + one - 1) / one * one;
        }
        let font = text(if tty { "" } else { "\\f[CR]" });
        width(&self.nodes_of(&[&font, &arg[..]].concat()))
    }

    fn begin_list(&mut self, args: &[Text]) {
        self.break_line(false);
        let mut kind = None;
        let (mut compact, mut nested) = (false, false);
        let (mut offset, mut size) = (0, None);
        // A typesetter needs less room between a tag and its text.
        let tty = self.dev.tty;
        let gap = self.ens(if tty { 2 } else { 1 });
        let mut columns = Vec::new();
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match plain(arg).as_str() {
                "-compact" => compact = true,
                "-nested" => nested = true,
                "-width" => {
                    if let Some(arg) = rest.next() {
                        size = Some(self.doc_width(arg) + gap);
                    }
                }
                "-offset" => {
                    if let Some(arg) = rest.next() {
                        offset = match plain(arg).as_str() {
                            "indent" => self.ens(6),
                            _ => self.doc_width(arg),
                        }
                    }
                }
                word => match list_kind(word) {
                    Some(found) if kind.is_none() => kind = Some(found),
                    _ if kind == Some(Kind::Column) => columns.push(arg.clone()),
                    _ => self.doc_warn(&format!("Unknown keyword '{word}' in .Bl macro")),
                },
            }
        }
        let kind = kind.unwrap_or(Kind::Item);
        let outer = self.env.indent;
        let from = outer + offset;
        let usual = match kind {
            Kind::Tag | Kind::Hang => 8,
            Kind::Bullet | Kind::Dash => 4,
            Kind::Enum => 5,
            _ => 0,
        };
        let usual = self.ens(usual - i64::from(!tty && usual > 0));
        let mut body = from
            + match kind {
                Kind::Item | Kind::Inset | Kind::Ohang | Kind::Diag => 0,
                _ => size.unwrap_or(usual),
            };
        if kind == Kind::Column {
            let gap = match columns.len() {
                0..=4 => 4,
                5 => 3,
                _ => 1,
            };
            let mut stops = Vec::new();
            body = from;
            let gap = self.ens(gap);
            for column in &columns {
                body += match tty {
                    true => self.doc_width(column) + gap,
                    false => width(&self.nodes_of(column)) + gap / 2,
                };
                stops.push((body - from, 'L'));
            }
            if !stops.is_empty() {
                self.env.tabs = Tabs {
                    stops,
                    repeat: vec![],
                };
            }
            if !compact {
                self.display_space();
            }
        }
        let prefix = match self.doc().lists.last() {
            Some(list) if nested && list.kind == Kind::Enum => {
                format!("{}{}.", list.prefix, list.count)
            }
            _ => String::new(),
        };
        if size.is_none() {
            body += self.ens(prefix.chars().count() as i64);
        }
        self.env.indent = body;
        let mut filled = None;
        if kind == Kind::Column {
            // Lines before the first item stand by themselves.
            self.env.indent = from;
            filled = Some(std::mem::replace(&mut self.env.fill, false));
        }
        self.doc().lists.push(List {
            kind,
            compact,
            from,
            body,
            outer,
            filled,
            prefix,
            count: 0,
        });
    }

    fn item(&mut self, args: &[Text]) {
        // Nothing has followed the last tag of a -diag list.
        let bare = matches!(
            self.env.partial.nodes.last(),
            Some(Node::Space { parts: 2, .. })
        );
        self.break_line(false);
        let Some(list) = self.doc().lists.last_mut() else {
            return;
        };
        list.count += 1;
        let (kind, compact, from, body) = (list.kind, list.compact, list.from, list.body);
        let filled = list.filled.take();
        let label = format!("{}{}.", list.prefix, list.count);
        self.lines_needed(3);
        match kind {
            Kind::Column => (),
            Kind::Diag if bare => (),
            _ if compact => (),
            Kind::Diag => self.paragraph_space(),
            _ => self.display_space(),
        }
        self.env.indent = body;
        if let Some(fill) = filled {
            self.env.fill = fill;
        }
        self.env.temporary = Some(from);
        match kind {
            Kind::Item => self.env.temporary = None,
            Kind::Column => {
                self.web_tag("col 1");
                let mut line = self.new_line();
                self.walk(&mut line, None, args);
                self.read_line(line, "");
            }
            Kind::Bullet | Kind::Dash | Kind::Enum => {
                let mark = match kind {
                    Kind::Bullet => "\\&\\f[B]\\[bu]\\f[R]",
                    Kind::Dash => "\\&\\f[B]\\-\\f[R]",
                    _ => &label,
                };
                self.start_doc_tag();
                self.insert(&[&text(mark)], "doc-tag");
            }
            Kind::Diag => {
                let mut line = self.new_line();
                line.word(&words(args), "B");
                line.items.extend(text("\\~"));
                self.read_line(line, "doc-gap");
            }
            _ if args.is_empty() => self.env.temporary = None,
            _ => {
                self.start_doc_tag();
                let mut line = self.new_line();
                self.walk(&mut line, None, args);
                let open = self.doc().extended > 0;
                self.read_line(line, if open { "" } else { "doc-tag" });
            }
        }
    }

    /// The text is in a list with columns.
    pub(crate) fn in_columns(&self) -> bool {
        let list = self.mdoc.as_ref().and_then(|doc| doc.lists.last());
        list.is_some_and(|list| list.kind == Kind::Column)
    }

    fn start_doc_tag(&mut self) {
        let fill = std::mem::replace(&mut self.env.fill, true);
        self.doc().tag = Some(fill);
    }

    /// Text goes beside a tag that leaves two columns free, and else below it.
    fn end_doc_tag(&mut self) {
        let Some(fill) = self.doc().tag.take() else {
            return;
        };
        self.doc().extended = 0;
        let Some(list) = self.doc().lists.last() else {
            return;
        };
        let (kind, from, body) = (list.kind, list.from, list.body);
        let space = self.env.partial.nodes.last().cloned();
        self.env.partial.pending = 0;
        strip_spaces(&mut self.env);
        let room = body - from - self.env.partial.width;
        let short = self.env.temporary.is_some();
        let least = self.ens(if self.dev.tty { 2 } else { 1 });
        match kind {
            Kind::Inset => {
                if let Some(space @ Node::Space { .. }) = space {
                    self.append(space);
                }
            }
            Kind::Ohang => self.break_line(false),
            Kind::Tag if !short || room < least => self.break_line(false),
            _ if short && room >= least => {
                // A tag's own spaces do not stretch with the line.
                for node in &mut self.env.partial.nodes {
                    if let (Node::Space { width, .. }, true) = (&*node, kind != Kind::Hang) {
                        *node = Node::Motion(*width);
                    }
                }
                self.append(Node::Motion(room));
                if kind != Kind::Hang {
                    self.web_tag("col 2");
                }
            }
            _ => {
                if let Some(mut space @ Node::Space { .. }) = space {
                    // A number's period does not end a sentence.
                    if let (Kind::Enum, Node::Space { width, .. }) = (kind, &mut space) {
                        *width = self.env.space;
                    }
                    self.append(space);
                }
            }
        }
        self.env.partial.start = self.env.partial.width;
        self.env.fill = fill;
    }

    fn save_display(&mut self) {
        let display = Display {
            indent: self.env.indent,
            hung: self.mdoc.as_ref().is_some_and(|doc| doc.hung),
            fill: self.env.fill,
            adjust: self.env.adjust,
            alignment: self.env.alignment,
            fonts: (self.env.font, self.env.previous_font),
        };
        self.doc().displays.push(display);
    }

    fn begin_display(&mut self, args: &[Text]) {
        self.break_line(false);
        let (mut offset, mut compact) = (0, false);
        let mut kind = String::new();
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match plain(arg).as_str() {
                "-compact" => compact = true,
                "-offset" => {
                    let Some(arg) = rest.next() else { break };
                    let room = self.env.length - self.env.indent;
                    offset = match plain(arg).as_str() {
                        "left" => 0,
                        "center" => super::layout::quantum(room / 4, self.dev.hor),
                        "right" => super::layout::quantum(self.env.length / 3, self.dev.hor),
                        "indent" => self.ens(6),
                        "indent-two" => self.ens(12),
                        _ => self.doc_width(arg),
                    };
                }
                "-file" => {
                    rest.next();
                }
                word if kind.is_empty() => kind = word.to_owned(),
                word => self.doc_warn(&format!("Unknown keyword '{word}' in .Bd macro")),
            }
        }
        if !compact {
            self.display_space();
        }
        self.lines_needed(2);
        self.save_display();
        self.env.indent += offset;
        match kind.as_str() {
            "-literal" | "-unfilled" => self.env.fill = false,
            "-ragged" => {
                self.env.fill = true;
                self.env.adjust = false;
            }
            "-centered" => {
                self.env.fill = true;
                self.env.adjust = true;
                self.env.alignment = 'c';
            }
            _ => {
                self.env.fill = true;
                self.env.adjust = true;
            }
        }
        if kind == "-literal" {
            if self.dev.tty {
                self.doc_tabs(8);
            } else {
                self.select_face("CR");
                self.doc_tabs(9);
            }
        }
    }

    /// Tab stops stay as they are after a display, too.
    fn doc_tabs(&mut self, columns: i64) {
        let apart = match (self.dev.tty, columns) {
            (false, 5) => self.dev.inch / 2,
            _ => self.ens(columns),
        };
        self.env.tabs = Tabs {
            stops: vec![],
            repeat: vec![(apart, 'L')],
        };
    }
}

/// The words for a system's macro, and how many arguments they used.
fn version(name: &str, args: &[Text]) -> (String, usize) {
    let word = |i: usize| {
        let word = args.get(i).map(|a| plain(a));
        word.filter(|w| !closing(w))
    };
    let first = word(0);
    let used = usize::from(first.is_some());
    let first = first.as_deref();
    match name {
        "Ux" => ("Unix".into(), 0),
        "Dx" => (system("DragonFly", first), used),
        "At" => {
            let said = match first {
                Some("32v") => "Version 7 AT&T UNIX/32V".into(),
                Some(v @ ("v1" | "v2" | "v3" | "v4" | "v5" | "v6" | "v7")) => {
                    format!("Version {} AT&T UNIX", &v[1..])
                }
                Some(v @ ("III" | "V")) => format!("AT&T System {v} UNIX"),
                Some(v @ ("V.1" | "V.2" | "V.3" | "V.4")) => {
                    format!("AT&T System V Release {} UNIX", &v[2..])
                }
                _ => return ("AT&T UNIX".into(), 0),
            };
            (said, 1)
        }
        "Bx" => match (first, word(1).as_deref()) {
            (None, _) => ("BSD".into(), 0),
            (Some("-devel"), _) => ("BSD (currently under development)".into(), 1),
            (Some("-alpha"), _) => ("BSD (currently in alpha test)".into(), 1),
            (Some("-beta"), _) => ("BSD (currently in beta test)".into(), 1),
            (
                Some(v),
                Some(
                    r @ ("Reno" | "reno" | "Tahoe" | "tahoe" | "Lite" | "lite" | "Lite2" | "lite2"),
                ),
            ) => (format!("{v}BSD\\-{}{}", r[..1].to_uppercase(), &r[1..]), 2),
            (Some(v), _) => (format!("{v}BSD"), 1),
        },
        "Bsx" => (system("BSD/OS", first), used),
        "Nx" => {
            let first = first.map(|v| v.strip_suffix('a').map_or(v.into(), |v| format!("{v}A")));
            (system("NetBSD", first.as_deref()), used)
        }
        "Fx" => (system("FreeBSD", first), used),
        "Ox" => (system("OpenBSD", first), used),
        _ => (String::new(), 0),
    }
}

/// Put a reference's parts in order (groff_mdoc(7), "References and
/// citations").
fn cite(line: &mut Line, parts: &[(char, Vec<Item>)]) {
    let of = |kind: char| parts.iter().filter(move |p| p.0 == kind).map(|p| &p.1);
    let authors: Vec<_> = of('A').collect();
    let within = parts.iter().any(|p| "BJ".contains(p.0));
    let mut any = !authors.is_empty();
    for (i, author) in authors.iter().enumerate() {
        if i > 0 {
            if authors.len() > 2 {
                line.close(&text(","));
            }
            if i + 1 == authors.len() {
                line.say("and");
            }
        }
        line.word(&parted(author), "");
    }
    for kind in "TBIJRNVUPQCDO".chars() {
        for part in of(kind) {
            let part = &parted(part);
            if any {
                line.close(&text(","));
            }
            any = true;
            match kind {
                'T' if within => {
                    line.open(&text("\\[lq]"));
                    line.word(part, "");
                    line.close(&text("\\[rq]"));
                }
                'T' | 'B' | 'I' | 'J' => line.word(part, "I"),
                _ => line.word(part, ""),
            }
        }
    }
    if any {
        line.point(&text("."));
    }
}
