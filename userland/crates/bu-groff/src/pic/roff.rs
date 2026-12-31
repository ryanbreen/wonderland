//! A picture as input of the formatter. Every stroke and every text is a line of its
//! own, after which the formatter goes back to the line before it.
use super::draw::{Drawn, Paper, Pen, Shape};
use super::run::{sub, Point};
use std::fmt::Write as _;

pub struct Roff {
    pub out: Vec<u8>,
    /// Use only what every postprocessor of troff knows.
    pub plain: bool,
    thick: Option<f64>,
    /// What stands before and after a shape for its colors.
    colors: (String, String),
}

/// A length in inches.
struct In(f64);
impl std::fmt::Display for In {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = (self.0 * 1000.0).round() / 1000.0 + 0.0;
        write!(f, "{n:.3}i")
    }
}

/// Points around a first one, as \D takes them.
fn moves(points: &[Point]) -> String {
    let mut text = String::new();
    for pair in points.windows(2) {
        let by = sub(rounded(pair[1]), rounded(pair[0]));
        let _ = write!(text, " {} {}", In(by.0), In(by.1));
    }
    text
}

fn rounded(p: Point) -> Point {
    let one = |n: f64| (n * 1000.0).round() / 1000.0;
    (one(p.0), one(p.1))
}

/// Characters that can stand around an argument, and mean nothing in it.
const AROUND: &[u8] = b"'\"@~^`!|;_\x02\x03\x05\x06";

impl Roff {
    pub fn new(plain: bool) -> Self {
        Roff {
            out: Vec::new(),
            plain,
            thick: None,
            colors: Default::default(),
        }
    }

    /// Begin a picture of this size.
    pub fn begin(&mut self, width: f64) {
        self.request(".nr pic*fill \\n[.u]\n.nf");
        self.request(&format!("\\h'{}'\n.sp -1", In(width)));
    }

    /// End it, `height` below its top, or at its top.
    pub fn end(&mut self, height: Option<f64>) {
        if self.thick.is_some_and(|t| t >= 0.0) {
            self.thickness(-1.0);
        }
        if let Some(height) = height {
            self.request(&format!(".sp {}+1v", In(height)));
        }
        self.request(".if \\n[pic*fill] .fi");
    }

    fn request(&mut self, line: &str) {
        self.out.extend_from_slice(line.as_bytes());
        self.out.push(b'\n');
    }

    fn put(&mut self, at: Point, what: &str) {
        let at = rounded(at);
        let (before, after) = self.colors.clone();
        self.request(&format!(
            "\\v'{}'\\h'{}'{before}{what}{after}\n.sp -1",
            In(at.1),
            In(at.0)
        ));
    }

    /// Draw with these colors for lines and for what is filled.
    fn color(&mut self, line: Option<&str>, fill: Option<&str>) {
        self.colors = Default::default();
        for (color, letter) in [(line, 'm'), (fill, 'M')] {
            if let Some(color) = color {
                self.colors.0.push_str(&format!("\\{letter}[{color}]"));
                self.colors.1.push_str(&format!("\\{letter}[]"));
            }
        }
    }

    fn thickness(&mut self, thick: f64) {
        let thick = if thick < 0.0 { -1.0 } else { thick };
        if self.plain || self.thick == Some(thick) {
            return;
        }
        self.thick = Some(thick);
        let size = if thick < 0.0 {
            "-1p".into()
        } else {
            format!("{thick:.3}p")
        };
        self.typeset(&format!("\\D't {size}'"));
    }

    /// Something that terminals do not know.
    fn typeset(&mut self, what: &str) {
        self.request(&format!(".if t \\{{\\\n{what}\n.sp -1\n.\\}}"));
    }

    fn shape(&mut self, shape: &Shape, filled: bool) {
        match shape {
            Shape::Polygon(points) if !self.plain => {
                let kind = if filled { 'P' } else { 'p' };
                self.put(points[0], &format!("\\D'{kind}{}'", moves(points)));
            }
            Shape::Polygon(points) => {
                for i in 0..points.len() {
                    let pair = [points[i], points[(i + 1) % points.len()]];
                    self.put(pair[0], &format!("\\D'l{}'", moves(&pair)));
                }
            }
            Shape::Path(points) => {
                self.put(points[0], &format!("\\D'l{}'", moves(points)));
            }
            Shape::Spline(points) => self.put(points[0], &format!("\\D'~{}'", moves(points))),
            Shape::Ellipse(center, half) => {
                let from = (center.0 - half.0, center.1);
                let size = match (half.0 == half.1, filled) {
                    (true, true) => format!("C {}", In(half.0 * 2.0)),
                    (true, false) => format!("c {}", In(half.0 * 2.0)),
                    (false, true) => format!("E {} {}", In(half.0 * 2.0), In(half.1 * 2.0)),
                    (false, false) => format!("e {} {}", In(half.0 * 2.0), In(half.1 * 2.0)),
                };
                self.put(from, &format!("\\D'{size}'"));
            }
            Shape::Arc(arc) => {
                self.put(
                    arc.start,
                    &format!("\\D'a{}'", moves(&[arc.start, arc.center, arc.end])),
                );
            }
            Shape::Dot(at) if self.plain => self.put(*at, "\\h'-(\\w'.'u/2u)'."),
            Shape::Dot(at) => self.put(*at, "\\D'l 0 0'"),
        }
    }

    fn text(&mut self, at: Point, text: &super::run::Text, line: usize, lines: usize) {
        if text.text.is_empty() {
            return;
        }
        let mut free = AROUND.iter().filter(|c| !text.text.contains(c));
        let (Some(outer), Some(inner)) = (free.next(), free.next()) else {
            return;
        };
        let at = rounded(at);
        let half_lines = 2 * line as i64 - (lines as i64 - 1) - i64::from(text.up);
        // One motion each, because terminals round each of them.
        let mut out = format!("\\v'({half_lines}v/2u)+.22m+{}'\\h", In(at.1)).into_bytes();
        out.push(*outer);
        out.extend_from_slice(format!("{}", In(at.0)).as_bytes());
        if text.side >= 0 {
            // The width is that of the text itself, so that eqn sets both alike.
            out.extend_from_slice(b"-(\\w");
            out.push(*inner);
            out.extend_from_slice(&text.text);
            out.push(*inner);
            out.extend_from_slice(if text.side == 0 { b"u/2u)" } else { b"u)" });
        }
        out.push(*outer);
        out.extend_from_slice(&text.text);
        out.extend_from_slice(b"\n.sp -1\n");
        self.out.extend_from_slice(&out);
    }
}

impl Paper for Roff {
    fn draw(&mut self, drawn: Drawn<'_>, pen: Pen<'_>) {
        let outline = pen.color.filter(|_| !self.plain);
        match drawn {
            Drawn::Fill(shape, gray, color) => {
                if self.plain {
                    return;
                }
                match color {
                    Some(_) => (),
                    None if gray > 1.0 => self.typeset("\\D'Fg 0'"),
                    None => self.typeset(&format!("\\D'Fg {:.3}'", 1.0 - gray.max(0.0))),
                }
                self.color(None, color);
                self.request(".if t \\{\\");
                self.shape(&shape, true);
                self.request(".\\}");
            }
            Drawn::Stroke(shape) => {
                self.thickness(pen.thick);
                self.color(outline, None);
                self.shape(&shape, false);
            }
            Drawn::Head(points) => {
                let shape = Shape::Polygon(points.to_vec());
                if self.plain {
                    self.shape(&Shape::Path(vec![points[1], points[0], points[2]]), false);
                    return;
                }
                if outline.is_none() {
                    self.typeset("\\D'Fg 0'");
                }
                self.color(outline, outline);
                self.thickness(0.1);
                self.request(".if t \\{\\");
                self.shape(&shape, true);
                self.shape(&shape, false);
                self.request(".\\}");
            }
            Drawn::Text(at, text, line, lines) => self.text(at, text, line, lines),
            Drawn::Turn(at, Some(angle)) => self.put(
                at,
                &format!(
                    "\\X'ps: exec gsave currentpoint currentpoint translate {:.4} rotate \
                     neg exch neg exch translate'",
                    -angle
                ),
            ),
            Drawn::Turn(at, None) => self.put(at, "\\X'ps: exec grestore'"),
        }
        self.colors = Default::default();
    }

    fn line(&mut self, line: &[u8], number: usize) {
        self.request(&format!(".lf {number}"));
        self.out.extend_from_slice(line);
        self.out.push(b'\n');
    }
}
