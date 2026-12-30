//! gauge, mixedgauge, pause, and rangebox.
use crate::{
    config::Part,
    options::{Code, Common, Wanted},
    texts::{click_button, press_button, Source},
    view::{End, Needs, Pane, Set, View, Widget},
};
use bu_boxes::{
    feed::{Line, Report, AT_ONCE},
    text::{cut, visible, width},
    Area, Grid, Key, Style,
};
use std::time::{Duration, Instant};

/// A bar over a part of its place, with a text in its middle that shows on both parts.
fn draw_bar(grid: &mut Grid, style: Style, area: Area, done: usize, text: &str, start: usize) {
    grid.fill(area, style);
    let end = area.right();
    grid.put_within(area.top, area.left + start, end, style, text);
    let done = Area::new(area.top, area.left, 1, done.min(area.columns));
    grid.restyle(done, |style| style.reversed());
}

/// The frame of a bar, three rows high, that ends in this row.
fn bar_frame(pane: &Pane, last: usize) -> Area {
    let area = pane.area;
    let top = last.saturating_sub(2).max(area.top + 1);
    let columns = area.columns.saturating_sub(6);
    Area::new(
        top,
        area.left + 3,
        3.min(area.rows.saturating_sub(2)),
        columns,
    )
}

pub struct Gauge {
    pane: Pane,
    percent: usize,
    source: Source,
    report: Report,
    common: Common,
}

impl Gauge {
    pub fn new(wanted: &Wanted, height: i64, width: i64, percent: i64, source: Source) -> Self {
        Self {
            pane: Pane::new(&wanted.common, wanted.text(0), height, width, Set::None),
            percent: usize::try_from(percent).unwrap_or(0).min(100),
            source,
            report: Report::default(),
            common: wanted.common.clone(),
        }
    }
}

/// `NN%` in the middle of a bar.
fn draw_percent(view: &View, grid: &mut Grid, frame: Area, percent: usize, lower: Part) {
    view.frame(grid, frame, Part::Border, lower);
    let inside = frame.inside();
    let start = inside.columns.saturating_sub(4) / 2;
    let done = inside.columns * percent / 100;
    let bar = Area { rows: 1, ..inside };
    draw_bar(
        grid,
        view.style(Part::Gauge),
        bar,
        done,
        &format!("{percent:3}%"),
        start,
    );
}

impl Widget for Gauge {
    fn name(&self) -> &'static str {
        "gauge"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 6,
                columns: 20,
                kept: 5,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let frame = bar_frame(&self.pane, self.pane.area.bottom().saturating_sub(2));
        draw_percent(view, grid, frame, self.percent, Part::Border2);
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        self.source.press(key);
        None
    }

    fn needs_keys(&self) -> bool {
        self.source.is_typed()
    }

    fn pace(&self) -> Option<Duration> {
        Some(Duration::from_millis(20))
    }

    fn tick(&mut self, _: &View) -> (bool, Option<End>) {
        let mut is_new = false;
        for _ in 0..AT_ONCE {
            let line = match self.source.line() {
                Line::Is(line) => line,
                Line::NotYet => return (is_new, None),
                Line::Over => return (is_new, Some(End::Button(Code::Ok))),
            };
            let (percent, text) = self.report.take(&line);
            is_new |= percent.is_some() || text.is_some();
            self.percent = percent.unwrap_or(self.percent);
            if let Some(text) = text {
                self.pane.text = crate::text::Text::new(&text, &self.common);
                // It stays as wide and as high as it is.
                let area = self.pane.area;
                self.pane.lines = self.pane.text.wrap(area.columns.saturating_sub(4));
                self.pane.text_rows = self.pane.lines.len().min(area.rows.saturating_sub(5));
            }
        }
        (is_new, None)
    }
}

/// The states of the parts of a job, which dialog(3) gives numbers.
const STATES: [&str; 10] = [
    "Succeeded",
    "Failed",
    "Passed",
    "Completed",
    "Checked",
    "Done",
    "Skipped",
    "In Progress",
    "",
    "N/A",
];

pub struct Mixed {
    pane: Pane,
    percent: usize,
    parts: Vec<(String, Vec<u8>)>,
}

impl Mixed {
    pub fn new(wanted: &Wanted, height: i64, width: i64, percent: i64) -> Self {
        let parts = wanted.groups().map(|g| (visible(&g[0]), g[1].clone()));
        Self {
            pane: Pane::new(&wanted.common, wanted.text(0), height, width, Set::None),
            percent: usize::try_from(percent).unwrap_or(0).min(100),
            parts: parts.collect(),
        }
    }
}

/// The columns of a state between its brackets.
const STATE: usize = 12;

impl Widget for Mixed {
    fn name(&self) -> &'static str {
        "mixedgauge"
    }

    fn arrange(&mut self, view: &View) {
        let tags = self.parts.iter().map(|p| width(&p.0)).max().unwrap_or(0);
        self.pane.arrange(
            view,
            Needs {
                rows: self.parts.len() + 8,
                columns: (tags + STATE + 8).max(38),
                kept: self.parts.len() + 7,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw_window(view, grid);
        let area = self.pane.area;
        let frame = bar_frame(&self.pane, area.bottom().saturating_sub(2));
        let style = view.style(Part::Dialog);
        let right = area.right().saturating_sub(2);
        let left = right.saturating_sub(STATE + 2).max(area.left + 2);
        let room = right.saturating_sub(left + 1);
        let mut row = area.top + 2;
        for (tag, state) in &self.parts {
            if row >= frame.top {
                break;
            }
            let text = String::from_utf8_lossy(state);
            let (state, percent) = match text.parse::<i64>() {
                Ok(n @ 0..=9) => (STATES[n as usize].to_owned(), None),
                Ok(n @ -100..=-1) => (format!("{:3}%", -n), Some(n.unsigned_abs() as usize)),
                _ => (visible(state), None),
            };
            // A state that says nothing leaves the row empty.
            if !(state.is_empty() && percent.is_none()) {
                grid.put_within(row, area.left + 2, left.saturating_sub(1), style, tag);
                let state = cut(&state, STATE);
                let start = (STATE - 1).saturating_sub(width(state)) / 2;
                let start = start + width(state) - width(state.trim_start());
                let state = state.trim_start();
                grid.put_within(row, left, right, style, "[");
                grid.put_within(row, left + 1 + STATE, right, style, "]");
                let place = Area::new(row, left + 1, 1, STATE.min(room));
                match percent {
                    Some(n) => {
                        let style = view.style(Part::Title);
                        draw_bar(grid, style, place, (STATE + 1) * n / 100, state, start);
                    }
                    None => {
                        grid.put_within(row, place.left + start, right, style, state);
                    }
                }
            }
            row += 1;
        }
        row += 1;
        for line in self.pane.lines.iter().take(frame.top.saturating_sub(row)) {
            let end = area.right().saturating_sub(1);
            line.draw(grid, row, area.left + 2, end, style);
            row += 1;
        }
        draw_percent(view, grid, frame, self.percent, Part::Dialog);
        let end = frame.right().saturating_sub(1);
        let title = view.style(Part::Title);
        grid.put_within(frame.top, frame.left + 2, end, title, "Overall Progress");
    }

    fn press(&mut self, _: &View, _: &Key) -> Option<End> {
        None
    }
}

pub struct Pause {
    pane: Pane,
    seconds: u64,
    start: Instant,
    shown: u64,
}

impl Pause {
    pub fn new(wanted: &Wanted, height: i64, width: i64, seconds: i64) -> Self {
        let seconds = u64::try_from(seconds).unwrap_or(0);
        Self {
            pane: Pane::new(&wanted.common, wanted.text(0), height, width, Set::OkCancel),
            seconds,
            start: Instant::now(),
            shown: seconds,
        }
    }
}

impl Widget for Pause {
    fn name(&self) -> &'static str {
        "pause"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 7,
                columns: 20,
                kept: 7,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let frame = bar_frame(&self.pane, self.pane.area.bottom().saturating_sub(4));
        view.frame(grid, frame, Part::Border, Part::Border2);
        let inside = Area {
            rows: 1,
            ..frame.inside()
        };
        let text = format!("{:3}", self.shown);
        let start = inside.columns.saturating_sub(4) / 2;
        let part = self.shown as f64 / self.seconds.max(1) as f64;
        let done = (inside.columns as f64 * part) as usize;
        draw_bar(grid, view.style(Part::Title), inside, done, &text, start);
        self.pane.draw_buttons(view, grid, true, true);
        grid.cursor_shown = false;
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        match key {
            // Letters choose no button here.
            Key::Byte(byte) if byte.is_ascii_graphic() => None,
            key => press_button(&mut self.pane, key),
        }
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        click_button(&mut self.pane, row, column)
    }

    fn needs_keys(&self) -> bool {
        false
    }

    fn pace(&self) -> Option<Duration> {
        Some(Duration::from_millis(50))
    }

    fn tick(&mut self, _: &View) -> (bool, Option<End>) {
        let left = self.seconds.saturating_sub(self.start.elapsed().as_secs());
        let is_new = std::mem::replace(&mut self.shown, left) != left;
        (is_new, (left == 0).then_some(End::Button(Code::Ok)))
    }
}

pub struct Range {
    pane: Pane,
    least: i64,
    most: i64,
    pub value: i64,
    /// The digit that has the keys, from the left.
    digit: Option<usize>,
}

impl Range {
    pub fn new(wanted: &Wanted, sizes: [i64; 2], [least, most, value]: [i64; 3]) -> Self {
        let most = most.max(least);
        Self {
            pane: Pane::new(
                &wanted.common,
                wanted.text(0),
                sizes[0],
                sizes[1],
                Set::OkCancel,
            ),
            least,
            most,
            value: value.clamp(least, most),
            digit: None,
        }
    }

    fn digits(&self) -> usize {
        self.least
            .to_string()
            .len()
            .max(self.most.to_string().len())
    }

    /// How much one column stands for.
    fn step(&self, columns: usize) -> i64 {
        let count = self.most.abs_diff(self.least).saturating_add(1);
        i64::try_from(count.div_ceil(columns.max(1) as u64)).unwrap_or(i64::MAX)
    }

    fn room(&self) -> usize {
        self.pane.area.columns.saturating_sub(6)
    }

    fn add(&mut self, count: i64) {
        self.value = self
            .value
            .saturating_add(count)
            .clamp(self.least, self.most);
    }

    fn set_digit(&mut self, digit: usize, to: u8) {
        let mut text = format!("{:>1$}", self.value, self.digits()).into_bytes();
        text[digit] = to;
        // Blanks behind it become zeros.
        let first = text.iter().position(|b| *b != b' ').unwrap_or(0);
        text[first..]
            .iter_mut()
            .filter(|b| **b == b' ')
            .for_each(|b| *b = b'0');
        let text = String::from_utf8_lossy(&text).trim().to_owned();
        if let Some(value) = text
            .parse()
            .ok()
            .filter(|v| (self.least..=self.most).contains(v))
        {
            self.value = value;
        }
    }
}

impl Widget for Range {
    fn name(&self) -> &'static str {
        "rangebox"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 8,
                columns: (2 * self.digits() + 8).max(20),
                kept: 7,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let (area, room) = (self.pane.area, self.room());
        let step = self.step(room);
        let count = self.most.abs_diff(self.least).saturating_add(1);
        // A short range has some columns for each value, and a long one some values for each.
        let wide = usize::try_from(count).map_or(1, |count| (room / count.max(1)).max(1));
        let columns = match (wide, step) {
            (1, 1) => count as usize,
            (1, step) => (count / step as u64) as usize + 1,
            (wide, _) => count as usize * wide,
        };
        let columns = columns.clamp(1, room.max(1));
        let top = area.bottom().saturating_sub(6).max(area.top + 1);
        let frame = Area::new(
            top,
            area.left + (area.columns.saturating_sub(columns + 2) / 2).max(1),
            3,
            columns + 2,
        );
        view.frame(grid, frame, Part::Border, Part::Border2);
        let inside = frame.inside();
        let far = self.value.abs_diff(self.least);
        let done = match wide {
            1 => far.div_ceil(step as u64).max(1) as usize,
            wide => (far as usize + 1) * wide,
        };
        let digits = self.digits();
        let start = (area.left + (area.columns.saturating_sub(digits)) / 2)
            .saturating_sub(inside.left + 2)
            .min(columns.saturating_sub(digits));
        let text = format!("{:>digits$}", self.value);
        draw_bar(grid, view.style(Part::Gauge), inside, done, &text, start);
        self.pane
            .draw_buttons(view, grid, true, self.digit.is_none());
        if let Some(digit) = self.digit {
            grid.cursor = (inside.top, inside.left + start + digit);
            grid.cursor_shown = true;
        }
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        let step = self.step(self.room());
        let back = matches!(key, Key::Left) || crate::inputs::is_back(key);
        let last = self.pane.buttons.len().saturating_sub(1);
        match key {
            Key::Home => self.value = self.least,
            Key::End => self.value = self.most,
            Key::PageUp => self.add(-step),
            Key::PageDown => self.add(step),
            Key::Up | Key::Byte(b'-') | Key::Down | Key::Byte(b'+') => {
                let less = matches!(key, Key::Up | Key::Byte(b'-'));
                let place = self.digit.map_or(0, |digit| self.digits() - 1 - digit);
                let count = 10_i64.saturating_pow(u32::try_from(place).unwrap_or(0));
                self.add(if less { -count } else { count });
            }
            Key::Byte(digit @ b'0'..=b'9') => {
                if let Some(place) = self.digit {
                    self.set_digit(place, *digit);
                }
            }
            // The buttons, and then each digit.
            Key::Byte(b'\t') | Key::Right | Key::Left | Key::Modified(..) => {
                let count = last + 1 + self.digits();
                let now = self
                    .digit
                    .map_or(self.pane.buttons.at, |digit| last + 1 + digit);
                let next = (now + if back { count - 1 } else { 1 }) % count;
                self.digit = next.checked_sub(last + 1);
                self.pane.buttons.at = if self.digit.is_some() { 0 } else { next };
            }
            key => return press_button(&mut self.pane, key),
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        click_button(&mut self.pane, row, column)
    }
}
