//! less(1) LESSHISTFILE: the searches and the shell commands of earlier
//! sessions, and the marks with --save-marks. Read anew when it is saved, so
//! that sessions that run at the same time keep each other's lines.
use super::{names, options::Options, secure::Feature};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
};

const FIRST: &[u8] = b".less-history-file:";

/// A mark as the file keeps it: the letter, the line of the screen that the
/// place belongs to, the byte, and the full name of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub letter: u8,
    pub line: isize,
    pub byte: usize,
    pub file: Vec<u8>,
}

#[derive(Default)]
pub struct History {
    path: Option<PathBuf>,
    pub search: Vec<Vec<u8>>,
    pub shell: Vec<Vec<u8>>,
    /// What this session added.
    new_search: Vec<Vec<u8>>,
    new_shell: Vec<Vec<u8>>,
    pub marks: Vec<Mark>,
}

/// The parts of a history file.
#[derive(Default)]
struct Parts {
    search: Vec<Vec<u8>>,
    shell: Vec<Vec<u8>>,
    marks: Vec<Vec<u8>>,
}
impl Parts {
    /// Nothing if a file is there that is no history, or that cannot be read.
    /// It must not be replaced.
    fn read(path: &Path) -> Option<Self> {
        let mut parts = Self::default();
        let text = match fs::metadata(path) {
            Ok(meta) if meta.is_file() => fs::read(path).ok()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(parts),
            _ => return None,
        };
        if text.is_empty() {
            return Some(parts);
        }
        let mut lines = text.split(|&c| c == b'\n');
        if lines.next() != Some(FIRST) {
            return None;
        }
        let mut section = b"".as_slice();
        for line in lines {
            match (line.first(), section) {
                (Some(b'.'), _) => section = line,
                (Some(b'"'), b".search") => parts.search.push(line[1..].to_vec()),
                (Some(b'"'), b".shell") => parts.shell.push(line[1..].to_vec()),
                (Some(b'm'), b".mark") => parts.marks.push(line.to_vec()),
                _ => (),
            }
        }
        Some(parts)
    }
}

impl Mark {
    fn read(line: &[u8]) -> Option<Self> {
        let mut fields = line.splitn(5, |&c| c == b' ').skip(1);
        let (letter, row, byte, file) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        let [letter] = letter else { return None };
        Some(Self {
            letter: *letter,
            line: std::str::from_utf8(row).ok()?.parse().ok()?,
            byte: std::str::from_utf8(byte).ok()?.parse().ok()?,
            file: file.to_vec(),
        })
    }
    fn write(&self) -> Vec<u8> {
        let place = format!(" {} {} ", self.line, self.byte);
        [
            b"m ",
            [self.letter].as_slice(),
            place.as_bytes(),
            &self.file,
        ]
        .concat()
    }
}

/// Where the history is: the variable's file, or the first one of the usual
/// places that is there, or the first place that can hold one.
fn place(opt: &Options) -> Option<PathBuf> {
    if opt.closed.has(Feature::History) {
        return None;
    }
    if let Some(name) = opt.env("LESSHISTFILE") {
        let none = name == "-" || name == "/dev/null" || name.is_empty();
        return (!none).then(|| name.into());
    }
    let var = |name: &str| opt.env(name).filter(|value| !value.is_empty());
    let home = var("HOME").map(PathBuf::from);
    let mut files = Vec::new();
    if let Some(folder) = var("XDG_STATE_HOME") {
        files.push((PathBuf::from(folder).join("lesshst"), true));
    }
    if let Some(home) = &home {
        files.push((home.join(".local/state/lesshst"), true));
    }
    // An older place, which gets no new file.
    if let Some(folder) = var("XDG_DATA_HOME") {
        files.push((PathBuf::from(folder).join("lesshst"), false));
    }
    if let Some(home) = &home {
        files.push((home.join(".lesshst"), true));
    }
    let there = files.iter().position(|(path, _)| path.is_file());
    let at = there.or_else(|| {
        let folder = |path: &Path| path.parent().is_some_and(Path::is_dir);
        files.iter().position(|(path, new)| *new && folder(path))
    })?;
    Some(files.swap_remove(at).0)
}

fn push(list: &mut Vec<Vec<u8>>, new: &mut Vec<Vec<u8>>, line: &[u8], single: bool) {
    // A line break would end the entry in the file.
    if line.is_empty() || line.contains(&b'\n') || list.last().is_some_and(|last| last == line) {
        return;
    }
    if single {
        list.retain(|old| old != line);
        new.retain(|old| old != line);
    }
    list.push(line.to_vec());
    new.push(line.to_vec());
}

impl History {
    pub fn open(opt: &Options) -> Self {
        let path = place(opt);
        let parts = path.as_deref().and_then(Parts::read).unwrap_or_default();
        Self {
            path,
            search: parts.search,
            shell: parts.shell,
            marks: parts
                .marks
                .iter()
                .filter_map(|line| Mark::read(line))
                .collect(),
            ..Self::default()
        }
    }

    pub fn add_search(&mut self, line: &[u8], opt: &Options) {
        push(
            &mut self.search,
            &mut self.new_search,
            line,
            opt.no_duplicates,
        )
    }
    pub fn add_shell(&mut self, line: &[u8], opt: &Options) {
        push(
            &mut self.shell,
            &mut self.new_shell,
            line,
            opt.no_duplicates,
        )
    }

    /// Write the file again with what is new, if it can be written.
    pub fn save(&self, opt: &Options, marks: &[Mark]) {
        let new = !self.new_search.is_empty() || !self.new_shell.is_empty() || opt.save_marks;
        if let Some(path) = self.path.as_ref().filter(|_| new) {
            let _ = self.write(path, opt, marks);
        }
    }

    fn write(&self, path: &Path, opt: &Options, marks: &[Mark]) -> io::Result<()> {
        // A link stays a link, and nothing but a history is replaced.
        let path = names::target(path);
        let Some(mut parts) = Parts::read(&path) else {
            return Ok(());
        };
        let size = opt.env("LESSHISTSIZE").and_then(|s| s.into_string().ok());
        let size = size.and_then(|s| s.trim().parse().ok()).filter(|&n| n > 0);
        let most: usize = size.unwrap_or(100);
        parts.search.extend(self.new_search.iter().cloned());
        parts.shell.extend(self.new_shell.iter().cloned());

        let mut text = [FIRST, b"\n"].concat();
        for (name, lines) in [(".search\n", parts.search), (".shell\n", parts.shell)] {
            if !lines.is_empty() {
                text.extend(name.as_bytes());
            }
            for line in &lines[lines.len().saturating_sub(most)..] {
                text.extend([b"\"", line.as_slice(), b"\n"].concat());
            }
        }
        // Without --save-marks the marks of other sessions stay.
        let marks = if opt.save_marks {
            // A line break in a name would start a line of its own.
            let whole = marks.iter().filter(|mark| !mark.file.contains(&b'\n'));
            whole.map(Mark::write).collect()
        } else {
            parts.marks
        };
        if !marks.is_empty() {
            text.extend(b".mark\n");
        }
        for line in marks {
            text.extend([line.as_slice(), b"\n"].concat());
        }
        replace(&path, &text)
    }
}

/// Write a file that only its owner can read, in one step.
fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned().into_vec();
    name.extend(format!(".{}", std::process::id()).bytes());
    let new = Path::new(std::ffi::OsStr::from_bytes(&name));
    let mut options = OpenOptions::new();
    let mut file: File = options.write(true).create_new(true).mode(0o600).open(new)?;
    let done = file.write_all(text).and_then(|()| fs::rename(new, path));
    if done.is_err() {
        let _ = fs::remove_file(new);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_a_history_is_replaced() {
        let folder = std::env::temp_dir().join(format!("less-history-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let opt = Options::default();
        let save = |name: &str, text: Option<&str>| {
            let path = folder.join(name);
            if let Some(text) = text {
                fs::write(&path, text).unwrap();
            }
            let mut history = History {
                path: Some(path.clone()),
                ..History::default()
            };
            history.add_search(b"new", &opt);
            history.save(&opt, &[]);
            fs::read_to_string(path).unwrap()
        };
        let new = ".less-history-file:\n.search\n\"new\n";
        assert_eq!(save("missing", None), new);
        assert_eq!(save("empty", Some("")), new);
        assert_eq!(save("history", Some(".less-history-file:\n")), new);
        assert_eq!(save("letter", Some("Dear reader\n")), "Dear reader\n");
        symlink("later", folder.join("link")).unwrap();
        assert_eq!(save("link", None), new);
        assert_eq!(
            fs::read_link(folder.join("link")).unwrap(),
            Path::new("later")
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_is_there_once() {
        let mut history = History::default();
        let opt = Options {
            no_duplicates: true,
            ..Options::default()
        };
        for line in [b"alpha".as_slice(), b"beta", b"alpha"] {
            history.add_search(line, &opt);
        }
        assert_eq!(history.search, [b"beta".as_slice(), b"alpha"]);
        assert_eq!(history.new_search, history.search);
    }
}
