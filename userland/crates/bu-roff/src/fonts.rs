//! The measures of a typesetter's fonts, for the drivers that print with them.
use crate::troff::faces;

/// The name that the fonts have for a character.
fn known(glyph: &str) -> &str {
    match glyph {
        "'" => "cq",
        "\"" => "dq",
        "\\" => "rs",
        "-" => "hy",
        name => name,
    }
}

/// The width of a glyph in ten thousandths of an em, when the font has it.
pub fn width(font: &str, glyph: &str) -> Option<i64> {
    let face = faces::face(faces::find(font)?);
    let id = faces::glyph_named(known(glyph))?;
    Some(face.metric(id)?.width)
}

/// The width of the glyph at a place in the font.
pub fn width_at(font: &str, code: u32) -> Option<i64> {
    Some(faces::face(faces::find(font)?).at(code)?.width)
}

/// How far a glyph reaches above and below the baseline.
pub fn reach(font: &str, glyph: &str) -> Option<[i64; 2]> {
    let face = faces::face(faces::find(font)?);
    let metric = face.metric(faces::glyph_named(glyph)?)?;
    Some([metric.height, metric.depth])
}

pub fn exists(font: &str) -> bool {
    faces::find(font).is_some()
}

/// The glyphs of a font for text by their places in it.
pub fn codes() -> Vec<(u32, &'static str)> {
    let mut codes = faces::codes();
    codes.sort_unstable();
    codes
}

/// The place of a glyph in the fonts for text.
pub fn code_of(glyph: &str) -> Option<u8> {
    faces::code_of(known(glyph))
}

/// A measure of ten thousandths of an em at a size in basic units.
pub fn scaled(measure: i64, size: i64) -> i64 {
    faces::scaled(measure, size)
}
