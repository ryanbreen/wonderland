//! The file that keeps a history from one shell to the next. Several shells can use it at once.
use crate::history::Entry;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, SystemTime},
};

fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs() as i64)
}

/// The time in a line of the file such as `#1700000000`.
fn stamp(line: &[u8]) -> Option<i64> {
    let digits = line.strip_prefix(b"#")?;
    let known = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits)
        .ok()?
        .parse()
        .ok()
        .filter(|_| known)
}

/// The commands in the lines of a file. With `times`, those after a time are
/// one command, if the first line is one.
pub fn entries(lines: &[&[u8]], times: bool) -> Vec<Entry> {
    let whole = times && lines.first().is_some_and(|line| stamp(line).is_some());
    let mut out: Vec<Entry> = Vec::new();
    let mut time = None;
    let mut starts = true;
    for line in lines {
        if let Some(seconds) = stamp(line) {
            (time, starts) = (Some(seconds), true);
            continue;
        }
        match out.last_mut() {
            Some(entry) if whole && !starts => {
                entry.text.push(b'\n');
                entry.text.extend(*line);
            }
            _ if line.is_empty() => continue,
            _ => out.push(Entry::new(line, Some(time.take().unwrap_or_else(now)))),
        }
        starts = false;
    }
    out
}

pub fn lines(text: &[u8]) -> Vec<&[u8]> {
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split(|&b| b == b'\n').collect()
}

pub fn count_lines(text: &[u8]) -> usize {
    text.iter().filter(|&&b| b == b'\n').count()
}

/// How often a shell looks whether the file is free, and how long it waits
/// after each time.
const TRIES: usize = 50;
const WAIT: Duration = Duration::from_millis(10);

/// Keep other shells from changing the file as long as the result lives. One
/// that holds it for long, and a file system without locks, do not keep this
/// shell from its work.
fn hold(name: &Path) -> Option<File> {
    for _ in 0..TRIES {
        if !fs::metadata(name).ok()?.is_file() {
            return None;
        }
        let file = File::open(name).ok()?;
        match bu_sys::lock_exclusive(file.as_fd()) {
            Ok(()) => {
                // Another shell can have put a new file in its place.
                let place = |file: fs::Metadata| (file.dev(), file.ino());
                let now = fs::metadata(name).ok().map(place);
                if now == file.metadata().ok().map(place) {
                    return Some(file);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(WAIT),
            Err(_) => return None,
        }
    }
    None
}

/// Add text to the end of a file.
pub fn append(name: &Path, text: &[u8]) -> io::Result<()> {
    let _held = hold(name);
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(name);
    file?.write_all(text)
}

/// Replace the text of a file. Whoever reads it meanwhile, and a failure,
/// find the old text.
pub fn replace(name: &Path, text: &[u8], mode: Option<u32>) -> io::Result<()> {
    let name = fs::canonicalize(name).unwrap_or_else(|_| name.into());
    let old = fs::metadata(&name).ok();
    let own = old
        .as_ref()
        .is_none_or(|old| old.uid() == bu_sys::user_ids().1);
    let mode = mode.or(old.as_ref().map(|old| old.mode() & 0o7777));
    if own
        && old
            .as_ref()
            .is_none_or(|old| old.is_file() && old.nlink() == 1)
    {
        let mut new = name.clone().into_os_string();
        new.push(format!("-{:05}.tmp", std::process::id()));
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new);
        if let Ok(mut file) = made {
            let mode = fs::Permissions::from_mode(mode.unwrap_or(0o600));
            let done = file
                .write_all(text)
                .and_then(|()| file.set_permissions(mode))
                .and_then(|()| fs::rename(&new, &name));
            if done.is_err() {
                // Nothing else is there to do about it.
                let _ = fs::remove_file(&new);
            }
            return done;
        }
    }
    fs::write(&name, text)
}

/// Keep only the last commands of a file, with their times. A line that starts with a NUL goes on
/// with the command before it, as bsh writes them.
pub fn shorten(name: &Path, most: usize) -> io::Result<()> {
    if !fs::metadata(name)?.is_file() {
        return Ok(());
    }
    let _held = hold(name);
    let text = fs::read(name)?;
    let all = lines(&text);
    let goes_on = |line: &[u8]| line.starts_with(b"\0");
    let begins = |line: &&&[u8]| stamp(line).is_none() && !goes_on(line);
    let commands = || all.iter().filter(begins).count();
    if commands() <= most {
        return Ok(());
    }
    let mut left = most;
    let mut start = all.len();
    while start > 0 {
        let is_time = stamp(all[start - 1]).is_some();
        if !is_time {
            if left == 0 {
                break;
            }
            left -= usize::from(!goes_on(all[start - 1]));
        } else if start == all.len() {
            break;
        }
        start -= 1;
    }
    let mut kept = all[start..].join(&b'\n');
    if !kept.is_empty() {
        kept.push(b'\n');
    }
    replace(name, &kept, None)
}

#[cfg(test)]
mod tests {
    use super::{append, shorten};
    use std::{fs, thread};

    #[test]
    fn a_command_of_several_lines_stays_whole() {
        let name = std::env::temp_dir().join(format!("history-lines-{}", std::process::id()));
        let kept = |most| {
            fs::write(&name, "a\n\0b\n\0c\nd\ne\n\0f\n").unwrap();
            shorten(&name, most).unwrap();
            fs::read_to_string(&name).unwrap()
        };
        assert_eq!(kept(3), "a\n\0b\n\0c\nd\ne\n\0f\n");
        assert_eq!(kept(2), "d\ne\n\0f\n");
        assert_eq!(kept(1), "e\n\0f\n");
        fs::remove_file(&name).unwrap();
    }

    #[test]
    fn shells_that_shorten_the_file_at_once_lose_no_line() {
        const LINES: usize = 100;
        let name = std::env::temp_dir().join(format!("history-{}", std::process::id()));
        fs::write(&name, "old\n".repeat(4 * LINES)).unwrap();
        thread::scope(|scope| {
            for shell in 0..4 {
                let name = &name;
                scope.spawn(move || {
                    for line in 0..LINES {
                        append(name, format!("{shell} {line}\n").as_bytes()).unwrap();
                        shorten(name, 4 * LINES).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&name).unwrap();
        fs::remove_file(&name).unwrap();
        assert_eq!(text.lines().count(), 4 * LINES);
        assert!(!text.contains("old"));
    }
}
