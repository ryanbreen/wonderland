//! The fonts of the ps and pdf devices: the sizes of their glyphs and the
//! kerning of pairs, from data/faces.txt, which says where they come from.
use std::{collections::HashMap, sync::OnceLock};

const DATA: &str = include_str!("../../data/faces.txt");

/// A glyph's measures in tenths of a thousandth of an em.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Metric {
    pub width: i64,
    pub height: i64,
    pub depth: i64,
    pub italic: i64,
    pub left_italic: i64,
    pub subscript: i64,
    /// Whether it has corrections at all, and so a skew.
    pub leans: bool,
}

/// Bits of the register `ct`.
pub(crate) const DESCENDS: i64 = 1;
pub(crate) const ASCENDS: i64 = 2;

#[derive(Debug, Default)]
pub(crate) struct Face {
    pub name: &'static str,
    /// The width of a space in thousandths of an em.
    pub space: i64,
    /// An accent goes this many times the height of a glyph to the right.
    pub slope: f64,
    /// From where a glyph ascends, and where it descends.
    ascender: i64,
    descender: i64,
    metrics: Vec<Option<Metric>>,
    kerns: HashMap<(u16, u16), i64>,
    codes: HashMap<u32, Metric>,
}

/// A glyph that no list of names has.
pub(crate) const NAMELESS: u16 = u16::MAX;

/// The scale of the measures.
const SCALE: i64 = 10_000;

fn tenths(word: &str) -> i64 {
    match word.split_once('.') {
        Some((whole, tenth)) => {
            let sign = if whole.starts_with('-') { -1 } else { 1 };
            whole.parse::<i64>().unwrap_or(0) * 10 + sign * tenth.parse::<i64>().unwrap_or(0)
        }
        None => word.parse::<i64>().unwrap_or(0) * 10,
    }
}

fn metric(words: &str) -> Metric {
    let mut numbers = words.split(',').map(tenths);
    let mut next = || numbers.next();
    let (width, height, depth) = (next(), next(), next());
    let italic = next();
    Metric {
        width: width.unwrap_or(0),
        height: height.unwrap_or(0),
        depth: -depth.unwrap_or(0),
        italic: italic.unwrap_or(0),
        left_italic: next().unwrap_or(0),
        subscript: next().unwrap_or(0),
        leans: italic.is_some(),
    }
}

struct Library {
    names: HashMap<&'static str, u16>,
    /// The glyphs by their codes in every font for text.
    codes: HashMap<u32, u16>,
    faces: Vec<Face>,
}

fn library() -> &'static Library {
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let mut names = HashMap::new();
        let mut faces: Vec<Face> = Vec::new();
        let mut codes = HashMap::new();
        let mut at = 0;
        for line in DATA.lines() {
            let mut words = line.split(' ');
            match words.next() {
                Some("N") => names.extend(words.zip(0..)),
                Some("F") => {
                    let name = words.next().unwrap_or_default();
                    let mut number = || {
                        let word = words.next();
                        word.and_then(|w| w.parse::<f64>().ok()).unwrap_or(0.0)
                    };
                    let known = faces.iter().position(|f| f.name == name);
                    at = known.unwrap_or_else(|| {
                        faces.push(Face {
                            name,
                            space: number() as i64,
                            slope: number(),
                            ascender: number() as i64 * 10,
                            descender: number() as i64 * 10,
                            ..Face::default()
                        });
                        faces.len() - 1
                    });
                }
                Some("G") => {
                    faces[at].metrics = words.map(|w| (w != "-").then(|| metric(w))).collect();
                }
                Some("K") => {
                    let left = words.next().and_then(|name| names.get(name));
                    let left = left.copied().unwrap_or(NAMELESS);
                    while let (Some(right), Some(by)) = (words.next(), words.next()) {
                        let right = names.get(right).copied().unwrap_or(NAMELESS);
                        faces[at].kerns.insert((left, right), tenths(by));
                    }
                }
                // The kerning is that of an earlier font.
                Some("L") => {
                    let name = words.next().unwrap_or_default();
                    if let Some(from) = faces.iter().find(|f| f.name == name) {
                        faces[at].kerns = from.kerns.clone();
                    }
                }
                Some("E") => {
                    codes = words
                        .filter_map(|w| {
                            let (code, name) = w.split_once(',')?;
                            Some((code.parse().ok()?, *names.get(name)?))
                        })
                        .collect();
                }
                Some("C") => {
                    faces[at].codes = words
                        .filter_map(|w| {
                            let (code, rest) = w.split_once(',')?;
                            Some((code.parse().ok()?, metric(rest)))
                        })
                        .collect();
                }
                _ => (),
            }
        }
        Library {
            names,
            codes,
            faces,
        }
    })
}

/// The number of a glyph's name.
pub(crate) fn glyph_named(name: &str) -> Option<u16> {
    let name = if name == "barex" { "braceex" } else { name };
    library().names.get(name).copied()
}

/// The glyphs of the fonts for text by their places.
pub(crate) fn codes() -> Vec<(u32, &'static str)> {
    let library = library();
    let mut names: HashMap<u16, &str> = HashMap::new();
    for (name, id) in &library.names {
        names.insert(*id, name);
    }
    let codes = library.codes.iter();
    codes
        .filter_map(|(code, id)| Some((*code, *names.get(id)?)))
        .collect()
}

pub(crate) fn code_of(name: &str) -> Option<u8> {
    static PLACES: OnceLock<HashMap<u16, u8>> = OnceLock::new();
    let places = PLACES.get_or_init(|| {
        let codes = library().codes.iter();
        codes.map(|(code, id)| (*id, *code as u8)).collect()
    });
    places.get(&glyph_named(name)?).copied()
}

/// The number of a font.
pub(crate) fn find(name: &str) -> Option<u16> {
    let faces = &library().faces;
    faces.iter().position(|f| f.name == name).map(|i| i as u16)
}

pub(crate) fn face(number: u16) -> &'static Face {
    &library().faces[number as usize]
}

impl Face {
    pub fn metric(&self, glyph: u16) -> Option<Metric> {
        *self.metrics.get(glyph as usize)?
    }

    /// The glyph at a place in the font (`\N`).
    pub fn at(&self, code: u32) -> Option<Metric> {
        if self.codes.is_empty() {
            return self.metric(*library().codes.get(&code)?);
        }
        self.codes.get(&code).copied()
    }

    /// Whether a glyph ascends and descends.
    pub fn kind(&self, metric: Metric) -> i64 {
        let up = metric.height >= self.ascender;
        let down = metric.depth >= self.descender;
        i64::from(up) * ASCENDS + i64::from(down) * DESCENDS
    }

    /// How much closer or further the second of two glyphs stands.
    pub fn kern(&self, left: u16, right: u16) -> i64 {
        self.kerns.get(&(left, right)).copied().unwrap_or(0)
    }

    /// A font whose glyphs text in any other font can use.
    pub fn special(&self) -> bool {
        matches!(self.name, "S" | "SS" | "ZD" | "ZDR")
    }
}

/// A measure of a font at a size in basic units.
pub(crate) fn scaled(measure: i64, size: i64) -> i64 {
    let product = measure * size;
    if product < 0 {
        -((-product + SCALE / 2) / SCALE)
    } else {
        (product + SCALE / 2) / SCALE
    }
}

/// The fonts that a typesetter has at its positions, after the four styles.
pub(crate) const PS: &[&str] = &[
    "TR", "CR", "CI", "CB", "CBI", "SS", "S", "ZD", "ZDR", "AB", "ABI", "AI", "AR", "BMB", "BMBI",
    "BMI", "BMR", "HB", "HBI", "HI", "HR", "HNB", "HNBI", "HNI", "HNR", "NB", "NBI", "NI", "NR",
    "PB", "PBI", "PI", "PR", "TB", "TBI", "TI",
];
pub(crate) const PDF: &[&str] = &[
    "TR", "CR", "CI", "CB", "CBI", "AB", "S", "ZD", "ABI", "AI", "AR", "BMB", "BMBI", "BMI", "BMR",
    "HB", "HBI", "HI", "HR", "HNB", "HNBI", "HNI", "HNR", "NB", "NBI", "NI", "NR", "PB", "PBI",
    "PI", "PR", "TB", "TBI", "TI",
];
