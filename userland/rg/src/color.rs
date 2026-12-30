//! The colors of each part of the output, and what turns them on.
const NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Color {
    Named(u8),
    Number(u8),
    Mix(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    front: Option<Color>,
    back: Option<Color>,
    bold: bool,
    intense: bool,
    under: bool,
}

/// What stands before and after a part.
pub const PLAIN: &[u8] = b"\x1b[0m";

impl Style {
    /// What turns the style on. It is what turns all off if there is no style.
    fn start(self) -> Vec<u8> {
        let mut out = PLAIN.to_vec();
        if self.bold {
            out.extend(b"\x1b[1m");
        }
        if self.under {
            out.extend(b"\x1b[4m");
        }
        for (color, layer) in [(self.front, 3), (self.back, 4)] {
            let text = match color {
                None => continue,
                Some(Color::Named(n)) if self.intense => format!("{layer}8;5;{}", n + 8),
                Some(Color::Named(n)) => format!("{layer}{n}"),
                Some(Color::Number(n)) => format!("{layer}8;5;{n}"),
                Some(Color::Mix(r, g, b)) => format!("{layer}8;2;{r};{g};{b}"),
            };
            out.extend(format!("\x1b[{text}m").bytes());
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Colors {
    path: Style,
    line: Style,
    column: Style,
    hit: Style,
}

impl Default for Colors {
    fn default() -> Self {
        let named = |n| Style {
            front: Some(Color::Named(n)),
            ..Style::default()
        };
        Self {
            path: named(5),
            line: named(2),
            column: Style::default(),
            hit: Style {
                bold: true,
                ..named(1)
            },
        }
    }
}

/// What stands before each part.
#[derive(Debug, Clone)]
pub struct Paint {
    pub path: Vec<u8>,
    pub line: Vec<u8>,
    pub column: Vec<u8>,
    pub hit: Vec<u8>,
}

impl Colors {
    pub fn paint(&self) -> Paint {
        Paint {
            path: self.path.start(),
            line: self.line.start(),
            column: self.column.start(),
            hit: self.hit.start(),
        }
    }

    /// Change what SPEC, such as `match:fg:blue`, names.
    pub fn change(&mut self, spec: &str) -> Result<(), String> {
        let wrong = || {
            format!(
                "invalid color spec format: '{spec}'. Valid format is \
                 '(path|line|column|match):(fg|bg|style):(value)'."
            )
        };
        let parts: Vec<&str> = spec.split(':').collect();
        let style = match parts[0].to_ascii_lowercase().as_str() {
            _ if !(2..=3).contains(&parts.len()) => return Err(wrong()),
            "path" => &mut self.path,
            "line" => &mut self.line,
            "column" => &mut self.column,
            "match" => &mut self.hit,
            other => {
                return Err(format!(
                    "unrecognized output type '{other}'. Choose from: path, line, column, match."
                ))
            }
        };
        let kind = parts[1].to_ascii_lowercase();
        if kind == "none" {
            *style = Style::default();
            return Ok(());
        }
        let Some(value) = parts.get(2) else {
            return Err(wrong());
        };
        match &kind[..] {
            "fg" => style.front = Some(color(value)?),
            "bg" => style.back = Some(color(value)?),
            "style" => match value.to_ascii_lowercase().as_str() {
                "bold" => style.bold = true,
                "nobold" => style.bold = false,
                "intense" => style.intense = true,
                "nointense" => style.intense = false,
                "underline" => style.under = true,
                "nounderline" => style.under = false,
                _ => {
                    return Err(format!(
                        "unrecognized style attribute '{value}'. Choose from: nobold, bold, \
                         nointense, intense, nounderline, underline."
                    ))
                }
            },
            other => {
                return Err(format!(
                    "unrecognized spec type '{other}'. Choose from: fg, bg, style, none."
                ))
            }
        }
        Ok(())
    }
}

fn color(text: &str) -> Result<Color, String> {
    let small = text.to_ascii_lowercase();
    if let Some(n) = NAMES.iter().position(|name| *name == small) {
        return Ok(Color::Named(n as u8));
    }
    let number = |text: &str| match text.strip_prefix("0x") {
        Some(digits) => u8::from_str_radix(digits, 16).ok(),
        None => text.parse::<u8>().ok(),
    };
    let numbers: Vec<Option<u8>> = small.split(',').map(number).collect();
    match numbers[..] {
        [Some(n)] => Ok(Color::Number(n)),
        [Some(r), Some(g), Some(b)] => Ok(Color::Mix(r, g, b)),
        _ if small.starts_with(|c: char| c.is_ascii_digit()) => Err(format!(
            "unrecognized ansi256 color number, should be '[0-255]' (or a hex number), but is \
             '{text}'"
        )),
        _ => Err(format!(
            "unrecognized color name '{text}'. Choose from: black, blue, green, red, cyan, \
             magenta, yellow, white"
        )),
    }
}
