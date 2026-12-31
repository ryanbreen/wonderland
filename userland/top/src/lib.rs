//! Task monitor from top(1), sections 1 through 6.
#![forbid(unsafe_code)]
mod columns;
mod config;
mod fields;
mod inspect;
mod keys;
mod line;
mod panel;
mod render;
mod run;
mod sample;
mod screens;
mod summary;
mod table;
mod topology;
mod window;
/// Runs top with argv, whose first item is the program name.
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    run::run(argv)
}

use columns::{named, Kind, FIELDS};
use keys::Session;
use std::time::Duration;
use window::Window;

/// The settings, and what the command line asks for.
#[derive(Default)]
struct Options {
    batch: bool,
    smt_shift: Option<u32>,
    threads: bool,
    frames: Option<u32>,
    delay: Duration,
    help: bool,
    version: bool,
    list: bool,
    secure: bool,
    width: Option<usize>,
    summary_scale: usize,
    task_scale: usize,
    solaris: bool,
    task_time: usize,
    /// Added to the fields that `X` widens. Below zero, they take what they need.
    extra_width: i32,
    suppress_zero: bool,
    windows: [Window; 4],
    current: usize,
    /// The memory node that `3` chose, for all windows.
    node: Option<usize>,
    alternate: bool,
    /// The lines for `Y`, as they are in the settings file.
    entries: Vec<Vec<u8>>,
    path: Option<std::path::PathBuf>,
    readonly: bool,
    self_indices: Vec<usize>,
    pids: Vec<u32>,
    session: Session,
}

fn number<T: std::str::FromStr>(v: &[u8]) -> Option<T> {
    std::str::from_utf8(v).ok()?.parse().ok()
}

// Error wording from suite/golden/ORACLE (procps). Keep offending bytes intact.
fn bad(label: &[u8], v: &[u8]) -> Vec<u8> {
    [label, b" '", v, b"'"].concat()
}

// top(1) section 5. A filter stays with its field when the field moves.
struct Predicate {
    /// As it was typed.
    raw: Vec<u8>,
    field: usize,
    test: u8,
    value: Vec<u8>,
    exact: bool,
    invert: bool,
}
impl Predicate {
    fn parse(raw: &[u8], exact: bool) -> Result<Self, Vec<u8>> {
        let body = raw.strip_prefix(b"!").unwrap_or(raw);
        let kind = if body.len() == raw.len() {
            "include"
        } else {
            "exclude"
        };
        let missing = |what| format!("'{kind}' filter {what} is missing").into_bytes();
        let at = body
            .iter()
            .position(|c| b"=<>".contains(c))
            .ok_or_else(|| missing("delimiter"))?;
        let field =
            named(&body[..at]).ok_or_else(|| bad(b"unrecognized field name", &body[..at]))?;
        let value = body[at + 1..].to_vec();
        if value.is_empty() {
            return Err(missing("value"));
        }
        Ok(Self {
            raw: raw.to_vec(),
            field,
            test: body[at],
            value: if exact {
                value
            } else {
                value.to_ascii_uppercase()
            },
            exact,
            invert: body.len() != raw.len(),
        })
    }
    fn numeric(&self, value: &[u8]) -> Option<f64> {
        let field = &FIELDS[self.field];
        let value = value.trim_ascii();
        match field.kind {
            Kind::Text => return None,
            Kind::Memory | Kind::Counter => {
                let units: &[u8] = if field.kind == Kind::Memory {
                    b"mgtpe"
                } else {
                    b"kmgtpe"
                };
                let (&last, digits) = value.split_last()?;
                if let Some(i) = units.iter().position(|b| *b == last.to_ascii_lowercase()) {
                    return Some(number::<f64>(digits)? * 1024f64.powi(i as i32 + 1));
                }
            }
            Kind::Number if field.name == "TIME+" => {
                let text = std::str::from_utf8(value).ok()?;
                if let Some((minutes, seconds)) = text.split_once(':') {
                    return Some(minutes.parse::<f64>().ok()? * 60. + seconds.parse::<f64>().ok()?);
                }
            }
            Kind::Number => (),
        }
        number(value)
    }
    /// Whether to show a task whose field looks like this, with its padding.
    fn accepts(&self, shown: &[u8]) -> bool {
        let folded;
        let shown = if self.exact {
            shown
        } else {
            folded = shown.to_ascii_uppercase();
            &folded
        };
        let matched = match self.test {
            b'=' => shown.windows(self.value.len()).any(|s| s == self.value),
            op => {
                let order = self
                    .numeric(shown)
                    .zip(self.numeric(&self.value))
                    .and_then(|(a, b)| a.partial_cmp(&b))
                    .unwrap_or_else(|| shown.trim_ascii().cmp(self.value.trim_ascii()));
                if op == b'<' {
                    order.is_lt()
                } else {
                    order.is_gt()
                }
            }
        };
        matched != self.invert
    }
}

const LONG: &[(&str, u8)] = &[
    ("apply-defaults", b'A'),
    ("batch-mode", b'b'),
    ("cmdline-toggle", b'c'),
    ("delay", b'd'),
    ("scale-summary-mem", b'E'),
    ("scale-task-mem", b'e'),
    ("threads-show", b'H'),
    ("help", b'h'),
    ("idle-toggle", b'i'),
    ("iterations", b'n'),
    ("list-fields", b'O'),
    ("sort-override", b'o'),
    ("pid", b'p'),
    ("accum-time-toggle", b'S'),
    ("secure-mode", b's'),
    ("filter-any-user", b'U'),
    ("filter-only-euser", b'u'),
    ("version", b'V'),
    ("width", b'w'),
    ("single-cpu-toggle", b'1'),
];

struct Filter {
    uid: u32,
    any: bool,
    invert: bool,
}
impl Filter {
    fn new(raw: &[u8], any: bool) -> Option<Self> {
        let name = raw.strip_prefix(b"!").unwrap_or(raw);
        if name.is_empty() {
            return None;
        }
        let uid = number(name).or_else(|| bu_proc::Proc::new("/").user_id(name).ok().flatten())?;
        Some(Self {
            uid,
            any,
            invert: name.len() != raw.len(),
        })
    }
}

fn delay(v: &[u8]) -> Result<Duration, Vec<u8>> {
    let mut raw = v.to_vec();
    if let Some(i) = raw.iter().position(|b| *b == b',') {
        raw[i] = b'.';
    }
    let seconds = number::<f64>(&raw).ok_or_else(|| bad(b"bad delay interval", v))?;
    if seconds < 0. {
        return Err(b"-d requires positive argument".to_vec());
    }
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|d| d.as_nanos() <= i64::MAX as u128)
        .ok_or_else(|| bad(b"bad delay interval", v))
}

#[cfg(test)]
fn parse(args: &[&[u8]]) -> Result<Options, Vec<u8>> {
    parse_with(args, Options::defaults())
}

fn parse_with(args: &[&[u8]], mut o: Options) -> Result<Options, Vec<u8>> {
    if args.len() != 1
        && args
            .iter()
            .any(|arg| matches!(*arg, b"-A" | b"--apply-defaults"))
    {
        return Err(b"-A must be used alone".to_vec());
    }
    let mut delay_set = false;
    let mut words = args.iter().copied().peekable();
    while let Some(arg) = words.next() {
        if arg == b"--" {
            match words.next() {
                Some(operand) => return Err(bad(b"unknown option", operand)),
                None => break,
            }
        }
        let mut rest = arg
            .strip_prefix(b"-")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad(b"unknown option", arg))?;
        while let Some((&short, tail)) = rest.split_first() {
            let mut key = short;
            rest = tail;
            let mut attached = None;
            if key == b'-' {
                let mut pair = tail.splitn(2, |c| *c == b'=');
                let name = pair.next().unwrap();
                let possible: Vec<_> = LONG
                    .iter()
                    .filter(|(long, _)| long.as_bytes().starts_with(name))
                    .collect();
                let &long = match possible[..] {
                    [] => return Err(bad(b"unrecognized option", arg)),
                    [one] => one,
                    _ => {
                        let mut message = bad(b"option", arg);
                        message.extend(b" is ambiguous; possibilities:");
                        for (long, _) in possible {
                            message.extend(format!(" '--{long}'").bytes());
                        }
                        return Err(message);
                    }
                };
                key = long.1;
                attached = pair.next();
                rest = b"";
                if attached.is_some() && !b"ndpoEeUuw".contains(&key) {
                    let message = format!("option '--{}' doesn't allow an argument", long.0);
                    return Err(message.into());
                }
            }
            if b"ndpoEeUuw".contains(&key) {
                let v = attached
                    .or_else(|| {
                        if !rest.is_empty() {
                            Some(rest)
                        } else if key == b'w' && words.peek().is_none_or(|w| w.starts_with(b"-")) {
                            Some(&b""[..])
                        } else {
                            words.next()
                        }
                    })
                    .ok_or_else(|| bad(b"option requires an argument --", &[key]))?;
                // top(1) §1 permits spaces on either side of '='.
                let v = if v == b"=" || (attached.is_some() && v.is_empty()) {
                    words.next().unwrap_or_default()
                } else if attached.is_none() {
                    v.strip_prefix(b"=").unwrap_or(v)
                } else {
                    v
                };
                rest = b"";
                match key {
                    b'n' => {
                        o.frames = Some(
                            number::<i32>(v)
                                .filter(|&n| n > 0)
                                .ok_or_else(|| bad(b"bad iterations argument", v))?
                                as u32,
                        )
                    }
                    b'd' => {
                        o.delay = delay(v)?;
                        delay_set = true;
                    }
                    b'w' => {
                        o.width = Some(if v.is_empty() {
                            0
                        } else {
                            number(v)
                                .filter(|n| (3..=512).contains(n))
                                .ok_or_else(|| bad(b"bad width arg", v))?
                        })
                    }
                    b'E' | b'e' => {
                        let scale = b"kmgtpe"
                            .iter()
                            .position(|c| v.eq_ignore_ascii_case(&[*c]))
                            .filter(|n| key == b'E' || *n < 5)
                            .ok_or_else(|| bad(b"bad memory scaling arg", v))?;
                        if key == b'E' {
                            o.summary_scale = scale;
                        } else {
                            o.task_scale = scale;
                        }
                    }
                    b'o' => {
                        if matches!(v.first(), Some(b'+' | b'-')) {
                            o.ascending = v.starts_with(b"-");
                        }
                        let field = v
                            .strip_prefix(b"-")
                            .or_else(|| v.strip_prefix(b"+"))
                            .unwrap_or(v);
                        let field =
                            named(field).ok_or_else(|| bad(b"unrecognized field name", v))?;
                        o.sort_by(field);
                    }
                    b'p' => {
                        if v.is_empty() {
                            return Err(b"-p argument missing".to_vec());
                        }
                        let list = v.strip_suffix(b",").unwrap_or(v);
                        let mut at = 0;
                        for raw in list.split(|b| *b == b',') {
                            if o.pids.len() == 20 {
                                return Err(b"pid limit (20) exceeded".to_vec());
                            }
                            let pid = number::<u32>(raw)
                                .filter(|&id| id <= i32::MAX as u32)
                                .ok_or_else(|| bad(b"bad pid", &v[at..]))?;
                            at += raw.len() + 1;
                            if pid == 0 {
                                o.self_indices.push(o.pids.len());
                            }
                            o.pids.push(if pid == 0 { std::process::id() } else { pid });
                        }
                    }
                    _ => {
                        if v.is_empty() {
                            return Err([b"-".as_slice(), &[key], b" argument missing"].concat());
                        }
                        if o.filter.is_some() {
                            return Err(b"conflicting process selections (U/p/u)".to_vec());
                        }
                        o.filter = Some(
                            Filter::new(v, key == b'U').ok_or_else(|| b"Invalid user".to_vec())?,
                        );
                    }
                }
                continue;
            }
            match key {
                b'A' if args.len() == 1 && matches!(arg, b"-A" | b"--apply-defaults") => (),
                b'b' => {
                    o.batch = true;
                }
                b'H' => o.threads = true,
                b'c' => o.args = !o.args,
                b'1' => o.cores = !o.cores,
                b'S' => o.cumulative = !o.cumulative,
                b's' => o.secure = true,
                b'i' => o.active = !o.active,
                b'h' => {
                    o.help = true;
                    return Ok(o);
                }
                b'V' => {
                    o.version = true;
                    return Ok(o);
                }
                b'O' => {
                    o.list = true;
                    return Ok(o);
                }
                _ => return Err(bad(b"invalid option --", &[key])),
            }
        }
    }
    if o.secure && delay_set {
        return Err(br#"-d disallowed in "secure" mode"#.to_vec());
    }
    if !o.pids.is_empty() && o.filter.is_some() {
        return Err(b"conflicting process selections (U/p/u)".to_vec());
    }
    Ok(o)
}

impl Options {
    /// Map -p0 to the recorded monitor when reading numbered snapshots.
    fn replay(&mut self, root: &std::path::Path) -> std::io::Result<()> {
        self.readonly = true;
        if !self.self_indices.is_empty() {
            let pid = std::fs::read_link(root.join("0/proc/self"))?;
            let id = number(pid.as_os_str().as_encoded_bytes())
                .ok_or(std::io::ErrorKind::InvalidData)?;
            for &i in &self.self_indices {
                self.pids[i] = id;
            }
        }
        Ok(())
    }

    /// The rows and columns to use, for a window of these. top(1) -w: Some(0) is a
    /// bare -w, which asks the environment, as batch mode does for its columns.
    fn dimensions(&self, height: usize, width: usize) -> (usize, usize) {
        let env = |key| {
            std::env::var(key)
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .map(|n| n.max(3))
        };
        let max = if self.batch { 512 } else { width.min(512) };
        let rows = if self.batch { usize::MAX } else { height };
        match self.width {
            None if self.batch => (rows, env("COLUMNS").unwrap_or(width).min(512)),
            None => (rows, width.min(512)),
            Some(0) => (
                env("LINES").unwrap_or(rows).min(rows),
                env("COLUMNS").unwrap_or(max).min(max),
            ),
            Some(n) => (rows, n.min(max)),
        }
    }
}

#[cfg(test)]
mod tests;
