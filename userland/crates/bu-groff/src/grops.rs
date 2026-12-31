//! grops(1): the formatter's output as PostScript, which follows the Document
//! Structuring Conventions 3.0.
use crate::{
    names,
    output::{
        self, angles, curves, decimal, Color, Converted, Driver, Figure, Fonts, Input, State,
    },
    source,
};

use bu_opt::{Arg::*, Spec};
use bu_roff::{clock::Clock, fonts, paper, Reach};
use std::{ffi::OsString, fmt::Write as _, path::PathBuf, process::ExitCode};

const NAME: &str = "grops";
pub(crate) const SYNOPSIS: &str = "\
usage: grops [-glm] [-b FLAGS] [-c COPIES] [-I FOLDER] [-p PAPER] [-P PROLOGUE] [-w THICKNESS]
             [FILE...]
usage: grops {-v | --version}
usage: grops --help
";
const HELP: &str = "
Turn the output of troff -T ps in each FILE, or standard input, into PostScript.

  -b FLAGS            work around old readers: add up 1 (no comments about the document's
                      setup), 2 and 4 (leave comments out of included files), 8 (say that
                      the file has version 2.0 of the conventions), and 16 (name no size
                      of paper)
  -c COPIES           print this many copies of each page
  -g                  let the printer say how long its paper is
  -I FOLDER           look for included files in FOLDER before the current one
  -l                  turn the pages on their sides
  -m                  feed the paper by hand
  -p PAPER            the paper, such as letter, a4, or a height and a width: 11i,8.5i
  -P PROLOGUE         use the procedures in this file and not our own
  -w THICKNESS        draw lines this many thousandths of an em thick, for 40
  -v, --version       show the version and exit
      --help          show this help and exit
";
pub(crate) const OPTIONS: &[Spec] = &[
    Spec::short_value("b", 'b'),
    Spec::short_value("c", 'c'),
    Spec::short_value("F", 'F'),
    Spec::short_only("g", 'g'),
    Spec::short_value("I", 'I'),
    Spec::short_only("l", 'l'),
    Spec::short_only("m", 'm'),
    Spec::short_value("p", 'p'),
    Spec::short_value("P", 'P'),
    Spec::short_value("w", 'w'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
];

/// How to write the document.
#[derive(Clone, Debug)]
pub struct Plan {
    pub flags: i64,
    pub copies: i64,
    pub guess: bool,
    pub landscape: bool,
    pub manual: bool,
    /// Height and width in points.
    pub paper: [f64; 2],
    pub prologue: Option<String>,
    pub rule: i64,
    pub folders: Vec<PathBuf>,
    /// The files that the document may name. One of a stranger's has no code of its own.
    pub reach: Reach,
    /// When the document is made.
    pub now: String,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            flags: 0,
            copies: 1,
            guess: false,
            landscape: false,
            manual: false,
            paper: paper::usual(),
            prologue: None,
            rule: 40,
            folders: vec![],
            reach: Reach::Any,
            now: String::new(),
        }
    }
}

/// Our procedures. A page's origin is at its top left, and down is positive.
const PROLOGUE: &str = r"/Wroff 60 dict def
Wroff begin
/M/moveto load def
/T{moveto{dup type/stringtype eq{show}{0 rmoveto}ifelse}forall}bind def
/S{moveto show}bind def
/SF{/Fs exch def[Fs 0 0 Fs neg 0 0]makefont setfont}bind def
/MF{makefont setfont}bind def
/G/setgray load def
/R/setrgbcolor load def
/K/setcmykcolor load def
/W/setlinewidth load def
/L{moveto lineto stroke}bind def
/Oval{/Om matrix currentmatrix def translate scale newpath 0 0 .5 0 360 arc closepath Om setmatrix}bind def
/E{Oval stroke}bind def
/EF{Oval fill}bind def
/A{newpath arcn stroke}bind def
/P{closepath stroke}bind def
/PF{closepath fill}bind def
/Rev{gsave translate -1 1 scale 0 0 moveto show grestore}bind def
/Euro{gsave translate dup neg scale .09 setlinewidth 0 setlinecap .43 .335 .3 50 310 arc stroke .02 .4 moveto .55 .4 lineto .02 .27 moveto .52 .27 lineto .055 setlinewidth stroke grestore}bind def
/RE{exch findfont dup length dict begin{1 index/FID ne{def}{pop pop}ifelse}forall/Encoding exch def currentdict end definefont}bind def
/BP{/Page save def 1 setlinecap 1 setlinejoin}bind def
/Hook{Defs/BPhook known{Defs begin BPhook end}if}bind def
/EP{Page restore showpage}bind def
/BI{/Ds countdictstack def count/Os exch def userdict begin/showpage{}def 0 setgray 0 setlinecap 1 setlinewidth 0 setlinejoin 10 setmiterlimit[]0 setdash newpath}bind def
/EI{count Os sub{pop}repeat countdictstack Ds sub{end}repeat}bind def
end
";

/// The place in our encoding for a glyph that the usual one has no place for.
const ELLIPSIS: u32 = 127;

/// A font, and how it is set.
#[derive(Clone, Debug, Default, PartialEq)]
struct Type {
    font: usize,
    size: i64,
    height: i64,
    slant: i64,
}

#[derive(Debug, Default)]
struct Run {
    /// Strings, and the distances between them.
    pieces: Vec<Result<Vec<u8>, f64>>,
    h: i64,
    v: i64,
    /// Where the printer is after the last glyph, in points.
    at: f64,
}

/// Turns the formatter's output into PostScript.
pub struct Grops {
    plan: Plan,
    unit: f64,
    pages: String,
    column: usize,
    count: usize,
    /// The groff names of the fonts that were used.
    used: Vec<String>,
    run: Run,
    face: Type,
    color: Option<Color>,
    thickness: Option<i64>,
    invisible: bool,
    /// Definitions of the document, and how many there may be.
    definitions: String,
    defined: i64,
    supplied: Vec<String>,
    pub errors: Vec<String>,
}

fn quoted(text: &[u8]) -> String {
    let mut out = String::from("(");
    for &byte in text {
        match byte {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(char::from(byte));
            }
            b' '..=b'~' => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "\\{byte:03o}");
            }
        }
    }
    out.push(')');
    out
}

fn paint(color: Color) -> String {
    let part = |p: u16| decimal(f64::from(p) / 65535.0);
    match color {
        Color::Usual => "0 G".into(),
        Color::Gray(p) => format!("{} G", part(p)),
        Color::Rgb([r, g, b]) => format!("{} {} {} R", part(r), part(g), part(b)),
        Color::Cmy([c, m, y]) => format!("{} {} {} 0 K", part(c), part(m), part(y)),
        Color::Cmyk([c, m, y, k]) => {
            format!("{} {} {} {} K", part(c), part(m), part(y), part(k))
        }
    }
}

impl Grops {
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            unit: 1000.0,
            pages: String::new(),
            column: 0,
            count: 0,
            used: vec![],
            run: Run::default(),
            face: Type::default(),
            color: None,
            thickness: None,
            invisible: false,
            definitions: String::new(),
            defined: 0,
            supplied: vec![],
            errors: vec![],
        }
    }

    /// A length in points.
    fn points(&self, n: i64) -> String {
        decimal(n as f64 / self.unit)
    }

    /// Add words to the page, on lines of no more than 80 characters.
    fn say(&mut self, words: &str) {
        for word in words.split_inclusive(' ') {
            if self.column + word.len() > 79 && self.column > 0 {
                self.pages.push('\n');
                self.column = 0;
            }
            self.pages += word;
            self.column += word.len();
        }
    }

    fn end_line(&mut self) {
        if self.column > 0 {
            self.pages.push('\n');
            self.column = 0;
        }
    }

    fn command(&mut self, words: &str) {
        self.say(words);
        self.end_line();
    }

    /// The number of a font of the document.
    fn number(&mut self, name: &str) -> usize {
        let known = self.used.iter().position(|n| n == name);
        known.unwrap_or_else(|| {
            self.used.push(name.to_owned());
            self.used.len() - 1
        })
    }

    fn colored(&mut self, color: Color) {
        if self.color != Some(color) {
            self.command(&paint(color));
            self.color = Some(color);
        }
    }

    /// Print the glyphs that wait.
    fn flush(&mut self) {
        let run = std::mem::take(&mut self.run);
        if run.pieces.is_empty() {
            return;
        }
        let place = format!("{} {}", self.points(run.h), self.points(run.v));
        if let [Ok(text)] = &run.pieces[..] {
            let words = format!("{}{place} S", quoted(text));
            return self.command(&words);
        }
        self.say("[");
        for piece in &run.pieces {
            let word = match piece {
                Ok(text) => quoted(text),
                Err(gap) => decimal(*gap),
            };
            // A string is one word, whatever spaces it has.
            if self.column + word.len() > 79 && self.column > 1 {
                self.end_line();
            }
            self.pages += &word;
            self.column += word.len();
        }
        self.command(&format!("]{place} T"));
    }

    fn set_face(&mut self, face: Type) {
        if self.face == face {
            return;
        }
        self.flush();
        let size = face.size as f64 / 1000.0;
        let words = if face.height == 0 && face.slant == 0 {
            format!("F{} {} SF", face.font, decimal(size))
        } else {
            let height = if face.height == 0 {
                size
            } else {
                face.height as f64 / 1000.0
            };
            let lean = (face.slant as f64).to_radians().tan() * height;
            format!(
                "F{}[{} 0 {} {} 0 0]MF",
                face.font,
                decimal(size),
                decimal(lean),
                decimal(-height)
            )
        };
        self.command(&words);
        self.face = face;
    }

    /// Print the glyph with a code of a font, and give its width.
    fn show(&mut self, state: &State, name: &str, code: u8, width: i64) -> i64 {
        let units = self.unit;
        // In ten thousandths of an em.
        let wide = width as f64 * state.size as f64 / 1e7;
        let advance = fonts::scaled(width, (wide_em(state.size, units)).round() as i64);
        if self.invisible {
            return advance;
        }
        if name == "ZDR" || name == "EURO" {
            self.flush();
            self.colored(state.stroke);
            let place = [state.h, state.v].map(|n| self.points(n));
            if name == "EURO" {
                let size = decimal(state.size as f64 / 1000.0);
                self.command(&format!("{size} {} {} Euro", place[0], place[1]));
                return advance;
            }
            let font = self.number(name);
            self.set_face(Type {
                font,
                size: state.size,
                height: state.height,
                slant: state.slant,
            });
            let right = decimal(state.h as f64 / units + wide);
            self.command(&format!("{}{right} {} Rev", quoted(&[code]), place[1]));
            return advance;
        }
        let font = self.number(name);
        self.set_face(Type {
            font,
            size: state.size,
            height: state.height,
            slant: state.slant,
        });
        if self.color != Some(state.stroke) {
            self.flush();
            self.colored(state.stroke);
        }
        let place = state.h as f64 / units;
        let gap = place - self.run.at;
        if self.run.pieces.is_empty() || self.run.v != state.v || gap.abs() > 200.0 {
            self.flush();
            self.run.h = state.h;
            self.run.v = state.v;
            self.run.at = place;
        } else if gap.abs() > 0.02 {
            let gap = (gap * 1000.0).round() / 1000.0;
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
            -1 => state.size * self.plan.rule / 1000,
            n => (n as f64 / self.unit * 1000.0) as i64,
        };
        if self.thickness != Some(thousandths) {
            self.command(&format!("{} W", decimal(thousandths as f64 / 1000.0)));
            self.thickness = Some(thousandths);
        }
    }

    /// The driver no longer knows what the document's own code left behind.
    fn forget(&mut self) {
        self.face = Type::default();
        self.color = None;
        self.thickness = None;
    }

    fn included(&mut self, name: &str) -> Option<Vec<u8>> {
        match self.plan.reach.read(name.as_ref(), &self.plan.folders) {
            Ok(data) => Some(data),
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                self.errors
                    .push(format!("error: can't open '{name}': {reason}"));
                None
            }
        }
    }

    /// Add a file to the page as it is.
    fn insert(&mut self, data: &[u8]) {
        // A file for DOS has the PostScript in the middle.
        let part = |at: usize| {
            let bytes = data.get(at..at + 4)?;
            Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
        };
        let data = if data.starts_with(&[0xc5, 0xd0, 0xd3, 0xc6]) {
            let range = part(4).zip(part(8));
            range
                .and_then(|(start, len)| data.get(start..start.checked_add(len)?))
                .unwrap_or(data)
        } else {
            data
        };
        for line in output::lines_of(data) {
            let sun = self.plan.flags & 2 != 0 && line.starts_with(b"%!");
            let paged = [&b"%%Page"[..], b"%%Trailer", b"%%EndProlog"];
            let paged = self.plan.flags & 4 != 0 && paged.iter().any(|name| line.starts_with(name));
            if sun || paged {
                continue;
            }
            // Bytes are kept as the characters of Latin-1 until the end.
            self.pages.extend(line.iter().map(|&b| char::from(b)));
        }
        if !self.pages.ends_with('\n') {
            self.pages.push('\n');
        }
    }

    fn import(&mut self, state: &State, arguments: &str) {
        let mut words = arguments.split_whitespace();
        let name = words.next().unwrap_or_default();
        let list: Vec<f64> = words.map_while(|w| w.parse().ok()).collect();
        let (corners, width, height) = match list[..] {
            [a, b, c, d, width] => ([a, b, c, d], width, None),
            [a, b, c, d, width, height] => ([a, b, c, d], width, Some(height)),
            _ => {
                self.errors.push(format!(
                    "error: wrong arguments of 'ps: import': '{arguments}'"
                ));
                return;
            }
        };
        let [left, low, right, high] = corners;
        if right <= left || high <= low {
            self.errors
                .push(format!("error: the picture '{name}' has no size"));
            return;
        }
        let Some(data) = self.included(name) else {
            return;
        };
        let across = width / self.unit / (right - left);
        let up = height.map_or(across, |h| h / self.unit / (high - low));
        let place = [state.h, state.v].map(|n| self.points(n));
        let number = |n: f64| format!("{n:.6}");
        self.command(&format!(
            "gsave {} {} translate {} {} scale {} {} translate",
            place[0],
            place[1],
            number(across),
            number(-up),
            decimal(-left),
            decimal(-low)
        ));
        self.command(&format!(
            "{} {} moveto {2} {1} lineto {2} {3} lineto {0} {3} lineto closepath clip",
            decimal(left),
            decimal(low),
            decimal(right),
            decimal(high)
        ));
        self.command("BI");
        let _ = writeln!(self.pages, "%%BeginDocument: {}", quoted(name.as_bytes()));
        self.insert(&data);
        self.pages += "%%EndDocument\n";
        self.command("EI grestore");
        self.supplied
            .push(format!("file {}", quoted(name.as_bytes())));
    }

    /// Whether a command holds PostScript that a stranger's page may not have. Of
    /// that, only what turns the text of a picture is known.
    fn is_strange(name: &str, body: &str) -> bool {
        let words: Vec<&str> = body.split_whitespace().collect();
        match (name, &words[..]) {
            ("exec", ["grestore"]) => false,
            ("exec", ["gsave", "currentpoint", "currentpoint", "translate", turn, rest @ ..]) => {
                let rest = rest.join(" ");
                let turn = turn.parse().is_ok_and(f64::is_finite);
                !turn || rest != "rotate neg exch neg exch translate"
            }
            ("exec" | "file" | "def" | "mdef" | "import", _) => true,
            _ => false,
        }
    }

    /// The whole document.
    pub fn finish(mut self) -> (Vec<u8>, Vec<String>) {
        let mut head = String::new();
        let old = self.plan.flags & 8 != 0;
        head += if old {
            "%!PS-Adobe-2.0\n"
        } else {
            "%!PS-Adobe-3.0\n"
        };
        head += "%%Creator: grops (Wonderland)\n";
        if !self.plan.now.is_empty() {
            let _ = writeln!(head, "%%CreationDate: {}", self.plan.now);
        }
        let mut needed: Vec<&str> = Vec::new();
        for name in self.used.iter().filter(|name| *name != "EURO") {
            let name = names::font(name);
            if !needed.contains(&name) {
                needed.push(name);
            }
        }
        let mut lead = "%%DocumentNeededResources:";
        for name in &needed {
            let _ = writeln!(head, "{lead} font {name}");
            lead = "%%+";
        }
        let _ = writeln!(
            head,
            "%%DocumentSuppliedResources: procset wonderland-grops 1.0 0"
        );
        for file in &self.supplied {
            let _ = writeln!(head, "%%+ {file}");
        }
        let _ = writeln!(head, "%%Pages: {}", self.count);
        head += "%%PageOrder: Ascend\n";
        let [height, width] = self.plan.paper;
        let media = self.plan.flags & 16 == 0;
        let (tall, wide) = (decimal(height), decimal(width));
        if media {
            let _ = writeln!(head, "%%DocumentMedia: Default {wide} {tall} 0 () ()");
        }
        let _ = writeln!(
            head,
            "%%Orientation: {}",
            if self.plan.landscape {
                "Landscape"
            } else {
                "Portrait"
            }
        );
        head += "%%EndComments\n%%BeginProlog\n%%BeginResource: procset wonderland-grops 1.0 0\n";
        head += self.plan.prologue.as_deref().unwrap_or(PROLOGUE);
        head += "%%EndResource\n%%EndProlog\n";
        let setup = self.plan.flags & 1 == 0;
        if setup {
            head += "%%BeginSetup\n";
        }
        if media {
            let _ = writeln!(
                head,
                "%%BeginFeature: *PageSize Default\n<</PageSize[{wide} {tall}]/ImagingBBox null>>\
                 setpagedevice\n%%EndFeature"
            );
        }
        if self.plan.manual {
            head += "%%BeginFeature: *ManualFeed True\n<</ManualFeed true>>setpagedevice\n\
                     %%EndFeature\n";
        }
        if self.plan.copies != 1 {
            let _ = writeln!(head, "/#copies {} def", self.plan.copies);
        }
        for name in &needed {
            let _ = writeln!(head, "%%IncludeResource: font {name}");
        }
        head += "Wroff begin\n";
        let _ = writeln!(head, "/u{{{} div}}bind def", decimal(self.unit));
        if self.used.iter().any(|name| !names::is_special(name)) {
            head += "/Enc 256 array 0 1 255{1 index exch/.notdef put}for\n";
            let mut line = String::new();
            let extra = [(ELLIPSIS, "u2026"), (32, "space"), (160, "space")];
            for (code, name) in fonts::codes().into_iter().chain(extra) {
                let word = format!("dup {code}/{} put ", names::text(name));
                if line.len() + word.len() > 79 {
                    head += line.trim_end();
                    head.push('\n');
                    line.clear();
                }
                line += &word;
            }
            head += line.trim_end();
            head += "\ndef\n";
        }
        for (at, name) in self.used.iter().enumerate() {
            let long = names::font(name);
            let _ = match name.as_str() {
                "EURO" => Ok(()),
                "S" | "ZD" | "ZDR" => writeln!(head, "/F{at}/{long} findfont def"),
                "SS" => writeln!(head, "/F{at}/{long} findfont[1 0 .277 1 0 0]makefont def"),
                _ => writeln!(head, "/F{at}/F{at}/{long} Enc RE def"),
            };
        }
        let _ = writeln!(head, "/Defs {} dict def", self.defined + 10);
        if !self.definitions.is_empty() {
            head += "Defs begin\n";
            head += &self.definitions;
            head += "end\n";
        }
        head += "end\n";
        if setup {
            head += "%%EndSetup\n";
        }
        self.pages += "%%Trailer\n%%EOF\n";
        let bytes = |text: &str| -> Vec<u8> {
            text.chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect()
        };
        let mut out = bytes(&head);
        out.append(&mut bytes(&self.pages));
        (out, self.errors)
    }
}

/// An em in basic units.
fn wide_em(size: i64, unit: f64) -> f64 {
    size as f64 * unit / 1000.0
}

impl Driver for Grops {
    fn errors(&mut self) -> &mut Vec<String> {
        &mut self.errors
    }

    fn device(&mut self, name: &str) -> Result<(), String> {
        match name {
            "ps" => Ok(()),
            _ => Err(format!("cannot load description of '{name}' device")),
        }
    }

    fn begin(&mut self, [inch, ..]: [i64; 3]) {
        self.unit = inch as f64 / 72.0;
    }

    fn page(&mut self, number: i64) {
        self.count += 1;
        let _ = writeln!(self.pages, "%%Page: {number} {}", self.count);
        self.pages += "%%BeginPageSetup\nWroff begin BP\n";
        let [height, _] = self.plan.paper;
        if self.plan.landscape {
            self.pages += "90 rotate 1 -1 scale\n";
        } else if self.plan.guess {
            self.pages += "0 clippath pathbbox 4 1 roll pop exch pop add translate 1 -1 scale\n";
        } else {
            let _ = writeln!(self.pages, "0 {} translate 1 -1 scale", decimal(height));
        }
        self.pages += "Hook\n%%EndPageSetup\n";
        self.forget();
    }

    fn end_page(&mut self, _length: i64) {
        self.flush();
        self.pages += "EP end\n";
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
            fonts::code_of(name).or((name == "u2026").then_some(ELLIPSIS as u8))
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
        self.flush();
        let solid = matches!(figure, Figure::Ellipse(_, true) | Figure::Polygon(_, true));
        self.colored(if solid { state.fill } else { state.stroke });
        if !solid {
            self.thick(state);
        }
        let (h, v) = (state.h as f64, state.v as f64);
        let at = |x: f64, y: f64| {
            let unit = self.unit;
            format!("{} {}", decimal((h + x) / unit), decimal((v + y) / unit))
        };
        let words = match figure {
            Figure::Line([a, b]) => {
                format!("{} {} L", at(*a as f64, *b as f64), at(0.0, 0.0))
            }
            Figure::Ellipse([wide, high], _) => format!(
                "{} {} {} {}",
                self.points(*wide),
                self.points(if *high == 0 { *wide } else { *high }),
                at(*wide as f64 / 2.0, 0.0),
                if solid { "EF" } else { "E" }
            ),
            Figure::Arc(numbers) => {
                let (radius, start, end) = angles(*numbers);
                format!(
                    "{} {} {} {} A",
                    at(numbers[0] as f64, numbers[1] as f64),
                    decimal(radius / self.unit),
                    decimal(-start),
                    decimal(-end)
                )
            }
            Figure::Polygon(points, _) => {
                let mut words = format!("{} M ", at(0.0, 0.0));
                let (mut x, mut y) = (0.0, 0.0);
                for [a, b] in points {
                    (x, y) = (x + *a as f64, y + *b as f64);
                    words += &format!("{} lineto ", at(x, y));
                }
                words + if solid { "PF" } else { "P" }
            }
            Figure::Spline(points) => {
                let (ends, pieces) = curves(points);
                let mut words =
                    format!("{} M {} lineto ", at(0.0, 0.0), at(ends[0][0], ends[0][1]));
                for piece in pieces {
                    for [x, y] in piece {
                        words += &format!("{} ", at(x, y));
                    }
                    words += "curveto ";
                }
                words + &format!("{} lineto stroke", at(ends[1][0], ends[1][1]))
            }
        };
        self.command(&words);
    }

    fn special(&mut self, state: &State, _fonts: &Fonts, command: &str) {
        if let Some(size) = command.strip_prefix("papersize=") {
            if let Some(paper) = paper::pair(size) {
                self.plan.paper = [paper[1], paper[0]];
            }
            return;
        }
        let Some(command) = command.trim_start().strip_prefix("ps:") else {
            return;
        };
        let command = command.trim_start();
        let end = command.find(char::is_whitespace).unwrap_or(command.len());
        let (name, rest) = command.split_at(end);
        let body = rest.get(1..).unwrap_or("");
        if self.plan.reach.is_strict() && Self::is_strange(name, body) {
            let what = format!("warning: 'ps: {name}' is left out: the page may be a stranger's");
            return self.errors.push(what);
        }
        match name {
            "invis" => {
                self.flush();
                self.invisible = true;
            }
            "endinvis" => self.invisible = false,
            _ if self.invisible => (),
            "exec" | "file" => {
                self.flush();
                let code = if name == "exec" {
                    let mut code = source::bytes(body);
                    code.push(b'\n');
                    code
                } else {
                    let Some(data) = self.included(body.trim()) else {
                        return;
                    };
                    data
                };
                let place = [state.h, state.v].map(|n| self.points(n));
                self.command(&format!("{} {} M Defs begin", place[0], place[1]));
                self.insert(&code);
                self.command("end");
                self.forget();
            }
            "def" => {
                self.definitions += body;
                self.definitions.push('\n');
                self.defined += 1;
            }
            "mdef" => {
                let body = body.trim_start();
                let end = body.find(char::is_whitespace).unwrap_or(body.len());
                match body[..end].parse::<i64>() {
                    Ok(count) if (0..100_000).contains(&count) => {
                        self.defined += count;
                        self.definitions += body[end..].get(1..).unwrap_or("");
                        self.definitions.push('\n');
                    }
                    _ => self
                        .errors
                        .push("error: 'ps: mdef' needs a number first".into()),
                }
            }
            "import" => {
                self.flush();
                self.import(state, body);
            }
            _ => self
                .errors
                .push(format!("error: X command '{name}' not recognized")),
        }
    }
}

/// Turn the formatter's output into a document.
pub fn convert(plan: Plan, inputs: &[Input]) -> Result<Converted, String> {
    let reach = plan.reach.clone();
    let mut driver = Grops::new(plan);
    for input in inputs {
        output::drive(input, &mut driver, &reach)?;
    }
    Ok(driver.finish())
}

/// Take the options over from their list. The error is what is wrong.
pub fn plan(options: &[bu_opt::OptionValue<'_>]) -> Result<Plan, String> {
    let now = Clock::read()
        .map_err(|why| format!(" fatal error: {why}"))?
        .told();
    let mut plan = Plan {
        now,
        ..Plan::default()
    };
    for option in options {
        let text = option.value.unwrap_or_default().to_string_lossy();
        let number = |what: &str, least: i64| match text.parse() {
            Ok(n) if n >= least => Ok(n),
            _ => Err(format!(" fatal error: invalid {what} '{text}'")),
        };
        match option.name {
            "b" => plan.flags = number("flags for old readers", 0)?,
            "c" => plan.copies = number("number of copies", 1)?,
            "g" => plan.guess = true,
            "I" => plan
                .folders
                .push(PathBuf::from(option.value.unwrap_or_default())),
            "l" => plan.landscape = true,
            "m" => plan.manual = true,
            "p" => {
                plan.paper = paper::named(&text)
                    .ok_or_else(|| format!(" fatal error: unknown paper format '{text}'"))?;
            }
            "P" => {
                let text = source::read(option.value.unwrap_or_default(), &[]).map_err(|e| {
                    let reason = bu_diag::file_error(&e);
                    format!(" fatal error: can't open '{text}': {reason}")
                })?;
                plan.prologue = Some(source::latin1(&text));
            }
            "w" => plan.rule = number("thickness of lines", 0)?,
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
