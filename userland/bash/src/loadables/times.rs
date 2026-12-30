//! `sleep`, `strftime`, and `sync`.
use super::{fail, failed, line, options, stopped};
use bu_shell::loadable::{loadable, number, usage, Bytes, Flow, Loadable, Shell};
use bu_sys::{screen::poll_input, signal::SIGCHLD};
use std::{
    io,
    time::{Duration, Instant, SystemTime},
};

pub const SLEEP: Loadable = loadable(
    "sleep",
    sleep,
    "sleep seconds[.fraction]",
    "Wait.",
    "The time can also be made of several numbers, each with one of the letters s, m,\n\
     h, and d after it, for seconds, minutes, hours, and days. A signal with an action\n\
     ends the wait.\n\n\
     Exit status:\n\
     0, or not 0 if the time is wrong.\n",
)
.plain();

fn sleep(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "seconds[.fraction]";
    let words = match &args[1..] {
        [first, rest @ ..] if first == b"--" => rest,
        words => words,
    };
    let [word] = words else {
        return Ok(usage(shell, "sleep", LINE));
    };
    if word.is_empty() {
        return Ok(0);
    }
    if word.starts_with(b"-") {
        return Ok(usage(shell, "sleep", LINE));
    }
    let Some(time) = interval(word) else {
        return Ok(fail(shell, &[b"sleep: ", word, b": bad sleep interval"]));
    };
    if time.is_zero() {
        return Ok(0);
    }
    // One that is too far away never comes.
    let end = Instant::now().checked_add(time);
    // A signal that comes right before a wait does not end it, so that none is long.
    const LONGEST: Duration = Duration::from_secs(1);
    loop {
        if shell.traps.ending_work().is_some() {
            return Ok(stopped(shell));
        }
        // As in the original, the end of a child does not end this. The shell runs the action.
        if shell.traps.waiting().any(|number| number != SIGCHLD) {
            return Ok(0);
        }
        let left = end.map_or(LONGEST, |end| end.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Ok(0);
        }
        match poll_input(None, left.min(LONGEST)) {
            Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                return Ok(failed(shell, &[b"sleep"], &error));
            }
            _ => {}
        }
    }
}

/// The time of numbers with letters after them, such as `1m30.5s`.
fn interval(word: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(word).ok()?;
    let mut rest = text.strip_prefix('+').unwrap_or(text);
    if rest.is_empty() {
        return None;
    }
    let mut seconds = 0.;
    while !rest.is_empty() {
        let end = rest.find(|c: char| c != '.' && !c.is_ascii_digit());
        let (digits, after) = rest.split_at(end.unwrap_or(rest.len()));
        let number: f64 = match digits {
            "" => return None,
            "." => 0.,
            digits => digits.parse().ok()?,
        };
        let mut letters = after.chars();
        let unit = match letters.next() {
            None | Some('s') => 1.,
            Some('m') => 60.,
            Some('h') => 3600.,
            Some('d') => 86400.,
            Some(_) => return None,
        };
        seconds += number * unit;
        rest = letters.as_str();
    }
    Some(Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX))
}

pub const STRFTIME: Loadable = loadable(
    "strftime",
    strftime,
    "strftime format [seconds]",
    "Print a time.",
    "FORMAT is one of strftime(3), and SECONDS are those since the start of 1970, or\n\
     the time is now. TZ names the zone.\n\n\
     Exit status:\n\
     0, or not 0 without a FORMAT or if SECONDS is no number.\n",
);

fn strftime(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options!(shell, args, b"", "format [seconds]");
    let Some(format) = words.first() else {
        return Ok(usage(shell, "strftime", "format [seconds]"));
    };
    let seconds = match words.get(1) {
        Some(word) => {
            let Some(seconds) = number(word).filter(|&seconds| seconds >= 0) else {
                let reason: &[u8] = match &word[..] {
                    [b'0', b'x' | b'X', ..] => b": invalid hex number",
                    [b'0', b'0'..=b'9', ..] => b": invalid octal number",
                    _ => b": invalid number",
                };
                return Ok(fail(shell, &[b"strftime: ", word, reason]));
            };
            seconds
        }
        None => {
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            now.map_or(0, |now| now.as_secs().try_into().unwrap_or(i64::MAX))
        }
    };
    if shell.format_time(seconds, b"%Y").is_empty() {
        return Ok(fail(shell, &[b"strftime: ", &words[1], b": out of range"]));
    }
    let text = match &format[..] {
        // The shell has a format of its own for none.
        b"" => Vec::new(),
        format => shell.format_time(seconds, format),
    };
    line(shell, "strftime", &text)
}

pub const SYNC: Loadable = loadable(
    "sync",
    |_, _| {
        bu_sys::sync_storage();
        Ok(0)
    },
    "sync",
    "Have the system write to the disks what it keeps in memory.",
    "Exit status:\nAlways 0.\n",
)
.plain();
