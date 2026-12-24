//! What is known of a copy, laid out as one line.
use std::time::Duration;

#[derive(Clone, Copy, Default)]
pub struct Units {
    pub bits: bool,
    pub si: bool,
    /// Lines or other items instead of bytes.
    pub items: bool,
}

impl Units {
    /// Three digits, the prefix, and the unit.
    fn count(self, n: f64) -> String {
        let n = if self.bits { n * 8. } else { n };
        let base = if self.si || self.items { 1000. } else { 1024. };
        let binary = base == 1024.;
        let mut n = n;
        let mut prefix = "";
        if n > 0. && n < 1. {
            n *= base;
            prefix = "m";
        }
        for larger in ["k", "M", "G", "T", "P", "E"] {
            if n < base {
                break;
            }
            n /= base;
            prefix = larger;
        }
        let number = if n > 99.9 {
            format!("{:4}", n as u64)
        } else {
            let decimals = if n > 9.99 { 1 } else { 2 };
            format!("{n:4.decimals$}")
        };
        let unit = match (self.items, self.bits) {
            (true, _) => "",
            (_, true) => "b",
            _ => "B",
        };
        let prefix = match (prefix, binary) {
            ("", true) => "  ".into(),
            ("", false) => " ".into(),
            ("k", true) => "Ki".into(),
            (p, true) => format!("{p}i"),
            (p, false) => p.to_owned(),
        };
        format!("{number}{prefix}{unit}")
    }

    /// The unit of a rate without a prefix.
    pub fn rate(self) -> &'static str {
        match (self.items, self.bits) {
            (true, _) => "/s",
            (_, true) => "b/s",
            _ => "B/s",
        }
    }
    pub fn scale(self) -> u64 {
        if self.bits && !self.items {
            8
        } else {
            1
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Block,
    Granular,
    Shaded,
}
impl Style {
    pub fn parse(name: &[u8]) -> Self {
        match name {
            b"block" => Self::Block,
            b"granular" => Self::Granular,
            b"shaded" => Self::Shaded,
            _ => Self::Plain,
        }
    }

    /// The part of the cells that is full, and at least the first one.
    fn draw(self, cells: usize, part: f64) -> String {
        const EIGHTHS: [&str; 7] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉"];
        const SHADES: [&str; 2] = ["▒", "▓"];
        let exact = cells as f64 * part.clamp(0., 1.);
        let full = exact as usize;
        let rest = exact - full as f64;
        if self == Self::Plain {
            if part > 1. {
                return "=".repeat(cells);
            }
            let full = full.max(1).min(cells);
            let mut bar = "=".repeat(full.saturating_sub(1));
            bar.push_str(if full > 0 { ">" } else { "" });
            return format!("{bar:<cells$}");
        }
        let (partial, empty) = match self {
            Self::Granular => (&EIGHTHS[..], " "),
            Self::Shaded => (&SHADES[..], "░"),
            _ => (&[][..], " "),
        };
        let mut bar = "█".repeat(full);
        let mut left = cells - full;
        let step = (rest * (partial.len() + 1) as f64 + 1e-9) as usize;
        if left > 0 && step > 0 {
            bar.push_str(partial[(step - 1).min(partial.len() - 1)]);
            left -= 1;
        }
        bar + &empty.repeat(left)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Bytes,
    Buffer,
    Timer,
    Rate,
    Average,
    Last,
    Progress,
    Eta,
    End,
    Name,
    Line,
    Amount,
    /// A bar without its frame, in the style given or in that of -u.
    Bar(Option<Style>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Text(Vec<u8>),
    Field(Field, Option<usize>),
}

impl Piece {
    /// The fields asked for, in their usual order.
    pub fn standard(fields: &[Field], last: usize) -> Vec<Self> {
        const ORDER: [Field; 9] = [
            Field::Bytes,
            Field::Buffer,
            Field::Timer,
            Field::Rate,
            Field::Average,
            Field::Last,
            Field::Progress,
            Field::Eta,
            Field::End,
        ];
        let mut pieces = vec![Self::Field(Field::Name, None)];
        for field in ORDER.into_iter().filter(|f| fields.contains(f)) {
            pieces.push(Self::Text(b" ".to_vec()));
            let width = (field == Field::Last).then_some(last);
            pieces.push(Self::Field(field, width));
        }
        pieces
    }

    /// The pieces of a -F format, and how many written bytes they show. What
    /// is no sequence stays as it is.
    pub fn parse(format: &[u8]) -> (Vec<Self>, usize) {
        let mut pieces = Vec::new();
        let mut text = Vec::new();
        let mut last = 0;
        let mut rest = format;
        while let Some((&first, tail)) = rest.split_first() {
            let Some((piece, tail)) = (first == b'%').then(|| sequence(tail)).flatten() else {
                text.push(first);
                rest = tail;
                continue;
            };
            rest = tail;
            match piece {
                Self::Text(more) => text.extend(more),
                field => {
                    if let Self::Field(Field::Last, width) = field {
                        last = last.max(width.unwrap_or(0));
                    }
                    if !text.is_empty() {
                        pieces.push(Self::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(field);
                }
            }
        }
        if !text.is_empty() {
            pieces.push(Self::Text(text));
        }
        (pieces, last)
    }
}

/// What follows a percent sign, and the rest of the format.
fn sequence(text: &[u8]) -> Option<(Piece, &[u8])> {
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let width = std::str::from_utf8(&text[..digits]).ok()?.parse().ok();
    let (&letter, tail) = text[digits..].split_first()?;
    let field = |field| Piece::Field(field, width);
    Some(match letter {
        b'%' => (Piece::Text(b"%".to_vec()), tail),
        b'{' => {
            let end = tail.iter().position(|&b| b == b'}')?;
            let (name, tail) = (std::str::from_utf8(&tail[..end]).ok()?, &tail[end + 1..]);
            let piece = match name {
                "progress" => field(Field::Progress),
                "progress-amount-only" => field(Field::Amount),
                "progress-bar-only" => field(Field::Bar(None)),
                "bar-plain" => field(Field::Bar(Some(Style::Plain))),
                "bar-block" => field(Field::Bar(Some(Style::Block))),
                "bar-granular" => field(Field::Bar(Some(Style::Granular))),
                "bar-shaded" => field(Field::Bar(Some(Style::Shaded))),
                "timer" => field(Field::Timer),
                "eta" => field(Field::Eta),
                "fineta" => field(Field::End),
                "rate" => field(Field::Rate),
                "average-rate" => field(Field::Average),
                "bytes" | "transferred" => field(Field::Bytes),
                "buffer-percent" => field(Field::Buffer),
                "last-written" => field(Field::Last),
                "previous-line" => field(Field::Line),
                "name" => field(Field::Name),
                _ => Piece::Text(rendition(name.strip_prefix("sgr:")?)),
            };
            (piece, tail)
        }
        _ => {
            let kind = match letter {
                b'p' => Field::Progress,
                b't' => Field::Timer,
                b'e' => Field::Eta,
                b'I' => Field::End,
                b'r' => Field::Rate,
                b'a' => Field::Average,
                b'b' => Field::Bytes,
                b'T' => Field::Buffer,
                b'A' => Field::Last,
                b'L' => Field::Line,
                b'N' => Field::Name,
                _ => return None,
            };
            (field(kind), tail)
        }
    })
}

/// The escape sequence for names such as red,bold.
fn rendition(names: &str) -> Vec<u8> {
    const COLORS: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let color = |name: &str| COLORS.iter().position(|c| *c == name);
    let codes: Vec<String> = names
        .split(',')
        .filter_map(|name| {
            Some(match name {
                "reset" | "none" => "0".into(),
                "bold" => "1".into(),
                "dim" => "2".into(),
                "italic" => "3".into(),
                "underscore" | "underline" => "4".into(),
                "blink" => "5".into(),
                "reverse" => "7".into(),
                "no-bold" | "no-dim" => "22".into(),
                "no-italic" => "23".into(),
                "no-underscore" | "no-underline" => "24".into(),
                "no-blink" => "25".into(),
                "no-reverse" => "27".into(),
                name => match (color(name), name.strip_prefix("bg-").and_then(color)) {
                    (Some(n), _) => (30 + n).to_string(),
                    (_, Some(n)) => (40 + n).to_string(),
                    _ => name.parse::<u8>().ok()?.to_string(),
                },
            })
        })
        .collect();
    format!("\x1b[{}m", codes.join(";")).into_bytes()
}

/// What is known when a line is drawn.
#[derive(Default)]
pub struct Reading<'a> {
    pub name: Option<&'a [u8]>,
    pub done: bool,
    pub moved: u64,
    pub total: Option<u64>,
    pub elapsed: Duration,
    pub rate: f64,
    pub average: f64,
    /// The highest rate so far, for a gauge.
    pub highest: Option<f64>,
    /// How often something had moved when a line was drawn.
    pub steps: usize,
    pub buffer: u64,
    /// The bytes written last, the newest at the end.
    pub last: &'a [u8],
    pub line: &'a [u8],
}

impl Reading<'_> {
    fn part(&self) -> Option<f64> {
        let total = self.total.filter(|&n| n > 0)?;
        Some(self.moved as f64 / total as f64)
    }

    /// Percent of the size. Without a size it goes up and down by two.
    pub fn percent(&self) -> u64 {
        match self.part() {
            Some(part) => (part * 100.) as u64,
            None => 100 - (self.steps as u64 * 2 % 200).abs_diff(100),
        }
    }

    fn left(&self) -> Option<f64> {
        let total = self.total.filter(|&n| n > 0 && self.moved > 0)?;
        let left = total.saturating_sub(self.moved) as f64;
        Some(left * self.elapsed.as_secs_f64() / self.moved as f64)
    }

    fn field(&self, field: Field, width: Option<usize>, o: &Layout) -> Vec<u8> {
        match field {
            Field::Bytes => o.units.count(self.moved as f64),
            Field::Buffer => format!("{{{:3}%}}", self.buffer),
            Field::Timer => clock(self.elapsed.as_secs()),
            Field::Rate => format!("[{}/s]", o.units.count(self.rate)),
            Field::Average => format!("({}/s)", o.units.count(self.average)),
            Field::Eta => match self.left() {
                _ if self.part().is_none() => String::new(),
                Some(left) if !self.done => format!("ETA {}", clock(left as u64)),
                _ => " ".repeat(11),
            },
            Field::End => match self.left() {
                Some(left) => end(left as i64),
                None => String::new(),
            },
            Field::Amount => match self.part() {
                Some(_) => format!("{:3}%", self.percent()),
                None => String::new(),
            },
            Field::Name => {
                let mut name = self.name.unwrap_or_default().to_vec();
                let blank = 9usize.saturating_sub(name.len());
                if self.name.is_some() {
                    name.push(b':');
                    name.splice(0..0, std::iter::repeat_n(b' ', blank));
                }
                return name;
            }
            Field::Last => {
                let width = width.unwrap_or(0);
                let shown = &self.last[self.last.len().saturating_sub(width)..];
                let mut out = vec![b'.'; width - shown.len()];
                out.extend(shown.iter().map(|&b| match b {
                    b' '..=b'~' => b,
                    _ => b'.',
                }));
                return out;
            }
            Field::Line | Field::Progress | Field::Bar(_) => {
                return self.stretched(field, width.unwrap_or(o.width), o)
            }
        }
        .into_bytes()
    }

    /// A field that takes the room it is given.
    fn stretched(&self, field: Field, width: usize, o: &Layout) -> Vec<u8> {
        let style = match field {
            Field::Line => {
                let line = self.line.iter().map(|&b| match b {
                    b' '..=b'~' => b,
                    _ => b' ',
                });
                let mut out: Vec<u8> = line.take(width).collect();
                out.resize(width, b' ');
                return out;
            }
            Field::Bar(style) => style.unwrap_or(o.style),
            _ => o.style,
        };
        let framed = field == Field::Progress;
        let bar = if let Some(part) = self.part() {
            if !framed {
                style.draw(width, part)
            } else if width < 7 {
                String::new()
            } else {
                let bar = style.draw(width - 7, part);
                format!("[{bar}] {:3}%", self.percent())
            }
        } else if let Some(highest) = self.highest.filter(|_| o.gauge) {
            let end = format!("]/{}/s", o.units.count(highest));
            match width.checked_sub(end.len() + 1).filter(|&n| n > 0) {
                Some(cells) => {
                    let part = if highest > 0. {
                        self.rate / highest
                    } else {
                        0.
                    };
                    format!("[{}{end}", style.draw(cells, part))
                }
                None => String::new(),
            }
        } else {
            let cells = if framed {
                width.saturating_sub(2)
            } else {
                width
            };
            if cells < 4 {
                String::new()
            } else {
                let at = (cells - 3) * self.percent() as usize / 100;
                let bar = format!("{:at$}<=>{:left$}", "", "", left = cells - 3 - at);
                if framed {
                    format!("[{bar}]")
                } else {
                    bar
                }
            }
        };
        bar.into_bytes()
    }
}

pub struct Layout<'a> {
    pub pieces: &'a [Piece],
    pub units: Units,
    pub style: Style,
    pub gauge: bool,
    pub width: usize,
}

impl Layout<'_> {
    pub fn line(&self, reading: &Reading) -> Vec<u8> {
        let stretches = |piece: &Piece| {
            matches!(
                piece,
                Piece::Field(Field::Progress | Field::Bar(_) | Field::Line, None)
            )
        };
        let mut parts: Vec<_> = self
            .pieces
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) => text.clone(),
                _ if stretches(piece) => Vec::new(),
                Piece::Field(field, width) => reading.field(*field, *width, self),
            })
            .collect();
        // A name that is not given takes the blank after it along, and a time
        // to the end that cannot be known the one before it.
        for at in 1..parts.len() {
            let (name, end) = (&self.pieces[at - 1], &self.pieces[at]);
            if matches!(name, Piece::Field(Field::Name, _))
                && parts[at - 1].is_empty()
                && parts[at] == b" "
            {
                parts[at].clear();
            }
            if matches!(end, Piece::Field(Field::Eta | Field::End, _))
                && parts[at].is_empty()
                && parts[at - 1] == b" "
            {
                parts[at - 1].clear();
            }
        }
        let used: usize = parts.iter().map(|p| columns(p)).sum();
        let count = self.pieces.iter().filter(|p| stretches(p)).count();
        let share = self.width.saturating_sub(used) / count.max(1);
        let mut line = Vec::new();
        for (piece, part) in self.pieces.iter().zip(parts) {
            match piece {
                Piece::Field(field, None) if stretches(piece) => {
                    line.extend(reading.stretched(*field, share, self));
                }
                _ => line.extend(part),
            }
        }
        line
    }

    /// The numbers of -n, with the percentage unless others were asked for.
    pub fn numbers(&self, reading: &Reading) -> String {
        let has = |field| {
            let mut pieces = self.pieces.iter();
            pieces.any(|p| matches!(p, Piece::Field(f, _) if *f == field))
        };
        let mut out = Vec::new();
        if has(Field::Timer) {
            out.push(format!("{:.4}", reading.elapsed.as_secs_f64()));
        }
        if has(Field::Bytes) {
            out.push((reading.moved * self.units.scale()).to_string());
        }
        if has(Field::Rate) {
            let rate = reading.rate * self.units.scale() as f64;
            out.push(format!("{rate:.4}"));
        }
        if !has(Field::Bytes) && !has(Field::Rate) {
            let part = reading.part().map(|part| (part * 100.).round() as u64);
            out.push(part.unwrap_or_else(|| reading.percent()).to_string());
        }
        out.join(" ")
    }
}

/// The columns of a text, without its escape sequences.
pub fn columns(text: &[u8]) -> usize {
    let mut rest = text;
    let mut count = 0;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b == 27 && tail.first() == Some(&b'[') {
            let end = tail.iter().position(|b| b.is_ascii_alphabetic());
            rest = end.map_or(&[], |end| &tail[end + 1..]);
        } else if b & 0xc0 != 0x80 {
            count += 1;
        }
    }
    count
}

fn clock(t: u64) -> String {
    let (hours, rest) = (t / 3600, format!("{:02}:{:02}", t / 60 % 60, t % 60));
    match hours / 24 {
        0 => format!("{hours}:{rest}"),
        days => format!("{days}:{:02}:{rest}", hours % 24),
    }
}

/// The time of day that is so many seconds away, with the date from six hours.
fn end(left: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_secs() as i64);
    let zone = std::env::var("TZ").ok();
    let zone = bu_time::Zone::load(zone.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc());
    let format = if left > 6 * 3600 {
        "FIN %Y-%m-%d %H:%M:%S"
    } else {
        "FIN %H:%M:%S"
    };
    bu_time::Timestamp::new(now.saturating_add(left), 0)
        .and_then(|time| zone.format(time, format))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout<'a>(pieces: &'a [Piece], width: usize) -> Layout<'a> {
        Layout {
            pieces,
            units: Units::default(),
            style: Style::Plain,
            gauge: false,
            width,
        }
    }

    #[test]
    fn counts_keep_three_digits() {
        let bytes = Units::default();
        let si = Units { si: true, ..bytes };
        let bits = Units {
            bits: true,
            ..bytes
        };
        let items = Units {
            items: true,
            ..bytes
        };
        for (units, n, shown) in [
            (bytes, 0., "0.00  B"),
            (bytes, 10., "10.0  B"),
            (bytes, 1000., "1000  B"),
            (bytes, 9999., "9.76KiB"),
            (bytes, 10239., "10.0KiB"),
            (bytes, 102_399., "  99KiB"),
            (bytes, 1_048_575., "1023KiB"),
            (bytes, 0.923, " 945miB"),
            (si, 1000., "1.00kB"),
            (si, 99_999., "  99kB"),
            (si, 9., "9.00 B"),
            (bits, 999., "7.80Kib"),
            (items, 3., "3.00 "),
            (items, 0.967, " 967m"),
        ] {
            assert_eq!(units.count(n), shown);
        }
    }

    #[test]
    fn a_line_fills_its_width() {
        let pieces = Piece::standard(
            &[
                Field::Eta,
                Field::Progress,
                Field::Rate,
                Field::Bytes,
                Field::Timer,
            ],
            0,
        );
        let reading = Reading {
            moved: 14,
            total: Some(100),
            elapsed: Duration::from_secs(2),
            rate: 9.81,
            ..Reading::default()
        };
        let line = String::from_utf8(layout(&pieces, 80).line(&reading)).unwrap();
        assert_eq!(
            line,
            "14.0  B 0:00:02 [9.81  B/s] [===>                             ]  14% ETA 0:00:12"
        );
        let line = layout(&pieces, 20).line(&reading);
        assert_eq!(line, b"14.0  B 0:00:02 [9.81  B/s]  ETA 0:00:12");
    }

    #[test]
    fn styles_and_formats() {
        assert_eq!(Style::Granular.draw(13, 2. / 3.), "████████▋    ");
        assert_eq!(Style::Shaded.draw(13, 2. / 3.), "████████▓░░░░");
        assert_eq!(Style::Plain.draw(5, 2.), "=====");
        let (pieces, last) = Piece::parse(b"%N|%12A%%%z%{nope}%{sgr:red,bold}%{bytes}%");
        assert_eq!(last, 12);
        assert_eq!(
            pieces,
            [
                Piece::Field(Field::Name, None),
                Piece::Text(b"|".to_vec()),
                Piece::Field(Field::Last, Some(12)),
                Piece::Text(b"%%z%{nope}\x1b[31;1m".to_vec()),
                Piece::Field(Field::Bytes, None),
                Piece::Text(b"%".to_vec()),
            ]
        );
        assert_eq!(columns(b"\x1b[31;1mx\xe2\x96\x88\x1b[0m"), 2);
        assert_eq!(clock(95_017), "1:02:23:37");
    }
}
