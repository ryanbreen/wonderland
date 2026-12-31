//! Characters that a typesetter's fonts lack, drawn from what they have. The
//! shapes are those of the reference's output.
use super::{faces::scaled, input::text, look::Mount, Node, Troff};
use crate::glyphs::GLYPHS;
use std::{collections::HashMap, sync::OnceLock};

/// Names, and the text that takes their place.
const DEFINED: &[(&str, &str)] = &[
    ("ru", r"\D'l .5m 0'"),
    ("ul", r"\v'.25m'\D'l .5m 0'\v'-.25m'"),
    ("rn", r"\v'-.75m'\D'l .5m 0'\v'.75m'"),
    ("br", r"\v'.25m'\D'l 0 -1m'\v'.75m'"),
    ("or", r"\h'.1m'\D'l 0 -.675m'\h'.1m'\v'.675m'"),
    ("ci", r"\h'.05m'\v'-.25m'\D'c .5m'\h'.05m'\v'.25m'"),
    (
        "sq",
        r"\h'.05m'\D'l .5m 0'\D'l 0 -.5m'\D'l -.5m 0'\D'l 0 .5m'\h'.55m'",
    ),
    ("va", r"\o'\[ua]\[da]'"),
    ("ff", "ff"),
    ("Fi", r"f\[fi]"),
    ("Fl", r"f\[fl]"),
    ("IJ", "IJ"),
    ("ij", "ij"),
    (
        "18",
        r"\v'-.28m'\s[\n[.ps]u*6u/10u]1\s0\v'.28m'\[f/]\s[\n[.ps]u*6u/10u]8\s0",
    ),
    (
        "38",
        r"\v'-.28m'\s[\n[.ps]u*6u/10u]3\s0\v'.28m'\[f/]\s[\n[.ps]u*6u/10u]8\s0",
    ),
    (
        "58",
        r"\v'-.28m'\s[\n[.ps]u*6u/10u]5\s0\v'.28m'\[f/]\s[\n[.ps]u*6u/10u]8\s0",
    ),
    (
        "78",
        r"\v'-.28m'\s[\n[.ps]u*6u/10u]7\s0\v'.28m'\[f/]\s[\n[.ps]u*6u/10u]8\s0",
    ),
    ("<<", r"<\h'-.2m'<"),
    (">>", r">\h'-.2m'>"),
    ("ne", r"\Z'\h'.13m'\v'.07m'\fR/\fP'\[==]"),
    ("|=", r"\v'.075m'\z\[mi]\v'-.15m'\[ap]\v'.075m'"),
    ("nc", r"\Z'\h'.15m'\v'.1m'\fR/\fP'\[sp]"),
    ("hbar", r"\Z'\h'.05m'\v'-.53m'\D'l .3m 0''\fIh\fP"),
    ("-h", r"\Z'\h'.05m'\v'-.53m'\D'l .3m 0''\fIh\fP"),
    ("u0130", r"\*[.accent I a.]"),
    ("u2016", r"\[ba]\[ba]"),
    (
        "u2017",
        r"\v'.25m'\D'l .5m 0'\h'-.5m'\v'.1m'\D'l .5m 0'\v'-.35m'",
    ),
    ("u2025", r".\|."),
    ("u203D", r"\o'?!'"),
    ("eu", r"\f[EURO]\N'0'\fP"),
    ("radicalex", r"\h'-\w'\[sr]'u'\[radicalex]\h'\w'\[sr]'u'"),
    ("sqrtex", r"\[radicalex]"),
];

/// The marks of groff_char(7) by the characters that combine.
fn mark(accent: char) -> Option<&'static str> {
    Some(match accent {
        '\u{300}' => "ga",
        '\u{301}' => "aa",
        '\u{302}' => "a^",
        '\u{303}' => "a~",
        '\u{304}' => "a-",
        '\u{306}' => "ab",
        '\u{307}' => "a.",
        '\u{308}' => "ad",
        '\u{30a}' => "ao",
        '\u{30b}' => "a\"",
        '\u{30c}' => "ah",
        '\u{327}' => "ac",
        '\u{328}' => "ho",
        _ => return None,
    })
}

/// Letters of European alphabets with the marks that they are made of.
const LETTERS: &str = "\
A\u{304}Ā a\u{304}ā A\u{306}Ă a\u{306}ă A\u{328}Ą a\u{328}ą C\u{301}Ć c\u{301}ć C\u{302}Ĉ c\u{302}ĉ \
C\u{307}Ċ c\u{307}ċ C\u{30c}Č c\u{30c}č D\u{30c}Ď E\u{304}Ē e\u{304}ē E\u{306}Ĕ e\u{306}ĕ E\u{307}Ė \
e\u{307}ė E\u{328}Ę e\u{328}ę E\u{30c}Ě e\u{30c}ě G\u{302}Ĝ g\u{302}ĝ G\u{306}Ğ g\u{306}ğ G\u{307}Ġ \
g\u{307}ġ G\u{327}Ģ H\u{302}Ĥ h\u{302}ĥ I\u{303}Ĩ I\u{304}Ī I\u{306}Ĭ I\u{328}Į i\u{328}į I\u{307}İ \
J\u{302}Ĵ K\u{327}Ķ k\u{327}ķ L\u{301}Ĺ l\u{301}ĺ L\u{327}Ļ l\u{327}ļ N\u{301}Ń n\u{301}ń N\u{327}Ņ \
n\u{327}ņ N\u{30c}Ň n\u{30c}ň O\u{304}Ō o\u{304}ō O\u{306}Ŏ o\u{306}ŏ O\u{30b}Ő o\u{30b}ő R\u{301}Ŕ \
r\u{301}ŕ R\u{327}Ŗ r\u{327}ŗ R\u{30c}Ř r\u{30c}ř S\u{301}Ś s\u{301}ś S\u{302}Ŝ s\u{302}ŝ S\u{327}Ş \
s\u{327}ş T\u{327}Ţ t\u{327}ţ T\u{30c}Ť U\u{303}Ũ u\u{303}ũ U\u{304}Ū u\u{304}ū U\u{306}Ŭ u\u{306}ŭ \
U\u{30a}Ů u\u{30a}ů U\u{30b}Ű u\u{30b}ű U\u{328}Ų u\u{328}ų W\u{302}Ŵ w\u{302}ŵ Y\u{302}Ŷ y\u{302}ŷ \
Z\u{301}Ź z\u{301}ź Z\u{307}Ż z\u{307}ż E\u{303}Ẽ e\u{303}ẽ Y\u{303}Ỹ y\u{303}ỹ Y\u{300}Ỳ y\u{300}ỳ";

fn letters() -> &'static HashMap<char, (char, char)> {
    static MAP: OnceLock<HashMap<char, (char, char)>> = OnceLock::new();
    MAP.get_or_init(|| {
        LETTERS
            .split(' ')
            .filter_map(|entry| {
                let mut chars = entry.chars();
                let (base, accent, whole) = (chars.next()?, chars.next()?, chars.next()?);
                Some((whole, (base, accent)))
            })
            .collect()
    })
}

fn number(name: &str) -> Option<char> {
    let digits = name.strip_prefix('u').filter(|d| d.len() >= 4)?;
    char::from_u32(u32::from_str_radix(digits, 16).ok()?)
}

impl Troff<'_> {
    /// What a special character is in Unicode, as the utf8 device has it.
    pub(crate) fn unicode(&self, name: &str) -> Option<String> {
        Self::lookup_in(super::Device::Utf8, name)
    }

    /// The name that the fonts have for a glyph given by its code, or by a letter
    /// and its marks.
    pub(crate) fn canonical(&self, name: &str) -> Option<String> {
        static NAMES: OnceLock<HashMap<&str, &str>> = OnceLock::new();
        let names = NAMES.get_or_init(|| {
            let mut names = HashMap::new();
            for &(name, utf8, ..) in GLYPHS {
                if name != "eu" && super::faces::glyph_named(name).is_some() {
                    names.entry(utf8).or_insert(name);
                }
            }
            names
        });
        if name.chars().count() == 1 || DEFINED.iter().any(|(n, _)| *n == name) {
            return Some(name.to_owned());
        }
        let text = self.unicode(name)?;
        if let Some(name) = names.get(text.as_str()) {
            return Some((*name).to_owned());
        }
        if text.len() == 1 {
            return Some(text);
        }
        let mut chars = text.chars();
        let (first, second) = (chars.next()?, chars.next());
        match second {
            None => {
                let row = GLYPHS.iter().find(|row| row.1 == text);
                let defined = row.filter(|row| DEFINED.iter().any(|(n, _)| *n == row.0));
                Some(defined.map_or(format!("u{:04X}", first as u32), |row| row.0.to_owned()))
            }
            Some(_) => {
                let codes: Vec<String> =
                    text.chars().map(|c| format!("{:04X}", c as u32)).collect();
                Some(format!("u{}", codes.join("_")))
            }
        }
    }

    /// A character made of others.
    pub(crate) fn composed(&mut self, name: &str) -> Option<Vec<Node>> {
        // The radical's top is a glyph of the symbol font, over a radical before it.
        if name == "radicalex" && matches!(self.face_at(self.env.face).name, "S") {
            return None;
        }
        if name == "radicalex" {
            let glyph = self.symbol(name)?;
            let back = self.symbol("sr")?.width();
            return Some(vec![Node::Motion(-back), glyph, Node::Motion(back)]);
        }
        if self.settings.device == super::Device::Pdf {
            // This device has no slanted symbols, and no hand that points left.
            if name == "lh" {
                let turn = Node::Special("pdf: xrev".into(), self.env.style());
                let hand = self.typeset("rh")?;
                return Some(vec![turn.clone(), hand, turn]);
            }
            let slanted = super::faces::find("SS").map(super::faces::face);
            let id = super::faces::glyph_named(name);
            if slanted
                .zip(id)
                .and_then(|(face, id)| face.metric(id))
                .is_some()
            {
                let slant = std::mem::replace(&mut self.env.slant, 16);
                let node = self.symbol(name);
                self.env.slant = slant;
                return Some(vec![node?]);
            }
        }
        match name {
            "u0106" => return self.marked("C", "aa"),
            "u0107" => return self.marked("c", "aa"),
            "u011E" => return self.marked("G", "ab"),
            "u011F" => return self.marked("g", "ab"),
            "u0130" => return self.marked("I", "a."),
            "u015E" => return Some(self.over_of("S", "ac")),
            "u015F" => return Some(self.over_of("s", "ac")),
            "u00A0" => return Some(vec![]),
            "u226A" => return self.composed("<<"),
            "u226B" => return self.composed(">>"),
            _ => (),
        }
        if let Some(c @ '\u{2160}'..='\u{217f}') = number(name) {
            const NUMERALS: [&str; 16] = [
                "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII", "L", "C",
                "D", "M",
            ];
            let at = c as usize - 0x2160;
            let mut letters = NUMERALS[at % 16].to_owned();
            if at >= 16 {
                letters = letters.to_lowercase();
            }
            return Some(self.defined(&text(&letters)));
        }
        let (_, definition) = DEFINED.iter().find(|(n, _)| *n == name)?;
        Some(self.defined(&text(definition)))
    }

    /// A glyph of the symbol font.
    fn symbol(&mut self, name: &str) -> Option<Node> {
        let at = self
            .mounts
            .iter()
            .position(|m| matches!(m, Some(Mount::Face(n, _)) if **n == *"S"))?;
        let face = std::mem::replace(&mut self.env.face, super::Font(at as u16));
        let node = self.typeset(name);
        self.env.face = face;
        node
    }

    fn over_of(&mut self, base: &str, mark: &str) -> Vec<Node> {
        let nodes = [base, mark].map(|name| self.typeset(name));
        vec![Node::over(nodes.into_iter().flatten().collect())]
    }

    /// A letter with a mark in the middle above it.
    fn marked(&mut self, base: &str, mark: &str) -> Option<Vec<Node>> {
        let (base, mark) = (self.typeset(base)?, self.typeset(mark)?);
        let Node::Glyph(glyph) = &base else {
            return None;
        };
        let height = self.metric_of(glyph).height;
        let low = super::faces::glyph_named("x");
        let low = low.and_then(|x| self.face_at(glyph.style.font).metric(x));
        let up = scaled(height - low.map_or(0, |m| m.height), self.em());
        let (wide, narrow) = (base.width(), mark.width());
        let side = (wide - narrow) / 2;
        Some(vec![
            base,
            Node::Motion(side - wide),
            Node::Raise(up),
            mark,
            Node::Motion(wide - side - narrow),
            Node::Raise(-up),
        ])
    }

    /// A letter with marks that no font has as one glyph.
    pub(crate) fn accented(&mut self, name: &str) -> Option<Vec<Node>> {
        let codes = name.strip_prefix('u')?;
        let mut chars: Vec<char> = codes
            .split('_')
            .map(|code| number(&format!("u{code}")))
            .collect::<Option<_>>()?;
        if let [whole] = chars[..] {
            let &(base, accent) = letters().get(&whole)?;
            chars = vec![base, accent];
        }
        let (&base, marks) = chars.split_first().filter(|(_, marks)| !marks.is_empty())?;
        let mut nodes = Vec::new();
        for &accent in marks {
            nodes.push(Node::Zero(vec![self.typeset(mark(accent)?)?]));
        }
        nodes.push(self.typeset_char(base)?);
        Some(nodes)
    }
}
