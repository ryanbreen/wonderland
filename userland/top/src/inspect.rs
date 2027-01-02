//! top(1) §4a Y and §6b: files and commands to look at for one process.
use super::{
    line::{Line, Look},
    window::{HEAD, SUMMARY},
    Options,
};
use bu_diag::file_error;
use bu_proc::Proc;
use bu_screen::Key;
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    process::{Command, Stdio},
};

/// What there is to look at with no entry in the settings file.
const ENTRIES: [&[u8]; 3] = [
    b"file\tStatus\t/proc/%d/status",
    b"file\tMappings\t/proc/%d/maps",
    b"file\tI/O\t/proc/%d/io",
];
/// The cells that a line moves for Left and Right.
const STOP: usize = 8;
/// The rows above the text.
const ABOVE: usize = 4;

struct Text {
    lines: Vec<Vec<u8>>,
    size: usize,
}
pub(super) struct Inspect {
    pub pid: u32,
    index: usize,
    text: Option<Text>,
    /// `=` shows where the text is from.
    source: bool,
    row: usize,
    column: usize,
    pub search: Vec<u8>,
}
/// A key that is not for the text itself.
pub(super) enum Ask {
    Nothing,
    End,
    Locate,
    Again,
}

/// How a byte that has no shape is shown, a tab included.
fn visible(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (c, bytes) in bu_locale::units(raw) {
        match bytes {
            [b @ (0..=31 | 127)] => out.extend([b'^', b ^ 64]),
            [b @ 128..=255] => out.extend(format!("<{b:02X}>").bytes()),
            _ if c.is_control() => {
                out.extend(bytes.iter().flat_map(|b| format!("<{b:02X}>").into_bytes()))
            }
            _ => out.extend(bytes),
        }
    }
    out
}

// File and pipe entries are opened only after explicit selection.
fn read(root: &Proc, pid: u32, entry: &[u8], o: &Options) -> io::Result<Vec<u8>> {
    let mut fields = entry.splitn(3, |&b| b == b'\t');
    let kind = fields.next();
    let mut raw = fields.nth(1).ok_or(io::ErrorKind::InvalidInput)?;
    let mut bytes = Vec::new();
    while let Some(i) = raw.windows(2).position(|s| s == b"%d") {
        bytes.extend(&raw[..i]);
        bytes.extend(pid.to_string().bytes());
        raw = &raw[i + 2..];
    }
    bytes.extend(raw);
    if kind == Some(b"pipe") {
        if o.secure || o.readonly {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(OsStr::from_bytes(&bytes))
            .stdin(Stdio::null());
        // top(1) §6b: Ctrl-C ends the pipe, leaving its output in Inspect.
        // A caught action resets on exec, whereas SIG_IGN would also
        // disable Ctrl-C in the shell. Restore the terminal handler on error too.
        #[cfg(target_os = "breenix")]
        let out = {
            use bu_sys::signal::{sigaction, Sigaction, SIGINT};
            let mut saved = Sigaction::default();
            sigaction(SIGINT, Some(&Sigaction::counted()), Some(&mut saved))
                .map_err(|e| io::Error::other(bu_sys::errno_name(&e)))?;
            let result = command.output();
            sigaction(SIGINT, Some(&saved), None)
                .map_err(|e| io::Error::other(bu_sys::errno_name(&e)))?;
            result?
        };
        #[cfg(not(target_os = "breenix"))]
        let out = command.output()?;
        return Ok([out.stdout, out.stderr].concat());
    }
    if let Some(name) = bytes.strip_prefix(b"/proc/") {
        return root.read(OsStr::from_bytes(name));
    }
    if o.readonly {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::read(OsStr::from_bytes(&bytes))
}

fn entries(o: &Options) -> Vec<&[u8]> {
    let own = o.entries.iter().map(Vec::as_slice).filter(|entry| {
        matches!(part(entry, 0), b"file" | b"pipe")
            && !part(entry, 1).is_empty()
            && !part(entry, 2).is_empty()
    });
    let own = own.collect::<Vec<_>>();
    if own.is_empty() {
        ENTRIES.to_vec()
    } else {
        own
    }
}
fn part(entry: &[u8], n: usize) -> &[u8] {
    entry.splitn(3, |&b| b == b'\t').nth(n).unwrap_or_default()
}

fn find(raw: &[u8], text: &[u8]) -> Option<usize> {
    (!text.is_empty())
        .then(|| raw.windows(text.len()).position(|s| s == text))
        .flatten()
}
fn digits(n: usize) -> usize {
    n.to_string().len()
}

impl Inspect {
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            index: 0,
            text: None,
            source: false,
            row: 0,
            column: 0,
            search: Vec::new(),
        }
    }
    fn open(&mut self, root: &Proc, o: &Options) {
        let entry = entries(o)[self.index];
        let bytes = read(root, self.pid, entry, o)
            .unwrap_or_else(|e| format!("Selection failed with: {}", file_error(&e)).into());
        let mut lines: Vec<_> = bytes.split(|&b| b == b'\n').map(visible).collect();
        if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        self.text = Some(Text {
            lines,
            size: bytes.len(),
        });
        self.row = 0;
        self.column = 0;
        self.source = false;
        self.search.clear();
    }
    pub fn key(&mut self, key: &Key, root: &Proc, o: &Options, height: usize) -> Ask {
        let page = height.saturating_sub(ABOVE).max(1);
        let Some(text) = &self.text else {
            match key {
                Key::Right => self.index = (self.index + 1).min(entries(o).len() - 1),
                Key::Left => self.index = self.index.saturating_sub(1),
                Key::Enter => self.open(root, o),
                Key::Byte(b'q') | Key::Escape => return Ask::End,
                _ => (),
            }
            return Ask::Nothing;
        };
        let last = text.lines.len() - 1;
        // The next key only puts the row back that the entry is on.
        if std::mem::take(&mut self.source) {
            return Ask::Nothing;
        }
        match key {
            Key::Byte(b'q') | Key::Escape => return Ask::End,
            Key::Enter => self.text = None,
            Key::Byte(b'=') => self.source = true,
            Key::Byte(b'/' | b'L') => return Ask::Locate,
            Key::Byte(b'n' | b'&') => return Ask::Again,
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(last),
            Key::PageUp | Key::Byte(b'b') => self.row = self.row.saturating_sub(page),
            Key::PageDown | Key::Byte(b' ') => self.row = (self.row + page).min(last),
            Key::Left => self.column = self.column.saturating_sub(STOP),
            Key::Right => self.column += STOP,
            Key::Home | Key::Byte(b'g') => (self.row, self.column) = (0, 0),
            Key::End | Key::Byte(b'G') => {
                (self.row, self.column) = ((last + 1).saturating_sub(page), 0);
            }
            _ => (),
        }
        Ask::Nothing
    }
    /// Bring the next string to the corner of the text. If there is none, tell whether
    /// one is in the corner now.
    pub fn locate(&mut self) -> Result<(), bool> {
        let Some(text) = self.text.as_ref().filter(|_| !self.search.is_empty()) else {
            return Ok(());
        };
        let mut here = false;
        for (at, line) in text.lines.iter().enumerate().skip(self.row) {
            let mut rest = line.as_slice();
            for (column, (_, unit)) in bu_locale::units(line).enumerate() {
                let corner = (self.row, self.column);
                if (at, column) >= corner && rest.starts_with(&self.search) {
                    if (at, column) > corner {
                        (self.row, self.column) = (at, column);
                        return Ok(());
                    }
                    here = true;
                }
                rest = &rest[unit.len()..];
            }
        }
        Err(here)
    }
    /// The rows, and the one for a prompt or a message.
    pub fn screen(
        &self,
        o: &Options,
        name: &[u8],
        height: usize,
        width: usize,
    ) -> (Vec<Vec<u8>>, usize) {
        let plain = Look::default();
        let strong = o.plain_strong();
        let picked = o.reversed(SUMMARY);
        let bar = o.reversed(HEAD);
        let entries = entries(o);
        let entry = entries[self.index];
        let row = |parts: &[(Look, &[u8])]| {
            let mut line = Line::new(width);
            for &(look, text) in parts {
                line.put(look, text);
            }
            line
        };
        let pid = self.pid.to_string();
        let Some(text) = &self.text else {
            let mut names = row(&[(strong, b"Options"), (plain, b": ")]);
            for (i, entry) in entries.iter().enumerate() {
                let look = if i == self.index { picked } else { plain };
                names.put(look, [b" ", &visible(part(entry, 1))[..], b" "].concat());
            }
            let lines = vec![
                row(&[
                    (strong, b"Inspection"),
                    (plain, b" Pause at: pid "),
                    (picked, pid.as_bytes()),
                    (plain, b", running "),
                    (picked, name),
                ])
                .done(),
                row(&[
                    (plain, b"Left and Right choose, "),
                    (strong, b"Enter"),
                    (plain, b" opens, and "),
                    (strong, b"q"),
                    (plain, b" or "),
                    (strong, b"Esc"),
                    (plain, b" goes back"),
                ])
                .done(),
                names.done(),
                Line::new(width).fill(bar).done(),
            ];
            return (lines, ABOVE - 1);
        };
        let looking: &[u8] = if self.search.is_empty() {
            b" N/A "
        } else {
            &self.search
        };
        let status = if self.source {
            [part(entry, 0), b": ", part(entry, 2)].concat()
        } else {
            let (count, last) = (text.lines.len(), self.column + width);
            let numbers = format!(
                ": {:lines$}-{count} lines, {:columns$}-{last} columns, {} bytes read",
                self.row + 1,
                self.column + 1,
                text.size,
                lines = digits(count),
                columns = digits(last),
            );
            [part(entry, 1), numbers.as_bytes()].concat()
        };
        let mut lines = vec![
            row(&[
                (strong, b"Inspection"),
                (plain, b" View at pid: "),
                (plain, pid.as_bytes()),
                (plain, b", running "),
                (plain, name),
                (plain, b".  Locating: "),
                (picked, &visible(looking)),
            ])
            .done(),
            row(&[
                (plain, b"The keys that scroll move the text, "),
                (strong, b"L"),
                (plain, b" and "),
                (strong, b"&"),
                (plain, b" find a string"),
            ])
            .done(),
            row(&[
                (strong, b"Enter"),
                (plain, b" goes to the options, and "),
                (strong, b"q"),
                (plain, b" or "),
                (strong, b"Esc"),
                (plain, b" to the tasks"),
            ])
            .done(),
            row(&[(bar, &visible(&status))]).fill(bar).done(),
        ];
        for text in text
            .lines
            .iter()
            .skip(self.row)
            .take(height - ABOVE.min(height))
        {
            let start = bu_locale::units(text)
                .take(self.column)
                .map(|(_, b)| b.len())
                .sum::<usize>();
            let mut line = Line::new(width);
            let mut rest = &text[start..];
            while let Some(at) = find(rest, &self.search) {
                let end = at + self.search.len();
                line.put(plain, &rest[..at]).put(picked, &rest[at..end]);
                rest = &rest[end..];
            }
            lines.push(line.put(plain, rest).done());
        }
        (lines, ABOVE - 1)
    }
}
