//! cal, after the one of Debian's ncal package.
#![forbid(unsafe_code)]
mod days;
mod grid;

use bu_color::When;
use bu_diag::Diagnostics;
use bu_locale::charset::Charset;
use bu_nls::find::{self, Locales};
use bu_nls::format::CATEGORIES;
use bu_nls::Times;
use bu_opt::{Arg, OptionValue, Spec};
use bu_time::{Timestamp, Zone};
use days::Reform;
use grid::{Grid, Names};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;
use std::time::SystemTime;

const HELP: &str = "Usage: cal [OPTION]... [[MONTH] YEAR]
  or:  cal [OPTION]... -m MONTH [YEAR]
Print the calendar of this month, of a month, or of a year.

  -1, --one            print one month, as without an option
  -3, --three          print the month before and the month after too
  -y, --year           print the whole year
  -m MONTH             print a month, by number or name; 5f is the next May, and 5p the last
  -A MONTHS            add as many months after; a negative number takes some away
  -B MONTHS            add as many months before
  -d YYYY-MM           take this month for the current one
  -j, --julian         number the days from January 1
  -C                   change nothing, as in Debian's cal
Options that Debian's cal lacks:
  -n, --months=N       print N months from the month on
  -Y, --twelve         print twelve months from the month on
  -S, --span           with -n or -Y, put the month in the middle
  -s, --sunday         start weeks on Sunday, as without an option
  -M, --monday         start weeks on Monday
  -t, --saturday       start weeks on Saturday
  -w, --week           print the number of each week
  -c, --columns=N      print N months in a row
      --color[=WHEN]   mark today: always, never, or on a terminal (auto)
      --reform=RULE    1752, gregorian, iso, or julian
      --iso            the same as --reform=iso
  -h, --help           print this help
  -V, --version        print the version
";

const OPTIONS: &[Spec] = &[
    Spec::new("one", Some('1'), Arg::Flag),
    Spec::new("three", Some('3'), Arg::Flag),
    Spec::new("year", Some('y'), Arg::Flag),
    Spec::short_value("month", 'm'),
    Spec::short_value("after", 'A'),
    Spec::short_value("before", 'B'),
    Spec::short_value("date", 'd'),
    Spec::new("julian", Some('j'), Arg::Flag),
    Spec::short_only("calendar", 'C'),
    Spec::new("months", Some('n'), Arg::Required),
    Spec::new("twelve", Some('Y'), Arg::Flag),
    Spec::new("span", Some('S'), Arg::Flag),
    Spec::new("sunday", Some('s'), Arg::Flag),
    Spec::new("monday", Some('M'), Arg::Flag),
    Spec::new("saturday", Some('t'), Arg::Flag),
    Spec::new("week", Some('w'), Arg::Flag),
    Spec::new("columns", Some('c'), Arg::Required),
    Spec::new("color", None, Arg::Optional),
    Spec::new("reform", None, Arg::Required),
    Spec::new("iso", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// The exit status of Debian's cal for each error of the command line.
const USAGE: u8 = 64;
const MAX_MONTHS: i64 = 119_988;

/// What a wrong word on the command line gets, with its bytes as they are.
type Message = OsString;

fn message(before: &str, word: &OsStr, after: &str) -> Message {
    let mut text = OsString::from(before);
    text.push(word);
    text.push(after);
    text
}

/// The number at the start of a word, as atoi(3) reads it, and what follows it.
fn leading_number(word: &[u8]) -> Option<(i64, &[u8])> {
    let word = word.trim_ascii_start();
    let (sign, digits) = match word {
        [b'-', rest @ ..] => (-1, rest),
        [b'+', rest @ ..] => (1, rest),
        _ => (1, word),
    };
    let length = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    let value = digits[..length].iter().fold(0_i64, |value, digit| {
        (10 * value + i64::from(digit - b'0')).min(i64::from(i32::MAX))
    });
    (length > 0).then_some((sign * value, &digits[length..]))
}

/// The year after or before the one that is meant, by the letter after a month.
#[derive(Clone, Copy, PartialEq)]
enum Shift {
    None,
    Following,
    Previous,
}

fn month(word: &OsStr, times: &Times) -> Result<(i64, Shift), Message> {
    let bytes = word.as_bytes();
    let numbered = leading_number(bytes).and_then(|(number, rest)| {
        let shift = match rest {
            [] => Shift::None,
            [b'f' | b'F', ..] => Shift::Following,
            [b'p' | b'P', ..] => Shift::Previous,
            _ => return None,
        };
        (1..=12).contains(&number).then_some((number, shift))
    });
    numbered
        .or_else(|| named_month(bytes, times, charset()).map(|month| (month, Shift::None)))
        .ok_or_else(|| message("", word, " is neither a month number (1..12) nor a name"))
}

/// The character set of the names of months.
fn charset() -> Charset {
    let (name, _) = bu_nls::current("LC_TIME");
    let category = CATEGORIES.into_iter().find(|c| c.name == "LC_TIME");
    let file = category.and_then(|c| Some((Locales::new().load(&name, c).ok()?, c)));
    let codeset = match &file {
        Some((file, category)) => Some(find::codeset(file, *category)),
        None => find::codeset_of_name(&name),
    };
    codeset
        .and_then(|codeset| Charset::parse(std::str::from_utf8(codeset).ok()?))
        .unwrap_or(Charset::Utf8)
}

/// The characters of a word in small letters. A byte that is none in the character set
/// becomes one for private use, so that no two words look the same.
fn small_letters(word: &[u8], charset: Charset) -> Vec<char> {
    let own = |byte: u8| char::from_u32(0xf0000 + u32::from(byte));
    grid::characters(word, charset)
        .map(|(c, bytes)| match *bytes {
            [byte] if c == char::REPLACEMENT_CHARACTER => own(byte).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// The month whose name in the language of the user, or in English, starts a word. It is
/// the longest such name: Czech has June in July, and Vietnamese has month 1 in month 12.
/// Of two months with one name, as in the Sotho of Debian, it is the first.
fn named_month(word: &[u8], times: &Times, charset: Charset) -> Option<i64> {
    let word = small_letters(word.trim_ascii_start(), charset);
    [times, &bu_nls::times::C].into_iter().find_map(|times| {
        let names = [
            &times.months,
            &times.months_alone,
            &times.short_months,
            &times.short_months_alone,
        ];
        let matched = |name: &Cow<[u8]>| {
            let name = small_letters(name.trim_ascii_start(), charset);
            if word.starts_with(&name) {
                name.len()
            } else {
                0
            }
        };
        let months = names.into_iter().flat_map(|names| (1..).zip(names.iter()));
        let (length, Reverse(month)) = months
            .map(|(month, name)| (matched(name), Reverse(month)))
            .max()?;
        (length > 0).then_some(month)
    })
}

fn in_range(year: i64, word: &OsStr) -> Result<i64, Message> {
    if (1..=9999).contains(&year) {
        Ok(year)
    } else {
        Err(message("year `", word, "' not in range 1..9999"))
    }
}

/// The year that a word names, or nothing if it is no number.
fn year(word: &OsStr) -> Option<Result<i64, Message>> {
    match leading_number(word.as_bytes()) {
        Some((year, [])) => Some(in_range(year, word)),
        None if word.is_empty() => Some(in_range(0, word)),
        _ => None,
    }
}

fn today() -> io::Result<(i64, i64, i64)> {
    let elapsed = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let zone = std::env::var_os("TZ").map(|zone| zone.to_string_lossy().into_owned());
    let text = Timestamp::new(elapsed.as_secs() as i64, 0)
        .and_then(|now| Zone::load(zone.as_deref())?.format(now, "%Y %m %d"))
        .map_err(|_| io::Error::other("the local time cannot be told"))?;
    let mut fields = text.split(' ').map(|field| field.parse().unwrap_or(1));
    let mut next = || fields.next().unwrap_or(1);
    Ok((next(), next(), next()))
}

/// Which months the last of -1, -3, -y, -Y, and -n chose.
#[derive(Clone, Copy, PartialEq)]
enum Range {
    Unset,
    One,
    Three,
    Year,
    Months(i64),
}

/// The first month and the number of months, each month counted from January of the year 0.
struct Choice {
    first: i64,
    count: i64,
}

/// What the operands name.
#[derive(Default)]
struct Operands {
    year: Option<i64>,
    month: Option<i64>,
}

/// A form of one operand that Debian's cal refuses: the name of a month, a date such as
/// 2024-03-05, or `tomorrow`.
fn single(word: &OsStr, times: &Times, now: (i64, i64, i64)) -> Option<Operands> {
    let of = |year, month| {
        Some(Operands {
            year: Some(year),
            month: Some(month),
        })
    };
    if word == "tomorrow" {
        let (_, last) = Reform::BRITAIN
            .month(now.0, now.1)
            .fold((0, 0), |(count, _), (day, _)| (count + 1, day));
        return match (now.2 < last, now.1) {
            (true, _) => of(now.0, now.1),
            (false, 12) => of(now.0 + 1, 1),
            (false, _) => of(now.0, now.1 + 1),
        };
    }
    if let Some(month) = named_month(word.as_bytes(), times, charset()) {
        // Its year is the current one, which -d can change.
        return Some(Operands {
            year: None,
            month: Some(month),
        });
    }
    let fields: Vec<&str> = word.to_str()?.split('-').collect();
    let [year, month, day] = fields[..] else {
        return None;
    };
    let number = |text: &str, range: std::ops::RangeInclusive<i64>| {
        text.parse().ok().filter(|n| range.contains(n))
    };
    number(day, 1..=31)?;
    of(number(year, 1..=9999)?, number(month, 1..=12)?)
}

fn operands(words: &[&OsStr], times: &Times, now: (i64, i64, i64)) -> Result<Operands, Message> {
    let not_a_year = |word| message("not a valid year ", word, "");
    match *words {
        [] => Ok(Operands::default()),
        [word] => match year(word) {
            Some(year) => Ok(Operands {
                year: Some(year?),
                month: None,
            }),
            None => single(word, times, now).ok_or_else(|| not_a_year(word)),
        },
        [ref day @ .., name, last] if day.len() < 2 => {
            if let [day] = *day {
                match leading_number(day.as_bytes()) {
                    Some((1..=31, [])) => (),
                    _ => return Err(message("not a valid day ", day, "")),
                }
            }
            // As in Debian's, a wrong year counts before a wrong month.
            let year = year(last).unwrap_or_else(|| Err(not_a_year(last)))?;
            let (month, shift) = month(name, times)?;
            let year = match shift {
                Shift::None => year,
                Shift::Following => year + 1,
                Shift::Previous => year - 1,
            };
            Ok(Operands {
                year: Some(year),
                month: Some(month),
            })
        }
        _ => Err("too many arguments".into()),
    }
}

fn count(value: &OsStr, what: &str) -> Result<i64, Message> {
    match leading_number(value.as_bytes()) {
        Some((count @ 1..=MAX_MONTHS, [])) => Ok(count),
        _ => Err(message(&format!("invalid number of {what}: "), value, "")),
    }
}

/// The options, before the operands say which month they are about.
struct Settings {
    range: Range,
    is_span: bool,
    /// The month and the letter after -m.
    month: Option<(i64, Shift)>,
    before: i64,
    after: i64,
    /// The year of -d with its text, and the month.
    date: Option<(i64, i64)>,
    grid: Grid,
    columns: Option<i64>,
    color: When,
}

impl Settings {
    fn read(options: &[OptionValue<'_>], times: &Times) -> Result<Self, Message> {
        let mut all = Self {
            range: Range::Unset,
            is_span: false,
            month: None,
            before: 0,
            after: 0,
            date: None,
            grid: Grid::default(),
            columns: None,
            color: When::Never,
        };
        let atoi = |value: &OsStr| leading_number(value.as_bytes()).map_or(0, |(n, _)| n);
        for option in options {
            let value = option.value.unwrap_or_default();
            match option.name {
                "one" => all.range = Range::One,
                "three" => all.range = Range::Three,
                "year" => all.range = Range::Year,
                "twelve" => all.range = Range::Months(12),
                "months" => all.range = Range::Months(count(value, "months")?),
                "span" => all.is_span = true,
                "month" => all.month = Some(month(value, times)?),
                "after" => all.after = atoi(value),
                "before" => all.before = atoi(value),
                "date" => {
                    let (year, rest) = leading_number(value.as_bytes()).unwrap_or((0, b""));
                    let month = rest.strip_prefix(b"-").and_then(leading_number);
                    all.date = Some((year, month.map_or(0, |(month, _)| month)));
                }
                "julian" => all.grid.is_ordinal = true,
                "calendar" => (),
                "sunday" => all.grid.first_day = 0,
                "monday" => all.grid.first_day = 1,
                "saturday" => all.grid.first_day = 6,
                "week" => all.grid.has_weeks = true,
                "columns" if value == "auto" => all.columns = None,
                "columns" => all.columns = Some(count(value, "columns")?),
                "color" => {
                    all.color = match option.value.map(OsStr::to_str) {
                        None => When::Auto,
                        Some(text) => text
                            .and_then(When::parse)
                            .ok_or_else(|| message("unknown time to mark today: ", value, ""))?,
                    }
                }
                "iso" => all.grid.reform = Reform::GREGORIAN,
                "reform" => {
                    all.grid.reform = match value.to_str() {
                        Some("gregorian" | "iso") => Reform::GREGORIAN,
                        Some("julian") => Reform::JULIAN,
                        Some("1752") => Reform::BRITAIN,
                        _ => return Err(message("unknown reform: ", value, "")),
                    }
                }
                _ => unreachable!("an option of the table"),
            }
        }
        Ok(all)
    }

    fn choose(&self, operands: Operands, now: (i64, i64, i64)) -> Result<Choice, Message> {
        let is_whole_year = operands.year.is_some()
            && operands.month.is_none()
            && self.month.is_none()
            && self.range == Range::Unset;
        let has_no_month =
            operands.year.is_some() && operands.month.or(self.month.map(|m| m.0)).is_none();
        if has_no_month && matches!(self.range, Range::One | Range::Three) {
            let flag = if self.range == Range::One { "-1" } else { "-3" };
            return Err(format!(
                "{flag} together with a given year but no given month is not supported."
            )
            .into());
        }
        let current = match (self.date, operands.year) {
            (Some((year, month)), None) => {
                in_range(year, OsStr::new(&year.to_string()))?;
                (year, month)
            }
            _ => (now.0, now.1),
        };
        // -m counts from January of a year that is given, and before it.
        let (mut year, base) = match operands.year {
            Some(year) => (year, 0),
            None => current,
        };
        let month = match (operands.month, self.month) {
            (Some(month), _) => month,
            (None, Some((month, shift))) => {
                match shift {
                    Shift::Following if month <= base => year += 1,
                    Shift::Previous if month >= base => year -= 1,
                    _ => (),
                }
                month
            }
            (None, None) if operands.year.is_some() => 1,
            (None, None) => base,
        };
        let is_year = is_whole_year || self.range == Range::Year;
        let month = if is_year { 1 } else { month };
        let (before, after) = match self.range {
            _ if is_year => (0, 11),
            Range::Three => (1, 1),
            Range::Months(count) if self.is_span => ((count - 1) / 2, count / 2),
            Range::Months(count) => (0, count - 1),
            _ => (0, 0),
        };
        let (before, after) = (before + self.before, after + self.after);
        let middle = 12 * year + month - 1;
        Ok(match before + after + 1 {
            ..=0 => Choice {
                first: middle,
                count: 1,
            },
            count => Choice {
                first: middle - before,
                count,
            },
        })
    }
}

/// Everything that a command line asks for.
fn plan(
    parsed: &bu_opt::Parsed<'_>,
    times: &Times,
    now: (i64, i64, i64),
) -> Result<(Settings, Choice), Message> {
    // As in Debian's, a wrong operand counts before the month of -m.
    let operands = operands(&parsed.operands, times, now)?;
    let settings = Settings::read(&parsed.options, times)?;
    let choice = settings.choose(operands, now)?;
    if choice.first < 0 {
        return Err("there is no calendar before the year 0".into());
    }
    Ok((settings, choice))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diagnostics = Diagnostics("cal");
    let args: Vec<OsString> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(error) => return diagnostics.usage(error, USAGE),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diagnostics.help(HELP, 0),
            "version" => return diagnostics.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    let now = match today() {
        Ok(now) => now,
        Err(error) => return diagnostics.error(error, 1),
    };
    let times = Times::current();
    let (mut settings, choice) = match plan(&parsed, &times, now) {
        Ok(plan) => plan,
        Err(message) => {
            let mut stderr = bu_sys::messages().lock();
            let _ = stderr
                .write_all(b"cal: ")
                .and_then(|()| stderr.write_all(message.as_bytes()))
                .and_then(|()| stderr.write_all(b"\n"));
            return USAGE.into();
        }
    };
    let has_terminal = || {
        let is_plain =
            std::env::var_os("TERM").is_none_or(|term| term.is_empty() || term == "dumb");
        io::stdout().is_terminal() && !is_plain
    };
    if settings.color == When::Always || settings.color == When::Auto && has_terminal() {
        settings.grid.today = Some(now);
    }
    let columns = settings
        .columns
        .unwrap_or(if settings.grid.is_ordinal { 2 } else { 3 });
    let names = Names::new(&times, charset());
    let printed = bu_diag::stdout(|out| {
        settings
            .grid
            .print(&names, choice.first, choice.count, columns, out)
    });
    diagnostics.finish(printed, 0)
}

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
}

#[test]
fn the_longest_name_of_a_month_counts() {
    let vietnamese: [Cow<[u8]>; 12] =
        std::array::from_fn(|i| Cow::Owned(format!("Th\u{e1}ng {}", i + 1).into_bytes()));
    let mut czech = vietnamese.clone();
    czech[5] = Cow::Borrowed("\u{10d}erven".as_bytes());
    czech[6] = Cow::Borrowed("\u{10d}ervenec".as_bytes());
    let times = |months_alone| Times {
        months_alone,
        ..bu_nls::times::C.clone()
    };
    let (vietnamese, czech) = (times(vietnamese), times(czech));
    for (word, times, month) in [
        ("th\u{e1}ng 1", &vietnamese, Some(1)),
        ("Th\u{e1}ng 12", &vietnamese, Some(12)),
        ("\u{10d}erven", &czech, Some(6)),
        ("\u{10d}ervenec", &czech, Some(7)),
        ("\u{10d}ervenc", &czech, Some(6)),
        ("sept", &czech, Some(9)),
        ("ju", &czech, None),
        ("", &czech, None),
    ] {
        let found = named_month(word.as_bytes(), times, Charset::Utf8);
        assert_eq!(found, month, "{word}");
    }
}

#[test]
fn a_month_is_read_in_the_character_set_of_the_locale() {
    // January, November, and January in capitals, in KOI8-R.
    let january = b"\xd1\xce\xd7\xc1\xd2\xd8";
    let november = b"\xce\xcf\xd1\xc2\xd2\xd8";
    let capitals = b"\xf1\xee\xf7\xe1\xf2\xf8";
    let mut months_alone = bu_nls::times::C.months_alone.clone();
    months_alone[0] = Cow::Borrowed(january);
    months_alone[10] = Cow::Borrowed(november);
    let times = Times {
        months_alone,
        ..bu_nls::times::C.clone()
    };
    let koi8 = Charset::parse("KOI8-R").unwrap();
    for (word, month) in [(january, 1), (november, 11), (capitals, 1)] {
        assert_eq!(named_month(word, &times, koi8), Some(month));
    }
    // Bytes that are no characters are still not the same.
    assert_eq!(named_month(january, &times, Charset::Utf8), Some(1));
}

#[test]
fn a_wrong_year_counts_before_a_wrong_month() {
    let words = ["2024", "x"].map(OsStr::new);
    let wrong = operands(&words, &bu_nls::times::C, (2024, 1, 1)).err();
    assert_eq!(wrong, Some("not a valid year x".into()));
}
