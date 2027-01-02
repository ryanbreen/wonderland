//! What make itself writes: messages, and the lines of recipes. With -O they go to the job that
//! they belong to, and come out with its output.
use bu_messages::{tr, Message};
use crate::text::seen;
use crate::{
    tree::{remove, Maker},
    Make, Place,
};
use std::{
    cell::{Cell, RefCell},
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    rc::Rc,
    sync::OnceLock,
    time::SystemTime,
};

/// The files that hold the output of a job until it is done.
pub struct Held {
    pub out: File,
    /// Its own file for errors, if these go elsewhere.
    pub err: Option<File>,
}
impl Held {
    /// New files that have no name any more.
    pub fn new() -> io::Result<Self> {
        let out = nameless()?;
        let same = match (bu_sys::shell::duplicate_number(1), bu_sys::shell::duplicate_number(2)) {
            (Ok(out), Ok(err)) => {
                let (out, err) = (File::from(out).metadata()?, File::from(err).metadata()?);
                (out.dev(), out.ino(), out.rdev()) == (err.dev(), err.ino(), err.rdev())
            }
            _ => true,
        };
        Ok(Self { out, err: if same { None } else { Some(nameless()?) } })
    }

    pub fn is_empty(&self) -> bool {
        let empty = |file: &File| file.metadata().is_ok_and(|data| data.len() == 0);
        empty(&self.out) && self.err.as_ref().is_none_or(empty)
    }
}

/// The directory for temporary files, once it is chosen.
static DIRECTORY: OnceLock<OsString> = OnceLock::new();

pub fn directory() -> &'static OsStr {
    DIRECTORY.get().map_or(OsStr::new("/tmp"), |name| name)
}

/// Take the first directory for temporary files that is one. What there is to say about the others.
pub fn choose_directory() -> Vec<Message> {
    let mut texts = Vec::new();
    for variable in ["MAKE_TMPDIR", "TMPDIR"] {
        let Some(name) = std::env::var_os(variable).filter(|name| !name.is_empty()) else { continue };
        let reason = match std::fs::metadata(&name) {
            Ok(data) if data.is_dir() => {
                let _ = DIRECTORY.set(name);
                return texts;
            }
            Ok(_) => tr!("not a directory"),
            Err(error) => crate::functions::reason_of(&error),
        };
        texts.push(tr!("%s value %s: %s", variable, seen(name.as_bytes()), reason));
    }
    if !texts.is_empty() {
        texts.push(tr!("using default temporary directory '%s'", "/tmp"));
    }
    texts
}

/// Make a file in the directory for temporary ones. Its name is one that nobody has yet.
fn new_file(start: &str) -> io::Result<(File, Vec<u8>)> {
    let directory = directory();
    let mut last = io::ErrorKind::AlreadyExists.into();
    for turn in 0..100 {
        let mixed = (crate::tree::now() as u64 ^ (turn << 40)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 24;
        let name = std::path::Path::new(directory).join(format!("{start}{}x{mixed:x}", std::process::id()));
        let mut options = File::options();
        options.read(true).append(true).create_new(true).mode(0o600);
        match options.open(&name) {
            Ok(file) => return Ok((file, name.into_os_string().into_vec())),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

fn nameless() -> io::Result<File> {
    let (file, name) = new_file("GmO")?;
    remove(&name, Maker::Make)?;
    Ok(file)
}

/// Keep the makefile from standard input in a file, and return its name. One that the run before
/// this one has kept already comes with the time that it had there.
pub fn input_file(text: &[u8], time: Option<SystemTime>) -> io::Result<Vec<u8>> {
    let (mut file, name) = new_file("Gm")?;
    let kept = file.write_all(text).and_then(|()| time.map_or(Ok(()), |time| file.set_modified(time)));
    if let Err(error) = kept {
        let _ = remove(&name, Maker::Make);
        return Err(error);
    }
    Ok(name)
}

/// Take the name from the file that holds the makefile from standard input, and keep it open for
/// the next run of this process. So no name is passed on, and that run removes only what it makes.
pub fn pass_input(name: &[u8]) -> io::Result<File> {
    let file = File::open(crate::tree::path(name))?;
    remove(name, Maker::Make)?;
    bu_sys::launch::inherit(file.as_raw_fd(), false)?;
    Ok(file)
}

/// The file that the run before this one has kept open, from `PROCESS:NUMBER`. Anything else is
/// not from there, and is left alone: a file that still has a name, too.
pub fn passed_input(value: &[u8]) -> Option<File> {
    let (process, number) = std::str::from_utf8(value).ok()?.split_once(':')?;
    let number = number.parse::<i32>().ok().filter(|&number| number > 2)?;
    if process.parse() != Ok(std::process::id()) {
        return None;
    }
    let file = File::from(bu_sys::shell::duplicate_number(number).ok()?);
    let data = file.metadata().ok()?;
    if !data.is_file() || data.nlink() != 0 {
        return None;
    }
    bu_sys::shell::close(number);
    Some(file)
}

/// The file whose lock says which make may write now.
pub fn new_mutex() -> Option<Vec<u8>> {
    new_file("Gm").ok().map(|(_, name)| name)
}

/// Standard output with its buffer. It is written before anything else can write there.
#[derive(Default)]
pub struct Out {
    buffer: RefCell<Vec<u8>>,
    trouble: RefCell<Option<io::Error>>,
    pub held: RefCell<Option<Rc<Held>>>,
    /// The line that names the directory, which goes in front of the first output.
    pub first: RefCell<Option<Message>>,
    /// Whether that line was written.
    pub entered: Cell<bool>,
}
impl Out {
    pub fn write(&self, bytes: &[u8]) {
        if self.held.borrow().is_none() {
            self.enter();
        }
        self.write_aside(bytes);
    }

    /// Write what does not count as output, so that the directory is not named for it.
    pub fn write_aside(&self, bytes: &[u8]) {
        if let Some(held) = &*self.held.borrow() {
            let _ = (&held.out).write_all(bytes);
            return;
        }
        let mut buffer = self.buffer.borrow_mut();
        buffer.extend_from_slice(bytes);
        if buffer.len() > 1 << 15 {
            drop(buffer);
            self.flush();
        }
    }

    /// Name the directory if that is still to be done.
    pub fn enter(&self) {
        if let Some(line) = self.first.take() {
            self.entered.set(true);
            self.buffer.borrow_mut().extend_from_slice(&line);
        }
    }

    pub fn flush(&self) {
        let mut buffer = self.buffer.borrow_mut();
        if buffer.is_empty() {
            return;
        }
        let mut to = bu_sys::stdout();
        if let Err(error) = to.write_all(&buffer).and_then(|()| to.flush()) {
            self.trouble.borrow_mut().get_or_insert(error);
        }
        buffer.clear();
    }

    pub fn error(&self, bytes: &[u8]) {
        if let Some(held) = &*self.held.borrow() {
            let _ = held.err.as_ref().unwrap_or(&held.out).write_all(bytes);
            return;
        }
        self.enter();
        self.flush();
        let _ = bu_sys::messages().write_all(bytes);
    }

    /// The first failed write of the output.
    pub fn take_trouble(&self) -> Option<io::Error> {
        self.trouble.borrow_mut().take()
    }

    /// Write out what a job left in its files.
    pub fn release(&self, held: &Held) {
        let copy = |mut file: &File, to: &mut dyn Write| -> io::Result<()> {
            file.seek(SeekFrom::Start(0))?;
            // It can be long, so it goes through a buffer of one size.
            let mut part = vec![0; 1 << 16];
            loop {
                let length = file.read(&mut part)?;
                if length == 0 {
                    break;
                }
                to.write_all(&part[..length])?;
            }
            to.flush()?;
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0)).map(drop)
        };
        let some = |file: &File| file.metadata().is_ok_and(|data| data.len() > 0);
        if some(&held.out) || held.err.as_ref().is_some_and(some) {
            self.enter();
        }
        self.flush();
        if let Err(error) = copy(&held.out, &mut bu_sys::stdout()) {
            self.trouble.borrow_mut().get_or_insert(error);
        }
        if let Some(err) = &held.err {
            let _ = copy(err, &mut bu_sys::messages());
        }
    }
}

impl Make {
    /// `make: TEXT` on standard error.
    pub fn say(&self, text: &[u8]) {
        self.out.error(&[self.prefix.as_bytes(), text, b"\n"].concat());
    }

    /// `make: TEXT` on standard output.
    pub fn tell(&self, text: &[u8]) {
        self.out.write(&[self.prefix.as_bytes(), text, b"\n"].concat());
    }

    /// The same with a place in a makefile in front, if there is one.
    pub fn say_at(&self, place: Option<&Place>, text: &[u8]) {
        match place.filter(|place| !place.file.is_empty() && *place.file != *b"<builtin>") {
            Some(place) if place.line == 0 => self.out.error(&[&place.file[..], b": ", text, b"\n"].concat()),
            Some(place) => {
                let line = format!(":{}: ", place.line);
                self.out.error(&[&place.file[..], line.as_bytes(), text, b"\n"].concat());
            }
            None => self.say(text),
        }
    }

    pub fn say_here(&self, text: &[u8]) {
        self.say_at(self.place.as_ref(), text);
    }

    /// A line for -d, as deep as its target is.
    pub fn debug<T: AsRef<[u8]>>(&self, depth: u32, kind: char, text: impl FnOnce() -> T) {
        let debug = &self.options.debug;
        let wanted = match kind {
            'b' => debug.basic,
            'v' => debug.verbose,
            'i' => debug.implicit,
            _ => debug.jobs,
        };
        if wanted {
            let mut line = vec![b' '; depth as usize];
            line.extend_from_slice(text().as_ref());
            line.push(b'\n');
            self.out.write_aside(&line);
        }
    }
}
