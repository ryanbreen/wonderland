//! The command line.
use crate::display::{Field, Piece, Style, Units};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    time::Duration,
};

pub const HELP: &str = "Usage: pv [OPTION]... [FILE]...
Copy input to standard output and show progress on the terminal.
What to show (by default -b -t -r -p -e):
  -p, --progress            Draw a bar for the part copied.
  -t, --timer               Show the elapsed time.
  -e, --eta                 Estimate the time left, for a known size.
  -I, --fineta              Estimate the time of day at the end.
  -r, --rate                Show the present rate.
  -a, --average-rate        Show the average rate.
  -m, --average-rate-window SEC  Average over the last SEC seconds, 30 unless given.
  -b, --bytes               Show the number of bytes copied.
  -T, --buffer-percent      Show how much of the buffer waits for the output.
  -A, --last-written N      Show the last N bytes written.
  -F, --format FORMAT       Show what FORMAT lays out, such as '%t %b %p'.
  -n, --numeric             Print a percentage per line, for another program.
  -q, --quiet               Show nothing.
How to show it:
  -8, --bits                Count bits instead of bytes.
  -k, --si                  Scale by 1000 instead of 1024.
  -l, --line-mode           Count lines instead of bytes.
  -0, --null                Count items that end with a zero byte.
  -s, --size SIZE           Expect SIZE bytes, or as many as @FILE has.
  -g, --gauge               Without a size, draw the rate against the highest one.
  -W, --wait                Start with the first byte.
  -D, --delay-start SEC     Show nothing for the first SEC seconds.
  -i, --interval SEC        Update every SEC seconds instead of every second.
  -w, --width N             Use N columns.
  -H, --height N            Take the terminal to have N rows.
  -N, --name NAME           Put NAME in front.
  -u, --bar-style STYLE     Draw a plain, block, granular, or shaded bar.
  -v, --stats               Print the lowest, average, and highest rate at the end.
  -f, --force               Show it even when standard error is no terminal.
How to copy:
  -o, --output FILE         Write to FILE.
  -L, --rate-limit RATE     Copy at most RATE bytes, or lines, a second.
  -B, --buffer-size SIZE    Read up to SIZE bytes at a time.
  -C, --no-splice           Read and write, which is all that this pv does.
  -E, --skip-errors         Put zeros where the input cannot be read.
  -Z, --error-skip-block N  Skip N bytes at each such place.
  -S, --stop-at-size        Stop after the size given with -s.
  -Y, --sync                Have each write reach the disk.
  -X, --discard             Read only.
  -U, --store-and-forward FILE  Read everything into FILE first, - for a scratch file.
  -d, --watchfd PID[:FD]    Watch how far another process is in its files.
  -P, --pidfile FILE        Keep the process ID in FILE.
  -h, --help                Show this summary.
  -V, --version             Print the release.
";

pub const OPTIONS: &[Spec] = &[
    Spec::new("progress", Some('p'), Arg::Flag),
    Spec::new("timer", Some('t'), Arg::Flag),
    Spec::new("eta", Some('e'), Arg::Flag),
    Spec::new("fineta", Some('I'), Arg::Flag),
    Spec::new("rate", Some('r'), Arg::Flag),
    Spec::new("average-rate", Some('a'), Arg::Flag),
    Spec::new("average-rate-window", Some('m'), Arg::Required),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("buffer-percent", Some('T'), Arg::Flag),
    Spec::new("last-written", Some('A'), Arg::Required),
    Spec::new("format", Some('F'), Arg::Required),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("bits", Some('8'), Arg::Flag),
    Spec::new("si", Some('k'), Arg::Flag),
    Spec::new("line-mode", Some('l'), Arg::Flag),
    Spec::new("null", Some('0'), Arg::Flag),
    Spec::new("size", Some('s'), Arg::Required),
    Spec::new("gauge", Some('g'), Arg::Flag),
    Spec::new("wait", Some('W'), Arg::Flag),
    Spec::new("delay-start", Some('D'), Arg::Required),
    Spec::new("interval", Some('i'), Arg::Required),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("height", Some('H'), Arg::Required),
    Spec::new("name", Some('N'), Arg::Required),
    Spec::new("bar-style", Some('u'), Arg::Required),
    Spec::new("stats", Some('v'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("rate-limit", Some('L'), Arg::Required),
    Spec::new("buffer-size", Some('B'), Arg::Required),
    Spec::new("no-splice", Some('C'), Arg::Flag),
    Spec::new("skip-errors", Some('E'), Arg::Flag),
    Spec::new("error-skip-block", Some('Z'), Arg::Required),
    Spec::new("stop-at-size", Some('S'), Arg::Flag),
    Spec::new("sync", Some('Y'), Arg::Flag),
    Spec::new("discard", Some('X'), Arg::Flag),
    Spec::new("store-and-forward", Some('U'), Arg::Required),
    Spec::new("watchfd", Some('d'), Arg::Required),
    Spec::new("pidfile", Some('P'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

pub enum Watch {
    All(u32),
    One(u32, u32),
}

pub struct Options {
    pub pieces: Vec<Piece>,
    pub units: Units,
    pub numeric: bool,
    pub quiet: bool,
    pub force: bool,
    pub gauge: bool,
    pub stats: bool,
    pub wait: bool,
    pub delay: Duration,
    pub interval: Duration,
    pub window: Duration,
    pub width: Option<usize>,
    pub style: Style,
    pub name: Option<Vec<u8>>,
    pub size: Option<u64>,
    /// -l counts the items that end with this byte.
    pub item: Option<u8>,
    pub last: usize,

    pub output: Option<PathBuf>,
    pub limit: Option<u64>,
    pub buffer: Option<usize>,
    pub skip: u8,
    pub skip_block: Option<u64>,
    pub stop: bool,
    pub sync: bool,
    pub discard: bool,
    pub store: Option<PathBuf>,
    pub watch: Vec<Watch>,
    pub pid_file: Option<PathBuf>,
}

/// A number with an optional K, M, G, or T, which stand for 1024 and its
/// powers, or for 1000 and its powers after -k.
pub fn size(text: &str, base: u64) -> Option<u64> {
    let text = text.trim_start_matches([' ', '\t']);
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(end);
    let power = match unit {
        "" => 0,
        "k" | "K" => 1,
        "m" | "M" => 2,
        "g" | "G" => 3,
        "t" | "T" => 4,
        _ => return None,
    };
    let scale = base.pow(power);
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() || part.contains('.') {
        return None;
    }
    // Work right to left so that even a long fraction needs no large number.
    let part = part
        .bytes()
        .rev()
        .fold(0, |n, digit| (n + u64::from(digit - b'0') * scale) / 10);
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(scale)?
        .checked_add(part)
}

fn seconds(text: &str) -> Option<Duration> {
    let number = text.trim_start();
    if !number.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    Duration::try_from_secs_f64(number.parse().ok()?).ok()
}

fn watch(text: &str) -> Option<Watch> {
    match text.split_once(':') {
        Some((pid, fd)) => Some(Watch::One(pid.parse().ok()?, fd.parse().ok()?)),
        None => text.parse().ok().map(Watch::All),
    }
}

pub fn read(parsed: &Parsed) -> Result<Options, String> {
    let mut o = Options {
        pieces: Vec::new(),
        units: Units::default(),
        numeric: false,
        quiet: false,
        force: false,
        gauge: false,
        stats: false,
        wait: false,
        delay: Duration::ZERO,
        interval: Duration::from_secs(1),
        window: Duration::from_secs(30),
        width: None,
        style: Style::Plain,
        name: None,
        size: None,
        item: None,
        last: 0,
        output: None,
        limit: None,
        buffer: None,
        skip: 0,
        skip_block: None,
        stop: false,
        sync: false,
        discard: false,
        store: None,
        watch: Vec::new(),
        pid_file: None,
    };
    let mut fields = Vec::new();
    let mut format: Option<OsString> = None;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        let bad = |what: &str| {
            let letter = match option.name {
                "size" => 's',
                "rate-limit" => 'L',
                "buffer-size" => 'B',
                "error-skip-block" => 'Z',
                "interval" => 'i',
                "delay-start" => 'D',
                "width" => 'w',
                "height" => 'H',
                "average-rate-window" => 'm',
                _ => 'A',
            };
            format!("-{letter}: {}: {what}", value.to_string_lossy())
        };
        let text = value.to_str().unwrap_or("?");
        let base = if o.units.si { 1000 } else { 1024 };
        let count = || size(text, base).ok_or_else(|| bad("numeric value not understood"));
        let time = || seconds(text).ok_or_else(|| bad("numeric argument expected"));
        let whole = || {
            text.trim_start()
                .parse::<u32>()
                .map_err(|_| bad("integer argument expected"))
        };
        match option.name {
            "progress" => fields.push(Field::Progress),
            "timer" => fields.push(Field::Timer),
            "eta" => fields.push(Field::Eta),
            "fineta" => fields.push(Field::End),
            "rate" => fields.push(Field::Rate),
            "average-rate" => fields.push(Field::Average),
            "bytes" => fields.push(Field::Bytes),
            "buffer-percent" => fields.push(Field::Buffer),
            "last-written" => {
                o.last = whole()? as usize;
                fields.push(Field::Last);
            }
            "average-rate-window" => o.window = Duration::from_secs(whole()?.max(1).into()),
            "format" => format = Some(value.to_owned()),
            "numeric" => o.numeric = true,
            "quiet" => o.quiet = true,
            "bits" => o.units.bits = true,
            "si" => o.units.si = true,
            "line-mode" => o.item = o.item.or(Some(b'\n')),
            "null" => o.item = Some(0),
            "size" => {
                o.size = Some(match text.strip_prefix('@') {
                    Some(_) => {
                        let file = OsStr::from_bytes(&value.as_bytes()[1..]);
                        let meta = std::fs::metadata(file).map_err(|e| {
                            let (file, e) = (file.to_string_lossy(), bu_diag::file_error(&e));
                            format!("{file}: failed to stat file: {e}")
                        })?;
                        meta.len()
                    }
                    None => count()?,
                });
            }
            "gauge" => o.gauge = true,
            "wait" => o.wait = true,
            "delay-start" => o.delay = time()?,
            "interval" => {
                let (low, high) = (Duration::from_millis(100), Duration::from_secs(600));
                o.interval = time()?.clamp(low, high);
            }
            "width" => o.width = Some(whole()? as usize).filter(|&w| w != 0),
            "height" => {
                whole()?;
            }
            "name" => o.name = Some(value.as_bytes().to_vec()),
            "bar-style" => o.style = Style::parse(value.as_bytes()),
            "stats" => o.stats = true,
            "force" => o.force = true,
            "output" => o.output = Some(value.into()),
            "rate-limit" => o.limit = Some(count()?).filter(|&n| n != 0),
            "buffer-size" => {
                o.buffer = usize::try_from(count()?).ok().filter(|&n| n != 0);
            }
            "skip-errors" => o.skip = o.skip.saturating_add(1),
            "error-skip-block" => o.skip_block = Some(count()?).filter(|&n| n != 0),
            "stop-at-size" => o.stop = true,
            "sync" => o.sync = true,
            "discard" => o.discard = true,
            "store-and-forward" => o.store = Some(value.into()),
            "watchfd" => o
                .watch
                .push(watch(text).ok_or("-d: process ID or pid:fd pair expected")?),
            "pidfile" => o.pid_file = Some(value.into()),
            _ => {}
        }
    }
    o.units.items = o.item.is_some();
    if fields.is_empty() && !o.numeric {
        fields = vec![
            Field::Bytes,
            Field::Timer,
            Field::Rate,
            Field::Progress,
            Field::Eta,
        ];
    }
    o.pieces = match format {
        Some(format) => {
            let (pieces, last) = Piece::parse(format.as_bytes());
            o.last = o.last.max(last);
            pieces
        }
        None => Piece::standard(&fields, o.last),
    };
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (text, base, n) in [
            ("5", 1024, Some(5)),
            (" 5", 1024, Some(5)),
            ("1.5k", 1024, Some(1536)),
            ("1.25K", 1000, Some(1250)),
            ("1.7", 1024, Some(1)),
            ("1T", 1024, Some(1 << 40)),
            ("0.5G", 1024, Some(1 << 29)),
            ("99999999999999999999", 1024, None),
            ("99999999999T", 1024, None),
            ("1kB", 1024, None),
            ("0x10", 1024, None),
            ("-1", 1024, None),
            ("", 1024, None),
        ] {
            assert_eq!(size(text, base), n, "{text}");
        }
        assert_eq!(seconds("0.5"), Some(Duration::from_millis(500)));
        assert_eq!(seconds("-1"), None);
        assert_eq!(seconds("nan"), None);
    }

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    }
}
