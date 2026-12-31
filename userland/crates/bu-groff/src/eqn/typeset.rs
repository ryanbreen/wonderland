//! Equations as roff. Each box of an equation gets a number. The string `0tN` prints
//! box N from its place on the baseline, and the registers `0wN`, `0hN`, `0dN`, `0kN`,
//! and `0sN` have its width, its height, its depth, how far a subscript goes back into
//! it, and how far an accent on it goes to the right.
use super::{
    parse::{Align, Column, Kind, Tree},
    State,
};
use std::{collections::HashMap, fmt::Write};

/// What the equations use of roff macros, once in each file.
///
/// `0<` and `0>` keep the font and the size of the text around an equation. `0D` makes a delimiter of the height `0n` around the axis `0a`, from
/// one character or a stack of pieces, which `0P` measures and `0A` adds. `0S` makes a
/// root sign for what is `0n` high. `eq*X` makes room for an equation in the line.
pub const MACROS: &str = r#".ds 0< "\R'0f \En[.f]'\fP\R'0F \En[.f]'\R'0p \En[.ps]'\s0\R'0q \En[.ps]'
.ds 0> "\f[\En[0F]]\f[\En[0f]]\s[\En[0q]u]\s[\En[0p]u]
.de 0P
.nr 0u\\$1 0
.nr 0v\\$1 0
.if !'\\$2'-' \{\
.nr 0W \w'\[\\$2]'>?\\n[0W]
.nr 0u\\$1 \\n[rst]
.nr 0v\\$1 0-\\n[rsb]
.\}
..
.de 0A
.if !'\\$3'-' .as 0t\\$1 \v'\\n[0u\\$2]u'\Z'\[\\$3]'\v'\\n[0v\\$2]u'
..
.de 0D
.nr 0w\\$1 0+\w'\\*[0t\\$1]'
.nr 0T \\n[rst]-\\n[rsb]
.nr 0B 0+\\n[rsb]
.nr 0i 0
.if \\n[0T]<\\n[0n] .if !'\\$2'-' .if c\[\\$2] .nr 0i 1
.ie \\n[0i] \{\
.nr 0W 0
.0P e \\$2
.0P t \\$3
.0P m \\$4
.0P b \\$5
.nr 0T \\n[0ut]+\\n[0vt]+\\n[0um]+\\n[0vm]+\\n[0ub]+\\n[0vb]
.nr 0e \\n[0ue]+\\n[0ve]>?1
.nr 0m 1
.if !'\\$4'-' .nr 0m 2
.nr 0N \\n[0n]-\\n[0T]/\\n[0m]>?0+\\n[0e]-1/\\n[0e]<?1000
.if \\n[0e]<2 .nr 0N 0
.nr 0T +\\n[0e]*\\n[0N]*\\n[0m]
.ds 0t\\$1 "\s[\\n[.ps]u]\f[\\$6]\v'-\\n[0a]u-(\\n[0T]u/2u)'
.0A \\$1 t \\$3
.nr 0i 0 1
.while \\n+[0i]<=\\n[0N] .0A \\$1 e \\$2
.if \\n[0m]=2 \{\
.0A \\$1 m \\$4
.nr 0i 0 1
.while \\n+[0i]<=\\n[0N] .0A \\$1 e \\$2
.\}
.0A \\$1 b \\$5
.as 0t\\$1 \v'\\n[0a]u-(\\n[0T]u/2u)'\h'\\n[0W]u'
.nr 0w\\$1 0+\\n[0W]
.\}
.el \{\
.nr 0B +\\n[0T]/2-\\n[0a]
.ds 0t\\$1 "\v'\\n[0B]u'\\*[0t\\$1]\v'-\\n[0B]u'
.\}
.nr 0h\\$1 \\n[0T]/2+\\n[0a]
.nr 0d\\$1 \\n[0T]/2-\\n[0a]
..
.de 0S
.nr 0z \\n[.ps]
.ps 1000
.nr 0Z \\n[.ps]
.ps \\n[0z]u
.nr 0i 1
.while \\n[0i] \{\
.nr 0v \w'\[sqrt]'
.nr 0T \\n[rst]-\\n[rsb]-\\$4M
.ie \\n[rst]&(\\n[0T]<\\n[0n])&(\\n[.ps]<\\n[0Z]) .ps +1
.el .nr 0i 0
.\}
.nr 0T -\\n[0n]
.nr 0P 0-\\n[0T]>?(0-\\n[0T]/2)-\\n[rsb]-\\n[0d\\$2]
.nr 0h\\$1 \\n[0h\\$2]>?(\\n[0P]+\\n[rst])+\\$4M
.nr 0d\\$1 \\n[0d\\$2]>?(0-\\n[0P]-\\n[rsb])
.nr 0W \\n[0w\\$2]>?\w'\[sqrtex]'
.nr 0w\\$1 \\n[0W]+\\n[0v]
.ds 0t\\$1 "\Z'\s[\\n[.ps]u]\v'-\\n[0P]u'\f[\\$3]\[sqrt]\l'\\n[0W]u\&\[sqrtex]''
.as 0t\\$1 "\Z'\h'\\n[0w\\$1]u-\\n[0w\\$2]u+\\n[0v]u/2u'\E*[0t\\$2]'\h'\\n[0w\\$1]u'
.ps \\n[0z]u
..
.de eq*X
.if !r0x .nr 0x 0
.ds 0x\\$1
.if !\\n[0x] \{\
.if \\n[0h\\$1]>\\$2 .as 0x\\$1 \x'-(\\n[0h\\$1]u-\\$2)'
.if \\n[0d\\$1]>\\$3 .as 0x\\$1 \x'\\n[0d\\$1]u-\\$3'
.\}
.ne (\\n[0h\\$1]u-\\$2>?0)+(\\n[0d\\$1]u-\\$3>?0)
..
"#;

/// An equation that is set: requests to give before it, and the text that prints it.
#[derive(Clone, Debug)]
pub struct Set {
    pub before: String,
    pub text: String,
    /// The number after those of its boxes.
    pub next: usize,
}

/// How large and how high the parts of a formula are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Style {
    Display,
    Text,
    Script,
    ScriptScript,
}

/// A piece of a line.
#[derive(Clone, Debug)]
enum Item {
    /// With its font, and whether it is a letter.
    Glyph(String, String, bool),
    /// Text with its font.
    Text(String, String),
    /// A motion across. False for the room between two types, which letters look past.
    Room(String, bool),
    /// A box.
    Whole(usize),
    /// `mark` or `lineup` stands here.
    Mark,
}

struct Typesetter<'a> {
    state: &'a State,
    out: String,
    next: usize,
    style: Style,
    /// No room above, so scripts stay lower.
    cramped: bool,
    /// The fonts for letters, and for the rest.
    fonts: [String; 2],
    /// `mark` is 1 and `lineup` 2.
    marked: usize,
    room: Option<i64>,
    /// For each box, the box whose registers `0kN` and `0sN` it has as its own. Without
    /// one, they are 0.
    leans: HashMap<usize, [Option<usize>; 2]>,
    /// The size of the next script is wanted in `0zN`.
    keep: bool,
}

/// The room between two pieces, as the name of a parameter.
fn between(left: Kind, right: Kind, small: bool) -> Option<&'static str> {
    use Kind::*;
    const THIN: Option<&str> = Some("thin_space");

    match (left, right) {
        (Opening | Suppress, _) | (_, Suppress) => None,
        (Ordinary | Operator | Closing | Inner, Operator) | (Operator, Ordinary) => THIN,
        _ if small => None,
        (Punctuation, _) => THIN,
        (Relation, Relation | Closing) => None,
        (Relation, _) | (_, Relation) => Some("thick_space"),
        (Binary, Closing | Punctuation) => None,
        (Binary, _) | (_, Binary) => Some("medium_space"),
        (_, Closing) => None,
        (Inner, _) | (_, Inner) => THIN,
        _ => None,
    }
}

/// A sign between two terms is one of an operation only then.
fn settle(kinds: &mut [Kind]) {
    use Kind::*;
    for at in 0..kinds.len() {
        let before = at.checked_sub(1).map(|i| kinds[i]);
        match kinds[at] {
            Binary
                if matches!(
                    before,
                    None | Some(Operator | Binary | Relation | Opening | Punctuation)
                ) =>
            {
                kinds[at] = Ordinary;
            }
            Relation | Closing | Punctuation if before == Some(Binary) => {
                kinds[at - 1] = Ordinary;
            }
            _ => (),
        }
    }
    if let Some(last) = kinds.last_mut().filter(|k| **k == Binary) {
        *last = Ordinary;
    }
}

pub fn kind(tree: &Tree) -> Kind {
    match tree {
        Tree::Glyph(_, kind, _) | Tree::Typed(kind, _) => *kind,
        Tree::Gap(_) | Tree::Room(_) => Kind::Suppress,
        Tree::List(list) if list.len() == 1 => kind(&list[0]),
        Tree::Script { base, .. }
        | Tree::Limits { base, .. }
        | Tree::Font(_, base)
        | Tree::Size(_, base)
        | Tree::Moved(_, base)
        | Tree::Fat(base)
        | Tree::Big(base)
        | Tree::Mark(base)
        | Tree::Lineup(base)
        | Tree::Prime(base)
        | Tree::Centered(base) => kind(base),
        Tree::Over(..) | Tree::Delimited { .. } => Kind::Inner,
        _ => Kind::Ordinary,
    }
}

/// The pieces of a list, with those of the lists in it.
fn flat(list: &[Tree]) -> Vec<&Tree> {
    let mut pieces = Vec::new();
    for tree in list {
        match inside(tree) {
            Some(list) => pieces.extend(flat(list)),
            None => pieces.push(tree),
        }
    }
    pieces
}

/// The list that something is, for which a type means nothing.
fn inside(tree: &Tree) -> Option<&[Tree]> {
    match tree {
        Tree::List(list) => Some(list),
        Tree::Typed(_, tree) => inside(tree).filter(|list| list.len() != 1),
        _ => None,
    }
}

/// The room after each piece of a list, by its parameter.
fn rooms(list: &[&Tree], small: bool) -> Vec<Option<&'static str>> {
    let mut kinds: Vec<Kind> = list.iter().map(|tree| kind(tree)).collect();
    settle(&mut kinds);
    let mut rooms: Vec<_> = kinds
        .windows(2)
        .map(|k| between(k[0], k[1], small))
        .collect();
    rooms.push(None);
    rooms
}

/// A piece that is one character, so that its scripts are closer.
pub fn single(tree: &Tree) -> bool {
    match tree {
        Tree::Glyph(..) => true,
        Tree::List(list) => list.len() == 1 && single(&list[0]),
        _ => false,
    }
}

/// The pieces of a stretched delimiter: what repeats, the top, the middle, and the
/// bottom.
fn pieces(name: &str) -> Option<[&'static str; 4]> {
    Some(match name {
        "(" => ["parenleftex", "parenlefttp", "-", "parenleftbt"],
        ")" => ["parenrightex", "parenrighttp", "-", "parenrightbt"],
        "[" => ["bracketleftex", "bracketlefttp", "-", "bracketleftbt"],
        "]" => ["bracketrightex", "bracketrighttp", "-", "bracketrightbt"],
        "{" => ["braceleftex", "bracelefttp", "braceleftmid", "braceleftbt"],
        "}" => [
            "bracerightex",
            "bracerighttp",
            "bracerightmid",
            "bracerightbt",
        ],
        r"\[lf]" => ["bracketleftex", "-", "-", "bracketleftbt"],
        r"\[rf]" => ["bracketrightex", "-", "-", "bracketrightbt"],
        r"\[lc]" => ["bracketleftex", "bracketlefttp", "-", "-"],
        r"\[rc]" => ["bracketrightex", "bracketrighttp", "-", "-"],
        "|" => ["barex", "-", "-", "-"],
        _ => return None,
    })
}

impl Typesetter<'_> {
    /// A parameter as a measure.
    fn em(&self, name: &str) -> String {
        format!("{}M", self.state.get(name))
    }

    fn number(&mut self) -> usize {
        self.next += 1;
        self.next - 1
    }

    fn register(&mut self, name: &str, id: usize, value: &str) {
        // A sign before the value would add to the old one.
        let _ = writeln!(self.out, ".nr 0{name}{id} 0+{value}");
    }

    /// Define what prints a box, in the size of its place.
    fn string(&mut self, id: usize, text: &str) {
        // What is after a box is in the size of its place too.
        let text = text.replace('\n', " ");
        let text = text.replace("]'\\", "]'\\s[\\n[.ps]u]\\");
        let _ = writeln!(self.out, ".ds 0t{id} \"\\s[\\n[.ps]u]{text}");
    }

    fn measure(&mut self, id: usize, exact: bool) {
        let _ = writeln!(
            self.out,
            ".nr 0w{id} 0+\\w'\\*[0t{id}]'\n.nr 0h{id} 0>?\\n[rst]\n.nr 0d{id} 0-\\n[rsb]>?0"
        );
        if exact {
            let _ = writeln!(self.out, ".nr 0k{id} 0-\\n[ssc]>?0\n.nr 0s{id} 0+\\n[skw]");
        }
        self.leans.insert(id, [Some(id).filter(|_| exact); 2]);
    }

    /// How far a subscript goes back into a box.
    fn kern(&self, id: usize) -> String {
        match self.leans.get(&id) {
            Some([Some(from), _]) => format!("\\n[0k{from}]"),
            _ => "0".to_owned(),
        }
    }

    /// How far an accent on a box goes to the right.
    fn skew(&self, id: usize) -> String {
        match self.leans.get(&id) {
            Some([_, Some(from)]) => format!("\\n[0s{from}]"),
            _ => "0".to_owned(),
        }
    }

    /// Give a box its size.
    fn sized(&mut self, id: usize, [width, height, depth]: [&str; 3]) {
        self.register("w", id, width);
        self.register("h", id, height);
        self.register("d", id, depth);
        self.leans.insert(id, [None; 2]);
    }

    /// The kerning of another box is this one's too.
    fn lean(&mut self, id: usize, from: usize) {
        let leans = self.leans.get(&from).copied().unwrap_or_default();
        self.leans.insert(id, leans);
    }

    /// Set something in another style, and in the size that goes with it.
    fn styled(&mut self, tree: &Tree, style: Style, cramped: bool) -> usize {
        let keep = std::mem::take(&mut self.keep);
        let old = (self.style, self.cramped);
        let steps = (style.max(Style::Text) as usize) - (self.style.max(Style::Text) as usize);
        let steps = match self.state.once {
            true if self.style >= Style::Script => 0,
            true => steps.min(1),
            false => steps,
        };
        (self.style, self.cramped) = (style, cramped);
        let size = self.next;
        if steps > 0 {
            let _ = writeln!(self.out, ".nr 0Z{size} \\n[.ps]");
        }
        for _ in 0..steps {
            let least = self.state.get("minimum_size");
            let _ = match self.state.script_change {
                Some(n) => writeln!(self.out, ".ps (u;\\n[.ps]-{n}z>?{least}z)"),
                None => writeln!(self.out, ".ps (u;\\n[.ps]*7+5/10>?{least}z)"),
            };
        }
        let id = self.whole(tree);
        if keep {
            self.register("z", id, "\\n[.ps]");
        }
        if steps > 0 {
            let _ = writeln!(self.out, ".ps \\n[0Z{size}]u");
        }
        (self.style, self.cramped) = old;
        id
    }

    /// The style of a script of something in the style of now.
    fn smaller(&self) -> Style {
        if self.style >= Style::Script {
            Style::ScriptScript
        } else {
            Style::Script
        }
    }

    /// Set something as one box.
    fn whole(&mut self, tree: &Tree) -> usize {
        let mut items = Vec::new();
        self.items(tree, &mut items);
        if let [Item::Whole(id)] = items[..] {
            return id;
        }
        let text = self.text(&items);
        let id = self.number();
        self.string(id, &text);
        self.measure(
            id,
            matches!(items.last(), Some(Item::Glyph(..) | Item::Text(..))),
        );
        let mut leans = self.leans.get(&id).copied().unwrap_or_default();
        if let Some(Item::Whole(last)) = items.last() {
            leans[0] = self.leans.get(last).and_then(|leans| leans[0]);
        }
        if items.len() > 1 {
            leans[1] = None;
        }
        self.leans.insert(id, leans);
        // The boxes in it are as high as they say, which their text need not be.
        let mut boxes: Vec<usize> = items
            .iter()
            .filter_map(|i| match i {
                Item::Whole(id) => Some(*id),
                _ => None,
            })
            .collect();
        if !boxes.is_empty() {
            let texts: Vec<Item> = items
                .iter()
                .filter(|i| !matches!(i, Item::Whole(_) | Item::Mark))
                .cloned()
                .collect();
            let only = texts
                .iter()
                .any(|i| matches!(i, Item::Glyph(..) | Item::Text(..)));
            if only {
                let text = self.text(&texts);
                let part = self.number();
                self.string(part, &text);
                self.measure(part, false);
                boxes.insert(0, part);
            }
            for side in ["h", "d"] {
                let of = |part| format!("\\n[0{side}{part}]");
                let mut all: Vec<String> = boxes.iter().map(of).collect();
                if !only {
                    all.insert(0, "0".to_owned());
                }
                self.register(side, id, &all.join(">?"));
            }
        }
        id
    }

    /// The text of a line. Letters next to each other stand as they are, and others are
    /// apart as far as their slant asks for.
    fn text(&mut self, items: &[Item]) -> String {
        let mut text = String::new();
        let mut now: Option<String> = None;
        let near = |item: Option<&Item>| match item {
            Some(Item::Glyph(_, font, true)) => Some(font.clone()),
            _ => None,
        };
        let between = |item: &&Item| !matches!(item, Item::Room(_, false) | Item::Mark);
        for (at, item) in items.iter().enumerate() {
            if let Item::Glyph(_, font, _) | Item::Text(_, font) = item {
                if now.as_ref() != Some(font) {
                    let _ = write!(text, "\\f[{font}]");
                    now = Some(font.clone());
                }
            }
            match item {
                Item::Glyph(name, font, is_letter) => {
                    let before = near(items[..at].iter().rev().find(between));
                    let after = near(items[at + 1..].iter().find(between));
                    let (joins, goes_on) = if *is_letter {
                        (before.as_ref() == Some(font), after.as_ref() == Some(font))
                    } else {
                        let plain = !name.starts_with('\\');
                        (plain && before.is_some(), plain && after.is_some())
                    };
                    if !joins {
                        text += "\\,";
                    }
                    text += name;
                    text += if goes_on { "\\&" } else { "\\/" };
                }
                Item::Text(words, _) => {
                    text += words;
                    text += "\\&";
                    // It may have changed the font.
                    now = now.filter(|_| !words.contains('\\'));
                }
                Item::Room(room, _) => {
                    let _ = write!(text, "\\h'{room}'");
                }
                Item::Whole(id) => {
                    let _ = write!(text, "\\E*[0t{id}]\\s[\\n[.ps]u]");
                    now = None;
                }
                Item::Mark => {
                    let _ = writeln!(self.out, ".ds 0m \"\\s[\\n[.ps]u]{text}");
                    self.out += ".nr 0mark \\w'\\*[0m]'\n";
                }
            }
        }
        text
    }

    /// The pieces of something that stands in a line.
    fn items(&mut self, tree: &Tree, items: &mut Vec<Item>) {
        match tree {
            Tree::List(list) => {
                let list = flat(list);
                let rooms = rooms(&list, self.style >= Style::Script);
                for (tree, room) in list.iter().zip(rooms) {
                    self.items(tree, items);
                    if let Some(name) = room {
                        items.push(Item::Room(self.em(name), false));
                    }
                }
            }
            Tree::Glyph(name, _, letter) => {
                let font = self.fonts[usize::from(!letter)].clone();
                items.push(Item::Glyph(name.to_string(), font, *letter));
            }
            Tree::Text(text) => {
                if !text.is_empty() {
                    items.push(Item::Text(text.clone(), self.fonts[0].clone()));
                }
            }
            Tree::Gap('~') => items.push(Item::Room(self.em("thick_space"), true)),
            Tree::Gap('^') => items.push(Item::Room(self.em("thin_space"), true)),
            Tree::Gap(tab) => items.push(Item::Text((*tab).into(), self.fonts[0].clone())),
            Tree::Typed(_, tree) => self.items(tree, items),
            Tree::Prime(tree) => {
                self.items(tree, items);
                items.push(Item::Glyph(r"\[fm]".into(), self.fonts[1].clone(), false));
            }
            Tree::Font(fonts, tree) => {
                let old = self.fonts.clone();
                for (font, new) in self.fonts.iter_mut().zip(fonts) {
                    if let Some(new) = new {
                        font.clone_from(new);
                    }
                }
                self.items(tree, items);
                self.fonts = old;
            }
            Tree::Mark(inner) | Tree::Lineup(inner) => {
                self.marked = if matches!(tree, Tree::Mark(_)) { 1 } else { 2 };
                items.push(Item::Mark);
                self.items(inner, items);
            }
            Tree::Room(n) => self.room = Some(*n),
            tree => {
                let id = self.boxed(tree);
                items.push(Item::Whole(id));
            }
        }
    }

    /// Set something that is more than a line.
    fn boxed(&mut self, tree: &Tree) -> usize {
        match tree {
            Tree::Sqrt(inner) => {
                let inner = self.styled(inner, self.style, true);
                let id = self.number();
                let (rule, x) = (self.em("default_rule_thickness"), self.em("x_height"));
                let _ = writeln!(
                    self.out,
                    ".nr 0n \\n[0h{inner}]+\\n[0d{inner}]+{rule}+({x}/4)"
                );
                let thick = self.state.get("default_rule_thickness");
                let _ = writeln!(self.out, ".0S {id} {inner} {} {thick}", self.fonts[0]);
                self.leans.insert(id, [None; 2]);
                id
            }
            Tree::Over(top, bottom, small) => self.fraction(top, bottom, *small),
            Tree::Script { base, sub, sup } => self.scripts(base, sub.as_deref(), sup.as_deref()),
            Tree::Limits { base, from, to } => self.limits(base, from.as_deref(), to.as_deref()),
            Tree::Delimited { left, right, inner } => self.delimited(left, right, inner),
            Tree::Pile(column) => self.columns(std::slice::from_ref(column), false),
            Tree::Matrix(columns) => self.columns(columns, true),
            Tree::Bar(inner) | Tree::Under(inner) => {
                let above = matches!(tree, Tree::Bar(_));
                let short = single(inner);
                let inner = self.styled(inner, self.style, self.cramped || above);
                let id = self.number();
                let rule = self.state.get("default_rule_thickness");
                let gap = 7 * rule;
                if short {
                    let (width, x) = (self.em("accent_width"), self.em("x_height"));
                    let line = self.line(&width);
                    let raise = if above {
                        format!("-{gap}M/2u-{x}")
                    } else {
                        format!("{gap}M/2u")
                    };
                    let back = if above {
                        format!("{gap}M/2u+{x}")
                    } else {
                        format!("-{gap}M/2u")
                    };
                    self.string(id, &format!("\\v'{raise}'{line}\\v'{back}'"));
                    self.measure(id, false);
                    return self.accented(inner, id, above);
                }
                let line = self.line(&format!("\\n[0w{inner}]u"));
                let width = format!("\\n[0w{inner}]");
                let (height, depth) = (format!("\\n[0h{inner}]"), format!("\\n[0d{inner}]"));
                let more = 5 * rule;
                if above {
                    let text =
                        format!("\\Z'\\v'-\\n[0h{inner}]u-({gap}M/2u)'{line}'\\E*[0t{inner}]");
                    self.string(id, &text);
                    self.sized(id, [&width, &format!("{height}+{more}M"), &depth]);
                } else {
                    let text =
                        format!("\\Z'\\v'\\n[0d{inner}]u+({gap}M/2u)'{line}'\\E*[0t{inner}]");
                    self.string(id, &text);
                    self.sized(id, [&width, &height, &format!("{depth}+{more}M")]);
                }
                id
            }
            Tree::Accent(inner, accent) | Tree::Below(inner, accent) => {
                let above = matches!(tree, Tree::Accent(..));
                let inner = self.styled(inner, self.style, self.cramped || above);
                let accent = self.whole(accent);
                self.accented(inner, accent, above)
            }
            Tree::Fat(inner) => {
                let inner = self.whole(inner);
                let id = self.number();
                let offset = self.em("fat_offset");
                let once = format!("\\E*[0t{inner}]");
                self.string(id, &format!("\\Z'{once}'\\h'{offset}'{once}"));
                let width = format!("\\n[0w{inner}]+{offset}");
                let rest = [format!("\\n[0h{inner}]"), format!("\\n[0d{inner}]")];
                self.sized(id, [&width, &rest[0], &rest[1]]);
                self.lean(id, inner);
                id
            }
            Tree::Big(inner) => self.resized("+5", inner),
            Tree::Size(size, inner) => self.resized(size, inner),
            Tree::Moved([h, v], inner) => {
                let inner = self.whole(inner);
                let id = self.number();
                let text = format!("\\h'{h}M'\\v'-{v}M'\\E*[0t{inner}]\\s[\\n[.ps]u]\\v'{v}M'");
                let text = text.replace("--", "");
                self.string(id, &text);
                let width = format!("\\n[0w{inner}]+({h}M)");
                let height = format!("\\n[0h{inner}]+({v}M)>?0");
                let depth = format!("\\n[0d{inner}]-({v}M)>?0");
                self.sized(id, [&width, &height, &depth]);
                id
            }
            Tree::Centered(inner) => {
                let inner = self.whole(inner);
                let id = self.number();
                let axis = self.em("axis_height");
                let up = format!("\\n[0d{inner}]-\\n[0h{inner}]/2+{axis}");
                self.register("p", id, &up);
                let text = format!("\\v'-\\n[0p{id}]u'\\E*[0t{inner}]\\v'\\n[0p{id}]u'");
                self.string(id, &text);
                let width = format!("\\n[0w{inner}]");
                let height = format!("\\n[0h{inner}]+\\n[0p{id}]>?0");
                let depth = format!("\\n[0d{inner}]-\\n[0p{id}]>?0");
                self.sized(id, [&width, &height, &depth]);
                self.lean(id, inner);
                id
            }
            Tree::Special(name, inner) => {
                let inner = self.whole(inner);
                let id = self.number();
                let _ = writeln!(self.out, ".ds 0s \"\\*[0t{inner}]");
                for name in ["w", "h", "d"] {
                    let _ = writeln!(self.out, ".nr 0{name} \\n[0{name}{inner}]");
                }
                let (kern, skew) = (self.kern(inner), self.skew(inner));
                let _ = writeln!(self.out, ".nr 0skern {kern}\n.nr 0skew {skew}");
                let _ = writeln!(self.out, ".{name}\n.rn 0s 0t{id}");
                for (name, of) in [
                    ("w", "w"),
                    ("h", "h"),
                    ("d", "d"),
                    ("skern", "k"),
                    ("skew", "s"),
                ] {
                    self.register(of, id, &format!("\\n[0{name}]"));
                }
                self.leans.insert(id, [Some(id); 2]);
                id
            }
            tree => self.whole(tree),
        }
    }

    fn resized(&mut self, size: &str, inner: &Tree) -> usize {
        let old = self.next;
        let _ = writeln!(self.out, ".nr 0Z{old} \\n[.ps]\n.ps {size}");
        let inner = self.whole(inner);
        let _ = writeln!(self.out, ".ps \\n[0Z{old}]u");
        inner
    }

    /// A line across, from here to the right.
    fn line(&self, width: &str) -> String {
        if self.state.get("draw_lines") != 0 {
            format!("\\D'l {width} 0'")
        } else {
            format!("\\f[{}]\\l'{width}\\&\\[ru]'", self.fonts[0])
        }
    }

    fn fraction(&mut self, top: &Tree, bottom: &Tree, small: bool) -> usize {
        let style = match (small, self.style) {
            (true, _) => self.smaller(),
            (false, style) => style,
        };
        let top = self.styled(top, style, self.cramped);
        let bottom = self.styled(bottom, style, true);
        let id = self.number();
        let rule = self.state.get("default_rule_thickness");
        let axis = self.em("axis_height");
        let gap = if small { rule } else { 3 * rule };
        let side = self.state.get("null_delimiter_space");
        let hang = self.state.get("over_hang");
        let least = if self.state.get("draw_lines") != 0 {
            ""
        } else {
            ">?\\w'\\[ru]'"
        };
        let width = format!(
            "\\n[0w{top}]>?\\n[0w{bottom}]{least}+{}M",
            2 * (side + hang)
        );
        let (up, down) = if small {
            (self.em("num2"), self.em("denom2"))
        } else {
            (self.em("num1"), self.em("denom1"))
        };
        let more = format!("({rule}M/2)+{gap}M");
        let (p, b) = (format!("\\n[0p{id}]"), format!("\\n[0b{id}]"));
        self.register("p", id, &format!("{up}>?(\\n[0d{top}]+{axis}+{more})"));
        self.register("b", id, &format!("{down}>?(\\n[0h{bottom}]-{axis}+{more})"));
        let height = format!("{p}+\\n[0h{top}]");
        let depth = format!("{b}+\\n[0d{bottom}]");
        self.sized(id, [&width, &height, &depth]);
        let line = self.line(&format!("\\n[0w{id}]u-{}M", 2 * side));
        let half = |part: usize| format!("\\h'\\n[0w{id}]u-\\n[0w{part}]u/2u'\\E*[0t{part}]");
        let text = format!(
            "\\Z'\\v'-{p}u'{}'\\Z'\\v'{b}u'{}'\\h'{side}M'\\v'-{axis}'{line}\\v'{axis}'\\h'{side}M'",
            half(top),
            half(bottom)
        );
        self.string(id, &text);
        id
    }

    fn scripts(&mut self, base: &Tree, sub: Option<&Tree>, sup: Option<&Tree>) -> usize {
        // What ends in a character has its scripts as close as a character.
        let last = match base {
            Tree::List(list) => flat(list).last().copied(),
            tree => Some(tree),
        };
        let close = last.is_some_and(single);
        let base = match base {
            // A subscript goes under the prime.
            Tree::Prime(under) if single(under) => {
                let under = self.whole(under);
                let base = self.whole(base);
                let prime = format!("\\w'\\f[{}]\\[fm]'+{}", self.fonts[1], self.kern(under));
                self.register("k", base, &prime);
                self.leans.entry(base).or_default()[0] = Some(base);
                base
            }
            base => self.whole(base),
        };
        let style = self.smaller();
        self.keep = !close;
        let sub = sub.map(|tree| self.styled(tree, style, true));
        self.keep = !close;
        let sup = sup.map(|tree| self.styled(tree, style, self.cramped));
        self.keep = false;
        let id = self.number();
        let x = self.em("x_height");
        let (p, b) = (format!("\\n[0p{id}]"), format!("\\n[0b{id}]"));
        // Scripts of a large thing go with its top and its bottom.
        // They are measured in the size of the scripts.
        let drop = |name: &str, side: &str, sign: char, script: Option<usize>| match script {
            Some(script) if !close => {
                let drop = self.state.get(name);
                format!("\\n[0{side}{base}]{sign}({drop}*\\n[0z{script}]+50/100)")
            }
            _ => "0".to_owned(),
        };
        let from_top = drop("sup_drop", "h", '-', sup);
        let from_bottom = drop("sub_drop", "d", '+', sub);
        let space = self.em("script_space");
        let mut wide = "0".to_owned();
        let mut text = format!("\\E*[0t{base}]\\s[\\n[.ps]u]");
        if let Some(sup) = sup {
            let least = match (self.cramped, self.style) {
                (true, _) => "sup3",
                (_, Style::Display) => "sup1",
                _ => "sup2",
            };
            let least = self.em(least);
            let up = format!("{from_top}>?{least}>?(\\n[0d{sup}]+({x}/4))");
            self.register("p", id, &up);
        }
        if let Some(sub) = sub {
            match sup {
                None => {
                    let least = self.em("sub1");
                    let down = format!("{from_bottom}>?{least}>?(\\n[0h{sub}]-({x}*4/5))");
                    self.register("b", id, &down);
                }
                Some(sup) => {
                    let least = self.em("sub2");
                    let rule = self.em("default_rule_thickness");
                    self.register("b", id, &format!("{from_bottom}>?{least}"));
                    let close = format!("\\n[0d{sup}]-{p}+\\n[0h{sub}]-{b}+(4*{rule})");
                    let _ = writeln!(self.out, ".nr 0i {close}\n.if \\n[0i] \\{{\\");
                    self.register("b", id, &format!("{b}+\\n[0i]"));
                    let up = format!("{x}*4/5-{p}+\\n[0d{sup}]>?0");
                    let _ = writeln!(self.out, ".nr 0i {up}");
                    self.register("p", id, &format!("{p}+\\n[0i]"));
                    self.register("b", id, &format!("{b}-\\n[0i]"));
                    self.out += ".\\}\n";
                }
            }
        }
        if let Some(sup) = sup {
            let _ = write!(text, "\\Z'\\v'-{p}u'\\E*[0t{sup}]'");
            wide = format!("{wide}>?\\n[0w{sup}]");
        }
        if let Some(sub) = sub {
            let kern = self.kern(base);
            let _ = write!(text, "\\Z'\\v'{b}u'\\h'-{kern}u'\\E*[0t{sub}]'");
            wide = format!("{wide}>?(\\n[0w{sub}]-{kern})");
        }
        let width = format!("\\n[0w{base}]+({wide}+{space}>?0)");
        let mut height = format!("\\n[0h{base}]");
        let mut depth = format!("\\n[0d{base}]");
        if let Some(sup) = sup {
            let _ = write!(height, ">?({p}+\\n[0h{sup}])");
            let _ = write!(depth, ">?(\\n[0d{sup}]-{p})");
        }
        if let Some(sub) = sub {
            let _ = write!(height, ">?(\\n[0h{sub}]-{b})");
            let _ = write!(depth, ">?({b}+\\n[0d{sub}])");
        }
        self.sized(id, [&width, &height, &depth]);
        let skew = self.leans.get(&base).and_then(|leans| leans[1]);
        self.leans.insert(id, [None, skew]);
        let _ = write!(text, "\\h'\\n[0w{id}]u-\\n[0w{base}]u'");
        self.string(id, &text);
        id
    }

    fn limits(&mut self, base: &Tree, from: Option<&Tree>, to: Option<&Tree>) -> usize {
        let style = self.smaller();
        let from = from.map(|tree| self.styled(tree, style, true));
        let to = to.map(|tree| self.styled(tree, style, self.cramped));
        let base = self.whole(base);
        let id = self.number();
        let wide = |part: Option<usize>| part.map(|part| format!("\\n[0w{part}]"));
        let kern = self.kern(base);
        let mut left = format!("\\n[0w{base}]");
        let mut width = left.clone();
        if let Some(from) = wide(from) {
            let _ = write!(left, ">?({kern}+{from})");
            let _ = write!(width, ">?{from}");
        }
        if let Some(to) = wide(to) {
            let _ = write!(left, ">?({to}-{kern})");
            let _ = write!(width, ">?{to}");
        }
        self.register("l", id, &format!("{left}/2"));
        let (mut height, mut depth) = (format!("\\n[0h{base}]"), format!("\\n[0d{base}]"));
        let mut text = String::new();
        let room = self.em("big_op_spacing5");
        let place = |part: usize, shift: &str| format!("\\h'\\n[0l{id}]u{shift}'\\E*[0t{part}]");
        if let Some(to) = to {
            let up = format!(
                "{}+\\n[0d{to}]>?{}+\\n[0h{base}]",
                self.em("big_op_spacing1"),
                self.em("big_op_spacing3")
            );
            self.register("p", id, &up);
            height = format!("\\n[0p{id}]+\\n[0h{to}]+{room}");
            let shift = format!("+({kern}u-\\n[0w{to}]u/2u)");
            let _ = write!(text, "\\Z'\\v'-\\n[0p{id}]u'{}'", place(to, &shift));
        }
        if let Some(from) = from {
            let down = format!(
                "{}+\\n[0h{from}]>?{}+\\n[0d{base}]",
                self.em("big_op_spacing2"),
                self.em("big_op_spacing4")
            );
            self.register("b", id, &down);
            depth = format!("\\n[0b{id}]+\\n[0d{from}]+{room}");
            let shift = format!("+(-{kern}u-\\n[0w{from}]u/2u)");
            let _ = write!(text, "\\Z'\\v'\\n[0b{id}]u'{}'", place(from, &shift));
        }
        let shift = format!("-(\\n[0w{base}]u/2u)");
        let _ = write!(text, "\\Z'{}'\\h'\\n[0w{id}]u'", place(base, &shift));
        self.sized(id, [&width, &height, &depth]);
        self.string(id, &text);
        id
    }

    /// Put an accent above something, or below it.
    fn accented(&mut self, inner: usize, accent: usize, above: bool) -> usize {
        let id = self.number();
        let skew = self.skew(inner);
        let (w, a) = (format!("\\n[0w{inner}]"), format!("\\n[0w{accent}]"));
        let (less, more) = if above {
            (format!("-{skew}"), format!("+{skew}"))
        } else {
            (String::new(), String::new())
        };
        self.register("l", id, &format!("{w}/2>?({a}/2{less})"));
        let width = format!("{w}/2>?({a}/2{more})+\\n[0l{id}]");
        let (height, depth) = (format!("\\n[0h{inner}]"), format!("\\n[0d{inner}]"));
        let place = if above {
            let x = self.em("x_height");
            self.register("p", id, &format!("{height}-{x}>?0"));
            let place = format!("\\h'\\n[0l{id}]u+{skew}u-({a}u/2u)'\\v'-\\n[0p{id}]u'");
            let height = format!("\\n[0h{accent}]+\\n[0p{id}]");
            self.sized(id, [&width, &height, &depth]);
            place
        } else {
            let depth = format!("\\n[0d{inner}]+\\n[0d{accent}]");
            self.sized(id, [&width, &height, &depth]);
            format!("\\h'\\n[0l{id}]u-({a}u/2u)'\\v'\\n[0d{inner}]u'")
        };
        let text = format!(
            "\\Z'{place}\\E*[0t{accent}]'\\Z'\\h'\\n[0l{id}]u-({w}u/2u)'\\E*[0t{inner}]'\\h'\\n[0w{id}]u'"
        );
        self.string(id, &text);
        if above {
            self.lean(id, inner);
        }
        id
    }

    fn delimited(&mut self, left: &Option<String>, right: &Option<String>, inner: &Tree) -> usize {
        let inner = self.whole(inner);
        let axis = self.em("axis_height");
        let factor = self.state.get("delimiter_factor");
        let short = self.em("delimiter_shortfall");
        let id = self.number();
        let reach = format!("(\\n[0h{inner}]-{axis}>?(\\n[0d{inner}]+{axis}))");
        self.register("n", id, &reach);
        let mut parts = [None, None];
        let sides = [(left, true), (right, false)];
        for (part, (name, is_left)) in parts.iter_mut().zip(sides) {
            let Some(name) = name else {
                continue;
            };
            let name = match (&**name, is_left) {
                ("floor", true) => r"\[lf]",
                ("floor", false) => r"\[rf]",
                ("ceiling", true) => r"\[lc]",
                ("ceiling", false) => r"\[rc]",
                (name, _) => name,
            };
            let side = self.number();
            let _ = writeln!(self.out, ".nr 0a {axis}");
            let n = format!("\\n[0n{id}]");
            let _ = writeln!(self.out, ".nr 0n {n}*{factor}/500>?({n}*2-{short})");
            let font = self.fonts[1].clone();
            self.string(side, &format!("\\f[{font}]{name}"));
            let [ext, top, middle, bottom] = pieces(name).unwrap_or(["-"; 4]);
            let _ = writeln!(
                self.out,
                ".0D {side} {ext} {top} {middle} {bottom} {}",
                self.fonts[0]
            );
            *part = Some(side);
        }
        let mut width = format!("\\n[0w{inner}]");
        let mut height = format!("\\n[0h{inner}]");
        let mut depth = format!("\\n[0d{inner}]");
        for part in parts.iter().flatten() {
            let _ = write!(width, "+\\n[0w{part}]");
            let _ = write!(height, ">?\\n[0h{part}]");
            let _ = write!(depth, ">?\\n[0d{part}]");
        }
        self.sized(id, [&width, &height, &depth]);
        let shown = |part: Option<usize>| part.map_or(String::new(), |n| format!("\\E*[0t{n}]"));
        let text = format!("{}\\E*[0t{inner}]{}", shown(parts[0]), shown(parts[1]));
        self.string(id, &text);
        id
    }

    fn columns(&mut self, columns: &[Column], matrix: bool) -> usize {
        let sets: Vec<Vec<usize>> = columns
            .iter()
            .map(|c| c.rows.iter().map(|row| self.whole(row)).collect())
            .collect();
        let id = self.number();
        let count = sets.iter().map(Vec::len).max().unwrap_or(0);
        if count == 0 {
            self.string(id, "");
            self.measure(id, false);
            return id;
        }
        let more = columns.iter().map(|c| c.more).max().unwrap_or(0).max(0);
        let least = self.state.get("baseline_sep") + more;
        let gap = 5 * self.state.get("default_rule_thickness");
        let mut apart = format!("{least}M");
        for rows in &sets {
            for pair in rows.windows(2) {
                let _ = write!(apart, ">?(\\n[0d{}]+\\n[0h{}]+{gap}M)", pair[0], pair[1]);
            }
        }
        apart += "+(\\n[.V]/2)/\\n[.V]*\\n[.V]";
        self.register("b", id, &apart);
        let b = format!("\\n[0b{id}]");
        let steps = count - 1;
        let lower = self.state.get("shift_down") - self.state.get("axis_height");
        self.register("p", id, &format!("{b}*{steps}/2+({lower}M)"));
        let p = format!("\\n[0p{id}]");
        let all = |side: &str, at: &dyn Fn(&Vec<usize>) -> Option<&usize>| {
            let list = sets.iter().filter_map(at);
            list.fold("0".to_owned(), |all, n| format!("{all}>?\\n[0{side}{n}]"))
        };
        let top = all("h", &|rows| rows.first());
        let bottom = all("d", &|rows| rows.get(count - 1));
        let height = format!("{p}+({top})>?0");
        let depth = format!("{b}*{steps}-{p}+({bottom})>?0");
        let side = self.em("matrix_side_sep");
        let between = self.em("column_sep");
        let mut text = String::new();
        let mut width = "0".to_owned();
        if matrix {
            let _ = write!(text, "\\h'{side}'");
            let _ = write!(width, "+(2*{side})");
        }
        for (at, (rows, column)) in sets.iter().zip(columns).enumerate() {
            let wide = rows
                .iter()
                .fold("0".to_owned(), |all, n| format!("{all}>?\\n[0w{n}]"));
            let name = format!("c{at},");
            self.register(&name, id, &wide);
            let wide = format!("\\n[0{name}{id}]");
            if at > 0 {
                let _ = write!(text, "\\h'{between}'");
                let _ = write!(width, "+{between}");
            }
            let _ = write!(width, "+{wide}");
            for (row, part) in rows.iter().enumerate() {
                let place = match column.align {
                    Align::Left => String::new(),
                    Align::Center => format!("\\h'{wide}u-\\n[0w{part}]u/2u'"),
                    Align::Right => format!("\\h'{wide}u-\\n[0w{part}]u'"),
                };
                // One motion after the other: a terminal rounds each.
                let up = format!("\\v'-{p}u'\\v'{row}u*{b}u'");
                let _ = write!(text, "\\Z'{up}{place}\\E*[0t{part}]'");
            }
            let _ = write!(text, "\\h'{wide}u'");
        }
        if matrix {
            let _ = write!(text, "\\h'{side}'");
        }
        self.sized(id, [&width, &height, &depth]);
        self.string(id, &text);
        id
    }
}

/// Set an equation, whose first box has the number `first`.
pub fn set(state: &State, tree: &Tree, first: usize) -> Set {
    let mut typesetter = Typesetter {
        state,
        out: String::from(".nr 0C \\n(.C\n.cp 0\n"),
        next: first,
        style: Style::Display,
        cramped: false,
        fonts: [state.fonts[0].clone(), state.fonts[1].clone()],
        marked: 0,
        room: None,
        leans: HashMap::new(),
        keep: false,
    };
    if let Some(size) = &state.size {
        let _ = writeln!(typesetter.out, ".nr 0Y \\n[.ps]\n.ps {size}");
    }
    let id = typesetter.whole(tree);
    if state.size.is_some() {
        typesetter.out += ".ps \\n[0Y]u\n";
    }
    let letters = &state.fonts[0];
    let marked = typesetter.marked;
    let _ = writeln!(typesetter.out, ".nr MK {marked}");
    let (mut before, mut after) = (String::new(), String::new());
    match marked {
        1 => {
            typesetter.out += ".nr 0smark \\n[0mark]\n";
            let _ = writeln!(typesetter.out, ".nr 0mwidth \\n[0w{id}]");
        }
        2 => {
            typesetter.out += ".if !r0smark .nr 0smark \\n[0mark]\n";
            let _ = writeln!(typesetter.out, ".if !r0mwidth .nr 0mwidth \\n[0w{id}]");
            before = "\\h'\\n[0smark]u-\\n[0mark]u'".into();
            after = format!("\\h'\\n[0mwidth]u-\\n[0smark]u-(\\n[0w{id}]u-\\n[0mark]u)'");
        }
        _ => (),
    }
    let room = match typesetter.room {
        Some(n) if n > 0 => format!("\\x'-{n}M'"),
        Some(n) if n < 0 => format!("\\x'{}M'", -n),
        Some(_) => String::new(),
        None => {
            let (height, depth) = (typesetter.em("body_height"), typesetter.em("body_depth"));
            let _ = writeln!(typesetter.out, ".eq*X {id} {height} {depth}");
            format!("\\E*[0x{id}]")
        }
    };
    typesetter.out += ".cp \\n(0C\n";
    Set {
        before: typesetter.out,
        text: format!("\\&\\*[0<]\\f[{letters}]{before}\\*[0t{id}]{after}\\*[0>]{room}"),
        next: typesetter.next,
    }
}
