//! gropdf(1): the formatter's output as a PDF.
mod file;
mod import;
mod mark;
#[cfg(test)]
mod tests;

use crate::{
    names,
    output::{
        self, angles, curves, decimal, Color, Converted, Driver, Figure, Fonts, Input, State,
    },
    source,
};
use bu_opt::{Arg::*, Spec};
use bu_roff::{clock::Clock, fonts, paper, Reach};
use file::Objects;
use mark::{Entries, Value};
use std::{env, ffi::OsString, fmt::Write as _, path::PathBuf, process::ExitCode};

const NAME: &str = "gropdf";
pub(crate) const SYNOPSIS: &str = "\
usage: gropdf [-dels] [-I FOLDER] [-p PAPER] [-u[MAP]] [FILE...]
usage: gropdf {-v | --version}
usage: gropdf --help
";
const HELP: &str = "
Turn the output of troff -T pdf in each FILE, or standard input, into a PDF.

  -d                  leave the PDF uncompressed, to read it
  -I FOLDER           look for pictures in FOLDER before the current one
  -l                  the pages are wider than high
  -p PAPER            the paper, such as letter, a4, or a height and a width: 11i,8.5i
  -s                  say in a comment at the end how many pages there are
  -u[MAP]             take the characters of the glyphs from the CMap in the file MAP, or
                      say nothing about them
  -e, -F FOLDER, -y FOUNDRY
                      ignored: fonts are named, and never put into the PDF
  -v, --version       show the version and exit
      --help          show this help and exit
";
pub(crate) const OPTIONS: &[Spec] = &[
    Spec::short_only("d", 'd'),
    Spec::short_only("e", 'e'),
    Spec::short_value("F", 'F'),
    Spec::short_value("I", 'I'),
    Spec::short_only("l", 'l'),
    Spec::short_value("p", 'p'),
    Spec::short_only("s", 's'),
    Spec::new("u", Some('u'), Optional),
    Spec::short_value("y", 'y'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
];

/// Which characters the glyphs stand for, so that text can be found and copied.
#[derive(Clone, Debug, Default)]
pub enum Characters {
    #[default]
    Ours,
    None,
    Given(Vec<u8>),
}

/// How to write the document.
#[derive(Clone, Debug)]
pub struct Plan {
    pub plain: bool,
    pub landscape: bool,
    pub statistics: bool,
    /// Height and width in points.
    pub paper: [f64; 2],
    pub characters: Characters,
    pub folders: Vec<PathBuf>,
    /// The files that the document may name. One of a stranger's has few marks.
    pub reach: Reach,
    /// A mark may start a program.
    pub unsafer: bool,
    /// Make one page of each, and not a slide of each of its parts.
    pub whole: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            plain: false,
            landscape: false,
            statistics: false,
            paper: paper::usual(),
            characters: Characters::Ours,
            folders: vec![],
            reach: Reach::Any,
            unsafer: false,
            whole: false,
        }
    }
}

/// The place in our encoding for a glyph that the usual one has no place for.
const ELLIPSIS: u8 = 127;
/// How thick lines are, in thousandths of an em.
const RULE: i64 = 40;

/// A font, and how it is set.
#[derive(Clone, Debug, Default, PartialEq)]
struct Type {
    font: usize,
    size: i64,
    height: i64,
    slant: i64,
    reversed: bool,
}

#[derive(Debug, Default)]
struct Run {
    /// Strings, and the distances between them in points.
    pieces: Vec<Result<Vec<u8>, f64>>,
    h: i64,
    v: i64,
    /// Where the pen is after the last glyph, in points.
    at: f64,
}

#[derive(Clone, Debug, Default)]
struct Page {
    /// The number of its object.
    object: usize,
    paper: [f64; 2],
    /// Boxes behind the text, and what is on the page. Characters stand for bytes.
    back: String,
    content: String,
    /// The numbers of its annotations.
    notes: Vec<usize>,
    name: Option<String>,
    transition: String,
    /// More entries of its dictionary.
    more: String,
    /// The part that only one slide shows.
    once: Option<[usize; 2]>,
}

/// A text that leads somewhere when it is clicked.
#[derive(Clone, Debug)]
struct Spot {
    top: f64,
    bottom: f64,
    /// How far it reaches around the text.
    lead: f64,
    entries: Entries,
    suspended: bool,
    /// Where the part on this line begins and ends, and the line.
    span: Option<[i64; 3]>,
}

/// A box behind the text.
#[derive(Clone, Debug)]
struct Backdrop {
    page: bool,
    fill: Option<Color>,
    stroke: Option<Color>,
    /// Left, top, right, and bottom, in points.
    corners: [f64; 4],
    weight: f64,
    /// Where it begins on this page.
    from: f64,
}

/// How one page follows another: mode, duration, dimension, motion, direction, scale,
/// and whether the area is opaque.
type Transition = [String; 7];

struct Bookmark {
    level: i64,
    open: bool,
    /// How many of the next ones are below it, when that is what the document says.
    below: Option<i64>,
    entries: String,
}

/// Turns the formatter's output into a PDF.
pub struct Gropdf {
    plan: Plan,
    unit: f64,
    objects: Objects,
    pages: Vec<Page>,
    page: Page,
    /// Where the next pages go, when that is not the end.
    place: Option<usize>,
    /// Where they go after this page.
    later: Option<Option<usize>>,
    /// The groff names of the fonts that were used.
    used: Vec<String>,
    run: Run,
    in_text: bool,
    face: Type,
    ink: [Option<Color>; 2],
    thickness: Option<i64>,
    /// How often the graphics state was saved on this page.
    saved: usize,
    invisible: bool,
    reversed: bool,
    spot: Option<Spot>,
    backdrops: Vec<Backdrop>,
    transitions: [Transition; 2],
    marks: Vec<Bookmark>,
    /// Places by name, and where they are.
    places: Vec<(String, String)>,
    info: Entries,
    catalog: String,
    pictures: Vec<(String, usize)>,
    errors: Vec<String>,
}

/// The operator that sets a color for lines or for areas.
fn paint(color: Color, lines: bool) -> String {
    let part = |p: u16| decimal(f64::from(p) / 65535.0);
    let (parts, name) = match color {
        Color::Usual => (vec![0], "g"),
        Color::Gray(p) => (vec![p], "g"),
        Color::Rgb(parts) => (parts.to_vec(), "rg"),
        Color::Cmy([c, m, y]) => (vec![c, m, y, 0], "k"),
        Color::Cmyk(parts) => (parts.to_vec(), "k"),
    };
    let mut words: Vec<String> = parts.into_iter().map(part).collect();
    words.push(if lines {
        name.to_uppercase()
    } else {
        name.into()
    });
    words.join(" ")
}

/// A length, in points when it says no unit.
fn length(word: &str, unit: f64) -> Option<f64> {
    let end = word.trim_end_matches(char::is_alphabetic).len();
    let (number, suffix) = word.split_at(end);
    let points = match suffix {
        "" | "p" => 1.0,
        "z" => 0.001,
        "u" => 1.0 / unit,
        "i" => 72.0,
        "c" => 72.0 / 2.54,
        "P" => 12.0,
        _ => return None,
    };
    let number: f64 = number.parse().ok()?;
    number.is_finite().then_some(number * points)
}

/// The curves of a part of an ellipse around a center, against the clock in degrees.
fn round(center: [f64; 2], radii: [f64; 2], start: f64, end: f64) -> (String, String) {
    let place = |x: f64, y: f64| {
        let (x, y) = (center[0] + x * radii[0], center[1] + y * radii[1]);
        format!("{} {}", decimal(x), decimal(y))
    };
    let count = ((end - start) / 90.0).ceil().max(1.0);
    let step = ((end - start) / count).to_radians();
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    let mut words = String::new();
    let mut angle = start.to_radians();
    for _ in 0..count as usize {
        let (s, c) = angle.sin_cos();
        angle += step;
        let (t, d) = angle.sin_cos();
        words += &format!(
            "{} {} {} c ",
            place(c - reach * s, s + reach * c),
            place(d + reach * t, t - reach * d),
            place(d, t)
        );
    }
    let (s, c) = start.to_radians().sin_cos();
    (place(c, s), words)
}

impl Gropdf {
    pub fn new(plan: Plan) -> Self {
        let paper = match plan.landscape {
            true => [plan.paper[1], plan.paper[0]],
            false => plan.paper,
        };
        let slide = ["R", "1", "H", "I", "0", "1.0", "false"].map(String::from);
        Self {
            plan,
            unit: 1000.0,
            objects: Objects::default(),
            pages: vec![],
            page: Page {
                paper,
                ..Page::default()
            },
            place: None,
            later: None,
            used: vec![],
            run: Run::default(),
            in_text: false,
            face: Type::default(),
            ink: [None; 2],
            thickness: None,
            saved: 0,
            invisible: false,
            reversed: false,
            spot: None,
            backdrops: vec![],
            transitions: [slide.clone(), slide],
            marks: vec![],
            places: vec![],
            info: vec![],
            catalog: String::new(),
            pictures: vec![],
            errors: vec![],
        }
    }

    fn high(&self) -> f64 {
        self.page.paper[0]
    }

    /// A place on the page, whose origin is at its lower left.
    fn at(&self, h: f64, v: f64) -> String {
        let (x, y) = (h / self.unit, self.high() - v / self.unit);
        format!("{} {}", decimal(x), decimal(y))
    }

    fn command(&mut self, words: &str) {
        if !words.is_empty() {
            self.page.content += words;
            self.page.content.push('\n');
        }
    }

    /// Add an operator that is not one of a text.
    fn graphics(&mut self, words: &str) {
        self.flush();
        if std::mem::take(&mut self.in_text) {
            self.command("ET");
            self.face = Type::default();
        }
        self.command(words);
    }

    fn colored(&mut self, color: Color, lines: bool) {
        if self.ink[usize::from(lines)] != Some(color) {
            self.flush();
            self.command(&paint(color, lines));
            self.ink[usize::from(lines)] = Some(color);
        }
    }

    /// How much narrower the font is than the one that is named.
    fn narrow(&self) -> f64 {
        let name = self.used.get(self.face.font).map_or("", |n| &**n);
        if name.starts_with("HN") {
            0.82
        } else {
            1.0
        }
    }

    /// Print the glyphs that wait.
    fn flush(&mut self) {
        let run = std::mem::take(&mut self.run);
        if run.pieces.is_empty() {
            return;
        }
        let size = self.face.size as f64 / 1000.0;
        let height = match self.face.height {
            0 => 1.0,
            height => height as f64 / self.face.size.max(1) as f64,
        };
        let special = self
            .used
            .get(self.face.font)
            .is_some_and(|name| name == "SS");
        let lean = (self.face.slant as f64).to_radians().tan() * height
            + if special { 0.277 * height } else { 0.0 };
        let wide = self.narrow() * if self.face.reversed { -1.0 } else { 1.0 };
        let mut place = format!(
            "{} 0 {} {} {} Tm ",
            decimal(wide),
            decimal(lean),
            decimal(height),
            self.at(run.h as f64, run.v as f64)
        );
        if let [Ok(text)] = &run.pieces[..] {
            place += &format!("{}Tj", file::quoted(text));
            return self.command(&place);
        }
        place.push('[');
        for piece in &run.pieces {
            place += &match piece {
                Ok(text) => file::quoted(text),
                Err(gap) => decimal(-gap * 1000.0 / size / wide),
            };
        }
        self.command(&(place + "]TJ"));
    }

    fn set_face(&mut self, face: Type) {
        if self.in_text && self.face == face {
            return;
        }
        self.flush();
        if !std::mem::replace(&mut self.in_text, true) {
            self.command("BT");
        }
        self.command(&format!(
            "/F{} {} Tf",
            face.font,
            decimal(face.size as f64 / 1000.0)
        ));
        self.face = face;
    }

    /// The number of a font of the document.
    fn number(&mut self, name: &str) -> usize {
        let known = self.used.iter().position(|n| n == name);
        known.unwrap_or_else(|| {
            self.used.push(name.to_owned());
            self.used.len() - 1
        })
    }

    /// The glyph for the euro, which the fonts of old readers lack.
    fn euro(&mut self, state: &State) {
        self.colored(state.stroke, true);
        let size = state.size as f64 / 1000.0;
        let x = state.h as f64 / self.unit;
        let y = self.high() - state.v as f64 / self.unit;
        let place = |h: f64, v: f64| format!("{} {}", decimal(x + h * size), decimal(y + v * size));
        let center = [x + 0.43 * size, y + 0.335 * size];
        let (start, curve) = round(center, [0.3 * size; 2], 50.0, 310.0);
        let words = format!(
            "q 0 J {} w {start} m {curve}S {} w {} m {} l {} m {} l S Q",
            decimal(0.09 * size),
            decimal(0.055 * size),
            place(0.02, 0.4),
            place(0.55, 0.4),
            place(0.02, 0.27),
            place(0.52, 0.27)
        );
        self.graphics(&words);
    }

    /// Print the glyph with a code of a font, and give its width.
    fn show(&mut self, state: &State, name: &str, code: u8, width: i64) -> i64 {
        // In points.
        let wide = width as f64 * state.size as f64 / 1e7;
        let em = (state.size as f64 * self.unit / 1000.0).round() as i64;
        let advance = fonts::scaled(width, em);
        if self.invisible || state.size <= 0 {
            return advance;
        }
        self.touch(state.h, state.h + advance, state.v);
        if name == "EURO" {
            self.euro(state);
            return advance;
        }
        let font = self.number(name);
        let reversed = (name == "ZDR") != self.reversed;
        self.set_face(Type {
            font,
            size: state.size,
            height: state.height,
            slant: state.slant,
            reversed,
        });
        self.colored(state.stroke, false);
        if reversed {
            self.flush();
            self.run.h = state.h + advance;
            self.run.v = state.v;
            self.run.pieces.push(Ok(vec![code]));
            self.flush();
            return advance;
        }
        let place = state.h as f64 / self.unit;
        let gap = place - self.run.at;
        if self.run.pieces.is_empty() || self.run.v != state.v || gap.abs() > 200.0 {
            self.flush();
            self.run.h = state.h;
            self.run.v = state.v;
            self.run.at = place;
        } else if gap.abs() > 0.02 {
            self.run.pieces.push(Err(gap));
            self.run.at += gap;
        }
        match self.run.pieces.last_mut() {
            Some(Ok(text)) => text.push(code),
            _ => self.run.pieces.push(Ok(vec![code])),
        }
        self.run.at += wide;
        advance
    }

    /// Get ready to draw lines.
    fn thick(&mut self, state: &State) {
        let thousandths = match state.thickness {
            -1 => state.size * RULE / 1000,
            n => (n as f64 / self.unit * 1000.0) as i64,
        };
        if self.thickness != Some(thousandths) {
            self.graphics(&format!("{} w", decimal(thousandths as f64 / 1000.0)));
            self.thickness = Some(thousandths);
        }
    }

    /// Nothing is known about how things are drawn.
    fn forget(&mut self) {
        self.face = Type::default();
        self.ink = [None; 2];
        self.thickness = None;
    }

    /// Text went from one place to another, which a link may be on.
    fn touch(&mut self, from: i64, to: i64, line: i64) {
        let Some(spot) = self.spot.as_mut().filter(|s| !s.suspended) else {
            return;
        };
        match &mut spot.span {
            Some([left, right, v]) if *v == line => {
                (*left, *right) = ((*left).min(from), (*right).max(to));
            }
            span => {
                let last = span.replace([from, to, line]);
                self.click(last);
            }
        }
    }

    /// Add the part of a link on one line.
    fn click(&mut self, span: Option<[i64; 3]>) {
        let (Some([left, right, v]), Some(spot)) = (span, self.spot.clone()) else {
            return;
        };
        let line = self.high() - v as f64 / self.unit;
        let corners = [
            left as f64 / self.unit - spot.lead,
            line + spot.bottom,
            right as f64 / self.unit + spot.lead,
            line + spot.top,
        ];
        self.annotate(&spot.entries, Some(corners));
    }

    /// The operand of `/View`, and its page: where on it, and how large.
    fn view(&self, view: Option<&Value>, page: usize) -> String {
        let mut parts = Vec::new();
        if let Some(Value::List(list)) = view {
            let kind = match list.first() {
                Some(Value::Name(kind)) => kind.as_str(),
                _ => "XYZ",
            };
            for (at, value) in list.iter().enumerate() {
                let up = matches!(
                    (kind, at),
                    ("FitH" | "FitBH", 1) | ("XYZ", 2) | ("FitR", 2 | 4)
                );
                parts.push(self.upward(value, up));
            }
        }
        if parts.is_empty() {
            parts.push("/Fit".into());
        }
        format!("[{page} 0 R {}]", parts.join(" "))
    }

    /// A number, which counts down from the page's top when it is in basic units.
    fn upward(&self, value: &Value, up: bool) -> String {
        match value {
            Value::Number(n, true) if up => decimal(self.high() + n / self.unit),
            Value::Number(n, true) => decimal(n / self.unit),
            other => other.written(),
        }
    }

    /// Where an entry of `pdfmark` leads, for a link, a bookmark, or the document.
    fn target(&self, entries: &Entries) -> String {
        let mut out = String::new();
        if let Some(action) = mark::get(entries, "Action") {
            let kept = |key: &str| {
                let value = mark::get(entries, key);
                value.map_or(String::new(), |v| mark::entry(key, v))
            };
            let action = match action {
                Value::Book(book) => {
                    let mut out = String::from("<<");
                    for (key, value) in book {
                        let key = if key == "Subtype" { "S" } else { key };
                        out += &mark::entry(key, value);
                    }
                    out + ">>"
                }
                Value::Name(name) if name == "Launch" => {
                    let file = mark::get(entries, "File").map_or("()".into(), Value::written);
                    format!("<</S/Launch/F {file}>>")
                }
                Value::Name(name) => {
                    format!("<</S{}{}{}>>", file::name(name), kept("URI"), kept("N"))
                }
                other => other.written(),
            };
            out += &format!("/A {action}");
        } else if let Some(name) = mark::get(entries, "Dest") {
            out += &format!("/Dest {}", name.written());
        } else if let Some(view) = mark::get(entries, "View") {
            let page = mark::get(entries, "Page").and_then(Value::number);
            let page = page.and_then(|n| self.pages.get((n as usize).checked_sub(1)?));
            let page = page.map_or(self.page.object, |page| page.object);
            out += &format!("/Dest {}", self.view(Some(view), page));
        }
        out
    }

    fn annotate(&mut self, entries: &Entries, corners: Option<[f64; 4]>) {
        let rect = match (corners, mark::get(entries, "Rect")) {
            (Some(corners), _) => {
                let list: Vec<_> = corners.iter().map(|n| decimal(*n)).collect();
                format!("[{}]", list.join(" "))
            }
            (None, Some(Value::List(list))) if list.len() == 4 => {
                let list = list.iter().enumerate();
                let list: Vec<_> = list.map(|(i, n)| self.upward(n, i % 2 == 1)).collect();
                format!("[{}]", list.join(" "))
            }
            _ => {
                self.errors
                    .push("error: a note has no place on the page".into());
                return;
            }
        };
        let mut body = format!("<</Type/Annot/Rect{rect}");
        for (key, value) in entries {
            let key = match key.as_str() {
                "Rect" | "Action" | "Dest" | "View" | "Page" | "URI" | "File" | "N" => continue,
                "Color" => "C",
                "Title" => "T",
                key => key,
            };
            body += &mark::entry(key, value);
        }
        if mark::get(entries, "Subtype").is_none() {
            body += "/Subtype/Text";
        }
        body += &self.target(entries);
        let note = self.objects.add(body + ">>");
        self.page.notes.push(note);
    }

    /// What a mark may say here, or none after a warning.
    fn allowed(&mut self, kind: &str, entries: Entries) -> Option<Entries> {
        let (allowed, why) = if self.plan.reach.is_strict() {
            let why = "the page may be a stranger's";
            (mark::harmless(kind, &entries), why)
        } else if !self.plan.unsafer && mark::is_active(&entries) {
            (None, "it can start a program, which needs groff's -U")
        } else {
            (Some(entries), "")
        };
        if allowed.is_none() {
            self.errors
                .push(format!("warning: a mark is left out: {why}"));
        }
        allowed
    }

    /// Do what a `pdfmark` says.
    fn mark(&mut self, text: &str) -> Result<(), String> {
        let (kind, entries) = mark::read(text)?;
        let Some(entries) = self.allowed(&kind, entries) else {
            return Ok(());
        };
        let number = |key: &str| mark::get(&entries, key).and_then(Value::number);
        match kind.as_str() {
            "OUT" => {
                let mut body = String::new();
                for (key, value) in &entries {
                    let key = match key.as_str() {
                        "Title" => "Title",
                        "Color" | "C" => "C",
                        "F" => "F",
                        _ => continue,
                    };
                    body += &mark::entry(key, value);
                }
                body += &self.target(&entries);
                let (level, below) = (number("Level"), number("Count"));
                self.marks.push(Bookmark {
                    level: level.map_or(1, |n| (n.abs() as i64).clamp(1, 50)),
                    open: level.or(below).unwrap_or(0.0) >= 0.0,
                    below: level.is_none().then(|| below.unwrap_or(0.0).abs() as i64),
                    entries: body,
                });
            }
            "ANN" => self.annotate(&entries, None),
            "DEST" => {
                let Some(Value::Name(name) | Value::Text(name)) = mark::get(&entries, "Dest")
                else {
                    return Err("a place has no name".into());
                };
                let place = self.view(mark::get(&entries, "View"), self.page.object);
                self.places.push((name.clone(), place));
            }
            "DOCINFO" => self.info.extend(entries),
            "DOCVIEW" => {
                let target = self.target(&entries);
                if let Some(place) = target.strip_prefix("/Dest").or(target.strip_prefix("/A")) {
                    self.catalog += &format!("/OpenAction {place}");
                }
                for (key, value) in &entries {
                    if !matches!(key.as_str(), "Action" | "Dest" | "View" | "Page" | "URI") {
                        self.catalog += &mark::entry(key, value);
                    }
                }
            }
            "PAGE" => {
                for (key, value) in &entries {
                    self.page.more += &mark::entry(key, value);
                }
            }
            _ => return Err(format!("'{kind}' is not known")),
        }
        Ok(())
    }

    /// `ps: exec`, of which what other programs of the kind need is known.
    fn exec(&mut self, state: &State, code: &str) {
        let code = code.trim();
        let words: Vec<&str> = code.split_whitespace().collect();
        if code.ends_with("pdfmark") {
            if let Err(what) = self.mark(code) {
                self.errors.push(format!("error: pdfmark: {what}"));
            }
            return;
        }
        match words[..] {
            ["gsave", "currentpoint", .., n, "rotate", _, _, _, _, "translate"] => {
                let Ok(n) = n.parse::<f64>() else {
                    return;
                };
                // Turned with the clock around this place.
                let (sin, cos) = (-n).to_radians().sin_cos();
                let x = state.h as f64 / self.unit;
                let y = self.high() - state.v as f64 / self.unit;
                let words = format!(
                    "q {cos:.6} {sin:.6} {:.6} {cos:.6} {} {} cm",
                    -sin,
                    decimal(x - x * cos + y * sin),
                    decimal(y - x * sin - y * cos)
                );
                self.graphics(&words);
                self.saved += 1;
            }
            ["grestore"] if self.saved > 0 => {
                self.graphics("Q");
                self.saved -= 1;
                self.forget();
            }
            [n @ ("0" | "1" | "2"), "setlinejoin"] => self.graphics(&format!("{n} j")),
            [n @ ("0" | "1" | "2"), "setlinecap"] => self.graphics(&format!("{n} J")),
            ["%%%%PAUSE"] => self.pause(true),
            ["%%%%BEGINONCE"] => {
                self.pause(false);
                self.graphics("");
                let at = self.page.content.len();
                self.page.once = Some([at, at]);
            }
            ["%%%%ENDONCE"] => {
                self.graphics("");
                self.forget();
                let end = self.page.content.len();
                if let Some(once) = &mut self.page.once {
                    once[1] = end;
                }
                if self.plan.whole {
                    self.drop_once();
                }
            }
            _ => (),
        }
    }

    fn drop_once(&mut self) {
        if let Some([start, end]) = self.page.once.take() {
            self.page.content.replace_range(start..end, "");
        }
    }

    /// Show the page as it is so far as a slide of its own.
    fn pause(&mut self, over: bool) {
        if self.plan.whole {
            return;
        }
        self.graphics("");
        self.forget();
        let mut shown = self.page.clone();
        for _ in 0..self.saved {
            shown.content += "Q\n";
        }
        self.keep(shown);
        self.page.object = self.objects.reserve();
        self.page.transition = self.transition(1);
        self.page.name = None;
        if over {
            self.drop_once();
        }
    }

    /// Put a page at its place among the others.
    fn keep(&mut self, page: Page) {
        match &mut self.place {
            Some(at) => {
                self.pages.insert((*at).min(self.pages.len()), page);
                *at += 1;
            }
            None => self.pages.push(page),
        }
    }

    fn transition(&self, kind: usize) -> String {
        let [mode, duration, dimension, motion, direction, scale, opaque] = &self.transitions[kind];
        if self.transitions[kind]
            .iter()
            .all(|word| word.chars().all(char::is_alphanumeric))
            && mode == "R"
            && duration == "1"
        {
            return String::new();
        }
        let mut out = format!("/Trans<</Type/Trans/S/{mode}/D {duration}");
        if matches!(mode.as_str(), "Split" | "Blinds") {
            out += &format!("/Dm/{dimension}");
        }
        if matches!(mode.as_str(), "Split" | "Box" | "Fly") {
            out += &format!("/M/{motion}");
        }
        if matches!(
            mode.as_str(),
            "Wipe" | "Glitter" | "Fly" | "Cover" | "Uncover" | "Push"
        ) {
            let name = if direction == "None" { "/" } else { " " };
            out += &format!("/Di{name}{direction}");
        }
        if mode == "Fly" {
            out += &format!("/SS {scale}/B {opaque}");
        }
        out + ">>"
    }

    /// `pdf: transition`
    fn change(&mut self, words: &[&str]) {
        let Some((kind, words)) = words.split_first() else {
            return;
        };
        let kind = usize::from(kind.eq_ignore_ascii_case("BLOCK"));
        for (old, word) in self.transitions[kind].iter_mut().zip(words) {
            // These words go into the PDF as they are.
            if *word != "." && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') {
                *old = (*word).to_owned();
            }
        }
    }

    /// Draw a box behind the text from where it began to `to`, in points from the top.
    fn backdrop(&mut self, at: usize, to: f64) {
        let shape = self.backdrops[at].clone();
        let [high, wide] = self.page.paper;
        let [left, _, right, _] = shape.corners;
        let area = if shape.page {
            [0.0, 0.0, wide, high]
        } else {
            [left, high - to, right - left, to - shape.from]
        };
        if area[3] <= 0.0 {
            return;
        }
        let mut words = String::from("q ");
        if let Some(color) = shape.fill {
            words += &paint(color, false);
            words.push(' ');
        }
        if let Some(color) = shape.stroke {
            words += &format!("{} {} w ", paint(color, true), decimal(shape.weight));
        }
        let area: Vec<_> = area.iter().map(|n| decimal(*n)).collect();
        words += &format!(
            "{} re {} Q\n",
            area.join(" "),
            match (shape.fill, shape.stroke) {
                (Some(_), Some(_)) => "B",
                (Some(_), None) => "f",
                _ => "S",
            }
        );
        if shape.page {
            self.page.back.insert_str(0, &words);
        } else {
            self.page.back += &words;
        }
    }

    /// `pdf: background`
    fn background(&mut self, state: &State, words: &[&str]) {
        let Some((kind, words)) = words.split_first() else {
            return;
        };
        let here = state.v as f64 / self.unit;
        let list: Vec<f64> = words.iter().map_while(|w| length(w, self.unit)).collect();
        let kind = kind.to_ascii_lowercase();
        if kind == "off" {
            if !self.backdrops.is_empty() {
                let last = self.backdrops.len() - 1;
                self.backdrop(last, here);
                self.backdrops.pop();
            }
            return;
        }
        let bottom = |n: f64| if n < 0.0 { self.high() + n } else { n };
        if kind == "footnote" {
            if let Some(n) = list.first() {
                let n = bottom(*n);
                self.backdrops.iter_mut().for_each(|b| b.corners[3] = n);
            }
            return;
        }
        let page = kind.contains("page");
        let mut corners = [0.0; 4];
        let given = corners
            .iter_mut()
            .zip(&list)
            .map(|(to, n)| *to = *n)
            .count();
        if given < 4 && !page {
            self.errors
                .push("error: 'pdf: background' needs four places".into());
            return;
        }
        corners[3] = bottom(corners[3]);
        let new = Backdrop {
            page,
            fill: kind.contains("fill").then_some(state.fill),
            stroke: kind.contains("box").then_some(state.stroke),
            corners,
            weight: list.get(4).copied().unwrap_or(1.0),
            from: here,
        };
        // A page has one color.
        if page {
            self.backdrops.retain(|b| !b.page);
            self.backdrops.insert(0, new);
        } else {
            self.backdrops.push(new);
        }
    }

    /// The number of a picture in a file, which is kept once, and its size in points.
    fn picture(&mut self, name: &str) -> Result<(usize, [f64; 2]), String> {
        let data = self.plan.reach.read(name.as_ref(), &self.plan.folders);
        let data = data.map_err(|e| format!("can't open '{name}': {}", bu_diag::file_error(&e)))?;
        let what = |what: &str| format!("can't use '{name}': {what}");
        let source = import::Source::read(&data).map_err(what)?;
        let size = source.size();
        if let Some((_, number)) = self.pictures.iter().find(|(known, _)| known == name) {
            return Ok((*number, size));
        }
        let number = source.copy(&mut self.objects).map_err(what)?;
        self.pictures.push((name.to_owned(), number));
        Ok((number, size))
    }

    /// `pdf: pdfpic FILE ALIGNMENT WIDTH HEIGHT LINE`
    fn draw_picture(&mut self, state: &State, words: &[&str]) {
        let (Some(name), align) = (words.first(), words.get(1).copied().unwrap_or("-L")) else {
            self.errors.push("error: 'pdf: pdfpic' needs a file".into());
            return;
        };
        let list = [2, 3, 4].map(|i| words.get(i).and_then(|w| length(w, self.unit)));
        let [width, height, line] = list.map(|n| n.unwrap_or(0.0));
        let (number, size) = match self.picture(name) {
            Ok(found) => found,
            Err(what) => {
                self.errors.push(format!("error: {what}"));
                return;
            }
        };
        let (across, up) = match (width > 0.0, height > 0.0) {
            (true, true) => (width / size[0], height / size[1]),
            (true, false) => (width / size[0], width / size[0]),
            (false, true) => (height / size[1], height / size[1]),
            _ => (1.0, 1.0),
        };
        let room = (line - across * size[0]).max(0.0);
        let left = match align {
            "-C" => room / 2.0,
            "-R" => room,
            _ => 0.0,
        };
        let x = state.h as f64 / self.unit + left;
        let y = self.high() - state.v as f64 / self.unit - up * size[1];
        self.graphics(&format!(
            "q {across:.6} 0 0 {up:.6} {} {} cm /P{number} Do Q",
            decimal(x),
            decimal(y)
        ));
    }

    /// `x X pdf:`
    fn own(&mut self, state: &State, command: &str) {
        let words: Vec<&str> = command.split_whitespace().collect();
        let (name, rest) = words.split_first().unwrap_or((&"", &[]));
        match *name {
            "markstart" => {
                let mut text = command.trim_start().strip_prefix("markstart").unwrap_or("");
                let mut sizes = [0.0; 3];
                for size in &mut sizes {
                    text = text.trim_start();
                    let end = text.find(char::is_whitespace).unwrap_or(text.len());
                    if let Some(n) = length(&(text[..end].to_owned() + "u"), self.unit) {
                        *size = n;
                        text = &text[end..];
                    }
                }
                match mark::entries(text) {
                    Ok(entries) => {
                        self.spot = None;
                        let Some(entries) = self.allowed("ANN", entries) else {
                            return;
                        };
                        let lead = sizes[2];
                        self.spot = Some(Spot {
                            top: sizes[0] + lead,
                            bottom: sizes[1] - lead,
                            lead,
                            entries,
                            suspended: false,
                            span: None,
                        });
                    }
                    Err(what) => self.errors.push(format!("error: 'pdf: markstart': {what}")),
                }
            }
            "markend" => {
                let span = self.spot.as_mut().and_then(|s| s.span.take());
                self.click(span);
                self.spot = None;
            }
            "marksuspend" | "markrestart" => {
                if let Some(spot) = &mut self.spot {
                    spot.suspended = *name == "marksuspend";
                }
            }
            "xrev" => self.reversed = !self.reversed,
            "pagename" => self.page.name = rest.first().map(|name| (*name).to_owned()),
            "switchtopage" => self.switch(rest),
            "transition" => self.change(rest),
            "background" => self.background(state, rest),
            "pdfpic" => self.draw_picture(state, rest),
            name => self
                .errors
                .push(format!("error: X command 'pdf: {name}' not recognized")),
        }
    }

    /// The pages after this one go before or after one that has a name.
    fn switch(&mut self, words: &[&str]) {
        let (after, name) = match words {
            ["after", name, ..] => (true, *name),
            ["before", name, ..] | [name, ..] => (false, *name),
            [] => return,
        };
        let here = self.place.unwrap_or(self.pages.len());
        // This page is not among the others yet.
        let own = self.page.name.as_deref() == Some(name);
        let place = match name {
            "top" => Some(0),
            "bottom" => None,
            _ if own => Some(here + usize::from(after)),
            _ => {
                let named = |p: &Page| p.name.as_deref() == Some(name);
                let Some(at) = self.pages.iter().position(named) else {
                    let what = format!("warning: cannot find page named '{name}'");
                    return self.errors.push(what);
                };
                // This page will push it on.
                Some(at + usize::from(after) + usize::from(at >= here))
            }
        };
        self.later = Some(place);
    }

    /// The outline as objects, and the number of its root.
    fn outline(&mut self) -> Option<usize> {
        if self.marks.is_empty() {
            return None;
        }
        // Where the document says how many come below one, their levels follow.
        let mut open: Vec<i64> = Vec::new();
        for mark in &mut self.marks {
            let Some(below) = mark.below else {
                continue;
            };
            while open.last() == Some(&0) {
                open.pop();
            }
            mark.level = open.len() as i64 + 1;
            if let Some(left) = open.last_mut() {
                *left -= 1;
            }
            if below > 0 && open.len() < 50 {
                open.push(below);
            }
        }
        let count = self.marks.len();
        // Each one's parent, where 0 is the root.
        let mut parents = vec![0; count + 1];
        let mut path: Vec<(i64, usize)> = Vec::new();
        for (at, mark) in self.marks.iter().enumerate() {
            while path.last().is_some_and(|(level, _)| *level >= mark.level) {
                path.pop();
            }
            parents[at + 1] = path.last().map_or(0, |(_, parent)| *parent);
            path.push((mark.level, at + 1));
        }
        let mut children = vec![Vec::new(); count + 1];
        for at in 1..=count {
            children[parents[at]].push(at);
        }
        // How many show below each one when it is open.
        let mut shown = vec![0_i64; count + 1];
        for at in (1..=count).rev() {
            let own = if self.marks[at - 1].open {
                shown[at]
            } else {
                0
            };
            shown[parents[at]] += 1 + own;
        }
        let first = self.objects.reserve();
        for _ in 0..count {
            self.objects.reserve();
        }
        let object = |at: usize| format!("{} 0 R", first + at);
        for at in 0..=count {
            let mut body = String::from("<<");
            if at > 0 {
                body += &self.marks[at - 1].entries;
                body += &format!("/Parent {}", object(parents[at]));
                let family = &children[parents[at]];
                let place = family.binary_search(&at).unwrap_or(0);
                if place > 0 {
                    body += &format!("/Prev {}", object(family[place - 1]));
                }
                if let Some(next) = family.get(place + 1) {
                    body += &format!("/Next {}", object(*next));
                }
            } else {
                body += "/Type/Outlines";
            }
            if let [first, ..] = children[at][..] {
                let last = children[at][children[at].len() - 1];
                let open = at == 0 || self.marks[at - 1].open;
                body += &format!(
                    "/First {}/Last {}/Count {}",
                    object(first),
                    object(last),
                    if open { shown[at] } else { -shown[at] }
                );
            }
            self.objects.set(first + at, body + ">>");
        }
        Some(first)
    }

    /// The fonts as objects, and the dictionary that names them.
    fn fonts(&mut self) -> String {
        let used = std::mem::take(&mut self.used);
        let mut out = String::from("<<");
        let mut codes: Vec<(u32, &str)> = fonts::codes();
        codes.push((u32::from(ELLIPSIS), "u2026"));
        codes.sort_unstable();
        codes.dedup_by_key(|(code, _)| *code);
        let mut encoding = None;
        let mut map = None;
        for (at, name) in used.iter().enumerate().filter(|(_, name)| *name != "EURO") {
            let long = names::font(name);
            let special = names::is_special(name);
            let base = long.replace("Helvetica-Narrow", "Helvetica");
            let base = base.trim_end_matches("-Roman");
            let base = if base == "Times" { "Times-Roman" } else { base };
            let base = if special
                || base.starts_with("Helvetica")
                || base.starts_with("Courier")
                || base.starts_with("Times")
            {
                base
            } else {
                long
            };
            let mut body = format!("<</Type/Font/Subtype/Type1/BaseFont/{base}");
            if !special {
                let encoding = *encoding.get_or_insert_with(|| {
                    let mut list = String::new();
                    let mut last = None;
                    for (code, name) in &codes {
                        if last.is_none_or(|last: u32| last + 1 != *code) {
                            let _ = write!(list, "\n{code}");
                        }
                        let _ = write!(list, "/{}", names::text(name));
                        last = Some(*code);
                    }
                    self.objects
                        .add(format!("<</Type/Encoding/Differences[{list}]>>"))
                });
                body += &format!("/Encoding {encoding} 0 R");
                if let Characters::Ours | Characters::Given(_) = self.plan.characters {
                    let map = *map.get_or_insert_with(|| {
                        let text = match &self.plan.characters {
                            Characters::Given(text) => text.clone(),
                            _ => cmap(&codes).into_bytes(),
                        };
                        self.objects.stream("", &text, self.plan.plain)
                    });
                    body += &format!("/ToUnicode {map} 0 R");
                }
            } else if matches!(self.plan.characters, Characters::Ours) && name.starts_with('S') {
                let text = cmap(&names::symbols());
                let map = self.objects.stream("", text.as_bytes(), self.plan.plain);
                body += &format!("/ToUnicode {map} 0 R");
            }
            let widths: Vec<i64> = (0..256)
                .map(|code| fonts::width_at(name, code).unwrap_or(0) / 10)
                .collect();
            let narrow = if name.starts_with("HN") { 0.82 } else { 1.0 };
            body += "/FirstChar 0/LastChar 255/Widths[";
            for (at, wide) in widths.iter().enumerate() {
                let end = if at % 20 == 19 { '\n' } else { ' ' };
                let _ = write!(body, "{}{end}", (*wide as f64 / narrow).round());
            }
            body.push(']');
            if base == long
                && !special
                && !base.starts_with("Times")
                && !base.starts_with("Cour")
                && !base.starts_with("Helv")
            {
                // A reader finds a font like it by these.
                let (bold, lean) = (
                    name.ends_with('B') || name.ends_with("BI"),
                    name.ends_with('I'),
                );
                let flags =
                    32 | if name.starts_with('A') { 0 } else { 2 } | if lean { 64 } else { 0 };
                let descriptor = self.objects.add(format!(
                    "<</Type/FontDescriptor/FontName/{base}/Flags {flags}/FontBBox[-170 -260 1100 950]\
                     /ItalicAngle {}/Ascent 720/Descent -240/CapHeight 700/StemV {}>>",
                    if lean { -12 } else { 0 },
                    if bold { 140 } else { 85 }
                ));
                body += &format!("/FontDescriptor {descriptor} 0 R");
            }
            let font = self.objects.add(body + ">>");
            let _ = write!(out, "/F{at} {font} 0 R");
        }
        out + ">>"
    }

    /// The whole document.
    pub fn finish(mut self) -> Result<Converted, String> {
        let outline = self.outline();
        let mut fonts = self.fonts();
        let tree = self.objects.reserve();
        let mut pictures = String::from("<<");
        for (_, number) in &self.pictures {
            let _ = write!(pictures, "/P{number} {number} 0 R");
        }
        fonts = format!("<</Font {fonts}/XObject {pictures}>>>>");
        let resources = self.objects.add(fonts);
        let mut kids = String::new();
        let pages = std::mem::take(&mut self.pages);
        for page in &pages {
            let content = source::bytes(&(page.back.clone() + "1 J 1 j\n" + &page.content));
            let content = self.objects.stream("", &content, self.plan.plain);
            let [high, wide] = page.paper;
            let mut body = format!(
                "<</Type/Page/Parent {tree} 0 R/MediaBox[0 0 {} {}]/Resources {resources} 0 R\
                 /Contents {content} 0 R",
                decimal(wide),
                decimal(high)
            );
            if !page.notes.is_empty() {
                let notes: Vec<_> = page.notes.iter().map(|n| format!("{n} 0 R")).collect();
                body += &format!("/Annots[{}]", notes.join(" "));
            }
            body += &page.transition;
            body += &page.more;
            self.objects.set(page.object, body + ">>");
            let _ = writeln!(kids, "{} 0 R", page.object);
        }
        let count = pages.len();
        self.objects
            .set(tree, format!("<</Type/Pages/Count {count}/Kids[{kids}]>>"));
        let mut root = format!("<</Type/Catalog/Pages {tree} 0 R{}", self.catalog);
        if let Some(outline) = outline {
            root += &format!("/Outlines {outline} 0 R");
        }
        if !self.places.is_empty() {
            let mut places = String::from("<<");
            for (name, place) in &self.places {
                places += &format!("{} {place}\n", file::name(name));
            }
            let places = self.objects.add(places + ">>");
            root += &format!("/Dests {places} 0 R");
        }
        let root = self.objects.add(root + ">>");
        let mut info =
            String::from("<</Creator(groff \\(Wonderland\\))/Producer(gropdf \\(Wonderland\\))");
        info += &format!(
            "/CreationDate(D:{}Z)",
            Clock::read()
                .map_err(|why| format!(" fatal error: {why}"))?
                .universal()
                .format("%Y%m%d%H%M%S")
        );
        for (key, value) in &self.info {
            info += &mark::entry(key, value);
        }
        let info = self.objects.add(info + ">>");
        let mut out = self.objects.file(root, info);
        if self.plan.statistics {
            out.extend_from_slice(format!("% Pages={count}\n").as_bytes());
        }
        Ok((out, self.errors))
    }
}

/// The CMap that says which characters a font's codes stand for.
fn cmap(codes: &[(u32, &str)]) -> String {
    let mut lines = Vec::new();
    for (code, name) in codes {
        if let Some(text) = names::unicode(name) {
            let units: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
            lines.push(format!("<{code:02X}><{units}>\n"));
        }
    }
    let mut out = String::from(
        "/CIDInit/ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo<</Registry(Adobe)/Ordering(UCS)/Supplement 0>>def\n\
         /CMapName/Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<00><FF>\nendcodespacerange\n",
    );
    for part in lines.chunks(100) {
        let _ = writeln!(
            out,
            "{} beginbfchar\n{}endbfchar",
            part.len(),
            part.concat()
        );
    }
    out + "endcmap\nCMapName currentdict/CMap defineresource pop\nend\nend\n"
}

impl Driver for Gropdf {
    fn errors(&mut self) -> &mut Vec<String> {
        &mut self.errors
    }

    fn device(&mut self, name: &str) -> Result<(), String> {
        match name {
            "pdf" => Ok(()),
            _ => Err(format!("cannot load description of '{name}' device")),
        }
    }

    fn begin(&mut self, [inch, ..]: [i64; 3]) {
        self.unit = inch as f64 / 72.0;
    }

    fn page(&mut self, _number: i64) {
        self.page = Page {
            object: self.objects.reserve(),
            paper: self.page.paper,
            transition: self.transition(0),
            ..Page::default()
        };
        for shape in &mut self.backdrops {
            shape.from = shape.corners[1];
        }
        self.saved = 0;
        self.forget();
    }

    fn end_page(&mut self, _length: i64) {
        self.graphics("");
        for _ in 0..std::mem::take(&mut self.saved) {
            self.command("Q");
        }
        let span = self.spot.as_mut().and_then(|s| s.span.take());
        self.click(span);
        for at in 0..self.backdrops.len() {
            self.backdrop(at, self.backdrops[at].corners[3]);
        }
        let page = std::mem::take(&mut self.page);
        self.page.paper = page.paper;
        self.keep(page);
        if let Some(place) = self.later.take() {
            self.place = place;
        }
        self.invisible = false;
    }

    fn glyph(&mut self, state: &State, fonts: &Fonts, name: &str) -> i64 {
        let font = fonts.name(state.font).to_owned();
        let Some(width) = fonts::width(&font, name) else {
            return 0;
        };
        let code = if names::is_special(&font) {
            names::special(&font, name)
        } else {
            fonts::code_of(name).or((name == "u2026").then_some(ELLIPSIS))
        };
        match code {
            Some(code) => self.show(state, &font, code, width),
            None => 0,
        }
    }

    fn numbered(&mut self, state: &State, fonts: &Fonts, code: i64) -> i64 {
        let font = fonts.name(state.font).to_owned();
        let Ok(code) = u8::try_from(code) else {
            return 0;
        };
        let width = fonts::width_at(&font, u32::from(code));
        width.map_or(0, |width| self.show(state, &font, code, width))
    }

    fn figure(&mut self, state: &State, _fonts: &Fonts, figure: &Figure) {
        if self.invisible {
            return;
        }
        let solid = matches!(figure, Figure::Ellipse(_, true) | Figure::Polygon(_, true));
        // A path may not begin inside of a text.
        self.graphics("");
        self.colored(if solid { state.fill } else { state.stroke }, !solid);
        if !solid {
            self.thick(state);
        }
        let (h, v) = (state.h as f64, state.v as f64);
        let points = |n: i64| n as f64 / self.unit;
        let middle = |x: f64, y: f64| [(h + x) / self.unit, self.high() - (v + y) / self.unit];
        let words = match figure {
            Figure::Line([a, b]) => {
                format!(
                    "{} m {} l S",
                    self.at(h, v),
                    self.at(h + *a as f64, v + *b as f64)
                )
            }
            Figure::Ellipse([wide, high], _) => {
                let high = if *high == 0 { *wide } else { *high };
                let center = middle(*wide as f64 / 2.0, 0.0);
                let radii = [points(*wide) / 2.0, points(high) / 2.0];
                let (start, curve) = round(center, radii, 0.0, 360.0);
                format!("{start} m {curve}h {}", if solid { "f" } else { "S" })
            }
            Figure::Arc(numbers) => {
                let (radius, start, mut end) = angles(*numbers);
                if end <= start {
                    end += 360.0;
                }
                let center = middle(numbers[0] as f64, numbers[1] as f64);
                let (start, curve) = round(center, [radius / self.unit; 2], start, end);
                format!("{start} m {curve}S")
            }
            Figure::Polygon(corners, _) => {
                let mut words = format!("{} m ", self.at(h, v));
                let (mut x, mut y) = (h, v);
                for [a, b] in corners {
                    (x, y) = (x + *a as f64, y + *b as f64);
                    words += &format!("{} l ", self.at(x, y));
                }
                words + if solid { "h f" } else { "h S" }
            }
            Figure::Spline(points) => {
                let (ends, pieces) = curves(points);
                let place = |[x, y]: [f64; 2]| self.at(h + x, v + y);
                let mut words = format!("{} m {} l ", self.at(h, v), place(ends[0]));
                for piece in pieces {
                    words += &piece.map(place).join(" ");
                    words += " c ";
                }
                words + &format!("{} l S", place(ends[1]))
            }
        };
        self.command(&words);
    }

    fn special(&mut self, state: &State, _fonts: &Fonts, command: &str) {
        if let Some(size) = command.strip_prefix("papersize=") {
            if let Some([width, height]) = paper::pair(size) {
                self.page.paper = [height, width];
            }
            return;
        }
        let command = command.trim_start();
        if let Some(command) = command.strip_prefix("pdf:") {
            return self.own(state, command);
        }
        let Some(command) = command.strip_prefix("ps:").map(str::trim_start) else {
            return;
        };
        let end = command.find(char::is_whitespace).unwrap_or(command.len());
        let (name, rest) = command.split_at(end);
        match name {
            "invis" => self.invisible = true,
            "endinvis" => self.invisible = false,
            "exec" if !self.invisible => self.exec(state, rest),
            _ => (),
        }
    }
}

/// Turn the formatter's output into a document.
pub fn convert(plan: Plan, inputs: &[Input]) -> Result<Converted, String> {
    let reach = plan.reach.clone();
    let mut driver = Gropdf::new(plan);
    for input in inputs {
        output::drive(input, &mut driver, &reach)?;
    }
    driver.finish()
}

/// Take the options over from their list. The error is what is wrong.
pub fn plan(options: &[bu_opt::OptionValue<'_>]) -> Result<Plan, String> {
    let mut plan = Plan {
        whole: env::var_os("GROPDF_NOSLIDE").is_some_and(|v| !v.is_empty() && v != "0"),
        ..Plan::default()
    };
    for option in options {
        let value = option.value.unwrap_or_default();
        let text = value.to_string_lossy();
        match option.name {
            "d" => plan.plain = true,
            "I" => plan.folders.push(PathBuf::from(value)),
            "l" => plan.landscape = true,
            "p" => {
                plan.paper = paper::named(&text)
                    .ok_or_else(|| format!(" fatal error: unknown paper format '{text}'"))?;
            }
            "s" => plan.statistics = true,
            "u" if option.value.is_none() => plan.characters = Characters::None,
            "u" => {
                let map = source::read(value, &[]).map_err(|e| {
                    let reason = bu_diag::file_error(&e);
                    format!(" fatal error: can't open '{text}': {reason}")
                })?;
                plan.characters = Characters::Given(map);
            }
            _ => (),
        }
    }
    Ok(plan)
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    output::main(
        NAME,
        SYNOPSIS,
        HELP,
        OPTIONS,
        argv,
        version,
        |parsed, inputs| convert(plan(&parsed.options)?, inputs),
    )
}
