//! What a picture means: its statements run as they are read, and leave objects.
use super::{
    lex::{self, Input, Loop, Token},
    Failure, Pic,
};
use std::{
    collections::{HashMap, VecDeque},
    f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI},
    rc::Rc,
};

pub type Point = (f64, f64);

/// How many objects a picture may have, so that no loop fills the memory.
const MOST: usize = 400_000;
/// How deep brackets may stand in one another.
const DEEPEST: usize = 100;

/// The variables with a meaning, their usual values, and whether `scale` changes them.
pub const VARIABLES: &[(&str, f64, bool)] = &[
    ("arcrad", 0.25, true),
    ("arrowhead", 1.0, false),
    ("arrowht", 0.1, true),
    ("arrowwid", 0.05, true),
    ("boxht", 0.5, true),
    ("boxrad", 0.0, true),
    ("boxwid", 0.75, true),
    ("circlerad", 0.25, true),
    ("dashwid", 0.05, true),
    ("ellipseht", 0.5, true),
    ("ellipsewid", 0.75, true),
    ("fillval", 0.5, false),
    ("lineht", 0.5, true),
    ("linethick", -1.0, false),
    ("linewid", 0.5, true),
    ("maxpsht", 11.0, false),
    ("maxpswid", 8.5, false),
    ("moveht", 0.5, true),
    ("movewid", 0.5, true),
    ("scale", 1.0, false),
    ("textht", 0.0, true),
    ("textwid", 0.0, true),
];

/// Names that are no variables.
const KEYWORDS: &[&str] = &[
    "above",
    "aligned",
    "and",
    "arc",
    "arrow",
    "at",
    "atan2",
    "below",
    "between",
    "bottom",
    "box",
    "by",
    "ccw",
    "center",
    "chop",
    "circle",
    "color",
    "colored",
    "colour",
    "coloured",
    "command",
    "copy",
    "cos",
    "cw",
    "dashed",
    "define",
    "diam",
    "diameter",
    "do",
    "dotted",
    "down",
    "east",
    "ellipse",
    "else",
    "end",
    "exp",
    "figname",
    "fill",
    "filled",
    "for",
    "from",
    "height",
    "ht",
    "if",
    "int",
    "invis",
    "invisible",
    "last",
    "left",
    "line",
    "ljust",
    "log",
    "lower",
    "max",
    "min",
    "move",
    "north",
    "of",
    "outline",
    "outlined",
    "plot",
    "print",
    "rad",
    "radius",
    "rand",
    "reset",
    "right",
    "rjust",
    "same",
    "sh",
    "shaded",
    "sin",
    "solid",
    "south",
    "spline",
    "sprintf",
    "sqrt",
    "srand",
    "start",
    "the",
    "then",
    "thick",
    "thickness",
    "thru",
    "to",
    "top",
    "undef",
    "until",
    "up",
    "upper",
    "way",
    "west",
    "wid",
    "width",
    "with",
    "xslanted",
    "yslanted",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Box,
    Circle,
    Ellipse,
    Arc,
    Line,
    Arrow,
    Spline,
    Move,
    Text,
    Block,
}

impl Kind {
    fn named(name: &str) -> Option<Kind> {
        Some(match name {
            "box" => Kind::Box,
            "circle" => Kind::Circle,
            "ellipse" => Kind::Ellipse,
            "arc" => Kind::Arc,
            "line" => Kind::Line,
            "arrow" => Kind::Arrow,
            "spline" => Kind::Spline,
            "move" => Kind::Move,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Box => "box",
            Kind::Circle => "circle",
            Kind::Ellipse => "ellipse",
            Kind::Arc => "arc",
            Kind::Line => "line",
            Kind::Arrow => "arrow",
            Kind::Spline => "spline",
            Kind::Move => "move",
            Kind::Text => "text object",
            Kind::Block => "[] object",
        }
    }
    pub fn open(self) -> bool {
        matches!(
            self,
            Kind::Arc | Kind::Line | Kind::Arrow | Kind::Spline | Kind::Move
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    Solid,
    Dashed(f64),
    Dotted(f64),
    None,
}

#[derive(Clone, Debug)]
pub struct Text {
    pub text: Vec<u8>,
    /// Less than 0 for text that begins at its place, and more for text that ends there.
    pub side: i8,
    /// How many half lines it is moved up.
    pub up: i8,
}

#[derive(Clone, Debug)]
pub struct Object {
    pub kind: Kind,
    pub center: Point,
    pub wid: f64,
    pub ht: f64,
    pub rad: f64,
    pub start: Point,
    pub end: Point,
    /// The corners of a line, all of them.
    pub points: Vec<Point>,
    /// How each piece of a line moves, for `same`.
    moves: Vec<Point>,
    pub cw: bool,
    pub stroke: Stroke,
    pub thick: f64,
    pub fill: Option<f64>,
    pub shade: Option<String>,
    pub outline: Option<String>,
    pub heads: (bool, bool),
    pub solid_heads: bool,
    pub slant: Point,
    pub aligned: bool,
    pub texts: Vec<Text>,
    pub inner: Option<Rc<Inner>>,
    /// Where the origin of the inner objects is.
    pub shift: Point,
}

#[derive(Clone, Debug)]
pub enum Item {
    Object(Rc<Object>),
    Line(Vec<u8>, usize),
}

#[derive(Clone, Debug)]
enum Named {
    Point(Point),
    Object(Rc<Object>),
}

#[derive(Debug, Default)]
pub struct Inner {
    labels: HashMap<String, Named>,
    objects: Vec<Rc<Object>>,
    pub items: Vec<Item>,
}

#[derive(Debug, Default)]
struct Scope {
    variables: HashMap<String, f64>,
    inner: Inner,
    bounds: Option<(Point, Point)>,
}

#[derive(Clone, Debug)]
struct Place {
    at: Point,
    object: Option<(Rc<Object>, Point)>,
}

#[derive(Clone, Debug)]
enum Value {
    Number(f64),
    Point(Point),
    Place(Place),
    Text(Vec<u8>),
}

impl Value {
    fn point(&self) -> Option<Point> {
        match self {
            Value::Point(p) => Some(*p),
            Value::Place(place) => Some(place.at),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn named(name: &str) -> Option<Direction> {
        Some(match name {
            "up" => Direction::Up,
            "down" => Direction::Down,
            "left" => Direction::Left,
            "right" => Direction::Right,
            _ => return None,
        })
    }
    fn unit(self) -> Point {
        match self {
            Direction::Up => (0.0, 1.0),
            Direction::Down => (0.0, -1.0),
            Direction::Left => (-1.0, 0.0),
            Direction::Right => (1.0, 0.0),
        }
    }
    /// After a quarter turn to the left.
    fn turned(self) -> Direction {
        match self {
            Direction::Up => Direction::Left,
            Direction::Left => Direction::Down,
            Direction::Down => Direction::Right,
            Direction::Right => Direction::Up,
        }
    }
}

pub fn add(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}
pub fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}
pub fn mul(a: Point, n: f64) -> Point {
    (a.0 * n, a.1 * n)
}
pub fn length(a: Point) -> f64 {
    a.0.hypot(a.1)
}
fn between(a: Point, b: Point, part: f64) -> Point {
    add(a, mul(sub(b, a), part))
}

/// The point of a compass, or of a line.
fn corner_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "n" | "north" | "t" | "top" => "n",
        "s" | "south" | "b" | "bot" | "bottom" => "s",
        "e" | "east" | "r" | "right" => "e",
        "w" | "west" | "l" | "left" => "w",
        "ne" => "ne",
        "nw" => "nw",
        "se" => "se",
        "sw" => "sw",
        "c" | "center" => "c",
        "start" => "start",
        "end" => "end",
        _ => return None,
    })
}

impl Object {
    fn new(kind: Kind) -> Object {
        Object {
            kind,
            center: (0.0, 0.0),
            wid: 0.0,
            ht: 0.0,
            rad: 0.0,
            start: (0.0, 0.0),
            end: (0.0, 0.0),
            points: Vec::new(),
            moves: Vec::new(),
            cw: false,
            stroke: Stroke::Solid,
            thick: -1.0,
            fill: None,
            shade: None,
            outline: None,
            heads: (false, false),
            solid_heads: true,
            slant: (0.0, 0.0),
            aligned: false,
            texts: Vec::new(),
            inner: None,
            shift: (0.0, 0.0),
        }
    }

    fn corner(&self, corner: &str) -> Point {
        match corner {
            "c" => return self.center,
            "start" if self.kind.open() => return self.start,
            "end" if self.kind.open() => return self.end,
            _ => (),
        }
        let has = |c| corner != "start" && corner != "end" && corner.contains(c);
        let side = |more, less| f64::from(i8::from(has(more)) - i8::from(has(less)));
        let (x, y) = (side('e', 'w'), side('n', 's'));
        if self.kind == Kind::Move {
            return self.center;
        }
        if self.kind.open() && self.kind != Kind::Arc {
            // A line has only the points at its ends.
            let end = match corner {
                "n" => self.end.1 > self.start.1,
                "s" => self.end.1 < self.start.1,
                "e" => self.end.0 > self.start.0,
                "w" => self.end.0 < self.start.0,
                _ => false,
            };
            return if end { self.end } else { self.start };
        }
        let diagonal = x != 0.0 && y != 0.0;
        let (mut a, mut b) = (self.wid / 2.0, self.ht / 2.0);
        match self.kind {
            Kind::Arc => (a, b) = (self.rad, self.rad),
            Kind::Box if diagonal => {
                let less = self.rad * (1.0 - FRAC_1_SQRT_2);
                (a, b) = (a - less, b - less);
            }
            _ => (),
        }
        if diagonal && matches!(self.kind, Kind::Circle | Kind::Ellipse | Kind::Arc) {
            (a, b) = (a * FRAC_1_SQRT_2, b * FRAC_1_SQRT_2);
        }
        add(self.center, (x * a, y * b))
    }

    /// The corners of the rectangle around it.
    fn bounds(&self) -> (Point, Point) {
        let mut all = match self.kind {
            Kind::Arc => {
                let mut all = vec![self.start, self.end];
                let turn = |p: Point| (p.1 - self.center.1).atan2(p.0 - self.center.0);
                let (from, to) = match self.cw {
                    true => (turn(self.end), turn(self.start)),
                    false => (turn(self.start), turn(self.end)),
                };
                let sweep = (to - from).rem_euclid(2.0 * PI);
                for (i, side) in ["e", "n", "w", "s"].iter().enumerate() {
                    if (i as f64 * FRAC_PI_2 - from).rem_euclid(2.0 * PI) < sweep {
                        all.push(self.corner(side));
                    }
                }
                all
            }
            Kind::Spline => curve_extremes(&self.points),
            _ if self.kind.open() => self.points.clone(),
            _ => {
                let half = (self.wid / 2.0, self.ht / 2.0);
                vec![sub(self.center, half), add(self.center, half)]
            }
        };
        let first = all.pop().unwrap_or_default();
        all.iter().fold((first, first), |(low, high), p| {
            (
                (low.0.min(p.0), low.1.min(p.1)),
                (high.0.max(p.0), high.1.max(p.1)),
            )
        })
    }
}

/// The ends of a spline, and the middles of its parabolas.
fn curve_extremes(points: &[Point]) -> Vec<Point> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Vec::new();
    };
    let mut all = vec![*first, *last];
    let middle = |i: usize| mul(add(points[i], points[i + 1]), 0.5);
    for i in 1..points.len().saturating_sub(1) {
        let (a, b, c) = (middle(i - 1), points[i], middle(i));
        all.push(mul(add(mul(add(a, c), 0.5), b), 0.5));
    }
    all
}

/// What the words after an object ask for.
#[derive(Default)]
struct Wanted {
    wid: Option<f64>,
    ht: Option<f64>,
    rad: Option<f64>,
    pieces: Vec<Piece>,
    piece: Option<Piece>,
    from: Option<Point>,
    at: Option<Point>,
    with: Option<With>,
    chops: Vec<f64>,
    direction: Option<Direction>,
}

#[derive(Clone, Copy)]
enum Piece {
    By(Point),
    To(Point),
}

enum With {
    /// The path to a part of a block, and the corner.
    Path(Vec<String>, &'static str),
    Offset(Point),
}

pub struct Picture<'a> {
    pub pic: &'a mut Pic,
    pub input: Input,
    ahead: VecDeque<Token>,
    scopes: Vec<Scope>,
    here: Point,
    direction: Direction,
    objects: usize,
    depth: usize,
    body_ended: bool,
    pub name: String,
}

type Res<T> = Result<T, Failure>;

/// What is left of a picture that has run.
pub struct Done {
    pub items: Vec<Item>,
    /// The rectangle around the objects, if there are any.
    pub bounds: Option<(Point, Point)>,
    pub name: String,
}

impl<'a> Picture<'a> {
    pub fn new(pic: &'a mut Pic, input: Input) -> Self {
        Picture {
            pic,
            input,
            ahead: VecDeque::new(),
            scopes: vec![Scope::default()],
            here: (0.0, 0.0),
            direction: Direction::Right,
            objects: 0,
            depth: 0,
            body_ended: false,
            name: "graph".into(),
        }
    }

    /// Run all of it. Of a picture with an error nothing is left but its variables.
    pub fn run(mut self) -> Done {
        let result = self.statements(None);
        self.scopes.truncate(1);
        let mut scope = self.scopes.pop().unwrap_or_default();
        if let Err(failure) = result {
            self.complain(&failure.text);
            self.complain("giving up on this picture");
            (scope.bounds, scope.inner) = Default::default();
        }
        if !scope.inner.items.is_empty() {
            scope.bounds.get_or_insert_default();
        }
        // The variables of the picture are there in the next one.
        self.pic.variables.extend(scope.variables);
        Done {
            items: scope.inner.items,
            bounds: scope.bounds,
            name: self.name,
        }
    }

    fn fetch(&mut self) -> Res<Token> {
        let token = self.input.token(&self.pic.macros)?;
        for fault in std::mem::take(&mut self.input.faults) {
            self.complain(fault);
        }
        if token != Token::End {
            return Ok(token);
        }
        let Some(each) = self.input.finished_loop() else {
            return Ok(Token::End);
        };
        // The last statement of the body ends here, before the variable changes.
        self.body_ended = !self.body_ended;
        if self.body_ended {
            return Ok(Token::Newline);
        }
        let now = self.variable(&each.variable)?;
        let next = if each.times {
            now * each.step
        } else {
            now + each.step
        };
        self.assign(&each.variable, next, false)?;
        let goes_on = goes_on(next, &each);
        self.input.again(goes_on)?;
        Ok(Token::Newline)
    }

    /// Say what is wrong, and go on.
    fn complain(&mut self, what: &str) {
        self.pic.failed = true;
        let text = format!(
            "pic:{}:{}: error: {what}\n",
            self.pic.shown, self.input.line
        );
        self.pic.messages.extend_from_slice(text.as_bytes());
    }

    fn peek_at(&mut self, n: usize) -> Res<&Token> {
        while self.ahead.len() <= n {
            let token = self.fetch()?;
            self.ahead.push_back(token);
        }
        Ok(&self.ahead[n])
    }
    fn peek(&mut self) -> Res<&Token> {
        self.peek_at(0)
    }
    fn next(&mut self) -> Res<Token> {
        self.peek()?;
        Ok(self.ahead.pop_front().unwrap_or(Token::End))
    }
    fn accept(&mut self, op: &str) -> Res<bool> {
        let found = matches!(self.peek()?, Token::Op(o) if *o == op);
        if found {
            self.next()?;
        }
        Ok(found)
    }
    fn accept_name(&mut self, name: &str) -> Res<bool> {
        let found = matches!(self.peek()?, Token::Name(n) if n == name);
        if found {
            self.next()?;
        }
        Ok(found)
    }
    fn expect(&mut self, op: &str) -> Res<()> {
        match self.accept(op)? {
            true => Ok(()),
            false => self.unexpected(),
        }
    }
    fn expect_name(&mut self, name: &str) -> Res<()> {
        match self.accept_name(name)? {
            true => Ok(()),
            false => self.unexpected(),
        }
    }
    fn unexpected<T>(&mut self) -> Res<T> {
        let what = match self.peek()? {
            Token::Number(n) => format!("'{}'", general(*n)),
            Token::Ordinal(n) => format!("'{}'", ordinal(*n)),
            Token::Th => "''th'".into(),
            Token::Name(name) | Token::Label(name) => format!("'{name}'"),
            Token::Text(text) => format!("'\"{}\"'", String::from_utf8_lossy(text)),
            Token::Dot(name) => format!("'.{name}'"),
            Token::Op(op) => format!("'{op}'"),
            Token::Other(c) => format!("'{c}'"),
            Token::Line(_) => "a line for the formatter".into(),
            Token::Newline => "newline".into(),
            Token::End => "the end of the picture".into(),
        };
        Err(format!("syntax error before {what}").into())
    }

    fn scope(&mut self) -> &mut Scope {
        if self.scopes.is_empty() {
            self.scopes.push(Scope::default());
        }
        let last = self.scopes.len() - 1;
        &mut self.scopes[last]
    }

    fn lookup(&self, name: &str) -> Option<f64> {
        let mut scopes = self.scopes.iter().rev();
        scopes
            .find_map(|s| s.variables.get(name))
            .or_else(|| self.pic.variables.get(name))
            .copied()
    }
    fn variable(&self, name: &str) -> Res<f64> {
        self.lookup(name)
            .ok_or_else(|| format!("there is no variable '{name}'").into())
    }
    fn assign(&mut self, name: &str, value: f64, outer: bool) -> Res<()> {
        if outer {
            let mut scopes = self.scopes.iter_mut().rev();
            let slot = scopes.find_map(|s| s.variables.get_mut(name));
            match slot.or_else(|| self.pic.variables.get_mut(name)) {
                Some(slot) => *slot = value,
                None => return Err(format!("variable '{name}' not defined").into()),
            }
        } else {
            self.scope().variables.insert(name.into(), value);
        }
        if name == "scale" {
            if value <= 0.0 || !value.is_finite() {
                return Err("scale must be more than 0".into());
            }
            for (name, usual, scaled) in VARIABLES {
                if *scaled {
                    self.scope().variables.insert((*name).into(), usual * value);
                }
            }
        }
        Ok(())
    }
    /// A variable with a meaning.
    pub fn known(&self, name: &str) -> f64 {
        self.lookup(name).unwrap_or_default()
    }

    /// Run statements up to this bracket, or the end.
    fn statements(&mut self, end: Option<&'static str>) -> Res<()> {
        loop {
            match self.peek()? {
                Token::Newline | Token::Op(";") => _ = self.next()?,
                Token::End if end.is_none() => return Ok(()),
                Token::Op(op) if Some(*op) == end => {
                    self.next()?;
                    return Ok(());
                }
                _ => {
                    self.statement()?;
                    let done = match self.peek()? {
                        Token::Newline | Token::Op(";" | "}") => true,
                        Token::End => true,
                        Token::Op("]") => end == Some("]"),
                        // Nothing needs to stand between a body and what follows it.
                        _ => self.pic.free,
                    };
                    self.pic.free = false;
                    if !done {
                        return self.unexpected();
                    }
                }
            }
        }
    }

    fn statement(&mut self) -> Res<()> {
        let token = self.peek()?.clone();
        match token {
            Token::Line(line) => {
                self.next()?;
                self.pic.free = true;
                let number = self.input.line;
                if let Some(rest) = line.strip_prefix(b".lf ") {
                    let rest = String::from_utf8_lossy(rest);
                    if let Some((n, name)) = crate::source::place(&rest) {
                        self.input.line = n;
                        if let Some(name) = name {
                            self.pic.shown = name.into();
                        }
                    }
                }
                self.scope()
                    .inner
                    .items
                    .push(Item::Line(line, number.saturating_sub(1)));
                Ok(())
            }
            Token::Op("{") => {
                self.next()?;
                let before = (self.here, self.direction);
                self.deeper(|p| p.statements(Some("}")))?;
                (self.here, self.direction) = before;
                self.pic.free = true;
                Ok(())
            }
            Token::Label(label) => {
                if !matches!(self.peek_at(1)?, Token::Op(":")) {
                    self.next()?;
                    return self.unexpected();
                }
                self.next()?;
                self.next()?;
                while matches!(self.peek()?, Token::Newline | Token::Op(";")) {
                    self.next()?;
                }
                let named = self.labelled()?;
                self.scope().inner.labels.insert(label, named);
                Ok(())
            }
            Token::Text(_) | Token::Op("[") => self.object().map(drop),
            Token::Name(name) => self.command(&name),
            _ => self.unexpected(),
        }
    }

    /// What stands after a label: an object, another label, or a position.
    fn labelled(&mut self) -> Res<Named> {
        let object = match self.peek()? {
            Token::Text(_) | Token::Op("[") => true,
            Token::Name(name) => Kind::named(name).is_some() || name == "plot" || name == "sprintf",
            Token::Label(_) => {
                if matches!(self.peek_at(1)?, Token::Op(":")) {
                    self.statement()?;
                    let scope = self.scope();
                    return match scope.inner.objects.last() {
                        Some(object) => Ok(Named::Object(object.clone())),
                        None => Ok(Named::Point(self.here)),
                    };
                }
                false
            }
            _ => false,
        };
        if object {
            return Ok(Named::Object(self.object()?));
        }
        let place = self.position()?;
        Ok(match place {
            Value::Place(Place {
                object: Some((object, shift)),
                ..
            }) => Named::Object(Rc::new(moved(&object, shift))),
            other => Named::Point(other.point().unwrap_or_default()),
        })
    }

    fn command(&mut self, name: &str) -> Res<()> {
        if Kind::named(name).is_some() || name == "plot" || name == "sprintf" {
            return self.object().map(drop);
        }
        if let Some(direction) = Direction::named(name) {
            self.next()?;
            self.direction = direction;
            return Ok(());
        }
        match name {
            "print" => {
                self.next()?;
                let mut text = self.printed()?;
                text.push(b'\n');
                self.pic.messages.extend_from_slice(&text);
                Ok(())
            }
            "command" => {
                self.next()?;
                let line = self.printed()?;
                let number = self.input.line;
                self.scope()
                    .inner
                    .items
                    .push(Item::Line(line, number.saturating_sub(1)));
                Ok(())
            }
            "define" => {
                self.next()?;
                let (name, body) = self.input.definition()?;
                self.pic.macros.insert(name, body.into());
                Ok(())
            }
            "undef" => {
                self.next()?;
                let name = self.input.bare_name()?;
                self.pic.macros.remove(&name);
                Ok(())
            }
            "reset" => self.reset(),
            "figname" => {
                self.next()?;
                self.expect("=")?;
                self.name = self.input.bare_name()?;
                Ok(())
            }
            "for" => self.repeat(),
            "if" => self.choose(),
            "copy" => self.copy(),
            "sh" => {
                self.next()?;
                let body = self.input.body()?;
                if !self.pic.unsafer {
                    let failed = self.pic.failed;
                    self.complain("ignoring an 'sh' command, which only -U allows");
                    self.pic.failed = failed;
                    return Ok(());
                }
                self.pic.shell(&body)
            }
            _ if KEYWORDS.contains(&name) => self.unexpected(),
            _ => {
                let outer = match self.peek_at(1)? {
                    Token::Op("=") => false,
                    Token::Op(":=") => true,
                    _ => {
                        self.next()?;
                        return self.unexpected();
                    }
                };

                self.next()?;
                self.next()?;
                let value = self.any()?;
                let value = self.number_of(value)?;
                self.assign(name, value, outer)
            }
        }
    }

    fn reset(&mut self) -> Res<()> {
        self.next()?;
        let mut names = Vec::new();
        while let Token::Name(name) = self.peek()?.clone() {
            self.next()?;
            self.accept(",")?;
            names.push(name);
        }
        if let Some(name) = names.iter().find(|n| !VARIABLES.iter().any(|v| v.0 == **n)) {
            return Err(format!("'{name}' is not a predefined variable").into());
        }
        if names.is_empty() || names.iter().any(|n| n == "scale") {
            self.scope().variables.insert("scale".into(), 1.0);
        }
        let scale = self.known("scale");
        for (name, usual, scaled) in VARIABLES {
            if *name != "scale" && (names.is_empty() || names.iter().any(|n| n == name)) {
                let value = if *scaled { usual * scale } else { *usual };
                self.scope().variables.insert((*name).into(), value);
            }
        }
        Ok(())
    }

    fn repeat(&mut self) -> Res<()> {
        self.next()?;
        let Token::Name(variable) = self.next()? else {
            return Err("syntax error after 'for'".into());
        };
        self.expect("=")?;
        let first = self.number()?;
        self.expect_name("to")?;
        let limit = self.number()?;
        let (mut step, mut times) = (1.0, false);
        if self.accept_name("by")? {
            times = self.accept("*")?;
            step = self.number()?;
        }
        self.expect_name("do")?;
        let body = self.input.body()?;
        if times && step <= 0.0 {
            return Err("the factor of a loop must be more than 0".into());
        }
        if step == if times { 1.0 } else { 0.0 } || step.is_nan() {
            return Err("the step of a loop changes nothing, so it would never end".into());
        }
        self.assign(&variable, first, false)?;
        let each = Loop {
            variable,
            limit,
            step,
            times,
        };
        self.pic.free = true;
        match goes_on(first, &each) {
            true => self.input.push(body.into(), Some(each)),
            false => Ok(()),
        }
    }

    fn choose(&mut self) -> Res<()> {
        self.next()?;
        let value = self.any()?;
        let yes = truth(&value);
        self.expect_name("then")?;
        let first = self.input.body()?;
        let second = match self.input.accept(b"else") {
            true => self.input.body()?,
            false => Vec::new(),
        };
        self.pic.free = true;
        self.input
            .push(if yes { first } else { second }.into(), None)
    }

    fn copy(&mut self) -> Res<()> {
        self.next()?;
        let mut file = None;
        if !matches!(self.peek()?, Token::Name(n) if n == "thru") {
            file = Some(self.text()?);
        }
        let text = match &file {
            None => None,
            Some(name) => {
                let text = self.pic.file(name).unwrap_or_else(|failure| {
                    self.complain(&failure.text);
                    Vec::new()
                });
                let lines = text.split_inclusive(|c| *c == b'\n');
                let ends = |line: &&[u8]| {
                    let word = line.get(..3).unwrap_or_default();
                    matches!(word, b".PS" | b".PE" | b".PF" | b".PY")
                };
                Some(
                    lines
                        .filter(|line| !ends(line))
                        .collect::<Vec<_>>()
                        .concat(),
                )
            }
        };
        if let Some(text) = &text {
            // Only `thru` may follow in the same line.
            if !matches!(self.peek()?, Token::Name(n) if n == "thru") {
                let after = std::mem::take(&mut self.ahead);
                if after
                    .iter()
                    .any(|t| !matches!(t, Token::Newline | Token::End | Token::Op(";")))
                {
                    self.ahead = after;
                    return self.unexpected();
                }
                self.pic.free = true;
                return self.input.push(text.clone().into(), None);
            }
        }
        self.next()?;
        let body = self.input.through(&self.pic.macros)?;
        let mut until = None;
        if self.input.accept(b"until") {
            until = Some(self.text()?);
        }
        let lines = match text {
            Some(text) => {
                let mut lines: Vec<Vec<u8>> = text.split(|c| *c == b'\n').map(Vec::from).collect();
                if lines.last().is_some_and(Vec::is_empty) {
                    lines.pop();
                }
                let first = |line: &Vec<u8>| {
                    line.split(u8::is_ascii_whitespace)
                        .find(|w| !w.is_empty())
                        .map(Vec::from)
                };
                if let Some(end) = lines
                    .iter()
                    .position(|l| until.is_some() && first(l) == until)
                {
                    lines.truncate(end);
                }
                lines
            }
            None => {
                self.ahead.clear();
                self.input.lines_until(until.as_deref())
            }
        };
        let mut all = Vec::new();
        for line in lines {
            let words: Vec<Vec<u8>> = line
                .split(u8::is_ascii_whitespace)
                .filter(|w| !w.is_empty())
                .map(Vec::from)
                .collect();
            if words.is_empty() {
                continue;
            }
            all.extend_from_slice(&lex::fill_in(&body, &words));
            all.push(b'\n');
            if all.len() > 100 << 20 {
                return Err("'copy thru' makes too much text".into());
            }
        }
        self.pic.free = true;
        self.input.push(all.into(), None)
    }

    /// The arguments of `print` and `command` as one text.
    fn printed(&mut self) -> Res<Vec<u8>> {
        let mut out = Vec::new();
        let mut some = false;
        while !matches!(
            self.peek()?,
            Token::Newline | Token::End | Token::Op(";" | "}" | "]")
        ) {
            some = true;
            let value = self.any()?;
            match self.complete(value)? {
                Value::Text(text) => out.extend_from_slice(&text),
                Value::Number(n) => out.extend_from_slice(general(n).as_bytes()),
                other => {
                    let (x, y) = other.point().unwrap_or_default();
                    out.extend_from_slice(format!("{}, {}", general(x), general(y)).as_bytes());
                }
            }
        }
        match some {
            true => Ok(out),
            false => self.unexpected(),
        }
    }

    fn deeper<T>(&mut self, run: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        if self.depth >= DEEPEST {
            return Err("brackets stand too deep in one another".into());
        }
        self.depth += 1;
        let result = run(self);
        self.depth -= 1;
        result
    }

    // Expressions.

    fn number_of(&mut self, value: Value) -> Res<f64> {
        match value {
            Value::Number(n) => Ok(n),
            _ => Err("a number is needed here".into()),
        }
    }
    fn number(&mut self) -> Res<f64> {
        let value = self.sum()?;
        self.number_of(value)
    }
    fn text(&mut self) -> Res<Vec<u8>> {
        match self.peek()? {
            Token::Text(_) => match self.next()? {
                Token::Text(text) => Ok(text),
                _ => self.unexpected(),
            },
            Token::Name(name) if name == "sprintf" => self.sprintf(),
            _ => self.unexpected(),
        }
    }

    /// A value of any kind, with the operators that compare.
    fn any(&mut self) -> Res<Value> {
        let mut value = self.all_of()?;
        while self.accept("||")? {
            let other = self.all_of()?;
            value = Value::Number(f64::from(truth(&value) || truth(&other)));
        }
        Ok(value)
    }
    fn all_of(&mut self) -> Res<Value> {
        let mut value = self.compared()?;
        while self.accept("&&")? {
            let other = self.compared()?;
            value = Value::Number(f64::from(truth(&value) && truth(&other)));
        }
        Ok(value)
    }
    fn compared(&mut self) -> Res<Value> {
        let mut value = self.sum()?;
        loop {
            let op = match self.peek()? {
                Token::Op(op) if ["==", "!=", "<", ">", "<=", ">="].contains(op) => *op,
                _ => return Ok(value),
            };
            self.next()?;
            let other = self.sum()?;
            if let (Value::Number(part), "<", Some(a)) = (&value, op, other.point()) {
                value = Value::Point(self.within(*part, a)?);
                continue;
            }
            let yes = match (&value, &other) {
                (Value::Text(a), Value::Text(b)) => match op {
                    "==" => a == b,
                    "!=" => a != b,
                    _ => return Err(format!("'{op}' compares no text").into()),
                },
                (Value::Number(a), Value::Number(b)) => match op {
                    "==" => a == b,
                    "!=" => a != b,
                    "<" => a < b,
                    ">" => a > b,
                    "<=" => a <= b,
                    _ => a >= b,
                },
                _ => return Err(format!("'{op}' compares only numbers or only text").into()),
            };
            value = Value::Number(f64::from(yes));
        }
    }
    /// The rest of `PART < A, B >`.
    fn within(&mut self, part: f64, a: Point) -> Res<Point> {
        self.expect(",")?;
        let b = self.position()?.point().unwrap_or_default();
        self.expect(">")?;
        Ok(between(a, b, part))
    }

    fn sum(&mut self) -> Res<Value> {
        let mut value = self.product()?;
        loop {
            let sign = match self.peek()? {
                Token::Op("+") => 1.0,
                Token::Op("-") => -1.0,
                _ => break,
            };
            self.next()?;
            let other = self.product()?;
            value = match (&value, &other) {
                (Value::Number(a), Value::Number(b)) => Value::Number(a + sign * b),
                (_, _) => {
                    let Some(a) = value.point() else {
                        return Err("a position is no number".into());
                    };
                    let b = match (&other, other.point()) {
                        (_, Some(b)) => b,
                        (Value::Number(x), None) => {
                            self.expect(",")?;
                            (*x, self.number()?)
                        }
                        _ => return Err("text is no number".into()),
                    };
                    Value::Point(add(a, mul(b, sign)))
                }
            };
        }
        let Value::Number(part) = value else {
            return Ok(value);
        };
        let mut found = matches!(self.peek()?, Token::Name(n) if n == "between");
        if !found && matches!(self.peek()?, Token::Name(n) if n == "of") {
            self.next()?;
            self.expect_name("the")?;
            self.expect_name("way")?;
            found = true;
        }
        if !found {
            return Ok(value);
        }
        self.expect_name("between")?;
        let a = self.position()?.point().unwrap_or_default();
        self.expect_name("and")?;
        let b = self.position()?.point().unwrap_or_default();
        Ok(Value::Point(between(a, b, part)))
    }

    fn product(&mut self) -> Res<Value> {
        let mut value = self.signed()?;
        loop {
            let op = match self.peek()? {
                Token::Op(op @ ("*" | "/" | "%")) => *op,
                _ => return Ok(value),
            };
            self.next()?;
            let b = self.signed()?;
            let (a, b) = (self.number_of(value)?, self.number_of(b)?);
            if b == 0.0 && op != "*" {
                self.peek()?;
                return Err(if op == "/" {
                    "division by zero"
                } else {
                    "modulus by zero"
                }
                .into());
            }
            value = Value::Number(match op {
                "*" => a * b,
                "/" => a / b,
                _ => a % b,
            });
        }
    }

    fn signed(&mut self) -> Res<Value> {
        let op = match self.peek()? {
            Token::Op(op @ ("-" | "!")) => *op,
            _ => return self.power(),
        };
        self.next()?;
        let value = self.deeper(Self::signed)?;
        if op == "!" {
            return Ok(Value::Number(f64::from(!truth(&value))));
        }
        match value.point() {
            Some(p) => Ok(Value::Point(mul(p, -1.0))),
            None => Ok(Value::Number(-self.number_of(value)?)),
        }
    }

    fn power(&mut self) -> Res<Value> {
        let value = self.primary()?;
        if !self.accept("^")? {
            return Ok(value);
        }
        let a = self.number_of(value)?;
        let b = self.deeper(Self::signed)?;
        let result = a.powf(self.number_of(b)?);
        if !result.is_finite() {
            self.peek()?;
            return Err("result of '^' operator out of range".into());
        }
        Ok(Value::Number(result))
    }

    /// Make a position of a number that a comma follows.
    fn complete(&mut self, value: Value) -> Res<Value> {
        let Value::Number(x) = value else {
            return Ok(value);
        };
        if !self.accept(",")? {
            return Ok(value);
        }
        Ok(Value::Point((x, self.number()?)))
    }

    /// A position, which is a place if it names an object.
    fn position(&mut self) -> Res<Value> {
        let value = self.sum()?;
        let value = match value {
            Value::Number(part) if self.accept("<")? => {
                let a = self.position()?.point().unwrap_or_default();
                Value::Point(self.within(part, a)?)
            }
            value => self.complete(value)?,
        };
        match value.point() {
            Some(_) => Ok(value),
            None => match self.peek()? {
                Token::Newline | Token::End | Token::Op(_) | Token::Name(_) => self.unexpected(),
                _ => Err("a position is needed here".into()),
            },
        }
    }
    fn point(&mut self) -> Res<Point> {
        Ok(self.position()?.point().unwrap_or_default())
    }

    fn primary(&mut self) -> Res<Value> {
        match self.peek()?.clone() {
            Token::Number(n) => {
                self.next()?;
                Ok(Value::Number(n))
            }
            Token::Text(text) => {
                self.next()?;
                Ok(Value::Text(text))
            }
            Token::Op("(") => {
                self.next()?;
                self.deeper(|p| {
                    let first = p.any()?;
                    if !p.accept(",")? {
                        p.expect(")")?;
                        return Ok(match first {
                            Value::Place(place) => Value::Place(place),
                            other => other,
                        });
                    }
                    let second = p.any()?;
                    p.expect(")")?;
                    match (&first, &second) {
                        (Value::Number(x), Value::Number(y)) => Ok(Value::Point((*x, *y))),
                        _ => match (first.point(), second.point()) {
                            (Some(a), Some(b)) => Ok(Value::Point((a.0, b.1))),
                            _ => Err("a position needs two numbers, or two positions".into()),
                        },
                    }
                })
                .and_then(|value| match value {
                    Value::Place(place) => self.property(place),
                    Value::Point(at) => self.property(Place { at, object: None }),
                    other => Ok(other),
                })
            }
            Token::Name(name) => self.named_value(&name),
            Token::Label(_) | Token::Ordinal(_) | Token::Op("`" | "'") | Token::Dot(_) => {
                let place = self.place()?;
                self.property(place)
            }
            _ => self.unexpected(),
        }
    }

    /// `.x` and its like after a place, if one stands there.
    fn property(&mut self, place: Place) -> Res<Value> {
        let Token::Dot(name) = self.peek()?.clone() else {
            return Ok(Value::Place(place));
        };
        let object = place.object.as_ref().map(|o| &o.0);
        let object =
            object.filter(|o| !o.kind.open() || o.kind == Kind::Arc && name.starts_with("rad"));
        let value = match (&name[..], object) {
            ("x", _) => place.at.0,
            ("y", _) => place.at.1,
            ("ht" | "height", Some(o)) => o.ht,
            ("wid" | "width", Some(o)) => o.wid,
            ("rad" | "radius", Some(o)) => match o.kind {
                Kind::Box => 0.0,
                Kind::Ellipse => o.wid / 2.0,
                _ => o.rad,
            },

            ("ht" | "height" | "wid" | "width" | "rad" | "radius", None) => 0.0,
            _ => return self.unexpected(),
        };
        self.next()?;
        Ok(Value::Number(value))
    }

    fn named_value(&mut self, name: &str) -> Res<Value> {
        if self.corner_words()?.is_some() || name == "last" {
            let place = self.place()?;
            return self.property(place);
        }
        if name == "sprintf" {
            return Ok(Value::Text(self.sprintf()?));
        }
        let arguments = match name {
            "sin" | "cos" | "log" | "exp" | "sqrt" | "int" | "srand" => 1..=1,
            "atan2" | "max" | "min" => 2..=2,
            "rand" => 0..=1,
            _ if KEYWORDS.contains(&name) => return self.unexpected(),
            _ => {
                let value = self.variable(name)?;
                self.next()?;
                return Ok(Value::Number(value));
            }
        };
        self.next()?;
        self.expect("(")?;
        let mut values = Vec::new();
        while values.len() < *arguments.end() {
            if values.is_empty() && *arguments.start() == 0 && self.accept(")")? {
                return Ok(Value::Number(self.pic.random()));
            }
            if !values.is_empty() {
                self.expect(",")?;
            }
            let value = self.deeper(Self::any)?;
            values.push(self.number_of(value)?);
        }
        self.expect(")")?;
        let a = values[0];
        Ok(Value::Number(match name {
            "sin" => a.sin(),
            "cos" => a.cos(),
            "log" => a.log10(),
            "exp" => 10f64.powf(a),
            "sqrt" if a < 0.0 => return Err("sqrt argument out of domain".into()),
            "sqrt" => a.sqrt(),
            "int" => a.trunc(),
            "srand" => {
                self.pic.seed = (a.to_bits() ^ 0x5851_f42d_4c95_7f2d) | 1;
                0.0
            }
            "rand" => 1.0 + (self.pic.random() * a).floor(),
            "atan2" => a.atan2(values[1]),
            "max" => a.max(values[1]),
            _ => a.min(values[1]),
        }))
    }

    fn sprintf(&mut self) -> Res<Vec<u8>> {
        self.next()?;
        self.expect("(")?;
        let format = self.text()?;
        let mut values = Vec::new();
        while self.accept(",")? {
            let value = self.deeper(Self::any)?;
            values.push(self.number_of(value)?);
        }
        self.expect(")")?;
        Ok(self.formatted(&format, &values))
    }

    fn formatted(&mut self, format: &[u8], values: &[f64]) -> Vec<u8> {
        let (text, fault) = formatted(format, values);
        if let Some(fault) = fault {
            self.complain(&fault);
        }
        text
    }

    /// The corner of `top of`, `upper left of`, and their like, and how many words it has.
    /// Without `of`, such a word is no corner.
    fn corner_words(&mut self) -> Res<Option<(&'static str, usize)>> {
        let Token::Name(first) = self.peek()?.clone() else {
            return Ok(None);
        };
        if first == "upper" || first == "lower" {
            let Token::Name(second) = self.peek_at(1)? else {
                return Ok(None);
            };
            return Ok(Some((
                match (&first[..], &second[..]) {
                    ("upper", "left") => "nw",
                    ("upper", "right") => "ne",
                    ("lower", "left") => "sw",
                    ("lower", "right") => "se",
                    _ => return Ok(None),
                },
                2,
            )));
        }
        if first.len() < 3 || !KEYWORDS.contains(&&first[..]) {
            return Ok(None);
        }
        let Some(corner) = corner_name(&first) else {
            return Ok(None);
        };
        let of = matches!(self.peek_at(1)?, Token::Name(n) if n == "of");
        Ok(of.then_some((corner, 1)))
    }

    /// An object, a corner of one, or a point with a name.
    fn place(&mut self) -> Res<Place> {
        let mut first = self.corner_words()?;
        if let Some((_, words)) = first {
            for _ in 0..words {
                self.next()?;
            }
            self.accept_name("of")?;
        } else if let Token::Dot(name) = self.peek()?.clone() {
            let Some(corner) = corner_name(&name) else {
                return self.unexpected();
            };
            self.next()?;
            self.accept_name("of")?;
            first = Some((corner, 1));
        }
        let mut place = self.whole_place()?;
        loop {
            let Token::Dot(name) = self.peek()?.clone() else {
                break;
            };
            if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                self.next()?;
                place = part_of(&place, &name)?;
            } else if let Some(corner) = corner_name(&name) {
                self.next()?;
                place = at_corner(&place, corner);
            } else {
                break;
            }
        }
        Ok(match first {
            Some((corner, _)) => at_corner(&place, corner),
            None => place,
        })
    }

    fn whole_place(&mut self) -> Res<Place> {
        let mut count = None;
        match self.next()? {
            Token::Label(name) if name == "Here" => {
                return Ok(Place {
                    at: self.here,
                    object: None,
                })
            }
            Token::Label(name) => {
                let mut scopes = self.scopes.iter().rev();
                let named = scopes.find_map(|s| s.inner.labels.get(&name)).cloned();
                return match named {
                    Some(Named::Point(at)) => Ok(Place { at, object: None }),
                    Some(Named::Object(o)) => Ok(Place {
                        at: o.center,
                        object: Some((o, (0.0, 0.0))),
                    }),
                    None => Err(format!("there is no place '{name}'").into()),
                };
            }
            Token::Ordinal(n) => count = Some(n),
            Token::Op("`" | "'") => {
                let value = self.deeper(Self::any)?;
                let n = self.number_of(value)?;
                if !matches!(self.next()?, Token::Th) {
                    return Err("''th' is missing after an expression".into());
                }
                count = Some(if (1.0..1e9).contains(&n) {
                    n as usize
                } else {
                    0
                });
            }
            Token::Name(name) if name == "last" => (),
            other => {
                self.ahead.push_front(other);
                return self.unexpected();
            }
        }
        let last = count.is_none() || self.accept_name("last")?;
        let count = count.unwrap_or(1);
        let kind = match self.next()? {
            Token::Name(name) if Kind::named(&name).is_some_and(|k| k != Kind::Move) => {
                Kind::named(&name).unwrap_or(Kind::Box)
            }
            Token::Op("[") => {
                self.expect("]")?;
                Kind::Block
            }
            Token::Text(_) => Kind::Text,
            other => {
                self.ahead.push_front(other);
                return self.unexpected();
            }
        };
        // Inside of brackets, what stands outside comes after what stands inside.
        let mut left = count;
        let found = self.scopes.iter().rev().find_map(|scope| {
            let fits = || scope.inner.objects.iter().filter(|o| o.kind == kind);
            match (count, last) {
                (0, _) => None,
                (n, false) => fits().nth(n - 1),
                _ => {
                    let here = fits().count();
                    let found = fits().rev().nth(left - 1);
                    left = left.saturating_sub(here).max(1);
                    found
                }
            }
        });
        match found {
            Some(o) => Ok(Place {
                at: o.center,
                object: Some((o.clone(), (0.0, 0.0))),
            }),
            None => {
                let last = if last { "last " } else { "" };
                Err(format!("there is no {} {last}{}", ordinal(count), kind.name()).into())
            }
        }
    }

    // Objects.

    /// Whether an expression begins here.
    fn value_ahead(&mut self) -> Res<bool> {
        if self.corner_words()?.is_some() {
            return Ok(true);
        }
        Ok(match self.peek()? {
            Token::Number(_) | Token::Ordinal(_) | Token::Label(_) => true,
            Token::Op(op) => ["(", "-", "!", "`", "'"].contains(op),
            Token::Name(name) => {
                [
                    "sin", "cos", "log", "exp", "sqrt", "int", "rand", "srand", "atan2", "max",
                    "min", "last",
                ]
                .contains(&&name[..])
                    || !KEYWORDS.contains(&&name[..])
            }
            _ => false,
        })
    }
    fn number_or(&mut self, usual: &str) -> Res<f64> {
        match self.value_ahead()? {
            true => self.number(),
            false => Ok(self.known(usual)),
        }
    }

    fn object(&mut self) -> Res<Rc<Object>> {
        let mut texts = Vec::new();
        let kind = match self.next()? {
            Token::Text(text) => {
                texts.push(Text {
                    text,
                    side: 0,
                    up: 0,
                });
                Kind::Text
            }
            Token::Name(name) if name == "sprintf" => {
                self.ahead.push_front(Token::Name(name));
                texts.push(Text {
                    text: self.sprintf()?,
                    side: 0,
                    up: 0,
                });
                Kind::Text
            }
            Token::Name(name) if name == "plot" => {
                let value = self.number()?;
                let format = match self.peek()? {
                    Token::Text(_) => self.text()?,
                    _ => b"%g".to_vec(),
                };
                texts.push(Text {
                    text: self.formatted(&format, &[value]),
                    side: 0,
                    up: 0,
                });
                Kind::Text
            }
            Token::Name(name) => Kind::named(&name).unwrap_or(Kind::Box),
            _ => Kind::Block,
        };
        let mut object = Object::new(kind);
        object.texts = texts;
        object.thick = self.known("linethick");
        object.solid_heads = self.known("arrowhead") != 0.0 && !self.pic.plain;
        object.heads.1 = kind == Kind::Arrow;
        let mut natural = (0.0, 0.0);
        if kind == Kind::Block {
            let before = self.direction;
            let here = std::mem::take(&mut self.here);
            self.scopes.push(Scope::default());
            self.deeper(|p| p.statements(Some("]")))?;
            let scope = self.scopes.pop().unwrap_or_default();
            (self.direction, self.here) = (before, here);
            self.pic.free = false;
            let (low, high) = scope.bounds.unwrap_or_default();
            (object.wid, object.ht) = sub(high, low);
            natural = mul(add(low, high), 0.5);
            object.inner = Some(Rc::new(scope.inner));
        }
        let wanted = self.attributes(&mut object)?;
        self.shape(&mut object, &wanted);
        self.put(&mut object, wanted, natural)?;
        self.objects += 1;
        if self.objects > MOST {
            return Err("the picture has too many objects".into());
        }
        let bounds = object.bounds();
        let object = Rc::new(object);
        let scope = self.scope();
        scope.bounds = Some(match scope.bounds {
            None => bounds,
            Some((low, high)) => (
                (low.0.min(bounds.0 .0), low.1.min(bounds.0 .1)),
                (high.0.max(bounds.1 .0), high.1.max(bounds.1 .1)),
            ),
        });
        scope.inner.objects.push(object.clone());
        scope.inner.items.push(Item::Object(object.clone()));
        Ok(object)
    }

    fn attributes(&mut self, object: &mut Object) -> Res<Wanted> {
        let mut w = Wanted::default();
        // The first arrow takes the place of the one that an `arrow` has by itself.
        let mut arrows = false;
        loop {
            let token = self.peek()?.clone();
            let name = match &token {
                Token::Text(text) => {
                    self.next()?;
                    object.texts.push(Text {
                        text: text.clone(),
                        side: 0,
                        up: 0,
                    });
                    continue;
                }
                Token::Op("->") => {
                    self.next()?;
                    (object.heads.1, arrows) = (true, true);
                    continue;
                }
                Token::Op("<-") => {
                    self.next()?;
                    object.heads = (true, arrows && object.heads.1);
                    arrows = true;
                    continue;
                }
                Token::Op("<->") => {
                    self.next()?;
                    object.heads = (true, true);
                    continue;
                }
                Token::Name(name) => &name[..],
                _ => "",
            };
            if let Some(direction) = Direction::named(name)
                .filter(|_| !matches!(self.ahead.get(1), Some(Token::Name(n)) if n == "of"))
            {
                self.next()?;
                self.go(object.kind, &mut w, direction)?;
                continue;
            }
            if self.value_ahead()? {
                let n = self.number()?;
                let direction = w.direction.unwrap_or(self.direction);
                step(&mut w, mul(direction.unit(), n));
                continue;
            }
            match name {
                "ht" | "height" | "wid" | "width" | "rad" | "radius" | "diam" | "diameter"
                | "then" | "from" | "to" | "at" | "with" | "by" | "same" | "chop" | "thick"
                | "thickness" | "dotted" | "dashed" | "solid" | "invis" | "invisible" | "fill"
                | "filled" | "xslanted" | "yslanted" | "colored" | "color" | "colour"
                | "coloured" | "outline" | "outlined" | "shaded" | "cw" | "ccw" | "ljust"
                | "rjust" | "above" | "below" | "aligned" => _ = self.next()?,
                "sprintf" => {
                    let text = self.sprintf()?;
                    object.texts.push(Text {
                        text,
                        side: 0,
                        up: 0,
                    });
                    continue;
                }
                _ => return Ok(w),
            }
            match name {
                "ht" | "height" => w.ht = Some(self.number()?),
                "wid" | "width" => w.wid = Some(self.number()?),
                "rad" | "radius" => w.rad = Some(self.number()?),
                "diam" | "diameter" => w.rad = Some(self.number()? / 2.0),
                "then" => {
                    let usual = Piece::By(self.usual_step(object.kind, w.direction));
                    let piece = w.piece.take().unwrap_or(usual);
                    w.pieces.push(piece);
                }
                "from" => w.from = Some(self.point()?),
                "to" => w.piece = Some(Piece::To(self.point()?)),
                "by" => {
                    let by = self.point()?;
                    step(&mut w, by);
                }
                "at" => w.at = Some(self.point()?),
                "with" => w.with = Some(self.with()?),
                "same" => self.same(object, &mut w),
                "chop" => {
                    let chop = self.number_or("circlerad")?;
                    w.chops.push(chop);
                }
                "thick" | "thickness" => object.thick = self.number()?,
                "dotted" => object.stroke = Stroke::Dotted(self.number_or("dashwid")?),
                "dashed" => object.stroke = Stroke::Dashed(self.number_or("dashwid")?),
                "solid" => object.stroke = Stroke::Solid,
                "invis" | "invisible" => object.stroke = Stroke::None,
                "fill" | "filled" => {
                    let gray = self.number_or("fillval")?;
                    object.fill = Some(gray).filter(|gray| *gray >= 0.0);
                    if object.fill.is_none() {
                        self.complain(&format!("bad fill value {}", general(gray)));
                    }
                }
                "xslanted" => object.slant.0 = self.number()?,
                "yslanted" => object.slant.1 = self.number()?,
                "color" | "colored" | "colour" | "coloured" => {
                    object.outline = Some(self.color()?);
                    object.shade = object.outline.clone();
                }
                "outline" | "outlined" => object.outline = Some(self.color()?),
                "shaded" => object.shade = Some(self.color()?),
                "cw" => object.cw = true,
                "ccw" => object.cw = false,
                "aligned" => object.aligned = true,
                _ => {
                    let Some(text) = object.texts.last_mut() else {
                        continue;
                    };
                    match name {
                        "ljust" => text.side = -1,
                        "rjust" => text.side = 1,
                        "above" => text.up = 1,
                        _ => text.up = -1,
                    }
                }
            }
        }
    }

    fn color(&mut self) -> Res<String> {
        let name = String::from_utf8_lossy(&self.text()?).into_owned();
        match name.contains([']', '\\', '\n']) {
            true => Err(format!("'{name}' is no color").into()),
            false => Ok(name),
        }
    }

    fn usual_step(&self, kind: Kind, direction: Option<Direction>) -> Point {
        let direction = direction.unwrap_or(self.direction);
        let upright = matches!(direction, Direction::Up | Direction::Down);
        let name = match (kind == Kind::Move, upright) {
            (true, true) => "moveht",
            (true, false) => "movewid",
            (false, true) => "lineht",
            (false, false) => "linewid",
        };
        mul(direction.unit(), self.known(name))
    }

    fn go(&mut self, kind: Kind, w: &mut Wanted, direction: Direction) -> Res<()> {
        w.direction = Some(direction);
        let by = match self.value_ahead()? {
            true => mul(direction.unit(), self.number()?),
            false => self.usual_step(kind, w.direction),
        };
        step(w, by);
        Ok(())
    }

    fn with(&mut self) -> Res<With> {
        let mut path = Vec::new();
        while let Token::Dot(name) = self.peek()?.clone() {
            if let Some(corner) = corner_name(&name) {
                self.next()?;
                return Ok(With::Path(path, corner));
            }
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                return self.unexpected();
            }
            self.next()?;
            path.push(name);
        }
        if !path.is_empty() {
            return Ok(With::Path(path, "c"));
        }
        if let Token::Name(name) = self.peek()?.clone() {
            if let Some(corner) = corner_name(&name) {
                self.next()?;
                return Ok(With::Path(path, corner));
            }
        }
        Ok(With::Offset(self.point()?))
    }

    fn same(&mut self, object: &Object, w: &mut Wanted) {
        let Some(last) = self
            .scope()
            .inner
            .objects
            .iter()
            .rev()
            .find(|o| o.kind == object.kind)
            .cloned()
        else {
            return;
        };
        if object.kind.open() && object.kind != Kind::Arc {
            w.pieces = last.moves.iter().map(|m| Piece::By(*m)).collect();
            w.piece = w.pieces.pop();
        } else {
            (w.wid, w.ht) = (Some(last.wid), Some(last.ht));
            w.rad = Some(last.rad);
        }
    }

    /// Give a closed object its size.
    fn shape(&mut self, object: &mut Object, w: &Wanted) {
        let (wid, ht, rad) = match object.kind {
            Kind::Box => ("boxwid", "boxht", "boxrad"),
            Kind::Ellipse => ("ellipsewid", "ellipseht", ""),
            Kind::Text => ("textwid", "textht", ""),
            Kind::Circle => ("", "", "circlerad"),
            Kind::Arc => ("", "", "arcrad"),
            _ => ("arrowwid", "arrowht", ""),
        };
        object.rad = w.rad.unwrap_or_else(|| self.known(rad));
        match object.kind {
            Kind::Circle => (object.wid, object.ht) = (object.rad * 2.0, object.rad * 2.0),
            Kind::Block => {
                object.wid = w.wid.unwrap_or(object.wid);
                object.ht = w.ht.unwrap_or(object.ht);
            }
            Kind::Ellipse if w.rad.is_some() && w.wid.is_none() && w.ht.is_none() => {
                (object.wid, object.ht) = (self.known(wid), self.known(ht));
            }
            _ => {
                let lines = if object.kind == Kind::Text {
                    object.texts.len() as f64
                } else {
                    1.0
                };
                object.wid = w.wid.unwrap_or_else(|| self.known(wid));
                object.ht = w.ht.unwrap_or_else(|| self.known(ht) * lines);
            }
        }
        if object.kind == Kind::Box {
            // A corner takes at most half of a side.
            let most = object.wid.abs().min(object.ht.abs()) / 2.0;
            object.rad = object.rad.clamp(0.0, most.max(0.0));
        }
        if object.kind == Kind::Arc {
            (object.wid, object.ht) = (
                w.wid.unwrap_or_else(|| self.known("arrowwid")),
                w.ht.unwrap_or_else(|| self.known("arrowht")),
            );
        }
    }

    /// Give it its place, and go on from there.
    fn put(&mut self, object: &mut Object, w: Wanted, natural: Point) -> Res<()> {
        match object.kind {
            Kind::Arc => self.put_arc(object, &w),
            kind if kind.open() => return self.put_line(object, w),
            _ => {
                let unit = self.direction.unit();
                let half = (unit.0 * object.wid / 2.0, unit.1 * object.ht / 2.0);
                object.center = match w.at {
                    None => add(self.here, half),
                    Some(at) => {
                        object.center = (0.0, 0.0);
                        object.shift = mul(natural, -1.0);
                        let offset = self.offset(object, &w.with, natural)?;
                        sub(at, offset)
                    }
                };
                object.shift = sub(object.center, natural);
                (object.start, object.end) = (object.center, object.center);
                self.here = add(object.center, half);
            }
        }
        Ok(())
    }

    /// Where the point that `with` names is, from the center.
    fn offset(&mut self, object: &Object, with: &Option<With>, natural: Point) -> Res<Point> {
        match with {
            None => Ok((0.0, 0.0)),
            Some(With::Offset(p)) if object.kind == Kind::Block => Ok(sub(*p, natural)),
            Some(With::Offset(p)) => Ok(*p),
            Some(With::Path(path, corner)) => {
                let mut place = Place {
                    at: object.center,
                    object: Some((Rc::new(object.clone()), (0.0, 0.0))),
                };
                for name in path {
                    place = part_of(&place, name)?;
                }
                Ok(at_corner(&place, corner).at)
            }
        }
    }

    fn put_line(&mut self, object: &mut Object, mut w: Wanted) -> Res<()> {
        if w.piece.is_some() || w.pieces.is_empty() {
            let usual = Piece::By(self.usual_step(object.kind, w.direction));
            w.pieces.push(w.piece.unwrap_or(usual));
        }
        let start = w.from.or(w.at).unwrap_or(self.here);
        let mut points = vec![start];
        let mut at = start;
        for piece in &w.pieces {
            let next = match piece {
                Piece::By(by) => add(at, *by),
                Piece::To(to) => *to,
            };
            object.moves.push(sub(next, at));
            points.push(next);
            at = next;
        }
        if points.len() > MOST {
            return Err("a line has too many points".into());
        }
        if let (Some(first), Some(last)) = (w.chops.first(), w.chops.last()) {
            let end = points.len() - 1;
            chop(&mut points, 0, 1, *first);
            chop(&mut points, end, end - 1, *last);
        }
        object.start = points[0];
        object.end = points[points.len() - 1];
        object.center = mul(add(object.start, object.end), 0.5);
        if let (Some(at), Some(With::Path(_, corner))) = (w.at, &w.with) {
            let by = sub(at, object.corner(corner));
            points.iter_mut().for_each(|p| *p = add(*p, by));
            (object.start, object.end) = (add(object.start, by), add(object.end, by));
            object.center = add(object.center, by);
        }
        object.points = points;
        self.here = object.end;
        if object.kind == Kind::Move {
            (object.center, object.start) = (object.end, object.end);
        }
        if let Some(direction) = w.direction {
            self.direction = direction;
        }
        Ok(())
    }

    fn put_arc(&mut self, object: &mut Object, w: &Wanted) {
        let direction = w.direction.unwrap_or(self.direction);
        let turned = match object.cw {
            true => direction.turned().turned().turned(),
            false => direction.turned(),
        };
        let start = w.from.unwrap_or(self.here);
        // The ways that it goes are not steps, unless they have a length.
        let to = match w.piece.or(w.pieces.last().copied()) {
            Some(Piece::To(to)) => Some(to),
            _ => None,
        };
        let radius = object.rad;
        (object.start, object.end, object.center) = match (w.at, to) {
            (Some(at), Some(to)) => {
                object.rad = length(sub(start, at));
                (start, to, at)
            }
            (Some(at), None) if w.from.is_some() => {
                let from = sub(start, at);
                object.rad = length(from);
                let end = if object.cw {
                    (from.1, -from.0)
                } else {
                    (-from.1, from.0)
                };
                (start, add(at, end), at)
            }
            (at, None) => {
                let side = mul(turned.unit(), radius);
                let by = match at {
                    Some(at) => sub(at, add(start, side)),
                    None => (0.0, 0.0),
                };
                let start = add(start, by);
                let center = add(start, side);
                (start, add(center, mul(direction.unit(), radius)), center)
            }
            (None, Some(to)) => {
                let chord = sub(to, start);
                let half = length(chord) / 2.0;
                let middle = mul(add(start, to), 0.5);
                if radius.abs() <= half || half == 0.0 {
                    object.rad = half;
                    (start, to, middle)
                } else {
                    let away = (radius * radius - half * half).sqrt();
                    let side = if object.cw {
                        (chord.1, -chord.0)
                    } else {
                        (-chord.1, chord.0)
                    };
                    (start, to, add(middle, mul(side, away / (2.0 * half))))
                }
            }
        };
        self.here = object.end;
        self.direction = turned;
    }
}

fn step(w: &mut Wanted, by: Point) {
    w.piece = Some(match w.piece {
        None => Piece::By(by),
        Some(Piece::By(before)) => Piece::By(add(before, by)),
        Some(to) => to,
    });
}

/// Move a point of a line toward another.
fn chop(points: &mut [Point], at: usize, toward: usize, by: f64) {
    let way = sub(points[toward], points[at]);
    let long = length(way);
    if long > 0.0 {
        points[at] = add(points[at], mul(way, by / long));
    }
}

fn goes_on(value: f64, each: &Loop) -> bool {
    match !each.times && each.step < 0.0 {
        true => value >= each.limit,
        false => value <= each.limit,
    }
}

fn truth(value: &Value) -> bool {
    match value {
        Value::Number(n) => *n != 0.0,
        Value::Text(text) => !text.is_empty(),
        _ => true,
    }
}

/// An object at another place.
fn moved(object: &Object, by: Point) -> Object {
    let mut object = object.clone();
    for p in [
        &mut object.center,
        &mut object.start,
        &mut object.end,
        &mut object.shift,
    ] {
        *p = add(*p, by);
    }
    object.points.iter_mut().for_each(|p| *p = add(*p, by));
    object
}

fn part_of(place: &Place, name: &str) -> Res<Place> {
    if let Some((object, shift)) = &place.object {
        let shift = add(*shift, object.shift);
        match object
            .inner
            .as_ref()
            .and_then(|inner| inner.labels.get(name))
        {
            Some(Named::Point(p)) => {
                return Ok(Place {
                    at: add(*p, shift),
                    object: None,
                })
            }
            Some(Named::Object(o)) => {
                return Ok(Place {
                    at: add(o.center, shift),
                    object: Some((o.clone(), shift)),
                });
            }
            None => (),
        }
    }
    Err(format!("object does not contain a place '{name}'").into())
}

fn at_corner(place: &Place, corner: &str) -> Place {
    let at = match &place.object {
        Some((object, shift)) => add(object.corner(corner), *shift),
        None => place.at,
    };
    Place { at, object: None }
}

fn ordinal(n: usize) -> String {
    let end = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// A number as printf's %g writes it.
pub fn general(n: f64) -> String {
    bu_fmt::real("%g", n).unwrap_or_default()
}

/// What sprintf makes of numbers, and what is wrong with it. Only the conversions of
/// numbers with a point are known.
fn formatted(format: &[u8], values: &[f64]) -> (Vec<u8>, Option<String>) {
    let mut out = Vec::new();
    let mut fault = None;
    let mut values = values.iter();
    let mut i = 0;
    while let Some(&c) = format.get(i) {
        i += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        if format.get(i) == Some(&b'%') {
            out.push(b'%');
            i += 1;
            continue;
        }
        let rest = &format[i..];
        let flags = rest.iter().take_while(|c| b"#-+ 0".contains(c)).count();
        let digits = |from: usize| {
            rest[from..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count()
        };
        let mut length = flags + digits(flags);
        let mut most = length - flags;
        if rest.get(length) == Some(&b'.') {
            let places = digits(length + 1);
            length += 1 + places;
            most = most.max(places);
        }
        let known = rest.get(length).is_some_and(|c| b"eEfgG".contains(c)) && most <= 3;
        let Some(value) = known.then(|| values.next()).flatten() else {
            // Whatever is no conversion stays as it is.
            fault = Some(match (known, rest.get(length)) {
                (true, _) => "too few arguments to sprintf".into(),
                (false, Some(c)) => {
                    format!("invalid sprintf conversion specifier '{}'", *c as char)
                }
                (false, None) => "the format of sprintf ends in a conversion".into(),
            });
            out.push(b'%');
            continue;
        };
        let spec = format!("%{}", String::from_utf8_lossy(&rest[..=length]));
        out.extend(bu_fmt::real(&spec, *value).unwrap_or_default().into_bytes());
        i += length + 1;
    }
    (out, fault)
}
