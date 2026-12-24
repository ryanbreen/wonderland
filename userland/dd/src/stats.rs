//! What went in and out, and the lines that report it.
use crate::job::Status;
use bu_human::Scale;
use bu_nls::Numbers;
use std::time::Duration;

#[derive(Default)]
pub struct Records {
    pub whole: u64,
    pub partial: u64,
}
impl Records {
    pub fn add(&mut self, len: usize, block: usize) {
        if len == block {
            self.whole += 1
        } else {
            self.partial += 1
        }
    }
}

#[derive(Default)]
pub struct Stats {
    pub truncated: u64,
    pub input: Records,
    pub output: Records,
    pub bytes: u64,
}

/// A size as in `4.1 kB`, with one decimal below 10.
pub fn units(bytes: u64, scale: Scale) -> String {
    let base = if scale == Scale::Si { 1000.0 } else { 1024.0 };
    let mut value = bytes as f64;
    if value < base {
        return format!("{bytes} B");
    }
    let mut suffix = "";
    for prefix in if scale == Scale::Si {
        ["k", "M", "G", "T", "P", "E"]
    } else {
        ["Ki", "Mi", "Gi", "Ti", "Pi", "Ei"]
    } {
        value /= base;
        suffix = prefix;
        if value < base {
            break;
        }
    }
    let places = usize::from(value < 9.95);
    format!("{value:.places$} {suffix}B")
}

impl Stats {
    /// The line about the bytes. A running total has whole seconds.
    pub fn transfer(&self, elapsed: Duration, running: bool) -> String {
        let seconds = elapsed.as_secs_f64();
        let bytes = self.bytes;
        let numbers = Numbers::current();
        let units = |bytes, scale| numbers.text(&units(bytes, scale));
        let extra = if bytes >= 1024 {
            format!(
                " ({}, {})",
                units(bytes, Scale::Si),
                units(bytes, Scale::IecI)
            )
        } else if bytes >= 1000 {
            format!(" ({})", units(bytes, Scale::Si))
        } else {
            String::new()
        };
        let per_second = bytes as f64 / seconds;
        let rate = if seconds == 0.0 {
            "Infinity B".into()
        } else if per_second < 1000.0 {
            // The reference has no unit below this one for a rate.
            numbers.text(&format!("{:.1} kB", per_second / 1000.0))
        } else {
            units(per_second.round() as u64, Scale::Si)
        };
        let time = if running {
            format!("{seconds:.0}")
        } else {
            let exact = seconds.to_string();
            numbers.text(&bu_fmt::number("%.6g", &exact).unwrap_or(exact))
        };
        let noun = if bytes == 1 { "byte" } else { "bytes" };
        format!("{bytes} {noun}{extra} copied, {time} s, {rate}/s")
    }

    /// Everything that `status=` leaves in.
    pub fn report(&self, elapsed: Duration, status: Status) -> String {
        if status == Status::None {
            return String::new();
        }
        let mut text = format!(
            "{}+{} records in\n{}+{} records out\n",
            self.input.whole, self.input.partial, self.output.whole, self.output.partial
        );
        if self.truncated != 0 {
            let noun = if self.truncated == 1 {
                "record"
            } else {
                "records"
            };
            text.push_str(&format!("{} truncated {noun}\n", self.truncated));
        }
        if status != Status::NoTransfer {
            text.push_str(&self.transfer(elapsed, false));
            text.push('\n');
        }
        text
    }
}
