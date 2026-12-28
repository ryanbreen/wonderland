//! The steps of reading a date, for a caller that shows them.
use super::*;
use parse::Clock;

/// What was read, line by line. One that is off keeps nothing.
#[derive(Default)]
pub struct Trace {
    pub lines: Vec<String>,
    on: bool,
    /// Where the zone of a date comes from that names none itself.
    pub(super) source: String,
    /// The zone that the text of the date asked for with TZ="...".
    pub zone: Option<String>,
}

const ORDINALS: [&str; 14] = [
    "last",
    "",
    "next/first",
    "(SECOND)",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
];

pub(super) fn show_date((y, m, d): (i64, i64, i64)) -> String {
    format!("(Y-M-D) {y:04}-{m:02}-{d:02}")
}
pub(super) fn show_clock(seconds: i64) -> String {
    let (hour, rest) = (seconds.div_euclid(3600), seconds.rem_euclid(3600));
    format!("{hour:02}:{:02}:{:02}", rest / 60, rest % 60)
}
pub(super) fn show_wall(wall: i64) -> String {
    let (day, clock) = (wall.div_euclid(DAY), wall.rem_euclid(DAY));
    format!("{} {}", show_date(civil(day)), show_clock(clock))
}
/// An offset from UTC, with minutes and seconds only when it has some.
pub(super) fn show_offset(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let n = offset.abs();
    let mut text = format!("{sign}{:02}", n / 3600);
    if n % 3600 != 0 {
        text += &format!(":{:02}", n / 60 % 60);
    }
    if n % 60 != 0 {
        text += &format!(":{:02}", n % 60);
    }
    text
}
pub(super) fn show_weekday((day, nth): (i64, i64), this: bool) -> String {
    let name = &bu_nls::times::C.days[day as usize];
    let name = String::from_utf8_lossy(&name[..3]);
    match ORDINALS.get(nth.wrapping_add(1) as usize) {
        Some(&"") if this => format!("this {name}"),
        Some(&"") => name.into_owned(),
        Some(word) => format!("{word} {name}"),
        None => format!("{nth} {name}"),
    }
}

impl Trace {
    /// Keep the steps. The zone's source is named as the caller words it.
    pub fn new(source: String) -> Self {
        Self {
            on: true,
            source,
            ..Self::default()
        }
    }
    pub(super) fn say(&mut self, line: impl FnOnce() -> String) {
        if self.on {
            self.lines.push(line());
        }
    }
    pub(super) fn date(&mut self, what: &str, date: Option<(i64, i64, i64)>) {
        self.say(|| {
            format!(
                "parsed {what} part: {}",
                date.map(show_date).unwrap_or_default()
            )
        });
    }
    pub(super) fn slashes(&mut self, first: &str) {
        self.say(|| {
            let value = match first.trim_start_matches('0') {
                "" => "0",
                value => value,
            };
            if first.len() < 4 {
                format!("warning: value {value} has less than 4 digits. Assuming MM/DD/YY[YY]")
            } else {
                let n = first.len();
                format!("warning: value {value} has {n} digits. Assuming YYYY/MM/DD")
            }
        });
    }
    /// A time, which with a date before it is named together with that date.
    pub(super) fn time(
        &mut self,
        what: &str,
        first: bool,
        date: Option<(i64, i64, i64)>,
        clock: &Clock,
        zone: Option<i64>,
    ) {
        if date.is_some() {
            self.lines.pop();
        }
        self.say(|| {
            let mut line = format!("parsed {what} part: ");
            if let Some(date) = date {
                line += &format!("{} ", show_date(date));
            }
            if first {
                line += &format!("{:02}:{:02}:{:02}", clock.hour, clock.minute, clock.second);
                if clock.nano != 0 {
                    line += &format!(".{:09}", clock.nano);
                }
                if clock.half == "pm" {
                    line += "pm";
                }
            }
            if let Some(zone) = zone {
                line += &format!(" UTC{}", show_offset(zone));
            }
            line
        });
    }
    pub(super) fn weekday(&mut self, day: Option<(i64, i64)>, this: bool) {
        self.say(|| {
            let shown = day.map(|day| {
                let (number, nth) = day;
                let name = show_weekday(day, this);
                format!("{name} (day ordinal={nth} number={number})")
            });
            format!("parsed day part: {}", shown.unwrap_or_default())
        });
    }
    pub(super) fn local_zone(&mut self, dst: Option<bool>) {
        self.say(|| {
            let shown = dst.map(|dst| format!("isdst={}", i32::from(dst)));
            format!("parsed local_zone part: {}", shown.unwrap_or_default())
        });
    }
    pub(super) fn zone(&mut self, offset: Option<i64>) {
        self.say(|| {
            let shown = offset.map(|offset| format!("UTC{}", show_offset(offset)));
            format!("parsed zone part: {}", shown.unwrap_or_default())
        });
    }
    pub(super) fn relative(&mut self, moves: &[i128; 7]) {
        const UNITS: [&str; 7] = [
            "year(s)",
            "month(s)",
            "day(s)",
            "hour(s)",
            "minutes",
            "seconds",
            "nanoseconds",
        ];
        self.say(|| {
            let shown: String = moves
                .iter()
                .zip(UNITS)
                .filter(|(n, _)| **n != 0)
                .map(|(n, unit)| format!(" {n:+} {unit}"))
                .collect();
            let shown = if shown.is_empty() {
                " today/this/now"
            } else {
                &shown
            };
            format!("parsed relative part:{shown}")
        });
    }
    /// A word that is none of a date. The one before it is only settled once it was read,
    /// so it is named first.
    pub(super) fn unknown(&mut self, word: &str) {
        if self.on && word.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let at = self.lines.len().saturating_sub(1);
            let line = format!("error: unknown word '{}'", word.to_ascii_uppercase());
            self.lines.insert(at, line);
        }
    }
    pub(super) fn stopped(&mut self, rest: &str) {
        self.say(|| {
            if rest.is_empty() {
                "error: parsing failed".into()
            } else {
                format!("error: parsing failed, stopped at '{rest}'")
            }
        });
    }
    /// A date or time that no clock in the zone shows, and what it would be carried on.
    pub(super) fn invalid(
        &mut self,
        (date, clock): ((i64, i64, i64), &Clock),
        normal: i64,
        skipped: bool,
    ) {
        let ((y, m, d), (hour, minute, second)) = (
            date,
            (clock.hour().unwrap_or(0), clock.minute, clock.second),
        );
        self.say(|| "error: invalid date/time value:".into());
        self.say(|| {
            let date = show_date(date);
            format!("    user provided time: '{date} {hour:02}:{minute:02}:{second:02}'")
        });
        self.say(|| format!("       normalized time: '{}'", show_wall(normal)));
        let (day, time) = (normal.div_euclid(DAY), normal.rem_euclid(DAY));
        let (ny, nm, nd) = civil(day);
        self.say(|| {
            let same = [
                y == ny,
                m == nm,
                d == nd,
                hour == time / 3600,
                minute == time / 60 % 60,
                second == time % 60,
            ];
            let marks: Vec<_> = same
                .iter()
                .zip(["----", "--", "--", "--", "--", "--"])
                .map(|(same, mark)| if *same { &"    "[..mark.len()] } else { mark })
                .collect();
            format!("{:33}{}", "", marks.join(" ")).trim_end().into()
        });
        self.say(|| "     possible reasons:".into());
        if skipped {
            self.say(|| "       nonexistent due to daylight-saving time;".into());
        }
        if (1..=12).contains(&m) && d != nd {
            self.say(|| "       invalid day/month combination;".into());
        }
        self.say(|| "       numeric values overflow;".into());
        self.say(|| "       missing timezone".into());
    }
}

/// An empty date is midnight of the current day. No case of date's suite can hold these
/// lines, because they name the day. They are what date 9.7 of GNU coreutils wrote for an
/// empty line of -f on 2026-12-25, up to the lines about the result, which date adds.
#[test]
fn an_empty_date_is_midnight_of_the_current_day() {
    let mut trace = Trace::new("TZ=\"UTC\" environment value".into());
    let now = Timestamp::new(1_798_156_800 + 76_543, 21).unwrap();
    let time = Zone::utc().parse_traced("", now, &mut trace).unwrap();
    assert_eq!((time.seconds(), time.nanoseconds()), (1_798_156_800, 0));
    assert_eq!(
        trace.lines,
        [
            "parsed number part: 00:00:00",
            "input timezone: TZ=\"UTC\" environment value",
            "using specified time as starting value: '00:00:00'",
            "using current date as starting value: '(Y-M-D) 2026-12-25'",
            "starting date/time: '(Y-M-D) 2026-12-25 00:00:00'",
            "'(Y-M-D) 2026-12-25 00:00:00' = 1798156800 epoch-seconds",
        ]
    );
}
