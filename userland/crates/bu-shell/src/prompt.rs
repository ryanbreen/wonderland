//! The escapes of a prompt, which bash(1) lists under PROMPTING, and the
//! times that the keyword `time` and `printf` write.
use crate::{
    ast::Bytes,
    shell::{Flow, Shell, Unwind},
    toggles::Toggle,
};
use bu_nls::Numbers;
use bu_prompt::keys::visible;
use bu_sys::shell as sys;
use bu_time::{Timestamp, Zone};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// What `time` measures from: the clock, and the processor times so far.
pub struct Clock {
    start: Instant,
    times: [f64; 4],
}

/// What `\[` and `\]` become.
const UNSEEN: u8 = 1;
const SEEN: u8 = 2;

/// A prompt without the marks around text that has no width.
pub fn plain(prompt: &[u8]) -> Bytes {
    let marks = |b: &&u8| ![UNSEEN, SEEN].contains(*b);
    prompt.iter().filter(marks).copied().collect()
}

/// Seconds since the epoch.
pub fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs() as i64)
}

/// The name of this machine.
pub fn host_name() -> Bytes {
    let fields = bu_sys::system_fields();
    fields.map_or_else(|_| Bytes::new(), |[_, name, ..]| name.into_vec())
}

/// The last component of a path.
fn base(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or(path)
}

/// The name of a directory as a line of the shell shows it. Without control
/// characters, it cannot change the screen.
pub fn shown_name(name: &[u8]) -> Bytes {
    let parts = name.split(|&b| b == b'\t').map(visible);
    parts.collect::<Vec<_>>().join(&b'\t')
}

/// Text that the expansions of a prompt leave as it is.
fn literal(out: &mut Bytes, text: &[u8]) {
    for &b in text {
        out.extend(b"$`\\".contains(&b).then_some(b'\\'));
        out.push(b);
    }
}

/// Take back what kept text from its expansions.
pub fn unprotected(text: Bytes) -> Bytes {
    let mut plain = Vec::new();
    let mut bytes = text.into_iter().peekable();
    while let Some(b) = bytes.next() {
        let next = bytes.next_if(|next| b == b'\\' && b"$`\\".contains(next));
        plain.push(next.unwrap_or(b));
    }
    plain
}

impl Shell {
    /// Format a time as strftime(3) does, in the zone that `TZ` names and in
    /// the language that `LC_TIME` names.
    pub fn format_time(&self, seconds: i64, format: &[u8]) -> Bytes {
        self.time_writer()(seconds, format)
    }

    /// The same for many times.
    pub fn time_writer(&self) -> impl Fn(i64, &[u8]) -> Bytes + '_ {
        let zone = self.value(b"TZ");
        let zone = zone.map(|zone| String::from_utf8_lossy(&zone).into_owned());
        let zone = Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc());
        let names = self.times();
        move |seconds, format| {
            let format = if format.is_empty() { b"%X" } else { format };
            let time = Timestamp::new(seconds, 0);
            let text = time.and_then(|time| zone.strftime(time, format, &names));
            text.unwrap_or_default()
        }
    }

    /// The working directory, with a tilde for the user's own.
    pub fn shown_directory(&self) -> Bytes {
        self.with_tilde(&self.value(b"PWD").unwrap_or_default())
    }

    /// A path, with a tilde for the home directory of the user.
    pub fn with_tilde(&self, path: &[u8]) -> Bytes {
        let home = self.value(b"HOME").filter(|home| home.len() > 1);
        let rest = home.as_ref().and_then(|home| path.strip_prefix(&home[..]));
        match rest.filter(|rest| rest.is_empty() || rest.starts_with(b"/")) {
            Some(rest) => [b"~", rest].concat(),
            None => path.to_vec(),
        }
    }

    /// Keep the last components of a directory, as `PROMPT_DIRTRIM` asks.
    fn trimmed_directory(&self, shown: Bytes) -> Bytes {
        let most = self.value(b"PROMPT_DIRTRIM");
        let most = most.and_then(|n| std::str::from_utf8(&n).ok()?.parse::<usize>().ok());
        let Some(most) = most.filter(|most| *most > 0) else {
            return shown;
        };
        // A tilde and its slash stay.
        let start = if shown.starts_with(b"~") { 2 } else { 0 };
        let mut slashes = (0..shown.len()).rev().filter(|&i| shown[i] == b'/');
        match slashes.nth(most - 1) {
            // The dots stand for more than they take.
            Some(end) if end > start + 3 => [&shown[..start], b"...", &shown[end..]].concat(),
            _ => shown,
        }
    }

    /// Replace the escapes of a prompt, and then expand the rest.
    pub fn expand_shown_prompt(&mut self, text: Bytes) -> Flow<Bytes> {
        if !text.contains(&b'\\') && self.toggles.is(Toggle::PromptVars) {
            return self.expand_or_keep(text);
        }
        let mut out = Vec::new();
        let mut at = 0;
        let expands = self.toggles.is(Toggle::PromptVars);
        while let Some(&b) = text.get(at) {
            at += 1;
            if b != b'\\' {
                out.push(b);
                continue;
            }
            let Some(&letter) = text.get(at) else {
                out.extend(b"\\\\");
                break;
            };
            at += 1;
            // What these stand for counts as if it were in the text, inside double quotes: the
            // backslash of `\\$` keeps the `$`, and one before a newline joins the lines.
            let raw = matches!(letter, b'\\' | b'\n' | b'"' | b'0'..=b'7') && expands;
            let time = |format: &[u8]| self.format_time(now(), format);
            let value: Bytes = match letter {
                b'a' => vec![7],
                b'e' => vec![0x1b],
                b'n' => vec![b'\n'],
                b'r' => vec![b'\r'],
                b'\\' => vec![b'\\'],
                // These mark text without a width, for the editor of lines.
                // Only a shell with prompts has the marks for its editor.
                b'[' | b']' if !self.session => Vec::new(),
                b'[' => vec![UNSEEN],
                b']' => vec![SEEN],
                b'd' => time(b"%a %b %d"),
                b't' => time(b"%H:%M:%S"),
                b'T' => time(b"%I:%M:%S"),
                b'@' => time(b"%I:%M %p"),
                b'A' => time(b"%H:%M"),
                b'D' if text.get(at) == Some(&b'{') => {
                    let rest = &text[at + 1..];
                    let end = rest.iter().position(|&b| b == b'}');
                    let format = &rest[..end.unwrap_or(rest.len())];
                    at += 1 + end.map_or(rest.len(), |end| end + 1);
                    time(format)
                }
                b'h' => {
                    let host = host_name();
                    let end = host.iter().position(|&b| b == b'.');
                    host[..end.unwrap_or(host.len())].to_vec()
                }
                b'H' => host_name(),
                b'j' => self.job_count().to_string().into(),
                b'l' => {
                    let name = bu_sys::identity::session::terminal_name(0);
                    let name = name.map(|name| base(OsStr::new(&name).as_bytes()).to_vec());
                    name.unwrap_or_else(|| b"tty".to_vec())
                }
                b's' => base(self.invoked.as_ref().unwrap_or(&self.name)).to_vec(),
                b'u' => self.user_name(),
                b'v' => b"5.2".to_vec(),
                b'V' => b"5.2.37".to_vec(),
                b'w' => shown_name(&self.trimmed_directory(self.shown_directory())),
                b'W' => {
                    let shown = self.shown_directory();
                    let name = base(&shown);
                    shown_name(if name.is_empty() { &shown } else { name })
                }
                b'!' => self.history_number(!self.runs_typed).to_string().into(),
                b'#' => (self.entries + usize::from(self.session && !self.runs_typed))
                    .to_string()
                    .into(),
                b'$' if bu_sys::user_ids().1 == 0 => b"#".to_vec(),
                b'$' => b"$".to_vec(),
                b'0'..=b'7' => {
                    let mut value = u32::from(letter - b'0');
                    for _ in 0..2 {
                        let Some(digit) = text.get(at).filter(|b| matches!(b, b'0'..=b'7')) else {
                            break;
                        };
                        value = value * 8 + u32::from(digit - b'0');
                        at += 1;
                    }
                    vec![value as u8]
                }
                other => vec![b'\\', other],
            };
            if raw {
                out.extend(value);
            } else {
                literal(&mut out, &value);
            }
        }
        if !expands {
            return Ok(unprotected(out));
        }
        self.expand_or_keep(out)
    }

    /// The expanded text, or the text itself where that is an error.
    fn expand_or_keep(&mut self, text: Bytes) -> Flow<Bytes> {
        match self.expand_prompt(text.clone()) {
            Err(unwind) if !matches!(unwind, Unwind::Interrupt) => Ok(unprotected(text)),
            expanded => expanded,
        }
    }

    /// The name of the user, by the effective number.
    fn user_name(&self) -> Bytes {
        let uid = bu_sys::user_ids().1;
        let name = bu_sys::owner_name(uid);
        name.map_or_else(|| b"I have no name!".to_vec(), OsString::into_vec)
    }

    pub fn start_clock(&self) -> Clock {
        Clock {
            start: Instant::now(),
            times: sys::times().unwrap_or_default(),
        }
    }

    /// Write how long the commands since then took, as `TIMEFORMAT` says.
    pub fn stop_clock(&mut self, clock: Clock, standard: bool) {
        let real = clock.start.elapsed().as_secs_f64();
        let format = if standard {
            b"real %2R\nuser %2U\nsys %2S".to_vec()
        } else {
            let own = self.value(b"TIMEFORMAT");
            own.unwrap_or_else(|| b"\nreal\t%3lR\nuser\t%3lU\nsys\t%3lS".to_vec())
        };
        self.write_times(&format, real, clock.times);
    }

    /// Write how long the shell and its commands ran so far.
    pub fn show_own_times(&mut self) {
        let real = self.started.0.elapsed().as_secs_f64();
        let own = self.value(b"TIMEFORMAT");
        let format = own.unwrap_or_else(|| b"user\t%2lU\nsys\t%2lS".to_vec());
        self.write_times(&format, real, <[f64; 4]>::default());
    }

    fn write_times(&mut self, format: &[u8], real: f64, before: [f64; 4]) {
        let now = sys::times().unwrap_or(before);
        let since = |i: usize| (now[i] - before[i]).max(0.0);
        let (user, system) = (since(0) + since(2), since(1) + since(3));
        if format.is_empty() {
            return;
        }
        match written_times(format, [real, user, system], &self.numbers()) {
            Ok(text) => self.error_text(&[&text[..], b"\n"].concat()),
            Err(bad) => {
                let reason = [b"TIMEFORMAT: `", &[bad][..], b"': invalid format character"];
                self.error(&reason.concat());
            }
        }
    }
}

/// Put the times into a format. The error is a letter that is none of its.
fn written_times(
    format: &[u8],
    [real, user, system]: [f64; 3],
    numbers: &Numbers,
) -> Result<Bytes, u8> {
    let mut out = Vec::new();
    let mut bytes = format.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let digits = bytes.next_if(u8::is_ascii_digit);
        let digits = digits.map_or(3, |digit| usize::from(digit - b'0').min(3));
        let long = bytes.next_if_eq(&b'l').is_some();
        let time = match bytes.next() {
            Some(b'%') => {
                out.push(b'%');
                continue;
            }
            Some(b'P') => {
                let share = if real > 0.0 {
                    (user + system) / real * 100.0
                } else {
                    0.0
                };
                out.extend(&*numbers.localize(format!("{share:.2}").as_bytes(), false));
                continue;
            }
            Some(b'R') => real,
            Some(b'U') => user,
            Some(b'S') => system,
            Some(other) => return Err(other),
            None => return Err(b'%'),
        };
        // Both drop the digits that they do not show.
        let scale = 10_u64.pow(digits as u32);
        let whole = (time * scale as f64 + 1e-6) as u64;
        let (seconds, part) = (whole / scale, whole % scale);
        let part = if digits > 0 {
            format!(".{part:0digits$}")
        } else {
            String::new()
        };
        let (minutes, seconds) = if long {
            (format!("{}m", seconds / 60), seconds % 60)
        } else {
            (String::new(), seconds)
        };
        let seconds = numbers.text(&format!("{seconds}{part}"));
        let unit = if long { "s" } else { "" };
        out.extend(format!("{minutes}{seconds}{unit}").bytes());
    }
    Ok(out)
}
