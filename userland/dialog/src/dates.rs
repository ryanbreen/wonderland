//! calendar and timebox.
use crate::{
    config::Part,
    inputs::is_back,
    options::Wanted,
    texts::{click_button, press_button},
    view::{draw_arrow, End, Needs, Pane, Set, View, Widget},
};
use bu_boxes::{text::cut, Area, Grid, Key};
use bu_nls::Times;
use bu_time::{Timestamp, Zone};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

/// A date and a time of the day, as the clock on the wall says them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Wall {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub time: [i64; 3],
}

/// The days from 1970-01-01, in the calendar of today.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years from March on have the leap day at their end, and 400 of them have 146097 days.
    let year = if month > 2 { year } else { year - 1 };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// From 0 for Sunday.
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn length(year: i64, month: i64) -> i64 {
    let (next_year, next) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    days(next_year, next, 1) - days(year, month, 1)
}

/// The number of the week that this day begins or is in. Week 1 has January 1 in it, or the
/// first Thursday of a year.
fn week(day: i64, year: i64, first: i64, iso: bool) -> i64 {
    let start = |of: i64| of - (weekday(of) - first).rem_euclid(7);
    if !iso {
        return (start(day) - start(days(year, 1, 1))) / 7 + 1;
    }
    let one = |year: i64| start(days(year, 1, 4));
    let year = (year - 1..=year + 1)
        .rev()
        .find(|&y| one(y) <= start(day))
        .unwrap_or(year);
    (start(day) - one(year)) / 7 + 1
}

pub struct Clock {
    zone: Zone,
    times: Times,
}

impl Clock {
    pub fn new() -> Self {
        let zone = std::env::var("TZ").ok();
        Self {
            zone: Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc()),
            times: Times::current(),
        }
    }

    pub fn now(&self) -> Wall {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seconds = since.map_or(0, |d| d.as_secs()) as i64;
        let text = self.write(seconds, b"%Y %m %d %H %M %S");
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut numbers = text.split(' ').map(|n| n.parse().unwrap_or(0));
        let mut next = || numbers.next().unwrap_or(0);
        Wall {
            year: next(),
            month: next(),
            day: next(),
            time: [next(), next(), next()],
        }
    }

    fn write(&self, seconds: i64, format: &[u8]) -> Vec<u8> {
        let written =
            Timestamp::new(seconds, 0).and_then(|t| self.zone.strftime(t, format, &self.times));
        written.unwrap_or_default()
    }

    pub fn format(&self, wall: &Wall, format: &OsStr) -> Vec<u8> {
        let [hour, minute, second] = wall.time;
        let day = days(wall.year, wall.month, wall.day);
        let seconds = day * 86_400 + hour * 3600 + minute * 60 + second;
        // An hour that the clock skips or has twice is taken as the zone tells it.
        let seconds = self.zone.told(seconds, None, &mut 0).unwrap_or(seconds);
        self.write(seconds, format.as_bytes())
    }

    fn name(&self, wall: &Wall, format: &str) -> String {
        String::from_utf8_lossy(&self.format(wall, OsStr::new(format))).into_owned()
    }
}

/// Go through a box whose parts Tab visits: the buttons first, and then so many others.
fn step(pane: &mut Pane, part: Option<usize>, count: usize, back: bool) -> Option<usize> {
    let buttons = pane.buttons.len();
    let all = buttons + count;
    let now = part.map_or(pane.buttons.at, |part| buttons + part);
    let next = (now + if back { all - 1 } else { 1 }) % all;
    pane.buttons.at = if next < buttons { next } else { 0 };
    next.checked_sub(buttons)
}

pub struct Calendar {
    pane: Pane,
    pub wall: Wall,
    clock: Clock,
    first: i64,
    /// The part that has the keys: the month, the year, or the days.
    part: Option<usize>,
}

impl Calendar {
    /// The numbers of the date can be missing, or less than 0. Those of today stand for them.
    pub fn new(
        wanted: &Wanted,
        sizes: [i64; 2],
        date: [i64; 3],
        clock: Clock,
    ) -> Result<Self, String> {
        let now = clock.now();
        let [day, month, year] = date;
        let or = |given: i64, now: i64| if given < 0 { now } else { given };
        let mut wall = now;
        // A year of 0 is today.
        if year != 0 {
            wall.year = or(year, now.year).min(9999);
            wall.month = or(month, now.month).clamp(1, 12);
            wall.day = or(day, now.day).clamp(1, length(wall.year, wall.month));
        }
        let height = if sizes[0] > 0 {
            sizes[0] + 16
        } else {
            sizes[0]
        };
        Ok(Self {
            pane: Pane::new(
                &wanted.common,
                wanted.text(0),
                height,
                sizes[1],
                Set::OkCancel,
            ),
            first: match &wanted.common.week_start[..] {
                b"" => i64::from(wanted.common.is(crate::options::Flag::IsoWeek)),
                text => first_day(text, &clock)?,
            },
            wall,
            clock,
            part: None,
        })
    }

    /// Where the days are drawn, without the frame.
    fn inside(&self) -> Area {
        let area = self.pane.area;
        let left = area.left + area.columns.saturating_sub(34) / 2;
        let top = area.bottom().saturating_sub(12);
        Area::new(top, left, 9, 34.min(area.columns)).inside()
    }

    fn add_days(&mut self, count: i64) {
        let wall = &mut self.wall;
        wall.day += count;
        if wall.day < 1 || wall.day > length(wall.year, wall.month) {
            if wall.day < 1 {
                self.add_months(-1, true);
            } else {
                let long = length(wall.year, wall.month);
                self.add_months(1, false);
                self.wall.day -= long;
            }
            self.add_days(0);
        }
    }

    /// Go to another month. The day stays, or goes on from the end of the month.
    fn add_months(&mut self, count: i64, from_end: bool) {
        let day = self.wall.day;
        let months = self.wall.year * 12 + self.wall.month - 1 + count;
        self.wall.year = months.div_euclid(12).clamp(1, 9999);
        self.wall.month = months.rem_euclid(12) + 1;
        let long = length(self.wall.year, self.wall.month);
        self.wall.day = if from_end { day + long } else { day };
    }

    fn move_by(&mut self, part: usize, count: i64) {
        match part {
            0 => self.add_months(count, false),
            1 => self.wall.year = (self.wall.year + count).clamp(1, 9999),
            _ => return self.add_days(count),
        }
        self.wall.day = self.wall.day.min(length(self.wall.year, self.wall.month));
    }

    fn draw_days(&self, view: &View, grid: &mut Grid) {
        let inside = self.inside();
        let frame = Area::new(
            inside.top - 1,
            inside.left - 1,
            inside.rows + 2,
            inside.columns + 2,
        );
        let plain = view.style(Part::MenuBox);
        grid.fill(frame, plain);
        view.frame(grid, frame, Part::MenuBoxBorder, Part::MenuBoxBorder2);
        for (row, up) in [(frame.top, true), (frame.bottom() - 1, false)] {
            draw_arrow(view, grid, (row, frame.left + 6, frame.right() - 1), up);
        }
        let end = inside.right();
        for i in 0..7 {
            // 1970-01-04 was a Sunday.
            let day = Wall {
                year: 1970,
                month: 1,
                day: 4 + (self.first + i) % 7,
                time: [12, 0, 0],
            };
            let name = self.clock.name(&day, "%a");
            let column = inside.left + 4 + 4 * i as usize;
            grid.put_within(inside.top, column, end, plain, cut(&name, 3));
        }
        let wall = &self.wall;
        let one = days(wall.year, wall.month, 1);
        let before = (weekday(one) - self.first).rem_euclid(7);
        let iso = view.is(crate::options::Flag::IsoWeek);
        for day in 1..=length(wall.year, wall.month) {
            let place = before + day - 1;
            let row = inside.top + 1 + (place / 7) as usize;
            let column = inside.left + 3 + 4 * (place % 7) as usize;
            if day == 1 || place % 7 == 0 {
                let week = week(one + day - 1, wall.year, self.first, iso);
                grid.put_within(row, inside.left, end, plain, &format!("{week:3}"));
            }
            let text = format!("{day:2}");
            let column = column + 2;
            let is_chosen = day == wall.day;
            let part = if is_chosen {
                Part::ItemSelected
            } else {
                Part::Item
            };
            grid.put_within(row, column, end, view.style(part), &text);
            if is_chosen && self.part == Some(2) {
                grid.cursor = (row, column);
                grid.cursor_shown = true;
            }
        }
    }
}

/// `--week-start`: a number, or the start of the name of a day.
fn first_day(text: &[u8], clock: &Clock) -> Result<i64, String> {
    let text = String::from_utf8_lossy(text).to_lowercase();
    if text == "locale" {
        return Ok(0);
    }
    if let Some(day) = text.parse().ok().filter(|d| (0..7).contains(d)) {
        return Ok(day);
    }
    let name = |day: i64| {
        let wall = Wall {
            year: 1970,
            month: 1,
            day: 4 + day,
            time: [12, 0, 0],
        };
        clock.name(&wall, "%A").to_lowercase()
    };
    (0..7)
        .find(|&day| name(day).starts_with(&text))
        .ok_or_else(|| format!("no day has the name '{text}' of '--week-start'"))
}

impl Widget for Calendar {
    fn name(&self) -> &'static str {
        "calendar"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 18,
                columns: 40,
                kept: 17,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let area = self.pane.area;
        // It has one size, and what a smaller screen cuts is cut.
        let left = self.inside().left - 1;
        let top = area.bottom().saturating_sub(15);
        let plain = view.style(Part::Dialog);
        let month = self.clock.name(&self.wall, "%B");
        let year = self.wall.year.to_string();
        for (i, (label, text)) in [("Month", month), ("Year", year)].iter().enumerate() {
            let frame = Area::new(top, left + 17 * i, 3, 17);
            let end = area.right().saturating_sub(1);
            grid.put_within(top.saturating_sub(1), frame.left, end, plain, label);
            grid.fill(frame, view.style(Part::MenuBox));
            view.frame(grid, frame, Part::MenuBoxBorder, Part::MenuBoxBorder2);
            let item = view.style(Part::Item);
            grid.put_within(top + 1, frame.left + 1, frame.right() - 1, item, text);
            if self.part == Some(i) {
                grid.cursor = (top + 1, frame.left + 1);
                grid.cursor_shown = true;
            }
        }
        self.draw_days(view, grid);
        self.pane
            .draw_buttons(view, grid, true, self.part.is_none());
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        let less = matches!(
            key,
            Key::Up | Key::Left | Key::PageUp | Key::Byte(b'-' | b'h' | b'k')
        );
        let more = matches!(
            key,
            Key::Down | Key::Right | Key::PageDown | Key::Byte(b'+' | b'l' | b'j')
        );
        match (key, self.part) {
            (Key::Byte(b'\t'), part) => self.part = step(&mut self.pane, part, 3, false),
            (key, part) if is_back(key) => self.part = step(&mut self.pane, part, 3, true),
            (Key::Enter | Key::Byte(b' ' | 4), _) => return self.pane.buttons.pressed(key),
            (Key::Byte(_), None) => return press_button(&mut self.pane, key),
            (_, None) if less || more => self.part = step(&mut self.pane, None, 3, less),
            (key, Some(part)) if less || more => {
                let sideways = matches!(key, Key::Left | Key::Right | Key::Byte(_));
                let sideways = sideways && !matches!(key, Key::Byte(b'j' | b'k'));
                let count = if part == 2 && !sideways { 7 } else { 1 };
                self.move_by(part, if less { -count } else { count });
            }
            _ => {}
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        let inside = self.inside();
        if inside.contains(row, column) && row > inside.top && column > inside.left + 3 {
            let before =
                (weekday(days(self.wall.year, self.wall.month, 1)) - self.first).rem_euclid(7);
            let place = 7 * (row - inside.top - 1) + (column - inside.left - 4) / 4;
            let day = place as i64 - before + 1;
            if (1..=length(self.wall.year, self.wall.month)).contains(&day) {
                self.wall.day = day;
                self.part = Some(2);
            }
            return None;
        }
        click_button(&mut self.pane, row, column)
    }
}

pub struct Time {
    pane: Pane,
    pub wall: Wall,
    part: Option<usize>,
}

const MOST: [i64; 3] = [23, 59, 59];

impl Time {
    pub fn new(wanted: &Wanted, sizes: [i64; 2], time: [i64; 3], now: Wall) -> Self {
        let mut wall = now;
        for (i, &given) in time.iter().enumerate() {
            if given >= 0 {
                wall.time[i] = given.min(MOST[i]);
            }
        }
        let height = if sizes[0] > 0 { sizes[0] + 7 } else { sizes[0] };
        Self {
            pane: Pane::new(
                &wanted.common,
                wanted.text(0),
                height,
                sizes[1],
                Set::OkCancel,
            ),
            wall,
            part: None,
        }
    }

    fn place(&self) -> (usize, usize) {
        let area = self.pane.area;
        let left = area.left + (area.columns.saturating_sub(16) / 2).max(1);
        (area.bottom().saturating_sub(7).max(area.top + 1), left)
    }
}

impl Widget for Time {
    fn name(&self) -> &'static str {
        "timebox"
    }

    fn arrange(&mut self, view: &View) {
        self.pane.arrange(
            view,
            Needs {
                rows: 9,
                columns: 20,
                kept: 8,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let (top, left) = self.place();
        let plain = view.style(Part::Dialog);
        for (i, number) in self.wall.time.iter().enumerate() {
            let frame = Area::new(top, left + 5 * i, 3, 4);
            view.frame(grid, frame, Part::MenuBoxBorder2, Part::MenuBoxBorder);
            grid.put(
                top + 1,
                frame.left + 1,
                view.style(Part::Item),
                &format!("{number:02}"),
            );
            if i > 0 {
                grid.put(top + 1, frame.left - 1, plain, ":");
            }
            if self.part == Some(i) {
                grid.cursor = (top + 1, frame.left + 2);
                grid.cursor_shown = true;
            }
        }
        self.pane
            .draw_buttons(view, grid, true, self.part.is_none());
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        match (key, self.part) {
            (Key::Byte(b'\t') | Key::Right, part) => {
                self.part = step(&mut self.pane, part, 3, false);
            }
            (Key::Left, part) => self.part = step(&mut self.pane, part, 3, true),
            (key, part) if is_back(key) => self.part = step(&mut self.pane, part, 3, true),
            (Key::Enter | Key::Byte(b' ' | 4), _) => return self.pane.buttons.pressed(key),
            (key, None) => return press_button(&mut self.pane, key),
            (key, Some(i)) => {
                let (now, most) = (self.wall.time[i], MOST[i]);
                self.wall.time[i] = match key {
                    Key::Up | Key::PageUp | Key::Byte(b'-') => (now + most) % (most + 1),
                    Key::Down | Key::PageDown | Key::Byte(b'+') => (now + 1) % (most + 1),
                    Key::Home => 0,
                    Key::End => most,
                    _ => now,
                };
            }
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        let (top, left) = self.place();
        if (top..top + 3).contains(&row) && (left..left + 14).contains(&column) {
            self.part = Some((column - left) / 5);
            return None;
        }
        click_button(&mut self.pane, row, column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_and_months_have_their_lengths() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2024, 3, 1) - days(2024, 2, 28), 2);
        assert_eq!(
            (weekday(days(2024, 3, 15)), length(2023, 2), length(2000, 2)),
            (5, 28, 29)
        );
        // The first row of March 2024, and of January 2023 as ISO 8601 has it.
        assert_eq!(week(days(2024, 3, 1), 2024, 0, false), 9);
        assert_eq!(week(days(2023, 1, 1), 2023, 1, true), 52);
        assert_eq!(week(days(2023, 1, 30), 2023, 1, true), 5);
        assert_eq!(week(days(2024, 12, 30), 2024, 1, true), 1);
    }
}
