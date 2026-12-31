//! Equations as MathML, W3C's language for them.
use super::{
    parse::{Align, Tree},
    State,
};
use std::fmt::Write;

/// Special characters whose names in HTML say more than their numbers.
const ENTITIES: &str = "pl plus mi minus eq equals mu times di div +- plusmn -+ mnplus if infin \
    is int pd part gr nabla fm prime sd Prime md middot <= le >= ge != ne == equiv ~= cong \
    ~~ asymp ap sim -> rarr <- larr <> harr rA rArr lA lArr hA hArr ua uarr da darr es empty \
    mo isin nm notin sb sub sp sup ib sube ip supe ca cap cu cup fa forall te exist AN and \
    OR or no not lf lfloor rf rfloor lc lceil rc rceil la lang ra rang << ll >> gg pt prop \
    *a alpha *b beta *g gamma *d delta *e epsilon *z zeta *y eta *h theta *i iota *k kappa \
    *l lambda *m mu *n nu *c xi *o omicron *p pi *r rho *s sigma ts sigmaf *t tau *u upsilon \
    *f phi *x chi *q psi *w omega *A Alpha *B Beta *G Gamma *D Delta *E Epsilon *Z Zeta \
    *Y Eta *H Theta *I Iota *K Kappa *L Lambda *M Mu *N Nu *C Xi *O Omicron *P Pi *R Rho \
    *S Sigma *T Tau *U Upsilon *F Phi *X Chi *Q Psi *W Omega de deg dg dagger dd Dagger bu bull";

/// Text with what the language keeps for itself as references.
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '&' => out += "&amp;",
            c if c.is_ascii() && !c.is_control() || c == '\n' => out.push(c),
            c => {
                let _ = write!(out, "&#x{:X};", u32::from(c));
            }
        }
    }
    out
}

/// A special character by its name.
fn special(name: &str) -> String {
    let mut words = ENTITIES.split_ascii_whitespace();
    let mut pairs = std::iter::from_fn(|| Some((words.next()?, words.next()?)));
    match pairs.find(|pair| pair.0 == name) {
        Some(pair) => format!("&{};", pair.1),
        None => escaped(&bu_roff::character(name).unwrap_or_default()),
    }
}

/// Quoted text, without what only roff can do.
fn words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out += &escaped(&rest[..at]);
        let mut chars = rest[at + 1..].chars();
        let kind = chars.next();
        rest = chars.as_str();
        // An argument after these.
        let mut argument = |delimited: bool| {
            let (skip, end) = match rest.chars().next() {
                Some('[') => {
                    let mut open = 0;
                    let close = rest.find(|c| {
                        open += i32::from(c == '[') - i32::from(c == ']');
                        open == 0
                    });
                    (1, close.unwrap_or(rest.len()))
                }
                Some('(') => {
                    let end = rest.char_indices().nth(3).map_or(rest.len(), |c| c.0);
                    let name = rest.get(1..end).unwrap_or_default();
                    rest = &rest[end..];
                    return name;
                }
                Some(c) if delimited => {
                    let start = c.len_utf8();
                    (
                        start,
                        rest[start..].find(c).map_or(rest.len(), |i| i + start),
                    )
                }
                Some(c) => (0, c.len_utf8()),
                None => return "",
            };
            let name = rest.get(skip..end).unwrap_or_default();
            let close = rest[end..].chars().next().filter(|_| skip > 0);
            rest = &rest[end + close.map_or(0, char::len_utf8)..];
            name
        };
        match kind {
            Some('f' | 'F' | 'm' | 'M' | 's' | 'n' | '*') => {
                argument(false);
            }
            Some('h' | 'v' | 'D' | 'L' | 'l' | 'X' | 'R' | 'x' | 'w') => {
                argument(true);
            }
            Some('[') => {
                let end = rest.find(']').unwrap_or(rest.len());
                out += &special(&rest[..end]);
                rest = rest.get(end + 1..).unwrap_or_default();
            }
            Some('(') => {
                let end = rest.char_indices().nth(2).map_or(rest.len(), |c| c.0);
                out += &special(&rest[..end]);
                rest = &rest[end..];
            }
            Some('e' | 'E') => out += "\\",
            Some('-') => out += "&minus;",
            Some(' ' | '~' | '0') => out += "&nbsp;",
            Some('|') => out += "&ThinSpace;",
            _ => (),
        }
    }
    out + &escaped(rest)
}

/// Markup with numbers for the names of characters, which only HTML knows.
pub fn numeric(text: &str) -> String {
    let words: Vec<&str> = ENTITIES.split_whitespace().collect();
    let more = [
        ("nbsp", '\u{a0}'),
        ("ThinSpace", '\u{2009}'),
        ("ensp", '\u{2002}'),
    ];
    let marks = [("macr", '\u{af}'), ("lowbar", '_')];
    let mut out = String::with_capacity(text.len());
    for (i, part) in text.split('&').enumerate() {
        if i == 0 {
            out += part;
            continue;
        }
        let end = part.find(';').unwrap_or(0);
        let name = &part[..end];
        let own = more
            .iter()
            .chain(&marks)
            .find(|(known, _)| *known == name)
            .map(|(_, c)| *c);
        let known = || {
            let pair = words.chunks(2).find(|pair| pair[1] == name)?;
            bu_roff::character(pair[0])?.chars().next()
        };
        match own.or_else(known) {
            Some(c) => {
                let _ = write!(out, "&#{}{}", u32::from(c), &part[end..]);
            }
            None => {
                out.push('&');
                out += part;
            }
        }
    }
    out
}

struct Writer<'a> {
    state: &'a State,
    out: String,
}

impl Writer<'_> {
    fn put(&mut self, text: &str) {
        self.out += text;
    }

    fn operator(&mut self, name: &str) {
        let text = match name.strip_prefix("\\[").and_then(|n| n.strip_suffix(']')) {
            Some(name) => special(name),
            None => words(name),
        };
        let _ = write!(self.out, "<mo>{text}</mo>");
    }

    /// Something in an element with attributes.
    fn wrapped(&mut self, element: &str, trees: &[&Tree]) {
        let _ = write!(self.out, "<{element}>");
        trees.iter().for_each(|tree| self.tree(tree));
        let name = element.split(' ').next().unwrap_or_default();
        let _ = write!(self.out, "</{name}>");
    }

    fn cell(&mut self, tree: Option<&Tree>, align: &str) {
        let _ = write!(self.out, "<mtd{align}>");
        if let Some(tree) = tree {
            self.tree(tree);
        }
        self.put("</mtd>");
    }

    fn tree(&mut self, tree: &Tree) {
        let align = |align| match align {
            Align::Left => "columnalign='left'",
            Align::Center => "columnalign='center'",
            Align::Right => "columnalign='right'",
        };
        match tree {
            Tree::List(list) => {
                let shown = |t: &&Tree| !matches!(t, Tree::Room(_));
                let list: Vec<&Tree> = list.iter().filter(shown).collect();
                match list[..] {
                    [only] => self.tree(only),
                    _ => self.wrapped("mrow", &list),
                }
            }
            Tree::Glyph(name, _, letter) => match name.chars().next() {
                Some(c) if name.len() == 1 && c.is_ascii_digit() => {
                    let _ = write!(self.out, "<mn>{c}</mn>");
                }
                Some(c) if *letter && c != '\\' => {
                    let _ = write!(self.out, "<mi>{c}</mi>");
                }
                _ => self.operator(name),
            },
            Tree::Text(text) => {
                let _ = write!(self.out, "<mtext>{}</mtext>", words(text));
            }
            Tree::Gap('^') => self.put("<mtext>&ThinSpace;</mtext>"),
            Tree::Gap(_) => self.put("<mtext>&ensp;</mtext>"),
            Tree::Room(_) => (),
            Tree::Typed(_, tree) | Tree::Centered(tree) | Tree::Mark(tree) | Tree::Lineup(tree) => {
                self.tree(tree);
            }
            Tree::Sqrt(tree) => self.wrapped("msqrt", &[tree]),
            Tree::Over(top, bottom, _) => self.wrapped("mfrac", &[top, bottom]),
            Tree::Script { base, sub, sup } => match (sub, sup) {
                (Some(sub), Some(sup)) => self.wrapped("msubsup", &[base, sub, sup]),
                (Some(sub), None) => self.wrapped("msub", &[base, sub]),
                (None, Some(sup)) => self.wrapped("msup", &[base, sup]),
                (None, None) => self.tree(base),
            },
            Tree::Limits { base, from, to } => match (from, to) {
                (Some(from), Some(to)) => self.wrapped("munderover", &[base, from, to]),
                (Some(from), None) => self.wrapped("munder", &[base, from]),
                (None, Some(to)) => self.wrapped("mover", &[base, to]),
                (None, None) => self.tree(base),
            },
            Tree::Delimited { left, right, inner } => {
                let side = |of: &mut Self, name: &Option<String>| match name.as_deref() {
                    None => (),
                    Some("floor") if name == left => of.operator(r"\[lf]"),
                    Some("floor") => of.operator(r"\[rf]"),
                    Some("ceiling") if name == left => of.operator(r"\[lc]"),
                    Some("ceiling") => of.operator(r"\[rc]"),
                    Some(name) => of.operator(name),
                };
                self.put("<mrow>");
                side(self, left);
                self.tree(inner);
                match right.as_deref() {
                    Some("floor") => self.operator(r"\[rf]"),
                    Some("ceiling") => self.operator(r"\[rc]"),
                    _ => side(self, right),
                }
                self.put("</mrow>");
            }
            Tree::Pile(column) => {
                let _ = write!(self.out, "<mtable {}>", align(column.align));
                for row in &column.rows {
                    self.put("<mtr>");
                    self.cell(Some(row), "");
                    self.put("</mtr>");
                }
                self.put("</mtable>");
            }
            Tree::Matrix(columns) => {
                let rows = columns.iter().map(|c| c.rows.len()).max().unwrap_or(0);
                self.put("<mtable>");
                for row in 0..rows {
                    self.put("<mtr>");
                    for column in columns {
                        let align = format!(" {}", align(column.align));
                        self.cell(column.rows.get(row), &align);
                    }
                    self.put("</mtr>");
                }
                self.put("</mtable>");
            }
            Tree::Bar(base) => {
                let accent = super::typeset::single(base);
                let _ = write!(self.out, "<mover accent='{accent}'>");
                self.tree(base);
                self.put("<mo>&macr;</mo></mover>");
            }
            Tree::Under(base) => {
                let accent = super::typeset::single(base);
                let _ = write!(self.out, "<munder accent='{accent}'>");
                self.tree(base);
                self.put("<mo>&lowbar;</mo></munder>");
            }
            Tree::Accent(base, accent) => {
                // What raises an accent for a typesetter says nothing here.
                let accent = match &**accent {
                    Tree::List(list) => match &list[..] {
                        [Tree::Moved(_, accent)] => accent,
                        _ => accent,
                    },
                    _ => accent,
                };
                self.wrapped("mover accent='true'", &[base, accent]);
            }
            Tree::Below(base, accent) => {
                let accent = match &**accent {
                    Tree::List(list) => match &list[..] {
                        [Tree::Moved(_, accent)] => accent,
                        _ => accent,
                    },
                    _ => accent,
                };
                self.wrapped("munder accent='true'", &[base, accent]);
            }
            Tree::Prime(base) => {
                self.tree(base);
                self.put("<mo>&prime;</mo>");
            }
            Tree::Fat(base) => self.wrapped("mstyle mathvariant='double-struck'", &[base]),
            Tree::Big(base) => self.wrapped("mstyle mathsize='big'", &[base]),
            Tree::Font([letters, _], base) => {
                let fonts = &self.state.fonts;
                let style = match letters.as_deref() {
                    Some("B" | "3") => "bold",
                    Some("BI" | "4") => "bold-italic",
                    Some(font) if font == fonts[2] => "bold",
                    Some("I" | "2") => "italic",
                    Some(font) if font == fonts[0] => "italic",
                    _ => "normal",
                };
                self.wrapped(&format!("mstyle mathvariant='{style}'"), &[base]);
            }
            Tree::Size(size, base) => {
                if matches!(size.as_str(), "+5" | "+8") {
                    return self.wrapped("mstyle mathsize='big'", &[base]);
                }
                self.wrapped(&format!("mstyle mathsize='{}'", escaped(size)), &[base]);
            }
            Tree::Moved([h, v], base) => {
                let em = |n: &i64| format!("{:.2}em", *n as f64 / 100.0);
                let element = format!("mpadded lspace='{}' voffset='{}'", em(h), em(v));
                self.wrapped(&element, &[base]);
            }
            Tree::Special(_, base) => self.tree(base),
        }
    }
}

pub fn write(state: &State, tree: &Tree) -> String {
    let mut writer = Writer {
        state,
        out: String::from("<math>"),
    };
    writer.tree(tree);
    writer.out + "</math>"
}
