//! What a picture draws: the objects as strokes, fillings, and text, apart from how
//! the formatter or TeX is told of them.
use super::run::{add, length, mul, sub, Item, Kind, Object, Point, Stroke, Text};
use std::{
    f64::consts::{FRAC_PI_2, PI},
    rc::Rc,
};

/// How many pieces one side or curve may be broken into.
const PIECES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    pub center: Point,
    pub start: Point,
    pub end: Point,
}

#[derive(Clone, Debug)]
pub enum Shape {
    /// Straight lines from point to point.
    Path(Vec<Point>),
    Polygon(Vec<Point>),
    Ellipse(Point, Point),
    /// Against the clock.
    Arc(Arc),
    Spline(Vec<Point>),
    Dot(Point),
}

pub enum Drawn<'a> {
    Stroke(Shape),
    /// With a gray from 0, which is white, to 1, or with this color.
    Fill(Shape, f64, Option<&'a str>),
    /// The head of an arrow, filled.
    Head([Point; 3]),
    /// The place, the text, and which line it is of how many.
    Text(Point, &'a Text, usize, usize),
    /// Turned by this many degrees around this place, until the next one, which has none.
    Turn(Point, Option<f64>),
}

/// How it is drawn.
#[derive(Clone, Copy, Debug)]
pub struct Pen<'a> {
    /// In points; less than 0 for the usual one.
    pub thick: f64,
    pub color: Option<&'a str>,
}

/// Whoever draws. Points are in inches from the upper left corner, and y grows down.
pub trait Paper {
    fn draw(&mut self, drawn: Drawn<'_>, pen: Pen<'_>);
    fn line(&mut self, line: &[u8], number: usize);
    /// Whether splines can be broken.
    fn broken_splines(&self) -> bool {
        false
    }
}

/// From the units of the picture to the paper.
#[derive(Clone, Copy)]
pub struct View {
    pub left: f64,
    pub top: f64,
    pub factor: f64,
}

impl View {
    fn at(&self, p: Point) -> Point {
        (
            (p.0 - self.left) * self.factor,
            (self.top - p.1) * self.factor,
        )
    }
}

pub fn items(paper: &mut dyn Paper, items: &[Item], view: View) {
    for item in items {
        match item {
            Item::Line(line, number) => paper.line(line, *number),
            Item::Object(object) => {
                let shifted = View {
                    left: view.left - object.shift.0,
                    top: view.top - object.shift.1,
                    factor: view.factor,
                };
                self::object(paper, object, view, shifted);
            }
        }
    }
}

fn object(paper: &mut dyn Paper, object: &Rc<Object>, view: View, inside: View) {
    let pen = Pen {
        thick: object.thick,
        color: object.outline.as_deref(),
    };
    if let Some(inner) = &object.inner {
        items(paper, &inner.items, inside);
    }
    let center = view.at(object.center);
    let half = (
        object.wid * view.factor / 2.0,
        object.ht * view.factor / 2.0,
    );
    let fill = match (&object.shade, object.fill) {
        (None, None) => None,
        (shade, gray) => Some((gray.unwrap_or(1.0), shade.as_deref())),
    };
    let mut one = |shape: Shape, broken: &dyn Fn(f64, bool) -> Vec<Shape>| {
        if let Some((gray, shade)) = fill {
            paper.draw(Drawn::Fill(shape.clone(), gray, shade), pen);
        }
        for shape in stroked(object.stroke, view.factor, shape, broken) {
            paper.draw(Drawn::Stroke(shape), pen);
        }
    };
    match object.kind {
        Kind::Box => {
            let radius = object.rad * view.factor;
            let slant = mul(object.slant, view.factor);
            if radius > 0.0 {
                round_box(paper, object, center, half, radius, fill, pen, view.factor);
            } else {
                let (a, b) = half;
                let corners = vec![
                    add(center, (a, b - slant.1)),
                    add(center, (a + slant.0, -b - slant.1)),
                    add(center, (slant.0 - a, -b)),
                    add(center, (-a, b)),
                ];
                let around = corners.clone();
                one(Shape::Polygon(corners), &|by, dots| {
                    // Every side begins and ends with a whole dash.
                    let sides = [(3, 0), (0, 1), (1, 2), (2, 3)];
                    let sides = sides
                        .iter()
                        .map(|(a, b)| broken_line(around[*a], around[*b], by, dots));
                    sides.flatten().collect()
                });
            }
        }
        Kind::Circle | Kind::Ellipse => {
            let half = (half.0.abs(), half.1.abs());
            one(Shape::Ellipse(center, half), &|by, dots| {
                broken_ellipse(center, half, by, dots)
            });
        }
        Kind::Arc => arc(paper, object, view, pen),
        Kind::Line | Kind::Arrow | Kind::Spline => line(paper, object, view, pen),
        Kind::Move | Kind::Text | Kind::Block => (),
    }
    let mut turn = None;
    if object.aligned && object.kind.open() {
        let way = sub(object.end, object.start);
        if length(way) > 0.0 && !object.texts.is_empty() {
            turn = Some(way.1.atan2(way.0).to_degrees());
        }
    }
    if turn.is_some() {
        paper.draw(Drawn::Turn(center, turn), pen);
    }
    for (i, text) in object.texts.iter().enumerate() {
        paper.draw(Drawn::Text(center, text, i, object.texts.len()), pen);
    }
    if turn.is_some() {
        paper.draw(Drawn::Turn(center, None), pen);
    }
}

fn stroked(
    stroke: Stroke,
    factor: f64,
    shape: Shape,
    broken: &dyn Fn(f64, bool) -> Vec<Shape>,
) -> Vec<Shape> {
    let (by, dots) = match stroke {
        Stroke::None => return Vec::new(),
        Stroke::Solid => return vec![shape],
        Stroke::Dashed(by) => (by * factor, false),
        Stroke::Dotted(by) => (by * factor, true),
    };
    let pieces = if by > 0.0 {
        broken(by, dots)
    } else {
        Vec::new()
    };
    if pieces.is_empty() {
        vec![shape]
    } else {
        pieces
    }
}

/// How many steps of this length fill a way.
fn steps(long: f64, step: f64) -> usize {
    let n = (long / step + 0.5).floor();
    if n >= 0.0 && n < PIECES as f64 {
        n as usize
    } else {
        0
    }
}

fn broken_line(from: Point, to: Point, by: f64, dots: bool) -> Vec<Shape> {
    let way = sub(to, from);
    let long = length(way);
    if long == 0.0 {
        return if dots {
            vec![Shape::Dot(from)]
        } else {
            Vec::new()
        };
    }
    if dots {
        let n = steps(long, by).max(1);
        return (0..=n)
            .map(|i| Shape::Dot(add(from, mul(way, i as f64 / n as f64))))
            .collect();
    }
    let n = steps(long - by, 2.0 * by);
    if n == 0 {
        return vec![Shape::Path(vec![from, to])];
    }
    let dash = mul(way, by / long);
    let gap = mul(sub(way, dash), 1.0 / n as f64);
    (0..=n)
        .map(|i| {
            let start = add(from, mul(gap, i as f64));
            Shape::Path(vec![start, add(start, dash)])
        })
        .collect()
}

fn on_circle(center: Point, radius: f64, angle: f64) -> Point {
    // Angles go against the clock, as seen on the paper.
    (
        center.0 + radius * angle.cos(),
        center.1 - radius * angle.sin(),
    )
}

fn part(center: Point, radius: f64, from: f64, to: f64) -> Shape {
    Shape::Arc(Arc {
        center,
        start: on_circle(center, radius, from),
        end: on_circle(center, radius, to),
    })
}

fn broken_arc(
    center: Point,
    radius: f64,
    from: f64,
    sweep: f64,
    by: f64,
    dots: bool,
) -> Vec<Shape> {
    let long = radius * sweep;
    if dots {
        let n = steps(long, by).max(1);
        return (0..=n)
            .map(|i| {
                Shape::Dot(on_circle(
                    center,
                    radius,
                    from + sweep * i as f64 / n as f64,
                ))
            })
            .collect();
    }
    let n = steps(long - by, 2.0 * by);
    if n == 0 {
        return Vec::new();
    }
    let dash = by / radius;
    let step = (sweep - dash) / n as f64;
    (0..=n)
        .map(|i| {
            let start = from + step * i as f64;
            part(center, radius, start, start + dash)
        })
        .collect()
}

fn broken_ellipse(center: Point, half: Point, by: f64, dots: bool) -> Vec<Shape> {
    let round = (half.0 - half.1).abs() < 1e-9;
    // The way along it, from the right end against the clock.
    let mut table = vec![0.0];
    const FINE: usize = 720;
    let at = |i: f64| {
        let angle = 2.0 * PI * i / FINE as f64;
        (
            center.0 + half.0 * angle.cos(),
            center.1 - half.1 * angle.sin(),
        )
    };
    for i in 0..FINE {
        table.push(table[i] + length(sub(at(i as f64 + 1.0), at(i as f64))));
    }
    let around = if round {
        2.0 * PI * half.0
    } else {
        table[FINE]
    };
    if around <= 0.0 {
        return Vec::new();
    }
    let place = |way: f64| {
        let way = way.rem_euclid(around);
        if round {
            return on_circle(center, half.0, way / half.0);
        }
        let i = table.partition_point(|t| *t < way).clamp(1, FINE);
        let step = table[i] - table[i - 1];
        at(i as f64 - 1.0
            + if step > 0.0 {
                (way - table[i - 1]) / step
            } else {
                0.0
            })
    };
    let fourths = |n: f64| (n * 4.0).clamp(0.0, PIECES as f64);
    if dots {
        let n = around / (4.0 * by);
        let n = fourths(if round { n.floor() } else { (n + 0.5).floor() }).max(2.0);
        return (0..n as usize)
            .map(|i| Shape::Dot(place(around * i as f64 / n)))
            .collect();
    }
    let count = around / (2.0 * by);
    if count < 1.0 {
        return Vec::new();
    }
    let n = if count < 2.0 {
        2.0
    } else {
        fourths((count / 4.0).ceil())
    };
    let mut all = Vec::new();
    for i in 0..n as usize {
        let middle = around * i as f64 / n;
        let (start, end) = (place(middle - by / 2.0), place(middle + by / 2.0));
        if round {
            all.push(Shape::Arc(Arc { center, start, end }));
        } else if let Some(center) = through(start, place(middle), end) {
            all.push(Shape::Arc(Arc { center, start, end }));
        } else {
            all.push(Shape::Path(vec![start, end]));
        }
    }
    all
}

/// The center of the circle through three points.
fn through(a: Point, b: Point, c: Point) -> Option<Point> {
    let (p, q) = (sub(b, a), sub(c, a));
    let twice = 2.0 * (p.0 * q.1 - p.1 * q.0);
    let (pp, qq) = (p.0 * p.0 + p.1 * p.1, q.0 * q.0 + q.1 * q.1);
    let center = ((q.1 * pp - p.1 * qq) / twice, (p.0 * qq - q.0 * pp) / twice);
    (center.0.is_finite() && center.1.is_finite() && length(center) < 1e4).then(|| add(a, center))
}

#[allow(clippy::too_many_arguments)]
fn round_box(
    paper: &mut dyn Paper,
    object: &Object,
    center: Point,
    half: Point,
    radius: f64,
    fill: Option<(f64, Option<&str>)>,
    pen: Pen<'_>,
    factor: f64,
) {
    let (a, b) = (half.0.abs() - radius, half.1.abs() - radius);
    // The centers of the corners, from the lower right one against the clock, each with
    // the angle where its arc begins.
    let corners: Vec<(Point, f64)> = [
        ((a, b), -1.0),
        ((a, -b), 0.0),
        ((-a, -b), 1.0),
        ((-a, b), 2.0),
    ]
    .iter()
    .map(|(by, quarter)| (add(center, *by), quarter * FRAC_PI_2))
    .collect();
    if let Some((gray, shade)) = fill {
        const FINE: usize = 12;
        let points = corners.iter().flat_map(|(center, from)| {
            (0..=FINE)
                .map(move |i| on_circle(*center, radius, from + FRAC_PI_2 * i as f64 / FINE as f64))
        });
        paper.draw(
            Drawn::Fill(Shape::Polygon(points.collect()), gray, shade),
            pen,
        );
    }
    let sides = |i: usize| {
        let (center, from) = corners[i];
        let (next, after) = corners[(i + 1) % 4];
        (
            on_circle(center, radius, from + FRAC_PI_2),
            on_circle(next, radius, after),
        )
    };
    let (by, dots) = match object.stroke {
        Stroke::None => return,
        Stroke::Dashed(by) if by > 0.0 => (by * factor, false),
        Stroke::Dotted(by) if by > 0.0 => (by * factor, true),
        _ => {
            for i in [3, 2, 1, 0] {
                let (center, from) = corners[i];
                paper.draw(
                    Drawn::Stroke(part(center, radius, from, from + FRAC_PI_2)),
                    pen,
                );
            }
            for i in 0..4 {
                let (from, to) = sides(i);
                paper.draw(Drawn::Stroke(Shape::Path(vec![to, from])), pen);
            }
            return;
        }
    };
    // Each side is broken by itself, from the middle of one corner to that of the next,
    // so that both ends look the same.
    let eighth = radius * FRAC_PI_2 / 2.0;
    for i in 0..4 {
        let (from, to) = sides(i);
        let long = length(sub(to, from));
        let whole = long + 2.0 * eighth;
        let n = steps(whole, if dots { by } else { 2.0 * by }).max(1);
        let ways = [(eighth, None), (long, Some((from, to))), (eighth, None)];
        for step in 0..=n {
            if dots && step == n {
                break;
            }
            let middle = whole * step as f64 / n as f64;
            let half = if dots { 0.0 } else { by / 2.0 };
            let mut begins = 0.0;
            for (k, (long, line)) in ways.iter().enumerate() {
                let (start, end) = (
                    (middle - half).max(begins) - begins,
                    (middle + half).min(begins + long) - begins,
                );
                let inside = if dots {
                    start < *long && end >= 0.0
                } else {
                    end - start > 1e-9
                };
                begins += long;
                if !inside {
                    continue;
                }
                let shape = if let Some((a, b)) = line {
                    let at = |way: f64| add(*a, mul(sub(*b, *a), way / long));
                    if dots {
                        Shape::Dot(at(start))
                    } else {
                        Shape::Path(vec![at(start), at(end)])
                    }
                } else {
                    // The second half of this corner, or the first one of the next.
                    let (center, from) = corners[(i + k / 2) % 4];
                    let first = from + if k == 0 { FRAC_PI_2 / 2.0 } else { 0.0 };
                    match dots {
                        true => Shape::Dot(on_circle(center, radius, first + start / radius)),
                        false => part(center, radius, first + start / radius, first + end / radius),
                    }
                };
                paper.draw(Drawn::Stroke(shape), pen);
                if dots {
                    break;
                }
            }
        }
    }
}

/// How much a line ends before the tip of an open head, so that it does not stick out.
fn short(pen: Pen<'_>) -> f64 {
    let thick = if pen.thick < 0.0 { 1.0 } else { pen.thick };
    thick / 4.0 / 72.0
}

/// Draw the head of an arrow. `back` is the middle of its rear.
fn head(paper: &mut dyn Paper, object: &Object, tip: Point, back: Point, wid: f64, pen: Pen<'_>) {
    let way = sub(back, tip);
    let long = length(way);
    if long == 0.0 {
        return;
    }
    let side = mul((-way.1, way.0), wid / 2.0 / long);
    let ends = [add(back, side), sub(back, side)];
    if object.solid_heads {
        paper.draw(Drawn::Head([tip, sub(back, side), add(back, side)]), pen);
        return;
    }
    let by = mul(way, short(pen) / long);
    for end in [ends[1], ends[0]] {
        paper.draw(
            Drawn::Stroke(Shape::Path(vec![add(end, by), add(tip, by)])),
            pen,
        );
    }
}

fn line(paper: &mut dyn Paper, object: &Object, view: View, pen: Pen<'_>) {
    let mut points: Vec<Point> = object.points.iter().map(|p| view.at(*p)).collect();
    if object.stroke == Stroke::None || points.len() < 2 {
        return;
    }
    let (ht, wid) = (object.ht * view.factor, object.wid * view.factor);
    let last = points.len() - 1;
    let spline = object.kind == Kind::Spline;
    let ends = [(object.heads.0, 0, 1), (object.heads.1, last, last - 1)];
    for (there, at, toward) in ends {
        let way = sub(points[toward], points[at]);
        let long = length(way);
        if !there || long == 0.0 {
            continue;
        }
        head(
            paper,
            object,
            points[at],
            add(points[at], mul(way, ht / long)),
            wid,
            pen,
        );
        let less = match (object.solid_heads, spline) {
            (false, _) => short(pen),
            // A curve bends away from its head, so it goes on into it.
            (true, true) => ht / 10.0,
            (true, false) => ht,
        };
        points[at] = add(points[at], mul(way, less / long));
    }
    if spline {
        if last == 1
            || !matches!(object.stroke, Stroke::Dashed(_) | Stroke::Dotted(_))
            || !paper.broken_splines()
        {
            paper.draw(Drawn::Stroke(Shape::Spline(points)), pen);
            return;
        }
    }
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let whole = Shape::Path(vec![from, to]);
        let shapes = stroked(object.stroke, view.factor, whole, &|by, dots| {
            broken_line(from, to, by, dots)
        });
        for shape in shapes {
            paper.draw(Drawn::Stroke(shape), pen);
        }
    }
}

fn arc(paper: &mut dyn Paper, object: &Object, view: View, pen: Pen<'_>) {
    if object.stroke == Stroke::None {
        return;
    }
    let center = view.at(object.center);
    let ends = [view.at(object.start), view.at(object.end)];
    let radius = length(sub(ends[0], center));
    if radius == 0.0 {
        return;
    }
    let (ht, wid) = (object.ht * view.factor, object.wid * view.factor);
    let turn = |p: Point| (center.1 - p.1).atan2(p.0 - center.0);
    let mut angles = [turn(ends[0]), turn(ends[1])];
    // Forward is against the clock, unless the arc goes with it.
    let forward = if object.cw { -1.0 } else { 1.0 };
    for (i, there) in [object.heads.0, object.heads.1].into_iter().enumerate() {
        if !there {
            continue;
        }
        let into = if i == 0 { forward } else { -forward };
        let by = |chord: f64| 2.0 * (chord / 2.0 / radius).clamp(-1.0, 1.0).asin();
        let tip = angles[i];
        head(
            paper,
            object,
            ends[i],
            on_circle(center, radius, tip + into * by(ht)),
            wid,
            pen,
        );
        angles[i] = tip + into * by(ht);
    }
    let (from, to) = if object.cw {
        (angles[1], angles[0])
    } else {
        (angles[0], angles[1])
    };
    let sweep = (to - from).rem_euclid(2.0 * PI);
    let shapes = stroked(
        object.stroke,
        view.factor,
        part(center, radius, from, to),
        &|by, dots| broken_arc(center, radius, from, sweep, by, dots),
    );
    for shape in shapes {
        paper.draw(Drawn::Stroke(shape), pen);
    }
}
