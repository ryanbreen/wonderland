//! The days of a month, with the change from the Julian to the Gregorian calendar.

/// The last Julian day where Britain and its colonies changed, September 2, 1752.
const BRITAIN: i64 = number(1752, 9, 2, false);

/// The number of a day, from March 1 of the year 0 in the Gregorian calendar.
const fn number(year: i64, month: i64, day: i64, is_gregorian: bool) -> i64 {
    // A year that starts in March has its leap day at the end.
    let years = year - (month < 3) as i64;
    let months = (month + 9) % 12;
    let days = 365 * years + years.div_euclid(4) + (153 * months + 2) / 5 + day - 1;
    if is_gregorian {
        days - years.div_euclid(100) + years.div_euclid(400)
    } else {
        days - 2
    }
}

/// When a calendar changes from the Julian to the Gregorian rules.
#[derive(Clone, Copy)]
pub struct Reform {
    last_julian: i64,
}

impl Reform {
    pub const BRITAIN: Self = Self {
        last_julian: BRITAIN,
    };
    pub const GREGORIAN: Self = Self {
        last_julian: i64::MIN,
    };
    pub const JULIAN: Self = Self {
        last_julian: i64::MAX,
    };

    /// The days that a month has, each with its number.
    pub fn month(self, year: i64, month: i64) -> impl Iterator<Item = (i64, i64)> {
        let days = |is_gregorian| {
            let (next_year, next) = match month {
                12 => (year + 1, 1),
                _ => (year, month + 1),
            };
            let first = number(year, month, 1, is_gregorian);
            let length = number(next_year, next, 1, is_gregorian) - first;
            (1..=length).map(move |day| (day, first + day - 1))
        };
        days(false)
            .filter(move |&(_, number)| number <= self.last_julian)
            .chain(days(true).filter(move |&(_, number)| number > self.last_julian))
    }

    pub fn new_year(self, year: i64) -> i64 {
        self.month(year, 1).next().map_or(0, |(_, number)| number)
    }
}

/// The day of the week, from 0 for Sunday.
pub fn weekday(number: i64) -> i64 {
    // March 1 of the year 0 was a Wednesday.
    (number + 3).rem_euclid(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_days_fall_on_their_weekdays() {
        for (year, month, day, is_gregorian, expected) in [
            (2024, 2, 29, true, 4),
            (1752, 9, 2, false, 3),
            (1752, 9, 14, true, 4),
            (1, 1, 1, false, 6),
        ] {
            assert_eq!(weekday(number(year, month, day, is_gregorian)), expected);
        }
        assert_eq!(BRITAIN + 1, number(1752, 9, 14, true));
        assert_eq!(Reform::BRITAIN.month(1752, 9).count(), 19);
        assert_eq!(Reform::BRITAIN.month(1700, 2).count(), 29);
        assert_eq!(Reform::GREGORIAN.month(1700, 2).count(), 28);
    }
}
