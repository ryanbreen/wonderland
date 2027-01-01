//! How far a transfer is: rows of dots, or a bar on a terminal, and the ways
//! to write a speed and a time.
use super::*;
use std::{collections::VecDeque, time::Instant};

/// --progress, --show-progress, and --report-speed.
#[derive(Clone, Copy, Default)]
pub(super) struct Style {
    bar: bool,
    dots: bool,
    /// Draw the bar on a file too.
    force: bool,
    /// Cut a long name instead of moving it.
    still: bool,
    rows: Rows,
    /// --show-progress says so in either direction.
    pub show: Option<bool>,
    pub bits: bool,
}
/// The bytes of a dot, and the dots of a group and of a row.
#[derive(Clone, Copy)]
struct Rows(u64, u64, u64);
impl Default for Rows {
    fn default() -> Self {
        Self(1024, 10, 50)
    }
}
impl Style {
    /// Read a value of --progress. The error is a part to warn of, or None for
    /// a value that is no type at all.
    pub fn read(&mut self, text: &str) -> std::result::Result<(), Option<String>> {
        let mut parts = text.split(':');
        match parts.next() {
            Some("dot") => {
                (self.bar, self.dots) = (false, true);
                parts.next().map_or(Ok(()), |name| self.dotted(name))
            }
            Some("bar") => {
                (self.bar, self.dots) = (true, false);
                for part in parts {
                    match part {
                        "force" => self.force = true,
                        "noscroll" => self.still = true,
                        _ => {}
                    }
                }
                Ok(())
            }
            _ => Err(None),
        }
    }
    pub fn dotted(&mut self, name: &str) -> std::result::Result<(), Option<String>> {
        self.rows = match name {
            "default" => Rows::default(),
            "binary" => Rows(8 << 10, 16, 48),
            "mega" => Rows(64 << 10, 8, 48),
            "giga" => Rows(1 << 20, 8, 32),
            _ => return Err(Some(name.into())),
        };
        Ok(())
    }
}

/// The columns of a text.
fn columns(text: &str) -> usize {
    text.chars().map(|c| bu_locale::wcwidth(c).max(0) as usize).sum()
}
/// Three digits, however large the number is.
fn digits(value: f64) -> String {
    let places = match value {
        v if v < 9.995 => 2,
        v if v < 99.95 => 1,
        _ => 0,
    };
    format!("{value:.places$}")
}
/// A rate in the largest unit that fits, and the letter of the unit.
fn scaled(bytes: u64, time: Duration, bits: bool) -> (f64, &'static str) {
    let step = if bits { 1000.0 } else { 1024.0 };
    let mut rate = bytes as f64 * if bits { 8.0 } else { 1.0 };
    // A clock can stand still for a short transfer.
    rate /= time.as_secs_f64().max(1e-9);
    let mut unit = 0;
    while rate >= step && unit < 4 {
        rate /= step;
        unit += 1;
    }
    (rate, ["", "K", "M", "G", "T"][unit])
}
/// A speed as the messages after a transfer have it, such as `1.11 MB/s`.
pub(super) fn speed(bytes: u64, time: Duration, bits: bool) -> String {
    let (rate, unit) = scaled(bytes, time, bits);
    format!("{} {unit}{}/s", digits(rate), if bits { "b" } else { "B" })
}
/// Whole seconds, in one or two units.
fn long(seconds: f64, gap: &str) -> String {
    let all = (seconds + 0.5) as u64;
    let (days, hours, minutes) = (all / 86400, all / 3600, all / 60);
    match all {
        0..100 => format!("{all}s"),
        _ if minutes < 100 => format!("{minutes}m{gap}{}s", all % 60),
        _ if hours < 48 => format!("{hours}h{gap}{}m", minutes % 60),
        _ if days < 100 => format!("{days}d{gap}{}h", hours % 24),
        _ => format!("{days}d"),
    }
}
/// A time that can be a part of a second.
pub(super) fn lasted(time: Duration) -> String {
    spent(time, " ")
}
fn spent(time: Duration, gap: &str) -> String {
    let seconds = time.as_secs_f64();
    match seconds {
        s if s >= 9.95 => long(s, gap),
        s if s >= 0.095 => format!("{s:.1}s"),
        s if s >= 0.0095 => format!("{s:.2}s"),
        s if s >= 0.00095 => format!("{s:.3}s"),
        _ => "0s".into(),
    }
}
/// The size in a bar.
fn short(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < 4 {
        size /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => bytes.to_string(),
        _ => format!("{size:.2}{}", ["", "K", "M", "G", "T"][unit]),
    }
}

/// The progress of one transfer.
pub(super) struct Meter<'a> {
    opt: &'a Options,
    gauge: Gauge,
    /// What was there before, and the size of the whole file.
    had: u64,
    whole: Option<u64>,
    got: u64,
    start: Instant,
}
enum Gauge {
    None,
    Dots(Dots),
    Bar(Bar),
}
#[derive(Default)]
struct Dots {
    rows: u64,
    dots: u64,
    /// Bytes that do not fill a dot yet, and those of this row.
    spare: u64,
    row: u64,
    begun: Duration,
}
struct Bar {
    name: String,
    width: usize,
    ticks: usize,
    drawn: Duration,
    /// The sizes of the last few seconds, by the time they came in.
    recent: VecDeque<(Duration, u64)>,
}
impl<'a> Meter<'a> {
    pub fn new(opt: &'a Options, name: &Name, had: u64, whole: Option<u64>) -> Self {
        let style = opt.progress;
        let shown = style.show.unwrap_or(!opt.quiet && !opt.terse);
        let columns = opt.columns();
        let bar = style.bar || !style.dots;
        let gauge = if !shown {
            Gauge::None
        } else if bar && opt.log.copy.is_none() && (style.force || columns.is_some()) {
            // Some terminals move to the next line after the last column.
            let width = usize::from(columns.unwrap_or(80)).max(45) - 1;
            Gauge::Bar(Bar {
                name: log::plain(name.to_string().as_bytes()),
                width,
                ticks: 0,
                drawn: Duration::ZERO,
                recent: VecDeque::new(),
            })
        } else {
            Gauge::Dots(Dots::default())
        };
        let mut meter = Self {
            opt,
            gauge,
            had,
            whole: whole.map(|n| n.max(had)),
            got: 0,
            start: Instant::now(),
        };
        meter.open();
        meter
    }
    /// Count the time from an earlier moment on.
    pub fn since(self, start: Instant) -> Self {
        Self { start, ..self }
    }
    fn show(&self, text: &str) {
        self.opt.draw(text);
    }
    fn open(&mut self) {
        let had = self.had;
        match &mut self.gauge {
            Gauge::None => {}
            Gauge::Bar(_) => {
                self.opt.say(format_args!("\n"));
                self.bar(None);
            }
            Gauge::Dots(dots) if had > 0 => {
                let Rows(size, group, line) = self.opt.progress.rows;
                let row = size * line;
                dots.rows = had / row;
                let left = had % row;
                dots.dots = left / size;
                dots.spare = left % size;
                let skipped = dots.rows * row / 1024;
                let mut text = String::new();
                if skipped > 0 {
                    text = "\n        ".to_owned() + &tr!("[ skipping %sK ]", skipped);
                }
                text += &format!("\n{skipped:6}K");
                for dot in 0..dots.dots {
                    text += if dot % group == 0 { " ," } else { "," };
                }
                self.show(&text);
            }
            Gauge::Dots(_) => {}
        }
    }
    pub fn add(&mut self, bytes: u64) {
        self.got += bytes;
        let now = self.start.elapsed();
        match &mut self.gauge {
            Gauge::None => {}
            Gauge::Bar(bar) => {
                let last = bar.recent.back().map_or(Duration::ZERO, |last| last.0);
                if now - last >= Duration::from_millis(150) {
                    bar.recent.push_back((now, self.got));
                    if bar.recent.len() > 21 {
                        bar.recent.pop_front();
                    }
                }
                if now - bar.drawn >= Duration::from_millis(200) {
                    bar.drawn = now;
                    self.bar(None);
                }
            }
            Gauge::Dots(dots) => {
                let Rows(size, group, line) = self.opt.progress.rows;
                dots.spare += bytes;
                dots.row += bytes;
                let mut text = String::new();
                while dots.spare >= size {
                    dots.spare -= size;
                    if dots.dots == 0 {
                        text += &format!("\n{:6}K", dots.rows * size * line / 1024);
                    }
                    text += if dots.dots % group == 0 { " ." } else { "." };
                    dots.dots += 1;
                    if dots.dots == line {
                        dots.rows += 1;
                        dots.dots = 0;
                        // What fills no dot counts for the next row.
                        let row = dots.row - dots.spare.min(dots.row);
                        let time = now.saturating_sub(dots.begun);
                        let there = dots.rows * size * line;
                        let rest = self.whole.map(|whole| whole.saturating_sub(there));
                        let left = rest.filter(|_| self.got > 0).map(|rest| {
                            let left = rest as f64 * now.as_secs_f64() / self.got as f64;
                            format!(" {}", long(left, ""))
                        });
                        let left = left.unwrap_or_default();
                        let bits = self.opt.progress.bits;
                        text += &format!("{}{left}", rate(there, self.whole, row, time, bits));
                        dots.begun = now;
                        dots.row = dots.spare;
                    }
                }
                if !text.is_empty() {
                    self.show(&text);
                }
            }
        }
    }
    /// End the display, and return the time that the transfer took.
    pub fn finish(mut self) -> Duration {
        let now = self.start.elapsed();
        match &self.gauge {
            Gauge::None => {}
            Gauge::Bar(_) => {
                self.bar(Some(now));
                self.show("\n");
                self.opt.say(format_args!("\n"));
            }
            Gauge::Dots(dots) => {
                let Rows(size, group, line) = self.opt.progress.rows;
                let mut text = String::new();
                if dots.dots == 0 {
                    text = format!("\n{:6}K", dots.rows * size * line / 1024);
                }
                for dot in dots.dots..line {
                    text += if dot % group == 0 { "  " } else { " " };
                }
                let time = now.saturating_sub(dots.begun);
                let bits = self.opt.progress.bits;
                text += &rate(self.had + self.got, self.whole, dots.row, time, bits);
                text += &format!("={}\n\n", spent(now, ""));
                self.show(&text);
            }
        }
        now
    }
    /// Draw the bar, with the time of the whole transfer once it is over.
    fn bar(&mut self, done: Option<Duration>) {
        let there = self.had + self.got;
        let now = done.unwrap_or_else(|| self.start.elapsed());
        let Gauge::Bar(bar) = &mut self.gauge else {
            return;
        };
        let style = self.opt.progress;
        let field = bar.width / 4;
        // The words before the time can take more columns than in English.
        let within = tr!("    in ");
        let more = columns(&within).saturating_sub(7).max(columns(&tr!("    eta %s", "")).saturating_sub(8));
        let room = bar.width.saturating_sub(field + 40 + more).max(4);
        let name = bar.title(field, style.still || done.is_some());
        let part = |size: u64, of: u64| (size as f64 / of as f64 * room as f64) as usize;
        let (percent, line) = match self.whole {
            Some(whole) => {
                let percent = (100 * u128::from(there))
                    .checked_div(u128::from(whole))
                    .unwrap_or(100)
                    .min(100);
                let (old, new) = match whole {
                    0 => (0, room),
                    _ => (
                        part(self.had, whole).min(room),
                        part(there, whole).min(room),
                    ),
                };
                let mut line = "+".repeat(old);
                if new > old {
                    line += &"=".repeat(new - old - 1);
                    line.push('>');
                }
                (format!("{percent:3}%"), format!("{line:room$}"))
            }
            None => {
                let turn = 2 * (room - 3).max(1);
                let at = bar.ticks % turn;
                let at = at.min(turn - at);
                let rest = room - at - 3;
                ("    ".into(), format!("{:at$}<=>{:rest$}", "", ""))
            }
        };
        let oldest = bar.recent.front().copied();
        let rate = match (oldest, bar.recent.back().copied()) {
            (Some((first, size)), Some(_)) if bar.recent.len() > 20 && now > first => {
                Some(scaled(self.got - size, now - first, style.bits))
            }
            (Some(_), _) => Some(scaled(self.got, now, style.bits)),
            _ => None,
        };
        let stalled = done.is_none()
            && bar
                .recent
                .back()
                .is_some_and(|last| now - last.0 > Duration::from_secs(5));
        let mark = if style.bits { "b/s" } else { "B/s" };
        let rate = match rate.filter(|_| !stalled) {
            Some((rate, unit)) => format!("{:>4}{unit:>1}{mark}", digits(rate)),
            None => format!("--.-K{mark}"),
        };
        let time = match (done, self.whole) {
            (Some(time), _) => format!("{within}{}", spent(time, " ")),
            (None, Some(whole)) if now >= Duration::from_secs(3) && self.got > 0 => {
                let rest = whole.saturating_sub(there) as f64;
                let left = rest * now.as_secs_f64() / self.got as f64;
                tr!("    eta %s", long(left, " "))
            }
            _ => String::new(),
        };
        let time = format!("{time}{:1$}", "", (15 + more).saturating_sub(columns(&time)));
        bar.ticks += 1;
        let size = short(there);
        self.show(&format!(
            "\r{name} {percent}[{line}]{size:>8}  {rate}{time}"
        ));
    }
}
impl Bar {
    /// The name in as many columns, moving through them if it is longer.
    fn title(&self, field: usize, still: bool) -> String {
        let name: Vec<char> = self.name.chars().collect();
        if name.len() <= field || still {
            let name: String = name.into_iter().take(field).collect();
            return format!("{name:field$}");
        }
        // It comes in from the right half and leaves on the left.
        let blank = field.div_ceil(2);
        let at = self.ticks % (blank + name.len());
        let cells = std::iter::repeat_n(' ', blank).chain(name);
        let title: String = cells.skip(at).take(field).collect();
        format!("{title:field$}")
    }
}
/// The percentage and the speed at the end of a row of dots.
fn rate(there: u64, whole: Option<u64>, row: u64, time: Duration, bits: bool) -> String {
    // An empty file has no part that is there.
    let percent = whole
        .and_then(|whole| (100 * u128::from(there)).checked_div(u128::from(whole)))
        .map(|percent| format!("{percent:3}%"));
    let (rate, unit) = if row == 0 {
        (0.0, "")
    } else {
        scaled(row, time, bits)
    };
    format!(
        "{} {:>4}{unit:1}",
        percent.unwrap_or_default(),
        digits(rate)
    )
}

#[test]
fn numbers_in_messages() {
    let time = |s: f64| lasted(Duration::from_secs_f64(s));
    let times = [
        0.0002, 0.0021, 0.34, 1.0, 7.26, 9.96, 96.0, 128.4, 6090.0, 200_000.0,
    ];
    let shown = [
        "0s", "0.002s", "0.3s", "1.0s", "7.3s", "10s", "96s", "2m 8s", "1h 41m", "2d 7h",
    ];
    assert_eq!(times.map(time), shown);
    let second = Duration::from_secs(1);
    let rates = [100, 40 << 10, 287 << 10, 1_163_919, 2 << 30].map(|n| speed(n, second, false));
    let shown = ["100 B/s", "40.0 KB/s", "287 KB/s", "1.11 MB/s", "2.00 GB/s"];
    assert_eq!(rates, shown);
    assert_eq!(speed(12_800, second, true), "102 Kb/s");
}
