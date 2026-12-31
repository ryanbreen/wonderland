//! The formatter's output, groff_out(5), as the drivers of the devices read it.
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Parsed, Spec};
use bu_roff::{Messages, Reach};
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, Write},
    process::ExitCode,
};

/// A color as `m` and `DF` give it, from 0 to 65535.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Usual,
    Rgb([u16; 3]),
    Cmy([u16; 3]),
    Cmyk([u16; 4]),
    Gray(u16),
}

impl Color {
    /// Red, green, and blue.
    pub fn rgb(self) -> [u16; 3] {
        const FULL: u32 = 65535;
        match self {
            Self::Usual => [0; 3],
            Self::Rgb(parts) => parts,
            Self::Cmy(parts) => parts.map(|p| u16::MAX - p),
            Self::Gray(part) => [part; 3],
            Self::Cmyk([c, m, y, k]) => [c, m, y].map(|part| {
                let ink = u32::from(part) * (FULL - u32::from(k)) / FULL + u32::from(k);
                (FULL - ink.min(FULL)) as u16
            }),
        }
    }
}

/// Everything that is set until it is set again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub h: i64,
    pub v: i64,
    /// The position of the font, and its name.
    pub font: usize,
    /// In scaled points, as are the size and the height, which is 0 when it is the
    /// size.
    pub size: i64,
    pub height: i64,
    pub slant: i64,
    pub stroke: Color,
    pub fill: Color,
    /// The thickness of lines, or -1 for one in proportion to the size.
    pub thickness: i64,
}

/// A figure of the command `D`, which begins at the state's place.
#[derive(Clone, Debug, PartialEq)]
pub enum Figure {
    Line([i64; 2]),
    /// The center from here, and the end from the center.
    Arc([i64; 4]),
    /// How wide and how high.
    Ellipse([i64; 2], bool),
    /// Each point is given from the one before it.
    Polygon(Vec<[i64; 2]>, bool),
    Spline(Vec<[i64; 2]>),
}

/// What a driver does with the output's parts.
pub trait Driver {
    /// What is wrong with the output, with `error: ` or `warning: ` first.
    fn errors(&mut self) -> &mut Vec<String>;
    /// The name of the device. The error says that it is not the driver's.
    fn device(&mut self, name: &str) -> Result<(), String>;
    /// The resolution and the least motions are known.
    fn begin(&mut self, _resolution: [i64; 3]) {}
    fn page(&mut self, _number: i64) {}
    /// A page of this length ended.
    fn end_page(&mut self, _length: i64) {}
    /// Print a glyph by its name, and give its width.
    fn glyph(&mut self, state: &State, fonts: &Fonts, name: &str) -> i64;
    /// Print the glyph at a place in the font.
    fn numbered(&mut self, state: &State, fonts: &Fonts, code: i64) -> i64;
    fn figure(&mut self, state: &State, fonts: &Fonts, figure: &Figure);
    /// `x X`, with each byte as the character that has its number.
    fn special(&mut self, _state: &State, _fonts: &Fonts, _command: &str) {}
    /// `x u`
    fn underline(&mut self, _on: bool) {}
    /// A line of text ended.
    fn line(&mut self) {}
    /// A space between words.
    fn space(&mut self) {}
    /// The thickness of lines changed.
    fn thickness(&mut self) {}
    /// The color of fillings changed.
    fn ink(&mut self, _state: &State) {}
}

/// The names of the mounted fonts.
#[derive(Clone, Debug, Default)]
pub struct Fonts(Vec<Option<String>>);

impl Fonts {
    pub fn name(&self, at: usize) -> &str {
        self.0.get(at).and_then(Option::as_deref).unwrap_or("")
    }
}

/// More fonts than any document mounts.
const POSITIONS: usize = 100_000;

/// A word and what follows it.
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let start = text
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(text.len());
    let text = &text[start..];
    let end = text
        .iter()
        .position(|b| matches!(b, b' ' | b'\t' | b'\n'))
        .unwrap_or(text.len());
    text.split_at(end)
}

/// A number, and what follows it.
fn number(text: &[u8]) -> (Option<i64>, &[u8]) {
    let start = text
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(text.len());
    let text = &text[start..];
    let sign = usize::from(matches!(text.first(), Some(b'-' | b'+')));
    let digits = text[sign..]
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(text.len() - sign);
    let (digits, rest) = text.split_at(sign + digits);
    let value = std::str::from_utf8(digits)
        .ok()
        .and_then(|d| d.parse().ok());
    // More than a page can hold is of no use, and must not overflow.
    let value = value.map(|n: i64| n.clamp(-(1 << 40), 1 << 40));
    (value, rest)
}

fn numbers(mut text: &[u8]) -> Vec<i64> {
    let mut list = Vec::new();
    loop {
        let (value, rest) = number(text);
        let Some(value) = value else {
            return list;
        };
        list.push(value);
        text = rest;
    }
}

fn color(text: &[u8]) -> Color {
    let (scheme, rest) = text.split_first().unwrap_or((&b'd', &[]));
    let list = numbers(rest);
    let part = |i: usize| list.get(i).map_or(0, |&n| n.clamp(0, 65535) as u16);
    match scheme {
        b'r' => Color::Rgb([part(0), part(1), part(2)]),
        b'c' => Color::Cmy([part(0), part(1), part(2)]),
        b'k' => Color::Cmyk([part(0), part(1), part(2), part(3)]),
        b'g' => Color::Gray(part(0)),
        _ => Color::Usual,
    }
}

fn pairs(list: &[i64]) -> Vec<[i64; 2]> {
    list.chunks(2)
        .map(|c| [c[0], c.get(1).copied().unwrap_or(0)])
        .collect()
}

/// Output of the formatter, and the name of its file.
pub type Input = (String, Vec<u8>);

/// A converted document, and what is wrong with it.
pub type Converted = (Vec<u8>, Vec<String>);

/// Read the output of the formatter from `input` and give its parts to `driver`.
/// The error says what is wrong with it, and at which line, or that what the driver keeps of
/// a stranger's page is too much for `reach`.
pub fn drive((name, input): &Input, driver: &mut dyn Driver, reach: &Reach) -> Result<(), String> {
    let mut at = 0;
    let result = read(input, driver, reach, &mut |line, driver, before| {
        at = line;
        for error in &mut driver.errors()[before..] {
            *error = format!("{name}:{line}: {error}");
        }
    });
    result.map_err(|what| format!("{name}:{}: fatal error: {what}", at + 1))
}

type EndOfLine<'a> = dyn FnMut(usize, &mut dyn Driver, usize) + 'a;

fn read(
    input: &[u8],
    driver: &mut dyn Driver,
    reach: &Reach,
    ended: &mut EndOfLine<'_>,
) -> Result<(), String> {
    let mut state = State {
        thickness: -1,
        ..State::default()
    };
    let mut fonts = Fonts::default();
    let mut lines = input.split(|b| *b == b'\n').enumerate().peekable();
    let mut open = false;
    let (mut known, mut resolved) = (false, false);
    while let Some((at, line)) = lines.next() {
        let bad = |what: &str| Err(what.to_owned());
        if !reach.pay(0) {
            return bad("the page holds too much text");
        }
        let before = driver.errors().len();
        let mut rest = line;
        while let Some((&command, after)) = rest.split_first() {
            rest = after;
            if !open
                && !matches!(
                    command,
                    b'x' | b'p' | b'#' | b' ' | b'\t' | b'\r' | b'm' | b'V'
                )
            {
                return bad(match (known, resolved) {
                    (false, _) => "the first command must be 'x T'",
                    (_, false) => "the second command must be 'x res'",
                    _ => "a command stands before the first page",
                });
            }
            match command {
                b' ' | b'\t' | b'\r' => (),
                b'w' => driver.space(),
                b'#' => break,
                b'H' | b'h' | b'V' | b'v' | b'f' | b's' | b'p' | b'N' | b'n' => {
                    let (value, after) = number(rest);
                    let Some(value) = value else {
                        return bad("a number is missing");
                    };
                    rest = after;
                    match command {
                        b'H' => state.h = value,
                        b'h' => state.h += value,
                        b'V' => state.v = value,
                        b'v' => state.v += value,
                        b's' => {
                            state.size = value;
                            state.height = 0;
                        }
                        b'f' => state.font = value.clamp(0, POSITIONS as i64) as usize,
                        b'p' => {
                            if open {
                                driver.end_page(state.v);
                            }
                            open = true;
                            state.v = 0;
                            driver.page(value);
                        }
                        b'N' => {
                            driver.numbered(&state, &fonts, value);
                        }
                        _ => {
                            rest = number(rest).1;
                            driver.line();
                        }
                    }
                }
                b'C' => {
                    let (name, after) = word(rest);
                    rest = after;
                    driver.glyph(&state, &fonts, &String::from_utf8_lossy(name));
                }
                b'c' => {
                    let Some((&c, after)) = rest.split_first() else {
                        return bad("a character is missing");
                    };
                    rest = after;
                    driver.glyph(&state, &fonts, &char::from(c).to_string());
                }
                b't' | b'u' => {
                    let mut track = 0;
                    if command == b'u' {
                        let (value, after) = number(rest);
                        track = value.unwrap_or(0);
                        rest = after;
                    }
                    let (text, _) = word(rest);
                    for &c in text {
                        let mut buffer = [0; 4];
                        let name: &str = char::from(c).encode_utf8(&mut buffer);
                        state.h += driver.glyph(&state, &fonts, name) + track;
                    }
                    rest = &[];
                }
                b'0'..=b'9' => {
                    let (Some(second @ b'0'..=b'9'), Some(c)) = (rest.first(), rest.get(1)) else {
                        return bad("two digits and a character are expected");
                    };
                    state.h += i64::from((command - b'0') * 10 + (second - b'0'));
                    driver.glyph(&state, &fonts, &char::from(*c).to_string());
                    rest = &rest[2..];
                }
                b'm' => {
                    state.stroke = color(rest);
                    rest = &[];
                }
                b'D' => {
                    draw(rest, &mut state, &fonts, driver);
                    rest = &[];
                }
                b'x' => {
                    let (name, arguments) = word(rest);
                    match name.first() {
                        Some(b'T') => {
                            driver.device(&String::from_utf8_lossy(word(arguments).0))?;
                            known = true;
                        }
                        Some(b'r') => {
                            let list = numbers(arguments);
                            let [Some(&inch), hor, vert] = [0, 1, 2].map(|i| list.get(i)) else {
                                return bad("the resolution is missing");
                            };
                            if inch <= 0 {
                                return bad("the resolution is no positive number");
                            }
                            resolved = true;
                            let least = |n: Option<&i64>| n.copied().unwrap_or(1).max(1);
                            driver.begin([inch, least(hor), least(vert)]);
                        }
                        Some(b'f') => {
                            let (at, name) = number(arguments);
                            let at = at.and_then(|at| usize::try_from(at).ok());
                            let Some(at) = at.filter(|at| *at <= POSITIONS) else {
                                return bad("a font's position is no number");
                            };
                            if fonts.0.len() <= at {
                                fonts.0.resize(at + 1, None);
                            }
                            let name = String::from_utf8_lossy(word(name).0).into_owned();
                            fonts.0[at] = Some(name);
                        }
                        Some(b'H') => {
                            let height = number(arguments).0.unwrap_or(0);
                            state.height = if height == state.size { 0 } else { height };
                        }
                        Some(b'S') => state.slant = number(arguments).0.unwrap_or(0).clamp(-89, 89),
                        Some(b'u') => driver.underline(number(arguments).0 == Some(1)),
                        Some(b's') => {
                            if open {
                                driver.end_page(state.v);
                            }
                            ended(at + 1, driver, before);
                            return Ok(());
                        }
                        Some(b'X') => {
                            let text = arguments.strip_prefix(b" ").unwrap_or(arguments);
                            let mut text = crate::source::characters(text);
                            while let Some((_, more)) = lines.next_if(|(_, l)| l.starts_with(b"+"))
                            {
                                text.push('\n');
                                text += &crate::source::characters(&more[1..]);
                            }
                            driver.special(&state, &fonts, &text);
                        }
                        _ => (),
                    }
                    rest = &[];
                }
                _ => {
                    let name = char::from(command);
                    driver
                        .errors()
                        .push(format!("warning: unrecognized command '{name}'"));
                    rest = &[];
                }
            }
        }
        ended(at + 1, driver, before);
    }
    if open {
        driver.end_page(state.v);
    }
    let before = driver.errors().len();
    if !input.is_empty() {
        driver
            .errors()
            .push("warning: no final 'x stop' command".into());
        ended(lines_of(input).count() + 1, driver, before);
    }
    Ok(())
}

fn draw(text: &[u8], state: &mut State, fonts: &Fonts, driver: &mut dyn Driver) {
    let Some((kind, rest)) = text.trim_ascii_start().split_first() else {
        return;
    };
    if *kind == b'F' {
        state.fill = color(rest);
        driver.ink(state);
        return;
    }
    let list = numbers(rest);
    let at = |i: usize| list.get(i).copied().unwrap_or(0);
    let figure = match kind {
        b'l' => Figure::Line([at(0), at(1)]),
        b'c' | b'C' => Figure::Ellipse([at(0), at(0)], *kind == b'C'),
        b'e' | b'E' => Figure::Ellipse([at(0), at(1)], *kind == b'E'),
        b'a' => Figure::Arc([at(0), at(1), at(2), at(3)]),
        b'p' | b'P' => Figure::Polygon(pairs(&list), *kind == b'P'),
        b'~' => Figure::Spline(pairs(&list)),
        b't' => {
            state.thickness = if at(0) < 0 { -1 } else { at(0) };
            state.h += at(0);
            driver.thickness();
            return;
        }
        b'f' => {
            // From white to black; other numbers are for the color of the lines.
            state.fill = match at(0) {
                n @ 0..=1000 => Color::Gray(((1000 - n) * 65535 / 1000) as u16),
                _ => state.stroke,
            };
            state.h += at(0);
            return;
        }
        _ => return,
    };
    driver.figure(state, fonts, &figure);
    let (h, v) = match &figure {
        Figure::Line([h, v]) => (*h, *v),
        Figure::Ellipse([across, _], _) => (*across, 0),
        Figure::Arc([a, b, c, d]) => (a + c, b + d),
        Figure::Polygon(points, _) | Figure::Spline(points) => points
            .iter()
            .fold((0, 0), |(h, v), [across, down]| (h + across, v + down)),
    };
    state.h += h;
    state.v += v;
}

/// The curves of a spline, each with two control points and its end, from the place
/// where it begins. The first and the last piece are straight.
pub fn curves(points: &[[i64; 2]]) -> (Vec<[f64; 2]>, Vec<[[f64; 2]; 3]>) {
    let mut at = [0.0, 0.0];
    let corners: Vec<[f64; 2]> = std::iter::once(at)
        .chain(points.iter().map(|[h, v]| {
            at = [at[0] + *h as f64, at[1] + *v as f64];
            at
        }))
        .collect();
    let middle = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let toward = |a: [f64; 2], b: [f64; 2]| {
        [
            a[0] + (b[0] - a[0]) * 2.0 / 3.0,
            a[1] + (b[1] - a[1]) * 2.0 / 3.0,
        ]
    };
    let mut pieces = Vec::new();
    for corner in corners.windows(3) {
        let (from, to) = (middle(corner[0], corner[1]), middle(corner[1], corner[2]));
        pieces.push([toward(from, corner[1]), toward(to, corner[1]), to]);
    }
    let first = match corners[..] {
        [a, b, _, ..] => middle(a, b),
        [_, b] => b,
        _ => [0.0, 0.0],
    };
    let last = corners.last().copied().unwrap_or([0.0, 0.0]);
    (vec![first, last], pieces)
}

/// Where the arc of `D a` begins and ends, in degrees against the clock.
pub fn angles([a, b, c, d]: [i64; 4]) -> (f64, f64, f64) {
    let radius = (a as f64).hypot(b as f64);
    let start = (b as f64).atan2(-a as f64).to_degrees();
    let end = (-d as f64).atan2(c as f64).to_degrees();
    (radius, start, end)
}

/// A number with three decimal places, or fewer.
pub fn decimal(n: f64) -> String {
    let n = (n * 1000.0).round() as i64;
    let (whole, part) = (n.abs() / 1000, n.abs() % 1000);
    let sign = if n < 0 { "-" } else { "" };
    if part == 0 {
        return format!("{sign}{whole}");
    }
    let part = format!("{part:03}");
    let part = part.trim_end_matches('0');
    if whole == 0 {
        format!("{sign}.{part}")
    } else {
        format!("{sign}{whole}.{part}")
    }
}

/// Read the files that a driver is given, or standard input. The files that cannot be
/// read are left out with a message, and do not change the status.
fn gather(program: &str, files: &[&OsStr]) -> Vec<Input> {
    let input = [OsStr::new("-")];
    let files = if files.is_empty() { &input } else { files };
    let mut inputs = Vec::new();
    for file in files {
        match crate::source::read(file, &[]) {
            Ok(text) => inputs.push((crate::source::name_of(file), text)),
            Err(_) => {
                let name = file.to_string_lossy();
                let _ = writeln!(io::stderr(), "{program}: error: can't open file '{name}'");
            }
        }
    }
    inputs
}

/// The status of a driver that had to give up.
pub const FATAL: u8 = 3;

/// Run a driver as a command. `convert` gets the options and the files that are read.
#[allow(clippy::too_many_arguments)]
pub fn main(
    name: &'static str,
    synopsis: &str,
    help: &str,
    options: &[Spec],
    argv: impl Iterator<Item = OsString>,
    version: &str,
    convert: impl FnOnce(&Parsed<'_>, &[Input]) -> Result<Converted, String>,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(options, &args);
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{synopsis}{help}"), 0),
            "version" => return diag.version(version, 0),
            _ => (),
        }
    }
    if let Err(error) = result {
        crate::source::option_error(name, synopsis, &error);
        return FAILURE.into();
    }
    let inputs = gather(name, &parsed.operands);
    finish(name, convert(&parsed, &inputs), |document| {
        diag.finish(send(document), 0)
    })
}

/// Say what is wrong with a converted document, and pass it on.
pub fn finish(
    name: &str,
    converted: Result<Converted, String>,
    send: impl FnOnce(&[u8]) -> ExitCode,
) -> ExitCode {
    match converted {
        Ok((document, errors)) => {
            for error in errors {
                let _ = writeln!(Messages(&mut io::stderr()), "{name}:{error}");
            }
            send(&document)
        }
        Err(reason) => {
            let _ = writeln!(Messages(&mut io::stderr()), "{name}:{reason}");
            FATAL.into()
        }
    }
}

/// Write to standard output, of which a reader may have had enough.
pub fn send(bytes: &[u8]) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    out.write_all(bytes)?;
    out.flush()
}

/// Lines of a file that is included in the output.
pub fn lines_of(data: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    let mut reader = io::BufReader::new(data);
    std::iter::from_fn(move || {
        let mut line = Vec::new();
        let n = reader.read_until(b'\n', &mut line).unwrap_or(0);
        (n > 0).then_some(line)
    })
}
