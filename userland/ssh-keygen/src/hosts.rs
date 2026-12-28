//! The files of known hosts: which lines are about a host, and what becomes of them.
use crate::{beside, fatal, options::Options, print, shown, why, Exit, Result};
use bu_ssh::{
    key::title,
    known::{hashed, Line, Mark},
    log, own,
};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

/// A line of the file, without its end.
struct Row<'a> {
    at: usize,
    text: &'a [u8],
    /// None is for a line that has no key.
    own: Option<Line>,
}
struct Hosts {
    file: PathBuf,
    text: Vec<u8>,
    mode: u32,
    /// Nobody of ours changes the file while this is open.
    _lock: File,
}
impl Hosts {
    fn open(options: &Options) -> Result<Self> {
        let usual = || options.who.folder().join("known_hosts");
        let mut file = options.file.clone().unwrap_or_else(usual);
        let name = file.display().to_string();
        let stat = |error: io::Error| fatal(&format!("Cannot stat {name}: {}", why(&error)));
        let status = file.metadata().map_err(stat)?;
        // A name that is a link stays one, and the old lines go beside the file that it leads to.
        while let Ok(target) = fs::read_link(&file) {
            file.pop();
            file.push(target);
        }
        let mut text = Vec::new();
        let lock = own::locked(&file, File::options().read(true)).and_then(|mut lock| {
            lock.read_to_end(&mut text)?;
            Ok(lock)
        });
        let lock = lock.map_err(|error| fatal(&format!("ssh-keygen: {name}: {}", why(&error))))?;
        Ok(Self {
            text,
            mode: status.permissions().mode() & 0o7777,
            _lock: lock,
            file,
        })
    }
    fn rows(&self) -> impl Iterator<Item = Row<'_>> {
        let text = self.text.strip_suffix(b"\n").unwrap_or(&self.text);
        let lines = text.split(|b| *b == b'\n').enumerate();
        lines.map(|(at, text)| Row {
            at: at + 1,
            text,
            own: Line::listed(text),
        })
    }
    /// Whether each line is one that such a file has. Those that are not have been told.
    fn is_sound(&self, rows: &[Row]) -> bool {
        let mut sound = true;
        for row in rows {
            let text = row.text.trim_ascii();
            if row.own.is_none() && !text.is_empty() && !text.starts_with(b"#") {
                let (file, at) = (self.file.display(), row.at);
                log::error(&format!("{file}:{at}: invalid line"));
                sound = false;
            }
        }
        sound
    }
    /// Give the file another text. The one before gets another name.
    fn change(&self, lines: &[Vec<u8>]) -> Result<()> {
        let file = self.file.display();
        let old = beside(&self.file, ".old");
        let mut text = lines.join(&b"\n"[..]);
        if !lines.is_empty() {
            text.push(b'\n');
        }
        let done = own::replace(&self.file, &text, self.mode, || {
            // What others added in the meantime is in neither text.
            if fs::read(&self.file)? != self.text {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            match fs::remove_file(&old) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => fs::hard_link(&self.file, &old),
            }
        });
        done.map_err(|error| fatal(&format!("ssh-keygen: {file}: {}", why(&error))))
    }
    /// The lines that say the same without a name in them, one for each name. None is for a line
    /// that has to stay as it is.
    fn hidden(&self, row: &Row, salts: &mut Salts, loud: bool) -> Result<Option<Vec<Vec<u8>>>> {
        let Row { at, text, own } = row;
        let Some(own) = own else {
            return Ok(None);
        };
        if own.hosts.starts_with(b"|") {
            return Ok(None);
        }
        if own.hosts.iter().any(|b| b"*?!".contains(b)) {
            if loud {
                let (file, names) = (self.file.display(), shown(&own.hosts));
                log::error(&format!(
                    "{file}:{at}: ignoring host name with wildcard: {names}"
                ));
            }
            return Ok(None);
        }
        if own.mark != Mark::None {
            return Ok(None);
        }
        let rest = text.trim_ascii_start()[own.hosts.len()..].trim_ascii_start();
        let mut lines = Vec::new();
        for name in own.hosts.split(|b| *b == b',') {
            let name = hashed(&String::from_utf8_lossy(name), &salts.next()?);
            lines.push([name.as_bytes(), b" ", rest].concat());
        }
        Ok(Some(lines))
    }

    /// What is said once the file has its new text.
    fn told(&self) -> Result<()> {
        let file = self.file.display();
        print(&format!(
            "{file} updated.\nOriginal contents retained as {file}.old\n"
        ))
    }
}

/// Random salts, of which the system gives some at a time.
#[derive(Default)]
struct Salts(Vec<[u8; 20]>);
impl Salts {
    fn next(&mut self) -> Result<[u8; 20]> {
        if self.0.is_empty() {
            let some: [u8; 240] = bu_cipher::random().map_err(|error| fatal(&why(&error)))?;
            self.0.extend(some.as_chunks().0);
        }
        Ok(self.0.pop().expect("there are some"))
    }
}

pub fn find(options: &Options, host: &str) -> Result<()> {
    let hosts = Hosts::open(options)?;
    let mut salts = Salts::default();
    let mut found = false;
    let hash = options.hashes;
    for row in hosts.rows() {
        let Some(own) = row.own.as_ref().filter(|own| own.names(host)) else {
            continue;
        };
        if options.prints && own.key.is_empty() {
            continue;
        }
        found = true;
        if !options.quiet {
            let mark = match own.mark {
                Mark::None => "",
                Mark::Revoked => "REVOKED",
                Mark::Authority => "CA",
            };
            print(&format!("# Host {host} found: line {} {mark}\n", row.at))?;
        }
        if !options.prints {
            let lines = match hash {
                true => hosts.hidden(&row, &mut salts, false)?,
                false => None,
            };
            for line in lines.unwrap_or_else(|| vec![row.text.to_vec()]) {
                print(&format!("{}\n", shown(&line)))?;
            }
            continue;
        }
        let print = options.print.text(&own.key);
        let note = match shown(&own.comment) {
            note if note.is_empty() => note,
            note => format!(" {note}"),
        };
        crate::print(&format!("{host} {} {print}{note}\n", title(&own.key)))?;
        if options.loud {
            crate::print(&options.print.art(&own.key))?;
        }
    }
    found.then_some(()).ok_or(Exit(1))
}

pub fn remove(options: &Options, host: &str) -> Result<()> {
    let hosts = Hosts::open(options)?;
    let rows: Vec<_> = hosts.rows().collect();
    let mut kept = Vec::new();
    let mut found = false;
    for row in &rows {
        // A mark of the user is about more than the key that a host has today.
        let gone = |own: &Line| own.mark == Mark::None && own.names(host);
        if row.own.as_ref().is_some_and(gone) {
            print(&format!("# Host {host} found: line {}\n", row.at))?;
            found = true;
        } else {
            kept.push(row.text.to_vec());
        }
    }
    refuse(&hosts, &rows)?;
    if !found {
        let file = hosts.file.display();
        log::error(&format!("Host {} not found in {file}", log::shown(host)));
        return Ok(());
    }
    hosts.change(&kept)?;
    hosts.told()
}
/// A file with lines that nobody understands stays as it is.
fn refuse(hosts: &Hosts, rows: &[Row]) -> Result<()> {
    if hosts.is_sound(rows) {
        return Ok(());
    }
    let file = hosts.file.display();
    log::error(&format!("{file} is not a valid known_hosts file."));
    log::error("Not replacing existing known_hosts file because of errors");
    Err(Exit(1))
}

pub fn hash(options: &Options) -> Result<()> {
    let hosts = Hosts::open(options)?;
    let rows: Vec<_> = hosts.rows().collect();
    let mut salts = Salts::default();
    let mut lines = Vec::new();
    let mut names = false;
    for row in &rows {
        let hidden = hosts.hidden(row, &mut salts, true)?;
        names |= hidden.is_some();
        lines.extend(hidden.unwrap_or_else(|| vec![row.text.to_vec()]));
    }
    refuse(&hosts, &rows)?;
    hosts.change(&lines)?;
    hosts.told()?;
    if names {
        let file = hosts.file.display();
        log::error(&format!("WARNING: {file}.old contains unhashed entries"));
        log::error("Delete this file to ensure privacy of hostnames");
    }
    Ok(())
}
