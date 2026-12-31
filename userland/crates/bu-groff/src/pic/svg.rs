//! A picture for a web page, in W3C's language for drawings. The formatter sets the
//! labels and knows the colors, so every part is a line of its own for the driver.
use super::draw::{Arc, Drawn, Paper, Pen, Shape};
use super::run::{length, sub, Point};
use crate::output::decimal;
use std::fmt::Write as _;

pub struct Svg {
    pub out: Vec<u8>,
    /// How the labels are turned.
    turn: Option<(Point, f64)>,
}

/// Points for an inch, which are the units of the drawing.
const INCH: f64 = 72.0;

fn at(p: Point) -> String {
    format!("{} {}", decimal(p.0 * INCH), decimal(p.1 * INCH))
}

fn path(points: &[Point], end: &str) -> String {
    let mut text = String::from("path d=\"");
    for (i, p) in points.iter().enumerate() {
        let _ = write!(text, "{}{}", if i == 0 { 'M' } else { 'L' }, at(*p));
    }
    text + end + "\""
}

fn arc(arc: &Arc) -> String {
    let radius = length(sub(arc.start, arc.center));
    let turn = |p: Point| (arc.center.1 - p.1).atan2(p.0 - arc.center.0);
    let sweep = (turn(arc.end) - turn(arc.start)).rem_euclid(std::f64::consts::TAU);
    let large = i32::from(sweep > std::f64::consts::PI);
    let radius = decimal(radius * INCH);
    format!(
        "path d=\"M{}A{radius} {radius} 0 {large} 0 {}\"",
        at(arc.start),
        at(arc.end)
    )
}

/// The curve that troff draws: from the first point straight to the middle of the first
/// side, and round every point to the middle of the next side.
fn spline(points: &[Point]) -> String {
    let middle = |a: Point, b: Point| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let [first, second, .., last] = points else {
        return path(points, "");
    };
    let mut text = format!("path d=\"M{}L{}", at(*first), at(middle(*first, *second)));
    for pair in points[1..].windows(2) {
        let _ = write!(text, "Q{} {}", at(pair[0]), at(middle(pair[0], pair[1])));
    }
    let _ = write!(text, "L{}\"", at(*last));
    text
}

fn element(shape: &Shape) -> String {
    match shape {
        Shape::Path(points) => path(points, ""),
        Shape::Polygon(points) => path(points, "Z"),
        Shape::Spline(points) => spline(points),
        Shape::Arc(part) => arc(part),
        Shape::Ellipse(center, half) => format!(
            "ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"",
            decimal(center.0 * INCH),
            decimal(center.1 * INCH),
            decimal(half.0 * INCH),
            decimal(half.1 * INCH)
        ),
        // A line without a length is a dot when its ends are round.
        Shape::Dot(place) => format!("path stroke-linecap=\"round\" d=\"M{0}L{0}\"", at(*place)),
    }
}

impl Svg {
    pub fn new() -> Self {
        Svg {
            out: Vec::new(),
            turn: None,
        }
    }

    fn request(&mut self, line: &str) {
        self.out.extend_from_slice(line.as_bytes());
        self.out.push(b'\n');
    }

    pub fn begin(&mut self, width: f64, height: f64) {
        let (wide, high) = (decimal(width * INCH), decimal(height * INCH));
        // Half of a line at the edge is outside.
        let (more, tall) = (decimal(width * INCH + 2.0), decimal(height * INCH + 2.0));
        self.request(&format!(
            ".br\n.output x X devtag:.picture <svg xmlns=\"http://www.w3.org/2000/svg\" \
             width=\"{more}pt\" height=\"{tall}pt\" viewBox=\"-1 -1 {more} {tall}\" \
             role=\"img\" aria-label=\"A picture, {wide} by {high} points\" \
             style=\"font-size:10px\">"
        ));
    }

    pub fn end(&mut self) {
        self.request(".br\n.output x X devtag:./picture");
    }

    /// `how` says what the driver does with the colors of the formatter.
    fn part(&mut self, how: &str, shape: &Shape, [line, fill]: [Option<&str>; 2]) {
        let mut out = String::new();
        let mut back = String::new();
        for (color, letter) in [(line, 'm'), (fill, 'M')] {
            if let Some(color) = color {
                let _ = write!(out, "\\{letter}[{color}]");
                let _ = write!(back, "\\{letter}[]");
            }
        }
        let element = element(shape);
        self.request(&format!(
            "{out}\\X\u{1}devtag:.draw {how} {element}\u{1}{back}\n.br"
        ));
    }
}

impl Paper for Svg {
    fn draw(&mut self, drawn: Drawn<'_>, pen: Pen<'_>) {
        // The usual thickness is a 25th of the size of the text.
        let thick = decimal(if pen.thick < 0.0 {
            0.4
        } else {
            pen.thick.max(0.1)
        });
        match drawn {
            Drawn::Fill(shape, gray, color) => {
                let gray = ((1.0 - gray.clamp(0.0, 1.0)) * 255.0).round() as u8;
                let how = match color {
                    Some(_) => "fill".into(),
                    None => format!("#{gray:02x}{gray:02x}{gray:02x}"),
                };
                self.part(&how, &shape, [None, color]);
            }
            Drawn::Stroke(shape) => self.part(&thick, &shape, [pen.color, None]),
            Drawn::Head(points) => {
                self.part("head", &Shape::Polygon(points.to_vec()), [pen.color, None]);
            }
            Drawn::Text(place, text, line, lines) if !text.text.is_empty() => {
                let half_lines = 2 * line as i64 - (lines as i64 - 1) - i64::from(text.up);
                let y = place.1 * INCH + half_lines as f64 * 6.0 + 2.2;
                let anchor = match text.side {
                    0 => "middle",
                    1.. => "end",
                    _ => "start",
                };
                let turn = self.turn.map_or(String::new(), |(place, angle)| {
                    format!(" transform=\"rotate({} {})\"", decimal(-angle), at(place))
                });
                self.request(&format!(
                    ".output x X devtag:.label x=\"{}\" y=\"{}\" text-anchor=\"{anchor}\"{turn}",
                    decimal(place.0 * INCH),
                    decimal(y)
                ));
                self.out.extend_from_slice(b"\\&");
                self.out.extend_from_slice(&text.text);
                self.request("\n.br\n.output x X devtag:./label");
            }
            Drawn::Text(..) => (),
            Drawn::Turn(place, angle) => self.turn = angle.map(|angle| (place, angle)),
        }
    }

    fn line(&mut self, line: &[u8], number: usize) {
        self.request(&format!(".lf {number}"));
        self.out.extend_from_slice(line);
        self.out.push(b'\n');
    }
}
