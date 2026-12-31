//! A picture as input of TeX: a box that holds \special commands of tpic, as a driver
//! that knows version 2 of them takes them, with positions in thousandths of an inch.
use super::draw::{Drawn, Paper, Pen, Shape};
use super::run::{sub, Point, Text};
use std::f64::consts::PI;

pub struct Tex {
    pub out: Vec<u8>,
    /// -c: lines with a period are commands of TeX, and .ps gives the thickness.
    pub compatible: bool,
    /// -z: dots are lines without a length.
    pub zero: bool,
    /// The usual thickness, in thousandths of an inch.
    usual: f64,
    pen: Option<i64>,
}

fn mils(n: f64) -> i64 {
    (n * 1000.0).round() as i64
}

impl Tex {
    pub fn new(compatible: bool, zero: bool) -> Self {
        Tex {
            out: Vec::new(),
            compatible,
            zero,
            usual: 8.0,
            pen: None,
        }
    }

    pub fn begin(&mut self, name: &str, width: f64) {
        self.say(&format!(
            "\\expandafter\\ifx\\csname {name}\\endcsname\\relax\n  \\csname newbox\\expandafter\\endcsname\
             \\csname {name}\\endcsname\n\\fi\n\\expandafter\\setbox\\csname {name}\\endcsname\n\
             =\\vtop{{\\vskip 0pt\\hbox to {width:.3}in{{%"
        ));
    }

    pub fn end(&mut self, height: f64) {
        self.say(&format!(
            "\\vrule height 0pt depth {height:.3}in width 0pt\\hss}}}}"
        ));
    }

    fn say(&mut self, line: &str) {
        self.out.extend_from_slice(line.as_bytes());
        self.out.push(b'\n');
    }
    fn special(&mut self, text: &str) {
        self.say(&format!("\\special{{{text}}}%"));
    }

    fn thickness(&mut self, thick: f64) {
        let mils = if thick < 0.0 {
            self.usual
        } else {
            thick / 72.0 * 1000.0
        }
        .round() as i64;
        if self.pen != Some(mils) {
            self.pen = Some(mils);
            self.special(&format!("pn {mils}"));
        }
    }

    fn path(&mut self, points: &[Point], end: &str) {
        for p in points {
            self.special(&format!("pa {} {}", mils(p.0), mils(p.1)));
        }
        self.special(end);
    }

    fn shape(&mut self, shape: &Shape, end: &str) {
        match shape {
            Shape::Path(points) => self.path(points, end),
            Shape::Polygon(points) => {
                let mut all = points.clone();
                all.extend(points.first());
                self.path(&all, end);
            }
            Shape::Spline(points) => self.path(points, "sp"),
            Shape::Ellipse(center, half) => {
                let kind = if end == "ip" { "ia" } else { "ar" };
                self.special(&format!(
                    "{kind} {} {} {} {} 0 6.28319",
                    mils(center.0),
                    mils(center.1),
                    mils(half.0),
                    mils(half.1)
                ));
            }
            Shape::Arc(arc) => {
                // Angles of tpic go with the clock.
                let turn = |p: Point| {
                    (p.1 - arc.center.1)
                        .atan2(p.0 - arc.center.0)
                        .rem_euclid(2.0 * PI)
                };
                let radius = super::run::length(sub(arc.start, arc.center));
                let (from, mut to) = (turn(arc.end), turn(arc.start));
                if to < from {
                    to += 2.0 * PI;
                }
                self.special(&format!(
                    "ar {} {} {radius} {radius} {from:.5} {to:.5}",
                    mils(arc.center.0),
                    mils(arc.center.1),
                    radius = mils(radius)
                ));
            }
            Shape::Dot(at) if self.zero => self.path(&[*at, *at], end),
            Shape::Dot(at) => {
                let half = self.pen.unwrap_or(8) as f64 / 2000.0;
                self.special("sh 1");
                self.special(&format!(
                    "ia {} {} {r} {r} 0 6.28319",
                    mils(at.0),
                    mils(at.1),
                    r = mils(half)
                ));
            }
        }
    }

    fn text(&mut self, at: Point, text: &Text, line: usize, lines: usize) {
        let up = (lines as f64 - 1.0) / 2.0 - line as f64 + f64::from(text.up) / 2.0;
        let (before, after) = match text.side {
            0 => ("\\hss ", "\\hss"),
            1.. => ("\\hss ", ""),
            _ => ("", "\\hss"),
        };
        let head = format!(
            "\\rlap{{\\kern {:.3}in\\smash{{\\lower {:.3}in\\hbox to 0pt{{{before}\\lower .5ex\
             \\hbox{{\\raise {up:.1}\\baselineskip\\hbox{{",
            at.0, at.1
        );
        self.out.extend_from_slice(head.as_bytes());
        self.out.extend_from_slice(&text.text);
        self.say(&format!("}}}}{after}}}}}}}%"));
    }
}

impl Paper for Tex {
    fn draw(&mut self, drawn: Drawn<'_>, pen: Pen<'_>) {
        match drawn {
            Drawn::Fill(shape, gray, _) => {
                self.special(&format!("sh {:.3}", gray.clamp(0.0, 1.0)));
                self.shape(&shape, "ip");
            }
            Drawn::Stroke(shape) => {
                self.thickness(pen.thick);
                self.shape(&shape, "fp");
            }
            Drawn::Head(points) => {
                self.special("sh 1");
                self.shape(&Shape::Polygon(points.to_vec()), "ip");
            }
            Drawn::Text(at, text, line, lines) => self.text(at, text, line, lines),
            Drawn::Turn(..) => (),
        }
    }

    fn line(&mut self, line: &[u8], _: usize) {
        if let Some(rest) = line.strip_prefix(b".ps").filter(|_| self.compatible) {
            let size = String::from_utf8_lossy(rest).trim().parse::<f64>();
            self.usual = size.unwrap_or(8.0).clamp(0.0, 1e6);
            return;
        }
        match line.strip_prefix(b".").filter(|_| self.compatible) {
            Some(rest) => {
                self.out.push(b'\\');
                self.out.extend_from_slice(rest);
            }
            None => self.out.extend_from_slice(line),
        }
        self.out.extend_from_slice(b"%\n");
    }
}
