//! What a job writes into a box: lines that come at their own time, and the messages of a gauge.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::PathBuf,
    sync::mpsc::{sync_channel, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// The lines of an input. They are read beside the box, so that it goes on listening to keys.
pub struct Feed(Receiver<Vec<u8>>);

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// With its line feed, unless it is the last one without it.
    Is(Vec<u8>),
    NotYet,
    Over,
}

/// How many lines a box takes before it looks for a key again.
pub const AT_ONCE: usize = 1000;

impl Feed {
    pub fn new(input: impl Read + Send + 'static) -> Self {
        let (send, lines) = sync_channel(64);
        std::thread::spawn(move || {
            let mut input = BufReader::new(input);
            loop {
                let mut line = Vec::new();
                // A line without an end does not fill the memory.
                match input.by_ref().take(1 << 16).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Self(lines)
    }

    pub fn line(&self, wait: Duration) -> Line {
        match self.0.recv_timeout(wait) {
            Ok(line) => Line::Is(line),
            Err(RecvTimeoutError::Timeout) => Line::NotYet,
            Err(RecvTimeoutError::Disconnected) => Line::Over,
        }
    }
}

/// The most bytes that a box takes from a file. One without an end does not fill the memory.
pub const MOST: usize = 64 << 20;

fn within(bytes: usize) -> io::Result<()> {
    match bytes > MOST {
        true => Err(io::Error::other("larger than 64 MiB")),
        false => Ok(()),
    }
}

/// All that an input says, up to `MOST`.
pub fn whole(input: impl Read) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    input.take(MOST as u64 + 1).read_to_end(&mut text)?;
    within(text.len()).map(|()| text)
}

/// A file that is opened and read beside the box. A pipe that says nothing yet does not keep
/// the keys waiting.
pub struct Load {
    parts: Receiver<io::Result<Vec<u8>>>,
    text: Vec<u8>,
}

impl Load {
    pub fn new(name: PathBuf) -> Self {
        let (send, parts) = sync_channel(64);
        std::thread::spawn(move || {
            let read = || -> io::Result<()> {
                let mut file = File::open(name)?;
                let mut all = 0;
                loop {
                    let mut part = Vec::with_capacity(1 << 16);
                    file.by_ref().take(1 << 16).read_to_end(&mut part)?;
                    all += part.len();
                    within(all)?;
                    if part.is_empty() || send.send(Ok(part)).is_err() {
                        return Ok(());
                    }
                }
            };
            if let Err(e) = read() {
                let _ = send.send(Err(e));
            }
        });
        Self {
            parts,
            text: Vec::new(),
        }
    }

    /// What the file says, or None if it goes on for longer than this.
    pub fn text(&mut self, wait: Duration) -> io::Result<Option<Vec<u8>>> {
        let start = Instant::now();
        loop {
            match self
                .parts
                .recv_timeout(wait.saturating_sub(start.elapsed()))
            {
                Ok(part) => self.text.extend(part?),
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    return Ok(Some(std::mem::take(&mut self.text)))
                }
            }
            if start.elapsed() >= wait {
                return Ok(None);
            }
        }
    }
}

/// What the lines of a gauge say. A number is a percentage. Between two lines of XXX stand a
/// percentage and a new text.
#[derive(Default)]
pub struct Report(Option<Vec<Vec<u8>>>);

/// A new percentage, a new text, or both.
pub type News = (Option<usize>, Option<Vec<u8>>);

impl Report {
    pub fn take(&mut self, line: &[u8]) -> News {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        match &mut self.0 {
            None if line == b"XXX" => self.0 = Some(Vec::new()),
            None => return (percent(line), None),
            Some(_) if line == b"XXX" => {
                let parts = self.0.take().unwrap_or_default();
                if let Some((first, text)) = parts.split_first() {
                    let text = (!text.is_empty()).then(|| text.join(&b'\n'));
                    return (percent(first), text);
                }
            }
            // A text that never ends is no text for a box.
            Some(parts) if parts.len() < 1000 => parts.push(line.to_vec()),
            Some(_) => {}
        }
        (None, None)
    }
}

/// As in the references, what is no percentage is a job that is over.
fn percent(line: &[u8]) -> Option<usize> {
    let number = std::str::from_utf8(line).ok()?.trim().parse::<i64>().ok()?;
    Some(usize::try_from(number).map_or(100, |n| n.min(100)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gauge_has_numbers_and_messages() {
        let mut report = Report::default();
        let mut say = |line: &str| report.take(line.as_bytes());
        assert_eq!(say("7\n"), (Some(7), None));
        assert_eq!(say("-5\n"), (Some(100), None));
        assert_eq!(say("x\n"), (None, None));
        for line in ["XXX\n", "40\n", "New\n", "text\n"] {
            assert_eq!(say(line), (None, None));
        }
        assert_eq!(say("XXX\n"), (Some(40), Some(b"New\ntext".to_vec())));
        assert_eq!(say("50"), (Some(50), None));
    }

    #[test]
    fn a_file_has_a_limit() {
        let wait = Duration::from_secs(60);
        assert!(Load::new("/dev/zero".into()).text(wait).is_err());
        assert!(whole(io::repeat(0)).is_err());
        assert_eq!(whole(&b"a\nb"[..]).ok(), Some(b"a\nb".to_vec()));
        let none = Load::new("/dev/null".into()).text(wait);
        assert_eq!(none.ok(), Some(Some(Vec::new())));
    }

    #[test]
    fn a_feed_ends() {
        let feed = Feed::new(&b"a\nb"[..]);
        let wait = Duration::from_secs(60);
        assert_eq!(feed.line(wait), Line::Is(b"a\n".to_vec()));
        assert_eq!(feed.line(wait), Line::Is(b"b".to_vec()));
        assert_eq!(feed.line(wait), Line::Over);
    }
}
