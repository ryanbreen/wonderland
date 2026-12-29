//! The table of -c and -C.
use crate::options::Summary;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Percent,
    Total,
    Least,
    Most,
    Average,
    Calls,
    Errors,
    Name,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    Time,
    Least,
    Most,
    Average,
    Calls,
    Errors,
    Name,
    None,
}

impl Column {
    pub fn usual() -> Vec<Self> {
        vec![Self::Percent, Self::Total, Self::Average, Self::Calls, Self::Errors, Self::Name]
    }
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "time-percent" | "time" | "time_percent" => Self::Percent,
            "total-time" | "time-total" | "total_time" | "time_total" => Self::Total,
            "min-time" | "shortest" | "time-min" | "min_time" | "time_min" => Self::Least,
            "max-time" | "longest" | "time-max" | "max_time" | "time_max" => Self::Most,
            "avg-time" | "time-avg" | "avg_time" | "time_avg" => Self::Average,
            "calls" | "count" => Self::Calls,
            "errors" | "error" => Self::Errors,
            "name" | "syscall" | "syscall-name" | "syscall_name" => Self::Name,
            _ => return None,
        })
    }
    /// The list of -U. Without the name it gets that last.
    pub fn list(text: &[u8]) -> Result<Vec<Self>, OsString> {
        let text = String::from_utf8_lossy(text);
        let mut columns = Vec::new();
        let mut rest = &*text;
        loop {
            let word = rest.split(',').next().unwrap_or_default();
            let column = Self::parse(word).ok_or_else(|| format!("unknown column name: '{word}'"))?;
            if columns.contains(&column) {
                return Err(format!(
                    "call summary column has been provided more than once: '{word}' (-U option residual: '{rest}')"
                )
                .into());
            }
            columns.push(column);
            match rest.split_once(',') {
                Some((_, after)) => rest = after,
                None => break,
            }
        }
        if !columns.contains(&Self::Name) {
            columns.push(Self::Name);
        }
        Ok(columns)
    }
    fn title(self) -> &'static str {
        match self {
            Self::Percent => "% time",
            Self::Total => "seconds",
            Self::Least => "shortest",
            Self::Most => "longest",
            Self::Average => "usecs/call",
            Self::Calls => "calls",
            Self::Errors => "errors",
            Self::Name => "syscall",
        }
    }
    fn width(self) -> usize {
        match self {
            Self::Percent => 6,
            Self::Least | Self::Most => 8,
            Self::Total | Self::Average => 11,
            Self::Calls | Self::Errors => 9,
            Self::Name => 16,
        }
    }
}

impl Order {
    pub fn parse(word: &[u8]) -> Option<Self> {
        let word = std::str::from_utf8(word).ok()?;
        if matches!(word, "nothing" | "none") {
            return Some(Self::None);
        }
        Some(match Column::parse(word)? {
            Column::Percent | Column::Total => Self::Time,
            Column::Least => Self::Least,
            Column::Most => Self::Most,
            Column::Average => Self::Average,
            Column::Calls => Self::Calls,
            Column::Errors => Self::Errors,
            Column::Name => Self::Name,
        })
    }
}

/// What was counted of one call, with times in nanoseconds.
#[derive(Clone, Copy)]
pub struct Count {
    pub calls: u64,
    pub errors: u64,
    pub time: u64,
    pub least: u64,
    pub most: u64,
}

/// The counts by whether the call is one of a 32-bit program, and by its number.
#[derive(Default)]
pub struct Counts(BTreeMap<(bool, u32), Count>);

/// More than the numbers that have names. A program can make calls of any number, and those that have none and come after
/// this many share the place of the last.
const MOST: usize = 4096;

impl Counts {
    pub fn add(&mut self, is_native: bool, number: u32, time: u64, failed: bool) {
        let mut key = (!is_native, number);
        if self.0.len() >= MOST && !self.0.contains_key(&key) {
            key.1 = u32::MAX;
        }
        let count = self.0.entry(key).or_insert(Count { calls: 0, errors: 0, time: 0, least: u64::MAX, most: 0 });
        count.calls += 1;
        count.errors += u64::from(failed);
        count.time += time;
        count.least = count.least.min(time);
        count.most = count.most.max(time);
    }

    pub fn write(&self, wanted: &Summary, out: &mut dyn Write) -> io::Result<()> {
        let mut rows: Vec<(String, Count)> = Vec::new();
        for (&(is_old, number), count) in &self.0 {
            let end = if is_old { "@32" } else { "" };
            let name = format!("{}{end}", crate::follow::call_name(!is_old, number));
            let mut count = *count;
            count.time = count.time.saturating_sub(wanted.overhead.saturating_mul(count.calls));
            rows.push((name, count));
        }
        if rows.is_empty() {
            return Ok(());
        }
        let total = rows.iter().fold(
            Count { calls: 0, errors: 0, time: 0, least: u64::MAX, most: 0 },
            |sum, (_, count)| Count {
                calls: sum.calls + count.calls,
                errors: sum.errors + count.errors,
                time: sum.time + count.time,
                least: sum.least.min(count.least),
                most: sum.most.max(count.most),
            },
        );
        let descending = |key: fn(&Count) -> u64| {
            move |one: &(String, Count), other: &(String, Count)| key(&other.1).cmp(&key(&one.1))
        };
        match wanted.order {
            Order::Time => rows.sort_by(descending(|count| count.time)),
            Order::Least => rows.sort_by(descending(|count| count.least)),
            Order::Most => rows.sort_by(descending(|count| count.most)),
            Order::Average => rows.sort_by(descending(|count| count.time / count.calls)),
            Order::Calls => rows.sort_by(descending(|count| count.calls)),
            Order::Errors => rows.sort_by(descending(|count| count.errors)),
            Order::Name => rows.sort_by(|one, other| one.0.cmp(&other.0)),
            Order::None => {}
        }
        let last = wanted.columns.len() - 1;
        let mut text = String::new();
        let line = |text: &mut String, cell: &dyn Fn(Column) -> String| {
            for (at, &column) in wanted.columns.iter().enumerate() {
                let width = column.width();
                let cell = cell(column);
                // Writing to a string can't fail.
                let _ = match (column, at == last) {
                    (Column::Name, true) => write!(text, "{cell}"),
                    (Column::Name, false) => write!(text, "{cell:<width$}"),
                    _ => write!(text, "{cell:>width$}"),
                };
                text.push(if at == last { '\n' } else { ' ' });
            }
        };
        let rule = |column: Column| "-".repeat(column.width());
        line(&mut text, &|column| column.title().to_string());
        line(&mut text, &rule);
        for (name, count) in &rows {
            line(&mut text, &|column| cell(column, name, count, total.time));
        }
        line(&mut text, &rule);
        line(&mut text, &|column| cell(column, "total", &total, total.time));
        out.write_all(text.as_bytes())
    }
}

fn cell(column: Column, name: &str, count: &Count, total: u64) -> String {
    let seconds = |time: u64| format!("{}.{:06}", time / 1_000_000_000, time % 1_000_000_000 / 1000);
    match column {
        Column::Percent => {
            // A program that took no time at all still took it as a whole.
            let share = if total == 0 { 0.0 } else { count.time as f64 * 100.0 / total as f64 };
            format!("{:.2}", if name == "total" { 100.0 } else { share })
        }
        Column::Total => seconds(count.time),
        Column::Least => seconds(if count.calls == 0 { 0 } else { count.least }),
        Column::Most => seconds(count.most),
        Column::Average => (count.time / count.calls.max(1) / 1000).to_string(),
        Column::Calls => count.calls.to_string(),
        Column::Errors if count.errors == 0 => String::new(),
        Column::Errors => count.errors.to_string(),
        Column::Name => name.to_string(),
    }
}
