//! post-grohtml(1): the formatter's output as a web page.
//!
//! The formatter lays a page out in columns of 24 units and rows of 40, as on a
//! terminal, and never ends a filled line itself. Its lines become paragraphs here, with
//! what `x X devtag:` says of them.
use crate::output::{self, Color, Converted, Driver, Figure, Fonts, Input, State};
use bu_opt::{Arg::*, OptionValue, Spec};
use bu_roff::{clock::Clock, Device, Reach};
use std::{
    collections::HashSet, ffi::OsString, fmt::Write as _, io::Write as _, process::ExitCode,
};

const NAME: &str = "post-grohtml";
pub(crate) const SYNOPSIS: &str = "\
usage: post-grohtml [-bCGhlnrVy] [-F FOLDER] [-j STEM] [-s SIZE] [-S LEVEL] [-x DIALECT]
                    [FILE...]
usage: post-grohtml {-v | --version}
usage: post-grohtml --help
";
const HELP: &str = "
Turn the output of troff -T html in each FILE, or standard input, into a web page.

  -b              give the page a white background
  -C              do not write when the page was made
  -F FOLDER       ignored, as the fonts are the browser's
  -G              do not write what made the page
  -h              make headings of bold text in a larger size
  -j STEM         write each section to a file, STEM-1.html, STEM-2.html, and so on
  -l              do not list the headings at the top
  -n              name headings by their numbers
  -r              draw no lines above and below the page
  -s SIZE         take text of SIZE points as that of the browser; the usual one is 10
  -S LEVEL        with -j, begin a file at headings of LEVEL too; the usual one is 1
  -V              link to a service that checks the page
  -x DIALECT      write HTML for 4, or XHTML for x
  -y              with -V, say what made the page
  -v, --version   show the version and exit
      --help      show this help and exit
";
pub(crate) const OPTIONS: &[Spec] = &[
    Spec::short_value("a", 'a'),
    Spec::short_only("b", 'b'),
    Spec::short_only("C", 'C'),
    Spec::short_value("D", 'D'),
    Spec::short_only("e", 'e'),
    Spec::short_value("F", 'F'),
    Spec::short_value("g", 'g'),
    Spec::short_only("G", 'G'),
    Spec::short_only("h", 'h'),
    Spec::short_value("i", 'i'),
    Spec::short_value("I", 'I'),
    Spec::short_value("j", 'j'),
    Spec::short_only("l", 'l'),
    Spec::short_only("n", 'n'),
    Spec::short_value("o", 'o'),
    Spec::short_only("p", 'p'),
    Spec::short_only("r", 'r'),
    Spec::short_value("s", 's'),
    Spec::short_value("S", 'S'),
    Spec::short_only("V", 'V'),
    Spec::short_value("x", 'x'),
    Spec::short_only("y", 'y'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
];

/// The width of a character and the height of a line, in the formatter's units.
const COLUMN: i64 = 24;
const ROW: i64 = 40;
/// The length of a line in a manual page, which is as wide as the window.
const WIDE: i64 = 78 * COLUMN;

pub(crate) struct Plan {
    white: bool,
    undated: bool,
    anonymous: bool,
    bold_headings: bool,
    unlisted: bool,
    numbered: bool,
    no_rules: bool,
    checked: bool,
    signed: bool,
    strict: bool,
    stem: Option<String>,
    size: i64,
    level: i64,
    now: String,
    /// What the page may take. One of a stranger's has no markup of its own.
    pub reach: Reach,
}

pub(crate) fn plan(options: &[OptionValue<'_>]) -> Result<Plan, String> {
    let mut plan = Plan {
        white: false,
        undated: false,
        anonymous: false,
        bold_headings: false,
        unlisted: false,
        numbered: false,
        no_rules: false,
        checked: false,
        signed: false,
        strict: false,
        stem: None,
        size: 10,
        level: 1,
        now: Clock::read()
            .map_err(|why| format!(" fatal error: {why}"))?
            .told(),
        reach: Reach::Any,
    };
    for option in options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        let number = |least: i64| {
            let number = value.trim().parse().ok().filter(|n| *n >= least);
            number.ok_or_else(|| format!(" fatal error: bad value of -{}: '{value}'", option.name))
        };
        match option.name {
            "b" => plan.white = true,
            "C" => plan.undated = true,
            "G" => plan.anonymous = true,
            "h" => plan.bold_headings = true,
            "j" => plan.stem = Some(value.into_owned()),
            "l" => plan.unlisted = true,
            "n" => plan.numbered = true,
            "r" => plan.no_rules = true,
            "s" => plan.size = number(1)?,
            "S" => plan.level = number(1)?,
            "V" => plan.checked = true,
            "x" => match &*value {
                "4" => plan.strict = false,
                "x" => plan.strict = true,
                _ => return Err(format!(" fatal error: unknown dialect of HTML: '{value}'")),
            },
            "y" => plan.signed = true,
            _ => (),
        }
    }
    Ok(plan)
}

/// How text looks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    bold: bool,
    italic: bool,
    code: bool,
    /// In percent of the usual size.
    size: i64,
    color: Color,
    fill: Color,
    /// Above the line, or below it.
    shift: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// A line of the page before its place is known.
#[derive(Clone, Debug, Default)]
struct Line {
    v: Option<i64>,
    /// Where it begins, and where the next character goes.
    start: i64,
    end: i64,
    html: String,
    plain: String,
    /// A space of the text comes next.
    space: bool,
    /// What each open element ends with, and the look that they give.
    open: Vec<&'static str>,
    look: Option<Look>,
    linked: Option<String>,
    heading: Option<i64>,
    title: bool,
    /// The cells before this one: where each begins, and its text.
    cells: Vec<(i64, String)>,
    rule: bool,
}

/// What the page's text is in now.
#[derive(Clone, Debug, PartialEq)]
enum Block {
    None,
    Paragraph { align: Align, at: i64 },
    Lines { align: Align, at: i64 },
}

/// A table that is open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Nest {
    /// The text beside a tag, which begins at a column.
    Beside { from: i64, at: i64 },
    /// A cell of a table of the document, whose text begins at a column.
    Cell { at: Option<i64> },
    /// The table around the cells, and whether it has a row.
    Table { row: bool },
}

struct Heading {
    level: i64,
    name: String,
    html: String,
    /// The part of the document that it is in.
    part: usize,
}

struct Page {
    plan: Plan,
    errors: Vec<String>,
    /// The parts of the document, which are files with -j.
    parts: Vec<String>,
    line: Line,
    fill: bool,
    align: Align,
    indent: i64,
    block: Block,
    nests: Vec<Nest>,
    /// Where the last line was. None is at the top of a page.
    last: Option<i64>,
    link: Option<String>,
    title: Option<String>,
    headings: Vec<Heading>,
    names: HashSet<String>,
    /// The element of a label in a picture, while one is open.
    label: Option<String>,
    picture: bool,
    /// Where the list of headings goes in the first part.
    list_at: usize,
    drew: bool,
    unknown: HashSet<String>,
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && c != '\n' => (),
            c => out.push(c),
        }
    }
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    escape(text, &mut out);
    out
}

fn hex(color: Color) -> String {
    let [r, g, b] = color.rgb().map(|part| part >> 8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// An address that a browser may follow. A page must not run a program in it, and a
/// stranger's leads only into the network, to a page, or to a place in itself.
fn safe(target: &str, stranger: bool) -> bool {
    let scheme = crate::source::scheme(target).unwrap_or_default();
    match scheme.as_str() {
        "http" | "https" | "ftp" | "mailto" | "man" => true,
        "javascript" | "vbscript" | "data" => false,
        _ => !stranger || target.starts_with('#'),
    }
}

impl Line {
    fn close(&mut self) {
        while let Some(end) = self.open.pop() {
            self.html.push_str(end);
        }
        self.look = None;
        self.linked = None;
    }

    fn open(&mut self, start: &str, end: &'static str) {
        self.html.push_str(start);
        self.open.push(end);
    }

    /// Have what follows look so, and lead to `link`.
    fn dress(&mut self, look: Look, link: Option<&String>, picture: bool) {
        if self.look == Some(look) && self.linked.as_ref() == link {
            return;
        }
        self.close();
        if let Some(link) = link {
            self.open(&format!("<a href=\"{}\">", escaped(link)), "</a>");
        }
        let mut style = String::new();
        if look.size != 100 {
            let _ = write!(style, "font-size:{}%;", look.size);
        }
        if look.color != Color::Usual {
            let name = if picture { "fill" } else { "color" };
            let _ = write!(style, "{name}:{};", hex(look.color));
        }
        if look.fill != Color::Usual && !picture {
            let _ = write!(style, "background-color:{};", hex(look.fill));
        }
        if picture {
            // The language of pictures has no elements for these.
            for (on, name) in [
                (look.bold, "font-weight:bold;"),
                (look.italic, "font-style:italic;"),
                (look.code, "font-family:monospace;"),
            ] {
                if on {
                    style.push_str(name);
                }
            }
            if !style.is_empty() {
                self.open(&format!("<tspan style=\"{style}\">"), "</tspan>");
            }
        } else {
            if !style.is_empty() {
                self.open(&format!("<span style=\"{style}\">"), "</span>");
            }
            match look.shift.signum() {
                1 => self.open("<sup>", "</sup>"),
                -1 => self.open("<sub>", "</sub>"),
                _ => (),
            }
            for (on, start, end) in [
                (look.code, "<code>", "</code>"),
                (look.bold, "<b>", "</b>"),
                (look.italic, "<i>", "</i>"),
            ] {
                if on {
                    self.open(start, end);
                }
            }
        }
        self.look = Some(look);
        self.linked = link.cloned();
    }

    fn is_empty(&self) -> bool {
        self.html.is_empty() && self.cells.is_empty() && !self.rule
    }
}

impl Page {
    fn out(&mut self) -> &mut String {
        if self.parts.is_empty() {
            self.parts.push(String::new());
        }
        let last = self.parts.len() - 1;
        &mut self.parts[last]
    }

    /// How an element without an end is written.
    fn single(&self, element: &str) -> String {
        let end = if self.plan.strict { "/>" } else { ">" };
        format!("<{element}{end}")
    }

    /// The gap before the next character, in the way of the text around it. With
    /// `changes`, what follows looks otherwise.
    fn gap(&mut self, h: i64, changes: bool) {
        let line = &mut self.line;
        if line.v.is_none() || line.html.is_empty() && line.cells.is_empty() {
            line.start = h;
            line.end = h;
            line.space = false;
            return;
        }
        let columns = ((h - line.end) / COLUMN).clamp(0, 1000);
        let columns = if line.plain.is_empty() { 0 } else { columns };
        let spaces = match (self.fill, line.space) {
            _ if columns == 0 => String::new(),
            (false, _) => " ".repeat(columns as usize),
            (true, true) => " ".into(),
            // A motion is as wide as it says.
            (true, false) => "\u{a0}".repeat(columns as usize - 1) + " ",
        };
        if !spaces.is_empty() {
            if changes {
                line.close();
            }
            line.html.push_str(&spaces);
            line.plain.push(' ');
        }
        line.space = false;
    }

    fn put(&mut self, state: &State, fonts: &Fonts, text: &str) -> i64 {
        // The same character twice in one place is a bold one of a printer.
        let twice = state.h < self.line.end && self.line.plain.ends_with(text);
        let width = bu_roff::glyph_columns(text) * COLUMN;
        if twice && !text.is_empty() {
            return width;
        }
        let v = self.line.v.unwrap_or(state.v);
        let font = fonts.name(state.font);
        let style = font.strip_prefix('C').unwrap_or(font);
        let look = Look {
            // A heading is bold anyway.
            bold: style.starts_with('B') && self.line.heading.is_none(),
            italic: style.ends_with('I'),
            code: font.starts_with('C'),
            size: state.size.clamp(1, 1000) * 100 / self.plan.size,
            color: state.stroke,
            fill: state.fill,
            shift: (v - state.v).signum(),
        };
        let link = self.link.clone();
        let same = self.line.look == Some(look) && self.line.linked == link;
        self.gap(state.h, !same);
        self.line.v = Some(v);
        self.line.dress(look, link.as_ref(), self.picture);
        escape(text, &mut self.line.html);
        self.line.plain.push_str(text);
        self.line.end = state.h + width;
        width
    }

    /// Text of HTML in the line.
    fn raw(&mut self, state: &State, text: &str) {
        self.gap(state.h, true);
        self.line.v.get_or_insert(state.v);
        self.line.close();
        let text = self.known(text);
        if self.picture {
            // A drawing has no such elements in its labels, so only their text goes there.
            let parts = text
                .split('<')
                .map(|part| part.split_once('>').map_or(part, |p| p.1));
            self.line.html.extend(parts);
        } else {
            self.line.html.push_str(&text);
        }
    }

    fn end_block(&mut self) {
        let end = match self.block {
            Block::None => return,
            Block::Paragraph { .. } => "</p>\n",
            Block::Lines { .. } => "</pre>\n",
        };
        self.out().push_str(end);
        self.block = Block::None;
    }

    /// Close the innermost table's row.
    fn pop(&mut self) {
        self.end_block();
        let end = match self.nests.pop() {
            Some(Nest::Beside { .. }) => "</td></tr>\n</table>\n",
            Some(Nest::Cell { .. }) => "</td>",
            Some(Nest::Table { row: true }) => "</tr>\n</table>\n",
            Some(Nest::Table { row: false }) => "</table>\n",
            None => "",
        };
        self.out().push_str(end);
    }

    /// End what is open before something that is not text and stands further left.
    fn end_outer(&mut self) {
        self.end_line();
        while matches!(self.nests.last(), Some(Nest::Beside { at, .. }) if self.indent < *at) {
            self.pop();
        }
        self.end_block();
    }

    /// Markup of a document or a preprocessor, in the way of the page's dialect.
    fn known(&self, text: &str) -> String {
        match self.plan.strict {
            true => crate::eqn::mathml::numeric(text),
            false => text.to_owned(),
        }
    }

    /// The column from which the places here count.
    fn base(&self) -> i64 {
        match self.nests.last() {
            Some(Nest::Beside { at, .. }) => *at,
            Some(Nest::Cell { at }) => at.unwrap_or(self.indent),
            Some(Nest::Table { .. }) | None => 0,
        }
    }

    /// The left margin and the space above, as an attribute.
    fn placed(&self, at: i64, rows: i64, more: &str) -> String {
        let mut style = String::new();
        let inside = (at - self.base()).max(0);
        if inside > 0 && self.nests.is_empty() {
            // A narrow window has narrow margins.
            let _ = write!(style, "margin-left:{}%;", (inside * 100 + WIDE / 2) / WIDE);
        } else if inside > 0 {
            let _ = write!(
                style,
                "margin-left:{}em;",
                output::decimal(inside as f64 / 48.0)
            );
        }
        if rows > 0 {
            let _ = write!(style, "margin-top:{}em;", rows.min(100));
        }
        style.push_str(more);
        match style.as_str() {
            "" => String::new(),
            style => format!(" style=\"{}\"", style.trim_end_matches(';')),
        }
    }

    fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        line.close();
        if line.is_empty() {
            return;
        }
        if let Some(label) = &self.label {
            let html = format!("{label}{}</text>\n", line.html);
            self.out().push_str(&html);
            return;
        }
        let v = line.v.unwrap_or(0);
        // How many rows are free above this one.
        let rows = match self.last {
            Some(last) => (v - last) / ROW - 1,
            None => 0,
        };
        self.last = Some(v);
        if line.title {
            return self.write_title(line);
        }
        if let Some(level) = line.heading {
            return self.write_heading(line, level);
        }
        if !line.cells.is_empty() {
            return self.write_row(line, rows);
        }
        while let Some(Nest::Beside { at, .. }) = self.nests.last() {
            if line.start >= *at {
                break;
            }
            self.pop();
        }
        if let Some(Nest::Cell { at }) = self.nests.last_mut() {
            at.get_or_insert(line.start);
        }
        if line.rule {
            self.end_block();
            let rule = self.single("hr") + "\n";
            return self.out().push_str(&rule);
        }
        if self.fill || self.align != Align::Left {
            self.write_paragraph(line, rows);
        } else {
            self.write_lines(line, rows);
        }
    }

    fn write_paragraph(&mut self, line: Line, rows: i64) {
        let (align, at) = (self.align, line.start);
        let goes_on = match self.block {
            Block::Paragraph {
                align: before,
                at: first,
            } => before == align && (first == at || align != Align::Left),
            _ => false,
        };
        if goes_on && rows <= 0 {
            let end = self.single("br") + "\n";
            self.out().push_str(&end);
        } else {
            self.end_block();
            // The lines after the first one can begin elsewhere.
            let hangs = self.indent - at;
            let (at, more) = match align {
                Align::Left if hangs != 0 && self.fill && self.indent > 0 => (
                    self.indent,
                    format!("text-indent:{}em;", output::decimal(-hangs as f64 / 48.0)),
                ),
                Align::Left => (at, String::new()),
                Align::Center => (0, "text-align:center;".into()),
                Align::Right => (0, "text-align:right;".into()),
            };
            let start = format!("<p{}>", self.placed(at, rows, &more));
            self.out().push_str(&start);
            self.block = Block::Paragraph {
                align,
                at: line.start,
            };
        }
        self.out().push_str(&line.html);
    }

    fn write_lines(&mut self, line: Line, rows: i64) {
        let from = match self.block {
            Block::Lines { align, at } if align == self.align && line.start >= at => {
                let ends = "\n".repeat(rows.clamp(0, 100) as usize + 1);
                self.out().push_str(&ends);
                at
            }
            _ => {
                self.end_block();
                let least = self.base();
                let at = self.indent.clamp(least, line.start.max(least));
                let start = format!("<pre{}>", self.placed(at, rows, ""));
                self.out().push_str(&start);
                self.block = Block::Lines {
                    align: self.align,
                    at,
                };
                at
            }
        };
        let indent = " ".repeat(((line.start - from) / COLUMN).clamp(0, 1000) as usize);
        self.out().push_str(&indent);
        self.out().push_str(&line.html);
    }

    fn write_title(&mut self, line: Line) {
        while !self.nests.is_empty() {
            self.pop();
        }
        self.end_block();
        let html = if self.plan.bold_headings {
            format!(
                "<p style=\"text-align:center\"><b style=\"font-size:150%\">{}</b></p>\n",
                line.html
            )
        } else {
            format!("<h1>{}</h1>\n", line.html)
        };
        self.out().push_str(&html);
        if self.title.is_none() {
            self.title = Some(line.plain);
            self.list_at = self.parts[0].len();
        }
    }

    fn write_heading(&mut self, line: Line, level: i64) {
        while !self.nests.is_empty() {
            self.pop();
        }
        self.end_block();
        if self.plan.stem.is_some() && level <= self.plan.level {
            self.out();
            self.parts.push(String::new());
        }
        let number = self.headings.len() + 1;
        let mut name = match self.plan.numbered {
            true => format!("heading{number}"),
            false => line.plain.split_whitespace().collect::<Vec<_>>().join("_"),
        };
        if name.is_empty() || !self.names.insert(name.clone()) {
            let _ = write!(name, "-{number}");
            self.names.insert(name.clone());
        }
        let element = (level + 1).clamp(2, 6);
        let id = escaped(&name);
        let html = if self.plan.bold_headings {
            format!(
                "<p style=\"margin-top:1em\"><b id=\"{id}\" style=\"font-size:120%\">{}</b></p>\n",
                line.html
            )
        } else {
            format!("<h{element} id=\"{id}\">{}</h{element}>\n", line.html)
        };
        self.out().push_str(&html);
        // A link in a link would be none.
        let shown = escaped(line.plain.trim());
        let part = self.parts.len() - 1;
        self.headings.push(Heading {
            level,
            name,
            html: shown,
            part,
        });
    }

    /// A line with columns, which are a tag and its text, or cells of a list.
    fn write_row(&mut self, line: Line, rows: i64) {
        let from = line.cells[0].0;
        while let Some(Nest::Beside { from: outer, at }) = self.nests.last() {
            // Another item of the same list is another row.
            if from >= *at || *outer == from && line.start == *at {
                break;
            }
            self.pop();
        }
        self.end_block();
        let next = matches!(self.nests.last(), Some(Nest::Beside { from: outer, at })
            if *outer == from && line.start == *at);
        let top = if rows > 0 {
            format!("padding-top:{}em;", rows.min(100))
        } else {
            String::new()
        };
        let mut out = String::new();
        if next {
            out += "</td></tr>\n";
        } else {
            let _ = writeln!(out, "<table{}>", self.placed(from, 0, ""));
        }
        out += "<tr>";
        let ends = line.cells.iter().skip(1).map(|c| c.0).chain([line.start]);
        for ((start, html), end) in line.cells.iter().zip(ends) {
            let least = output::decimal((end - start).max(0) as f64 / 48.0);
            let _ = writeln!(out, "<td style=\"{top}min-width:{least}em\">{html}</td>");
        }
        let top = top.trim_end_matches(';');
        out += &match top {
            "" => "<td>".to_owned(),
            top => format!("<td style=\"{top}\">"),
        };
        self.out().push_str(&out);
        if !next {
            self.nests.push(Nest::Beside {
                from,
                at: line.start,
            });
        }
        // The text goes on in the same way below.
        self.block = Block::Paragraph {
            align: Align::Left,
            at: line.start,
        };
        let start = "<p>".to_owned() + &line.html;
        self.out().push_str(&start);
    }

    fn close_cell(&mut self) {
        self.end_line();
        while matches!(self.nests.last(), Some(Nest::Beside { .. })) {
            self.pop();
        }
        self.end_block();
        if matches!(self.nests.last(), Some(Nest::Cell { .. })) {
            self.pop();
        }
    }

    /// Leave markup out that the preprocessors did not write.
    fn refuse(&mut self, what: &str) {
        self.errors
            .push(format!("warning: markup is left out: '{what}'"));
    }

    /// What the formatter and the preprocessors of this project say.
    fn tag(&mut self, state: &State, tag: &str) {
        let (name, value) = tag.split_once(' ').unwrap_or((tag, ""));
        let number = value.trim().parse().unwrap_or(0);
        let word = |value: &str| {
            let known = |c: char| c.is_ascii_alphanumeric() || "#.".contains(c);
            value.chars().all(known)
        };
        let anew = |text: &str| crate::markup::anew(text, self.plan.reach.is_strict());
        let markup = match (name, value.split_once(' ')) {
            ("table", Some((_, style))) => crate::markup::is_style(style).then(String::new),
            ("draw", Some((how, element))) if word(how) => anew(&format!("<{element}>")),
            ("draw", _) => None,
            ("label", _) => anew(&format!("<text {value}>")),
            ("td", _) if !value.starts_with("<td") => None,
            ("td" | "block" | "picture", _) => anew(value),
            _ => Some(String::new()),
        };
        let Some(markup) = markup else {
            return self.refuse(name);
        };
        match name {
            "fi" => self.fill = number != 0,
            "ce" | "rj" => {
                let kind = if name == "ce" {
                    Align::Center
                } else {
                    Align::Right
                };
                match number {
                    0 if self.align == kind => self.align = Align::Left,
                    0 => (),
                    _ => self.align = kind,
                }
            }
            "in" => self.indent = number,
            "NH" => self.line.heading = Some(number.max(1)),
            "tl" => self.line.title = true,
            "col" => {
                self.line.close();
                if number > 1 && self.line.v.is_some() {
                    let html = std::mem::take(&mut self.line.html);
                    let html = html.trim_end_matches([' ', '\u{a0}']).to_owned();
                    self.line.cells.push((self.line.start, html));
                    self.line.plain.clear();
                    self.line.start = state.h;
                    self.line.end = state.h;
                    self.line.space = false;
                }
            }
            "table" => {
                self.end_outer();
                let (place, style) = value.split_once(' ').unwrap_or((value, ""));
                let rows = self.last.map_or(0, |last| (state.v - last) / ROW).min(1);
                let (at, more) = match place {
                    "center" => (0, format!("margin-left:auto;margin-right:auto;{style}")),
                    _ => (self.indent, style.to_owned()),
                };
                let style = self.placed(at, rows, &format!("border-collapse:collapse;{more}"));
                self.out().push_str(&format!("<table{style}>\n"));
                self.nests.push(Nest::Table { row: false });
            }
            "tr" => {
                self.close_cell();
                if let Some(Nest::Table { row }) = self.nests.last_mut() {
                    let end = if std::mem::replace(row, true) {
                        "</tr>\n<tr>"
                    } else {
                        "<tr>"
                    };
                    self.out().push_str(end);
                }
            }
            "td" => {
                self.close_cell();
                if !matches!(self.nests.last(), Some(Nest::Table { row: true })) {
                    return;
                }
                self.out().push_str(&markup);
                self.nests.push(Nest::Cell { at: None });
                self.last = None;
            }
            "/table" => {
                self.close_cell();
                if let Some(Nest::Table { row }) = self.nests.last().copied() {
                    self.nests.pop();
                    self.out().push_str(if row {
                        "</tr>\n</table>\n"
                    } else {
                        "</table>\n"
                    });
                }
                self.last = Some(state.v);
            }
            "rule" => {
                self.end_line();
                self.end_block();
                let rule = self.single("hr") + "\n";
                self.out().push_str(&rule);
            }
            "block" => {
                self.end_outer();
                let text = self.known(&markup);
                self.out().push_str(&text);
                self.out().push('\n');
                self.last = Some(state.v);
            }
            "picture" => {
                self.end_outer();
                let start = format!("<div{}>{markup}\n", self.placed(self.indent, 0, ""));
                self.out().push_str(&start);
            }
            "/picture" => {
                self.end_line();
                self.out().push_str("</svg></div>\n");
                self.last = Some(state.v);
            }
            "draw" => {
                let how = value.split(' ').next().unwrap_or_default();
                let element = markup.trim_end_matches('>');
                let line = match state.stroke {
                    Color::Usual => "currentColor".to_owned(),
                    color => hex(color),
                };
                let paint = match how {
                    "head" => format!("fill=\"{line}\""),
                    "fill" => format!("fill=\"{}\"", hex(state.fill)),
                    gray if gray.starts_with('#') => format!("fill=\"{gray}\""),
                    thick => format!("fill=\"none\" stroke=\"{line}\" stroke-width=\"{thick}\""),
                };
                self.out().push_str(&format!("{element} {paint}/>\n"));
            }
            "label" => {
                self.end_line();
                self.picture = true;
                self.label = Some(markup);
            }
            "/label" => {
                self.end_line();
                self.picture = false;
                self.label = None;
                self.last = Some(state.v);
            }
            _ => (),
        }
    }

    /// Links to the headings.
    fn list(&self) -> String {
        let mut out = String::new();
        if self.headings.is_empty() || self.plan.unlisted {
            return out;
        }
        for heading in &self.headings {
            let file = match (&self.plan.stem, heading.part) {
                (Some(stem), part) if part > 0 => {
                    escaped(&format!("{}-{part}.html", file_name(stem)))
                }
                _ => String::new(),
            };
            let inset = match heading.level {
                0 | 1 => "",
                _ => "&#160;&#160;",
            };
            let _ = writeln!(
                out,
                "{inset}<a href=\"{file}#{}\">{}</a>{}",
                escaped(&heading.name),
                heading.html,
                self.single("br")
            );
        }
        out = format!("<p>{}</p>\n", out.trim_end());
        if !self.plan.no_rules {
            out += &(self.single("hr") + "\n");
        }
        out
    }

    fn head(&self, title: &str) -> String {
        let mut out = String::new();
        if self.plan.strict {
            out += "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n\
                    <html xmlns=\"http://www.w3.org/1999/xhtml\">\n";
        } else {
            out += "<!DOCTYPE html>\n<html>\n";
        }
        out += "<head>\n";
        for element in [
            "meta charset=\"utf-8\"",
            "meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"",
        ] {
            out += &(self.single(element) + "\n");
        }
        if !self.plan.anonymous {
            out += "<!-- Creator: groff (Wonderland) -->\n";
        }
        if !self.plan.undated {
            let _ = writeln!(out, "<!-- CreationDate: {} -->", self.plan.now);
        }
        let background = if self.plan.white {
            "body { background: white }\n"
        } else {
            ""
        };
        let _ = write!(
            out,
            "<title>{}</title>\n<style>\n{background}\
             h1 {{ text-align: center }}\n\
             p, pre, table {{ margin: 0 }}\n\
             pre {{ overflow-x: auto }}\n\
             td {{ vertical-align: top; padding: 0 }}\n\
             svg {{ max-width: 100% }}\n\
             </style>\n</head>\n<body>\n",
            escaped(title)
        );
        out
    }

    fn foot(&self) -> String {
        let mut out = String::new();
        if self.plan.checked {
            out += "<p><a href=\"https://validator.w3.org/check?uri=referer\">Check this page</a>";
            if self.plan.signed {
                out += " <i>This document was produced using groff (Wonderland).</i>";
            }
            out += "</p>\n";
        }
        out + "</body>\n</html>\n"
    }

    /// The whole document. With -j, its parts are written to files.
    fn finish(mut self) -> Result<Converted, String> {
        self.out();
        let title = self.title.clone().or_else(|| {
            let first = self.headings.first()?;
            Some(first.name.clone())
        });
        let title = title.unwrap_or_default();
        let list = self.list();
        let at = self.list_at;
        self.parts[0].insert_str(at, &list);
        let rule = match self.plan.no_rules {
            true => String::new(),
            false => self.single("hr") + "\n",
        };
        let parts = std::mem::take(&mut self.parts);
        let first = self.head(&title) + &parts[0];
        if let Some(stem) = &self.plan.stem {
            let short = escaped(&file_name(stem));
            for (n, part) in parts.iter().enumerate().skip(1) {
                let mut ways = Vec::new();
                if n > 1 {
                    ways.push(format!("<a href=\"{short}-{}.html\">prev</a>", n - 1));
                }
                if n + 1 < parts.len() {
                    ways.push(format!("<a href=\"{short}-{}.html\">next</a>", n + 1));
                }
                ways.push(format!("<a href=\"{short}.html\">top</a>"));
                let ways = format!("<p>[ {} ]</p>\n", ways.join(" | "));
                let page = self.head(&title) + &ways + &rule + part + &rule + &ways + &self.foot();
                let path = format!("{stem}-{n}.html");
                bu_sys::replace_file(path.as_ref(), 0o666, |file| file.write_all(page.as_bytes()))
                    .map_err(|e| {
                        format!(
                            " fatal error: can't write '{path}': {}",
                            bu_diag::file_error(&e)
                        )
                    })?;
            }
        }
        let document = first + &rule + &self.foot();
        Ok((document.into_bytes(), self.errors))
    }
}

/// A file's name without its folder, for a link to one in the same folder.
fn file_name(stem: &str) -> String {
    stem.rsplit('/').next().unwrap_or(stem).to_owned()
}

impl Driver for Page {
    fn errors(&mut self) -> &mut Vec<String> {
        &mut self.errors
    }

    fn device(&mut self, name: &str) -> Result<(), String> {
        match Device::named(name) {
            Some(Device::Html) => Ok(()),
            _ => Err(format!("cannot load description of '{name}' device")),
        }
    }

    fn page(&mut self, _number: i64) {
        self.last = None;
    }

    fn end_page(&mut self, _length: i64) {
        self.end_line();
        self.end_block();
    }

    fn glyph(&mut self, state: &State, fonts: &Fonts, name: &str) -> i64 {
        match bu_roff::printed(Device::Html, name) {
            // What a reader copies from the page should be what is typed.
            Some(text) if text == "\u{2010}" => self.put(state, fonts, "-"),
            Some(text) => self.put(state, fonts, &text),
            None => {
                if self.unknown.insert(name.to_owned()) {
                    self.errors
                        .push(format!("error: the device has no '{name}'"));
                }
                COLUMN
            }
        }
    }

    fn numbered(&mut self, state: &State, fonts: &Fonts, code: i64) -> i64 {
        let c = u32::try_from(code).ok().and_then(char::from_u32);
        c.map_or(0, |c| self.put(state, fonts, c.encode_utf8(&mut [0; 4])))
    }

    fn figure(&mut self, _state: &State, _fonts: &Fonts, figure: &Figure) {
        match figure {
            Figure::Line([across, 0]) if self.line.html.is_empty() && across.abs() > COLUMN => {
                self.line.rule = true;
            }
            _ if !std::mem::replace(&mut self.drew, true) => {
                let what = "warning: a drawing outside of pic's pictures is left out";
                self.errors.push(what.into());
            }
            _ => (),
        }
    }

    fn special(&mut self, state: &State, _fonts: &Fonts, command: &str) {
        let command = String::from_utf8_lossy(&crate::source::bytes(command)).into_owned();
        if let Some(tag) = command.strip_prefix("devtag:.") {
            self.tag(state, tag);
        } else if let Some(text) = command.strip_prefix("html:") {
            let text = text.strip_prefix(' ').unwrap_or(text);
            if !self.plan.reach.is_strict() {
                return self.raw(state, text);
            }
            match crate::markup::anew(text, true) {
                Some(text) => self.raw(state, &text),
                None => self.refuse("html:"),
            }
        } else if let Some(target) = command.strip_prefix("tty: link") {
            let target = target.trim();
            let safe = !target.is_empty() && safe(target, self.plan.reach.is_strict());
            self.link = safe.then(|| target.to_owned());
        }
    }

    fn line(&mut self) {
        self.end_line();
    }

    fn space(&mut self) {
        self.line.space = true;
    }
}

/// The documents as a page, and what is wrong with them.
pub(crate) fn convert(plan: Plan, inputs: &[Input]) -> Result<Converted, String> {
    let reach = plan.reach.clone();
    let mut page = Page {
        plan,
        errors: Vec::new(),
        parts: Vec::new(),
        line: Line::default(),
        fill: true,
        align: Align::Left,
        indent: 0,
        block: Block::None,
        nests: Vec::new(),
        last: None,
        link: None,
        title: None,
        headings: Vec::new(),
        names: HashSet::new(),
        label: None,
        picture: false,
        list_at: 0,
        drew: false,
        unknown: HashSet::new(),
    };
    for input in inputs {
        output::drive(input, &mut page, &reach)?;
    }
    page.end_line();
    while !page.nests.is_empty() {
        page.pop();
    }
    page.end_block();
    page.finish()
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
