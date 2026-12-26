//! Months side by side.
use crate::days::{weekday, Reform};
use bu_nls::Times;
use std::io::{self, Write};

/// A name with the columns that it takes.
struct Name {
    text: Vec<u8>,
    width: usize,
}

fn width(text: &[u8]) -> usize {
    bu_locale::units(text)
        .map(|(c, _)| bu_locale::wcwidth(c).max(0) as usize)
        .sum()
}

impl Name {
    /// A month, with a capital.
    fn month(name: &[u8]) -> Self {
        // Japanese names have a space before a number of one digit.
        let name = name.trim_ascii_start();
        let mut text = Vec::with_capacity(name.len());
        let mut units = bu_locale::units(name);
        if let Some((c, bytes)) = units.next() {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(upper), None) if bytes.len() == c.len_utf8() => {
                    text.extend(upper.encode_utf8(&mut [0; 4]).as_bytes());
                }
                _ => text.extend(bytes),
            }
        }
        units.for_each(|(_, bytes)| text.extend(bytes));
        Self {
            width: width(&text),
            text,
        }
    }

    /// The part of the name of a day that fits in two columns.
    fn day(name: &[u8]) -> Self {
        let mut day = Self {
            text: Vec::new(),
            width: 0,
        };
        // The Persian name of Tuesday has a mark in its middle that joins no letters.
        for (c, bytes) in bu_locale::units(name).filter(|unit| unit.0 != '\u{200c}') {
            let width = bu_locale::wcwidth(c).max(0) as usize;
            if day.width + width > 2 {
                break;
            }
            day.width += width;
            day.text.extend(bytes);
        }
        day
    }
}

pub struct Names {
    months: Vec<Name>,
    days: Vec<Name>,
}

impl Names {
    pub fn new(times: &Times) -> Self {
        Self {
            months: times.months_alone.iter().map(|s| Name::month(s)).collect(),
            days: times.short_days.iter().map(|s| Name::day(s)).collect(),
        }
    }
}

/// How each month looks.
pub struct Grid {
    /// The first day of a week, from 0 for Sunday.
    pub first_day: i64,
    /// Whether a day has its number in the year.
    pub is_ordinal: bool,
    pub has_weeks: bool,
    pub reform: Reform,
    /// The day to mark.
    pub today: Option<(i64, i64, i64)>,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            first_day: 0,
            is_ordinal: false,
            has_weeks: false,
            reform: Reform::BRITAIN,
            today: None,
        }
    }
}

/// The columns of the number of a week, with the space after it.
const WEEK: usize = 3;
/// The lines of weeks that each month takes.
const ROWS: usize = 6;

fn pad(line: &mut Vec<u8>, count: usize) {
    line.resize(line.len() + count, b' ');
}

/// Text in the middle of a field, with a spare column after it.
fn center(line: &mut Vec<u8>, text: &[u8], columns: usize, field: usize) {
    let spare = field.saturating_sub(columns);
    pad(line, spare / 2);
    line.extend(text);
    pad(line, spare - spare / 2);
}

impl Grid {
    fn digits(&self) -> usize {
        if self.is_ordinal {
            3
        } else {
            2
        }
    }

    fn month_width(&self) -> usize {
        7 * (self.digits() + 1) - 1 + if self.has_weeks { WEEK } else { 0 }
    }

    /// The number of the week that starts with a day. The week of January 1 is the first
    /// one, but ISO 8601 has weeks from Monday, and gives each the year of its Thursday.
    fn week(&self, start: i64, year: i64) -> i64 {
        let is_iso = self.first_day == 1;
        let of = |year| {
            let new_year = self.reform.new_year(year);
            let counted = if is_iso { start + 3 } else { start + 6 };
            (counted - new_year).div_euclid(7)
        };
        let is_next = |year| of(year + 1) >= 0;
        if is_iso && is_next(year) {
            of(year + 1) + 1
        } else if of(year) < 0 {
            of(year - 1) + 1
        } else {
            of(year) + 1
        }
    }

    fn days(&self, year: i64, month: i64, rows: &mut [Vec<u8>]) {
        let digits = self.digits();
        let new_year = self.reform.new_year(year);
        let first = self
            .reform
            .month(year, month)
            .next()
            .map_or(0, |(_, number)| number);
        // The first day of the week that has the first day of the month.
        let start = first - (weekday(first) - self.first_day).rem_euclid(7);
        let mut days = self.reform.month(year, month).peekable();
        for (row, line) in (0_i64..).zip(rows) {
            let start = start + 7 * row;
            if self.has_weeks {
                match days.peek() {
                    Some(_) => line.extend(format!("{:2} ", self.week(start, year)).as_bytes()),
                    None => pad(line, WEEK),
                }
            }
            for number in start..start + 7 {
                match days.next_if(|day| day.1 == number) {
                    Some((day, number)) => {
                        let shown = if self.is_ordinal {
                            number - new_year + 1
                        } else {
                            day
                        };
                        let text = shown.to_string();
                        pad(line, digits.saturating_sub(text.len()));
                        if self.today == Some((year, month, day)) {
                            line.extend(b"\x1b[7m");
                            line.extend(text.as_bytes());
                            line.extend(b"\x1b[27m");
                        } else {
                            line.extend(text.as_bytes());
                        }
                    }
                    None => pad(line, digits),
                }
                line.push(b' ');
            }
            line.push(b' ');
        }
    }

    /// COUNT months from FIRST on, which counts from January of the year 0.
    pub fn print(
        &self,
        names: &Names,
        first: i64,
        count: i64,
        columns: i64,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        // A year stands above its months when no line has months of two years.
        let has_years =
            columns > 1 && 12 % columns == 0 && first % columns == 0 && count >= columns;
        let last = first + count;
        let mut lines = vec![Vec::new(); 2 + ROWS];
        let mut shown = None;
        for start in (first..last).step_by(columns as usize) {
            if start != first {
                writeln!(out)?;
            }
            if has_years && shown != Some(start / 12) {
                shown = Some(start / 12);
                let year = (start / 12).to_string();
                let width = self.month_width() * columns as usize;
                let left = width.saturating_sub(year.len()) / 2;
                writeln!(out, "{:left$}{year}", "")?;
            }
            lines.iter_mut().for_each(Vec::clear);
            for index in start..last.min(start + columns) {
                let (year, month) = (index / 12, index % 12);
                let name = &names.months[month as usize];
                let mut title = name.text.clone();
                let mut width = name.width;
                if !has_years {
                    let year = format!(" {year}");
                    width += year.len();
                    title.extend(year.as_bytes());
                }
                center(&mut lines[0], &title, width, self.month_width());
                pad(&mut lines[0], 2);
                let line = &mut lines[1];
                pad(line, if self.has_weeks { WEEK } else { 0 });
                for day in 0..7 {
                    let day = &names.days[((self.first_day + day) % 7) as usize];
                    pad(line, self.digits() - day.width);
                    line.extend(&day.text);
                    line.push(b' ');
                }
                line.push(b' ');
                self.days(year, month + 1, &mut lines[2..]);
            }
            for line in &lines {
                out.write_all(line)?;
                writeln!(out)?;
            }
        }
        Ok(())
    }
}

#[test]
fn today_is_marked_and_keeps_the_columns() {
    let names = Names::new(&bu_nls::times::C);
    let print = |today| {
        let grid = Grid {
            today,
            ..Grid::default()
        };
        let mut out = Vec::new();
        grid.print(&names, 12 * 2026 + 11, 1, 3, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    let marked = print(Some((2026, 12, 6)));
    assert!(marked.contains("\n \x1b[7m6\x1b[27m  7 "), "{marked}");
    assert_eq!(
        marked.replace("\x1b[7m", "").replace("\x1b[27m", ""),
        print(None)
    );
}
