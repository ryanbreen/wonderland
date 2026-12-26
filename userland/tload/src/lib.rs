//! tload(1): the load average of the last minute as a graph that scrolls.
#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
#[cfg(not(target_os = "breenix"))]
use bu_sys::load_averages;
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::fd::AsFd,
    process::ExitCode,
};
#[cfg(target_os = "breenix")]
fn load_averages() -> io::Result<[f64; 3]> {
    let data = std::fs::read("/proc/loadavg")?;
    let mut words = data
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty());
    let mut a = [0.; 3];
    for n in &mut a {
        *n = words
            .next()
            .and_then(|s| std::str::from_utf8(s).ok()?.parse::<f64>().ok())
            .filter(|x| x.is_finite() && *x >= 0.)
            .ok_or_else(|| io::Error::other("invalid load averages"))?
    }
    Ok(a)
}
/// The size that the graph has where the output is not a terminal.
const NO_TERMINAL: (usize, usize) = (25, 80);

/// A column: a reading, and the rows per unit of load that it is drawn with.
/// Each has its own scale: a high load doesn't make the columns before and
/// after it smaller.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    load: f64,
    scale: f64,
}
impl Sample {
    /// A reading on a screen of `rows`, by the scale of -s or that height.
    fn new(load: f64, scale: Option<f64>, rows: usize) -> Self {
        let scale = fit(scale.unwrap_or(rows as f64), load, rows);
        Self { load, scale }
    }

    /// The character of this column in `row` of `rows`, counted from 1 at the
    /// bottom. A tick between two rows stands in the upper one, and one that
    /// is less than a row above the screen stands in the top row.
    fn mark(&self, row: usize, rows: usize) -> u8 {
        let top = row == rows;
        let row = row as f64;
        let units = if top {
            ((row + 1.) / self.scale).ceil() - 1.
        } else {
            (row / self.scale).floor()
        };
        let tick = units >= 1. && units * self.scale > row - 1.;
        match (tick, row <= (self.load * self.scale).trunc()) {
            (true, true) => b'=',
            (true, false) => b'-',
            (false, true) => b'*',
            (false, false) => b' ',
        }
    }
}

/// Halve `scale` until a column for `load` fits in `rows`.
fn fit(mut scale: f64, load: f64, rows: usize) -> f64 {
    while load * scale >= rows as f64 {
        scale /= 2.;
    }
    scale
}

/// The screen: the columns from the left, the averages over the top row, and
/// the last column free.
fn draw(samples: &[Sample], averages: [f64; 3], rows: usize, cols: usize) -> Vec<Vec<u8>> {
    let mut lines = vec![vec![b' '; cols]; rows];
    for (i, line) in lines.iter_mut().rev().enumerate() {
        for (cell, sample) in line.iter_mut().zip(samples) {
            *cell = sample.mark(i + 1, rows);
        }
    }
    let [one, five, fifteen] = averages;
    let label = format!(" {one:.2}, {five:.2}, {fifteen:.2} ");
    // On a terminal narrower than the averages, they go on in the next row.
    for (cell, byte) in lines.iter_mut().flatten().zip(label.bytes()) {
        *cell = byte;
    }
    lines
}

fn graph(output: impl Write + AsFd, delay: u32, scale: Option<f64>) -> io::Result<()> {
    let mut loads = VecDeque::new();
    let fd = output.as_fd().try_clone_to_owned()?;
    let mut display = bu_screen::Screen::primary(output, false);
    loop {
        let size = bu_sys::terminal::window_size(fd.as_fd()).unwrap_or_default();
        let given = |n: u16, default| if n == 0 { default } else { usize::from(n) };
        let rows = given(size.ws_row, NO_TERMINAL.0);
        let cols = given(size.ws_col, NO_TERMINAL.1);
        if rows * cols > 4_194_304 {
            return Err(io::Error::other("terminal too large"));
        }
        let averages = load_averages()?;
        // The average as it is shown, in hundredths.
        loads.push_back((averages[0] * 100.).round() / 100.);
        loads.drain(..loads.len().saturating_sub(cols.max(2) - 1));
        // The size of the terminal can have changed since the earlier readings.
        let samples: Vec<_> = loads.iter().map(|&load| Sample::new(load, scale, rows)).collect();
        display.draw(rows, cols, &draw(&samples, averages, rows, cols), false)?;
        bu_sys::wait_interval(u64::from(delay) * 1_000_000_000)?;
    }
}

struct Options<'a> {
    scale: Option<f64>,
    delay: u32,
    terminal: Option<&'a OsStr>,
}

fn options<'a>(parsed: &Parsed<'a>) -> Result<Options<'a>, String> {
    let mut o = Options { scale: None, delay: 5, terminal: parsed.operands.first().copied() };
    for option in &parsed.options {
        let text = option.value.unwrap_or_default().to_string_lossy();
        let number = text.trim_ascii_start();
        let bad = || format!("failed to parse argument: '{text}'");
        match option.name {
            "delay" => {
                let n = number.parse::<i64>().map_err(|_| bad())?;
                if n < 1 {
                    return Err("delay must be positive integer".into());
                }
                o.delay = u32::try_from(n).map_err(|_| "too large delay value")?;
            }
            "scale" => {
                let n = number.parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(bad)?;
                if n < 0. {
                    return Err("scale cannot be negative".into());
                }
                // 0 asks for the scale that no -s gives.
                o.scale = (n > 0.).then_some(n);
            }
            _ => unreachable!(),
        }
    }
    Ok(o)
}

fn run(parsed: &Parsed) -> io::Result<()> {
    let o = options(parsed).map_err(io::Error::other)?;
    let Some(path) = o.terminal else {
        return graph(bu_sys::stdout(), o.delay, o.scale);
    };
    let named = |reason: &dyn std::fmt::Display| {
        io::Error::other(format!("{}: {reason}", path.to_string_lossy()))
    };
    let file = std::fs::File::options()
        .write(true)
        .open(path)
        .map_err(|e| named(&bu_diag::file_error(&e)))?;
    // A graph would write over the start of an ordinary file.
    if !bu_sys::isatty(file.as_fd()) {
        return Err(named(&"not a terminal"));
    }
    graph(file, o.delay, o.scale)
}

const HELP: &str = "Usage: tload [-s SCALE] [-d SECONDS] [TTY]
  -s, --scale N    Draw N rows per unit of load (default: the height of the
                   terminal), or fewer where the load does not fit
  -d, --delay N    Add a column every N seconds (default 5)
  -h, --help       Show usage
  -V, --version    Show the release
Graph the load average of the last minute on TTY or standard output.
";
const OPTIONS: &[Spec] = &[
    Spec::new("scale", Some('s'), Arg::Required),
    Spec::new("delay", Some('d'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("tload");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => diag.error(bu_diag::file_error(&e), 1),
    }
}

#[cfg(test)]
mod tests;
