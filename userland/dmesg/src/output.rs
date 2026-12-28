use crate::{
    options::{Format, Options, FAC, LEVELS},
    record::Record,
};
use bu_time::{moment, Timestamp, Zone};
use std::io::{self, Write};

/// Local clock = record's monotonic time plus the measured realtime
/// offset (dmesg(1) -T). Use signed microseconds across a second boundary.
pub struct Clock {
    pub zone: Zone,
    pub boot: i128,
    pub since: Option<i128>,
    pub until: Option<i128>,
}

fn stamp(us: i128) -> io::Result<Timestamp> {
    Timestamp::new(
        us.div_euclid(1_000_000) as i64,
        us.rem_euclid(1_000_000) as u32 * 1000,
    )
    .map_err(|_| io::Error::other("timestamp out of range"))
}

impl Clock {
    pub fn new(o: &Options) -> crate::Result<Self> {
        let mut clock = Self {
            zone: Zone::utc(),
            boot: 0,
            since: None,
            until: None,
        };
        if o.since.is_none()
            && o.until.is_none()
            && (o.json
                || o.formats
                    .iter()
                    .all(|f| matches!(f, Format::Raw | Format::Delta)))
        {
            return Ok(clock);
        }
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "invalid system time")?
            .as_micros() as i128;
        let mono = bu_sys::klog::monotonic().map_err(|_| "cannot read monotonic clock")?;
        clock.boot = wall - i128::from(mono.tv_sec) * 1_000_000 - i128::from(mono.tv_nsec) / 1000;
        let tz = std::env::var_os("TZ");
        clock.zone = Zone::load(
            tz.as_deref()
                .map(|s| s.to_str().ok_or("invalid TZ"))
                .transpose()?,
        )
        .map_err(|_| "invalid TZ")?;
        let now = stamp(wall).map_err(|_| "invalid system time")?;
        let parse = |word: &std::ffi::OsStr| {
            word.to_str()
                .and_then(|s| match s.strip_prefix('@') {
                    // Seconds since 1970, which last(1) does not take.
                    Some(seconds) => Timestamp::new(seconds.parse().ok()?, 0).ok(),
                    None => moment::parse(s, &clock.zone, now),
                })
                .map(|t| i128::from(t.seconds()) * 1_000_000 + i128::from(t.nanoseconds() / 1000))
                .ok_or_else(|| crate::error_value("invalid time value \"", word, "\""))
        };
        clock.since = o.since.map(parse).transpose()?;
        clock.until = o.until.map(parse).transpose()?;
        Ok(clock)
    }

    /// Whether a record begins another minute than the one before it.
    fn breaks(&self, us: u64, prev: Option<u64>) -> bool {
        let minute = |us: u64| (self.boot + i128::from(us)).div_euclid(60_000_000);
        prev.is_none_or(|prev| minute(prev) != minute(us))
    }

    fn time(&self, formats: &[Format], us: u64, prev: Option<u64>) -> io::Result<String> {
        use Format::*;
        let wall = self.boot + i128::from(us);
        let calendar = |fmt| {
            self.zone
                .format(stamp(wall)?, fmt)
                .map_err(|_| io::Error::other("invalid date"))
        };
        let elapsed = i128::from(us) - i128::from(prev.unwrap_or(us));
        let sign = if elapsed < 0 { "-" } else { "" };
        let delta = format!(
            "{sign}{}.{:06}",
            elapsed.abs() / 1_000_000,
            elapsed.abs() % 1_000_000
        );
        let paired = formats.iter().any(|f| matches!(f, Raw | Ctime)) && formats.contains(&Delta);
        let mut suffix = if paired {
            format!(" <{delta:>12}>")
        } else {
            String::new()
        };
        let mut out = String::new();
        for f in formats {
            let part = match f {
                Raw => format!("[{}{}] ", seconds(us), std::mem::take(&mut suffix)),
                Ctime => format!(
                    "[{}{}] ",
                    calendar("%a %b %e %T %Y")?,
                    std::mem::take(&mut suffix)
                ),
                Iso => calendar("%Y-%m-%dT%T,%6N%:z ")?,
                Delta if paired => continue,
                Delta => format!("[<{delta:>12}>] "),
                Rel if !self.breaks(us, prev) => {
                    let signed = if elapsed < 0 {
                        delta.clone()
                    } else {
                        format!("+{delta}")
                    };
                    format!("[{signed:>11}] ")
                }
                Rel => calendar("[%b%e %H:%M] ")?,
            };
            out.push_str(&part);
        }
        Ok(out)
    }
}

// Field widths, indentation, JSON layout and SGR sequences from
// bcapture --linux (suite/golden/{device,formats,decoded,color}.out).
fn seconds(us: u64) -> String {
    format!("{:5}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// Write the bytes in the colors of the codes, which the original selects one by one.
fn paint(out: &mut Vec<u8>, codes: &[&str], bytes: &[u8]) {
    if codes.is_empty() || bytes.is_empty() {
        out.extend_from_slice(bytes);
        return;
    }
    for code in codes {
        out.extend_from_slice(b"\x1b[");
        out.extend_from_slice(code.as_bytes());
        out.push(b'm');
    }
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\x1b[0m");
}

fn escaped(out: &mut Vec<u8>, bytes: &[u8], json: bool) -> io::Result<()> {
    let is_plain = |&b: &u8| matches!(b, b' '..=b'~') && !(json && matches!(b, b'"' | b'\\'));
    if bytes.iter().all(is_plain) {
        out.extend_from_slice(bytes);
        return Ok(());
    }
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '"' if json => out.extend_from_slice(b"\\\""),
                '\\' if json => out.extend_from_slice(b"\\\\"),
                '\n' if json => out.extend_from_slice(b"\\n"),
                '\t' if json => out.extend_from_slice(b"\\t"),
                '\r' if json => out.extend_from_slice(b"\\r"),
                '\t' | '\n' => out.push(c as u8),
                c if c.is_control() && json => write!(out, "\\u{:04x}", c as u32)?,
                c if c.is_control() => {
                    for b in c.encode_utf8(&mut [0; 4]).bytes() {
                        write!(out, "\\x{b:02x}")?;
                    }
                }
                _ => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        for b in chunk.invalid() {
            if json {
                write!(out, "\\\\x{b:02x}")?;
            } else {
                write!(out, "\\x{b:02x}")?;
            }
        }
    }
    Ok(())
}

pub fn raw(out: &mut impl Write, data: &[u8], noescape: bool) -> io::Result<()> {
    if noescape {
        return out.write_all(data);
    }
    let mut buf = Vec::new();
    escaped(&mut buf, data, false)?;
    out.write_all(&buf)
}

pub struct Output<'a, W> {
    opts: &'a Options<'a>,
    clock: Clock,
    previous: Option<u64>,
    /// The last time that the log has before the first record.
    pub before: Option<u64>,
    started: bool,
    out: W,
}

impl<'a, W: Write> Output<'a, W> {
    pub fn new(opts: &'a Options, clock: Clock, out: W) -> Self {
        Self {
            opts,
            clock,
            previous: None,
            before: None,
            started: false,
            out,
        }
    }

    pub fn record(&mut self, mut r: Record) -> io::Result<()> {
        let o = self.opts;
        // A line without a time counts as written with the one before it.
        let bare = o.timeless && !r.timed;
        if bare {
            r.us = self.previous.or(self.before).unwrap_or(0);
        }
        let prev = if bare { self.previous } else { self.previous.replace(r.us) };
        let wall = self.clock.boot + i128::from(r.us);
        if !o.selected(r.pri)
            || self.clock.since.is_some_and(|n| wall < n)
            || self.clock.until.is_some_and(|n| wall > n)
        {
            return Ok(());
        }
        let level = r.pri % LEVELS.len();
        let name = LEVELS[level];
        let facility = FAC.get(r.pri / LEVELS.len()).copied().unwrap_or("unknown");
        let mut line = Vec::new();
        if o.json {
            if !self.started {
                line.extend_from_slice(b"{\n   \"dmesg\": [\n      ");
            } else {
                line.push(b',');
            }
            self.started = true;
            line.extend_from_slice(b"{\n");
            if o.decode {
                writeln!(
                    line,
                    "         \"fac\": \"{facility}\",\n         \"pri\": \"{name}\","
                )?;
            } else {
                writeln!(line, "         \"pri\": {},", r.pri)?;
            }
            if !bare {
                writeln!(line, "         \"time\": {},", seconds(r.us))?;
            }
            if let Some((caller, _)) = r.caller {
                line.extend_from_slice(b"         \"caller\": \"");
                escaped(&mut line, caller, true)?;
                line.extend_from_slice(b"\",\n");
            }
            line.extend_from_slice(b"         \"msg\": \"");
            escaped(&mut line, &r.text, true)?;
            line.extend_from_slice(b"\"\n      }");
        } else {
            if o.decode {
                write!(line, "{facility:<6}:{name:<6}: ")?;
            }
            if o.raw {
                write!(line, "<{}>", r.pri)?;
            }
            let ts = if bare { String::new() } else { self.clock.time(&o.formats, r.us, prev)? };
            let mut width = line.len() + ts.len();
            let colors: &[&str] = match o.color {
                false => &[],
                true if o.formats.contains(&Format::Rel) && self.clock.breaks(r.us, prev) => {
                    &["32", "1"]
                }
                true => &["32"],
            };
            paint(&mut line, colors, ts.as_bytes());
            if let Some((caller, column)) = r.caller {
                let start = line.len();
                line.push(b'[');
                line.resize(line.len() + column.saturating_sub(caller.len()), b' ');
                escaped(&mut line, caller, false)?;
                line.extend_from_slice(b"] ");
                width += line.len() - start;
            }
            let mut body = Vec::new();
            for (i, part) in r.text.split(|&b| b == b'\n').enumerate() {
                if i != 0 {
                    body.push(b'\n');
                    if o.prefix {
                        body.extend_from_slice(&line);
                    } else {
                        body.resize(body.len() + width, b' ');
                    }
                }
                if o.noescape {
                    body.extend_from_slice(part);
                } else {
                    escaped(&mut body, part, false)?;
                }
            }
            let mut body = &body[..];
            let severity: &[&str] = if o.color {
                // A heading such as `Call Trace:` has nothing after it to set it off from.
                let name = body.windows(2).position(|s| s == b": ").map(|n| n + 2);
                if let Some(n) = name.filter(|&n| n < body.len()) {
                    paint(&mut line, &["33"], &body[..n]);
                    body = &body[n..];
                }
                match level {
                    1 => &["7", "31"],
                    2 => &["1", "31"],
                    3 => &["31"],
                    4 => &["1"],
                    _ if body.windows(11).any(|s| s == b"segfault at") => &["2", "31"],
                    _ => &[],
                }
            } else {
                &[]
            };
            paint(&mut line, severity, body);
            line.push(b'\n');
        }
        self.out.write_all(&line)?;
        if o.follow != crate::options::Follow::Off {
            self.out.flush()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        if self.started {
            self.out.write_all(b"\n   ]\n}\n")?;
        }
        self.out.flush()
    }
}
