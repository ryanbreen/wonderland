//! The commands that move files, and the lists of the server's files.
use crate::{
    client::{complain, say, time, told, Args, Client, Kind},
    input::{broken, Input, Watch},
    names,
};
use bu_sys::Entry;
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    net::TcpStream,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, UNIX_EPOCH},
};

/// Bytes that a copy holds at a time.
const CHUNK: usize = 128 * 1024;
/// How long a list of names can be that a server gives.
const NAMES: u64 = 64 << 20;

/// The name of a file here.
struct Local {
    name: Vec<u8>,
    /// It is a word of this command as the user typed it, so `-` and `|COMMAND`
    /// are no files. A name that a pattern found, or that ftp made of another
    /// one, is a file whatever it is, because others can choose that.
    typed: bool,
}
impl Local {
    fn typed(name: &[u8]) -> Self {
        Self {
            name: name.to_vec(),
            typed: true,
        }
    }
    fn made(name: Vec<u8>) -> Self {
        Self { name, typed: false }
    }
    fn is_file(&self) -> bool {
        !self.typed || self.name != b"-" && !self.name.starts_with(b"|")
    }
}

/// Where the bytes go here.
enum Place {
    Screen,
    Command(Vec<u8>),
    File(Vec<u8>, Start),
    /// The first name with a number after it that no file has.
    Unique(Vec<u8>, Start),
}
#[derive(Clone, Copy)]
enum Start {
    New,
    /// In a file that is there. What it has after this place stays until new
    /// bytes replace it, or until the transfer is complete.
    At(u64),
    End,
    /// The server chose the name, so take no device, link, or place outside of
    /// this folder.
    Chosen,
}
impl Place {
    fn named(local: &Local, start: Start) -> Self {
        match &local.name[..] {
            name if local.is_file() => Self::File(name.to_vec(), start),
            [b'|', command @ ..] => Self::Command(command.to_vec()),
            _ => Self::Screen,
        }
    }
    /// What messages call it.
    fn name(&self) -> Vec<u8> {
        match self {
            Self::Screen => b"-".to_vec(),
            Self::Command(command) => [b"|", &command[..]].concat(),
            Self::File(name, _) | Self::Unique(name, _) => name.clone(),
        }
    }
    fn open(&self) -> io::Result<Sink> {
        Ok(match self {
            Self::Screen => Sink::Screen,
            Self::Command(command) => Sink::Command(shell(command).stdin(Stdio::piped()).spawn()?),
            Self::File(name, start) => Sink::File(create(name, *start, false)?),
            Self::Unique(name, start) => Sink::File(unique(name, *start)?),
        })
    }
}
/// Make the first file of these names that is not there. Another program can
/// take a name at any moment, so only the one that this call makes is free.
fn unique(name: &[u8], start: Start) -> io::Result<File> {
    for name in names::numbered(name) {
        match create(&name, start, true) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
    Err(io::Error::other("can't find unique file name"))
}
/// Open a file to write. `new` wants one that is not there yet.
fn create(name: &[u8], start: Start, new: bool) -> io::Result<File> {
    let name = OsStr::from_bytes(name);
    match start {
        Start::New if new => File::create_new(name),
        Start::New => File::create(name),
        Start::End => File::options().append(true).create(true).open(name),
        Start::At(place) => {
            let mut file = File::options().write(true).open(name)?;
            file.seek(SeekFrom::Start(place))?;
            Ok(file)
        }
        Start::Chosen => chosen(Path::new(name), new),
    }
}
/// Take away what an old file has after the new bytes.
fn cut(file: &mut File) -> io::Result<()> {
    if file.metadata()?.is_file() {
        let end = file.stream_position()?;
        file.set_len(end)?;
    }
    Ok(())
}
/// Go from folder to folder, and follow no link on the way.
fn chosen(name: &Path, new: bool) -> io::Result<File> {
    let mut folder: Option<File> = None;
    let parts = name.components().filter(|part| *part != Component::CurDir);
    let mut parts = parts.peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        let entry = Entry {
            parent: folder.as_ref(),
            name: Path::new(part),
        };
        if parts.peek().is_some() {
            folder = Some(entry.pin_directory_nofollow()?);
            continue;
        }
        if !new {
            match entry.open_write_nofollow() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Ok(file) => {
                    let data = file.metadata()?;
                    if !data.is_file() || data.nlink() != 1 {
                        break;
                    }
                    file.set_len(0)?;
                    return Ok(file);
                }
                Err(e) => return Err(e),
            }
        }
        return entry.create_new(0o666);
    }
    Err(io::Error::other(
        "not a safe place for a name from the server",
    ))
}
fn shell(text: &[u8]) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(OsStr::from_bytes(text));
    command
}

enum Sink {
    Screen,
    Command(Child),
    File(File),
}
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Screen => io::stdout().write(bytes),
            Self::Command(child) => child.stdin.as_mut().unwrap().write(bytes),
            Self::File(file) => file.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Screen => bu_sys::stdout().flush(),
            _ => Ok(()),
        }
    }
}

/// The bytes of a file to send.
enum Source<'a> {
    Input(&'a mut Input),
    Command(Child),
    File(File),
}
impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Input(input) => input.read(buf),
            Self::Command(child) => child.stdout.as_mut().unwrap().read(buf),
            Self::File(file) => file.read(buf),
        }
    }
}

/// One side of a copy, which an interruption ends. It counts the bytes and
/// shows a mark for each block of them.
struct Side<T> {
    inner: T,
    watch: Watch,
    count: u64,
    /// The size of a block, if marks show.
    block: Option<u64>,
    failed: bool,
}
impl<T> Side<T> {
    fn new(inner: T, watch: Watch, block: Option<u64>) -> Self {
        Self {
            inner,
            watch,
            count: 0,
            block,
            failed: false,
        }
    }
    fn result(&mut self, result: io::Result<usize>) -> io::Result<usize> {
        // A copy goes on after `Interrupted`, so the user's key needs another
        // error.
        if self.watch.check().is_err() {
            return Err(io::Error::other("interrupted"));
        }
        match &result {
            Ok(count) => {
                let old = self.count;
                self.count += *count as u64;
                if let Some(block) = self.block {
                    self.mark(self.count / block - old / block)?;
                }
            }
            Err(e) => self.failed |= e.kind() != io::ErrorKind::Interrupted,
        }
        result
    }
    fn mark(&self, count: u64) -> io::Result<()> {
        if count == 0 {
            return Ok(());
        }
        let mut out = io::stdout();
        out.write_all(&b"#".repeat(count as usize))?;
        out.flush()
    }
    /// The mark for the rest, and the end of the line.
    fn finish(&self) -> io::Result<()> {
        if self.block.is_some() && self.count > 0 {
            self.mark(1)?;
            writeln!(bu_sys::stdout())?;
        }
        Ok(())
    }
}
impl<T: Read> Read for Side<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.watch
            .check()
            .map_err(|_| io::Error::other("interrupted"))?;
        let result = self.inner.read(buf);
        self.result(result)
    }
}
impl<T: Write> Write for Side<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.watch
            .check()
            .map_err(|_| io::Error::other("interrupted"))?;
        let result = self.inner.write(bytes);
        self.result(result)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
fn copy(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    let mut buf = vec![0; CHUNK];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return to.flush(),
            Ok(count) => to.write_all(&buf[..count])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Copy with the ends of lines of the network. A carriage return stays as it is,
/// without the zero byte of RFC 854, because servers would store that.
fn text(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    let mut buf = vec![0; CHUNK];
    let mut out = Vec::with_capacity(CHUNK + CHUNK / 8);
    loop {
        let count = match from.read(&mut buf) {
            Ok(0) => return to.flush(),
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        out.clear();
        for line in buf[..count].split_inclusive(|b| *b == b'\n') {
            match line.strip_suffix(b"\n") {
                Some(line) => out.extend([line, b"\r\n"].concat()),
                None => out.extend(line),
            }
        }
        to.write_all(&out)?;
    }
}

/// Refuse a place to start that would leave a hole before it.
fn inside(place: u64, data: &Metadata) -> io::Result<()> {
    if data.is_file() && data.len() < place {
        let text = format!("offset {place} is after the end of the file");
        return Err(io::Error::other(text));
    }
    Ok(())
}

fn no(answer: &Option<Vec<u8>>) -> bool {
    match answer {
        Some(text) => matches!(text.first(), Some(b'n' | b'N')),
        None => true,
    }
}

/// The seconds from 1970 to a time in UTC.
fn seconds([year, month, day, hour, minute, second]: [u64; 6]) -> i64 {
    let [year, month, day, hour, minute, second] =
        [year, month, day, hour, minute, second].map(|field| field as i64);
    // March begins the year here, so that a leap day ends one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days =
        365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 719_469;
    ((days * 24 + hour) * 60 + minute) * 60 + second
}

fn report(time: Duration, bytes: u64, verb: &str) -> io::Result<()> {
    if bytes == 0 {
        return Ok(());
    }
    let time = time.as_secs_f64().max(0.000_001);
    let rate = bytes as f64 / time;
    let (rate, unit) = match rate {
        r if r >= 1_048_576.0 => (r / 1_048_576.0, "Mbytes"),
        r if r >= 1024.0 => (r / 1024.0, "kbytes"),
        r => (r, "bytes"),
    };
    writeln!(
        io::stdout(),
        "{bytes} bytes {verb} in {time:.4} seconds ({rate:.4} {unit}/s)"
    )
}

impl Client {
    /// The files here that a word stands for, which is one at least.
    fn here(&self, word: &[u8]) -> Vec<Local> {
        let typed = Local::typed(word);
        if !self.set.glob || !typed.is_file() {
            return vec![typed];
        }
        let names = names::local(word).into_iter();
        names.map(Local::made).collect()
    }
    fn first(&self, word: &[u8]) -> Local {
        self.here(word).swap_remove(0)
    }
    fn tell_names(&self, local: &[u8], remote: &[u8]) -> io::Result<()> {
        if self.set.verbose {
            say(&[b"local: ", local, b" remote: ", remote].concat())?;
        }
        Ok(())
    }

    /// Start a transfer. Nothing means that the server refused it.
    fn begin(
        &mut self,
        verb: &[u8],
        remote: Option<&[u8]>,
        offset: u64,
        what: &str,
    ) -> io::Result<Option<TcpStream>> {
        let over_v4 = self.set.extended;
        let session = &mut self.link()?.session;
        let result = session.begin(verb, remote, offset);
        self.set.extended = over_v4 && session.extended;
        match result {
            Ok(Some(stream)) => {
                self.trace(&stream);
                Ok(Some(stream))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(self.stop(what)),
            result => result,
        }
    }
    /// Stop a transfer after an interruption. The result is its error.
    fn stop(&mut self, what: &str) -> io::Error {
        let mut stop = || {
            writeln!(bu_sys::stdout())?;
            let session = &mut self.link()?.session;
            if session.is_pending() {
                writeln!(
                    io::stdout(),
                    "{what} aborted\nwaiting for remote to finish abort"
                )?;
                session.abort()?;
            }
            Ok(())
        };
        match stop() {
            Ok(()) => broken(),
            Err(error) => error,
        }
    }

    /// Bring a file here, or a list.
    fn receive(
        &mut self,
        verb: &[u8],
        remote: Option<&[u8]>,
        place: Place,
        offset: u64,
        kind: Kind,
    ) -> io::Result<()> {
        self.settle(kind)?;
        let watch = Watch::new();
        let Some(stream) = self.begin(verb, remote, offset, "receive")? else {
            return Ok(());
        };
        let label = [b"local: ", &place.name()[..]].concat();
        let resumes = matches!(place, Place::File(_, Start::At(_)));
        let mut sink = match place.open() {
            Ok(sink) => sink,
            Err(error) => {
                complain(&label, &error);
                drop(stream);
                self.link()?.session.abort()?;
                return Err(told());
            }
        };
        let start = Instant::now();
        let marks = self.set.marks && !matches!(sink, Sink::Screen);
        let mut from = Side::new(stream, watch, marks.then_some(self.set.block));
        let result = bu_sys::unbroken(|| {
            let mut to = Side::new(&mut sink, watch, None);
            // Only a file can keep the carriage returns.
            match kind == Kind::Ascii && (self.set.strip || verb != b"RETR") {
                true => bu_ftp::ascii(&mut from, &mut to, false).map(|_| ()),
                false => copy(&mut from, &mut to),
            }
        })?;
        let time = start.elapsed();
        let (count, net) = (from.count, from.failed);
        from.finish()?;
        drop(from);
        if watch.check().is_err() {
            let error = self.stop("receive");
            end(&mut sink);
            return Err(error);
        }
        end(&mut sink);
        if let Err(error) = &result {
            complain(if net { b"data connection" } else { &label }, error);
        }
        let reply = self.link()?.session.end()?;
        result.map_err(|_| told())?;
        if let (true, b'2', Sink::File(file)) = (resumes, reply[0], &mut sink) {
            cut(file).map_err(|error| {
                complain(&label, &error);
                told()
            })?;
        }
        if self.set.verbose && matches!(verb, b"RETR") {
            report(time, count, "received")?;
        }
        Ok(())
    }

    /// Take a file to the server.
    fn send(&mut self, verb: &[u8], local: &Local, remote: &[u8], names: bool) -> io::Result<()> {
        if names {
            self.tell_names(&local.name, remote)?;
        }
        // It is for this file, also if that is not there.
        let offset = std::mem::take(&mut self.set.restart);
        let label = [b"local: ", &local.name[..]].concat();
        let failed = |error: io::Error| {
            complain(&label, &error);
            told()
        };
        let source = match &local.name[..] {
            name if local.is_file() => {
                let path = OsStr::from_bytes(name);
                // Do not open a device or wait for a pipe.
                if !std::fs::metadata(path).map_err(failed)?.is_file() {
                    say(&[name, b": not a plain file."].concat())?;
                    return Err(told());
                }
                let mut file = File::open(path).map_err(failed)?;
                inside(offset, &file.metadata()?).map_err(failed)?;
                file.seek(SeekFrom::Start(offset)).map_err(failed)?;
                Some(Source::File(file))
            }
            [b'|', command @ ..] => {
                let mut command = shell(command);
                let child = command.stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
                Some(Source::Command(child.map_err(failed)?))
            }
            _ => None,
        };
        self.settle(self.set.kind)?;
        let watch = Watch::new();
        let Some(stream) = self.begin(verb, Some(remote), offset, "send")? else {
            return Ok(());
        };
        let start = Instant::now();
        let mut to = Side::new(stream, watch, self.set.marks.then_some(self.set.block));
        let mut source = source.unwrap_or(Source::Input(&mut self.input));
        let mut from = Side::new(&mut source, watch, None);
        let result = match self.set.kind {
            Kind::Ascii => text(&mut from, &mut to),
            _ => copy(&mut from, &mut to),
        };
        let time = start.elapsed();
        let count = to.count;
        to.finish()?;
        let net = to.failed;
        drop(to);
        if let Source::Command(mut child) = source {
            drop(child.stdout.take());
            let _ = child.wait();
        }
        if watch.check().is_err() {
            return Err(self.stop("send"));
        }
        if let Err(error) = &result {
            complain(if net { b"data connection" } else { &label }, error);
        }
        self.link()?.session.end()?;
        result.map_err(|_| told())?;
        if self.set.verbose {
            report(time, count, "sent")?;
        }
        Ok(())
    }

    pub fn get(&mut self, name: &str, args: &mut Args) -> io::Result<()> {
        let usage = match name {
            "recv" => "get",
            name => name,
        };
        let usage = format!("{usage} remote-file [ local-file ]");
        let none = args.words.len() < 2;
        if !self.need(args, 1, "remote-file", &usage)?
            || none
                && matches!(name, "get" | "recv")
                && !self.need(args, 2, "local-file", &usage)?
        {
            return Ok(());
        }
        let remote = args.words[1].clone();
        let (local, typed) = match args.get(2) {
            Some(typed) => (self.first(typed), typed),
            None => (Local::made(self.set.changes.arriving(&remote)), &remote[..]),
        };
        let names = args.words.len() < 3 && local.name != typed;
        if self.proxied {
            return self.relay(b"RETR", &remote, &local.name);
        }
        let mut start = match std::mem::take(&mut self.set.restart) {
            0 => Start::New,
            place => Start::At(place),
        };
        let label = [b"local: ", &local.name[..]].concat();
        let data = std::fs::metadata(OsStr::from_bytes(&local.name));
        if name == "reget" {
            let data = data.map_err(|error| {
                complain(&label, &error);
                told()
            })?;
            start = Start::At(data.len());
        } else if let (Start::At(place), Ok(data)) = (start, &data) {
            inside(place, data).map_err(|error| {
                complain(&label, &error);
                told()
            })?;
        } else if let ("newer", Ok(data)) = (name, data) {
            let reply = self.quietly(b"MDTM", Some(&remote))?;
            let Some(theirs) = time(&reply).map(seconds) else {
                return say(&reply);
            };
            let ours = data.modified()?.duration_since(UNIX_EPOCH);
            if ours.map_or(0, |time| time.as_secs() as i64) >= theirs {
                let text = [
                    b"Local file \"",
                    &local.name[..],
                    b"\" is newer than remote file \"",
                    &remote,
                    b"\"",
                ];
                return say(&text.concat());
            }
        }
        self.fetch(&remote, &local, start, names)
    }
    /// Get one file. `names` shows both names.
    fn fetch(&mut self, remote: &[u8], local: &Local, start: Start, names: bool) -> io::Result<()> {
        if names {
            self.tell_names(&local.name, remote)?;
        }
        let place = match (self.set.runique, Place::named(local, start)) {
            (true, Place::File(name, Start::New | Start::Chosen)) => {
                // Without one, do not even ask the server.
                if !names::numbered(&name).any(|name| names::is_free(&name)) {
                    return writeln!(bu_sys::stdout(), "runique: can't find unique file name.");
                }
                Place::Unique(name, start)
            }
            (_, place) => place,
        };
        let offset = match start {
            Start::At(place) => place,
            _ => 0,
        };
        self.receive(b"RETR", Some(remote), place, offset, self.set.kind)
    }
    pub fn put(&mut self, verb: &[u8], args: &mut Args) -> io::Result<()> {
        let usage = if verb == b"APPE" { "append" } else { "put" };
        let usage = format!("{usage} local-file remote-file");
        let none = args.words.len() < 2;
        if !self.need(args, 1, "local-file", &usage)?
            || none && !self.need(args, 2, "remote-file", &usage)?
        {
            return Ok(());
        }
        let typed = &args.words[1];
        let local = self.first(typed);
        let remote = match args.get(2) {
            Some(remote) => remote.to_vec(),
            None => self.set.changes.leaving(&local.name),
        };
        if self.proxied {
            return self.relay(verb, &local.name, &remote);
        }
        let names = local.name != *typed || args.words.len() < 3 && remote != local.name;
        self.send(verb, &local, &remote, names)
    }

    /// Whether the user wants a list in this file.
    fn agrees(&mut self, local: &Local) -> io::Result<bool> {
        if !self.set.ask || !local.is_file() {
            return Ok(true);
        }
        let question = [b"output to local-file: ", &local.name[..], b"? "].concat();
        Ok(!no(&self.input.ask(&question)?))
    }
    pub fn list(&mut self, verb: &[u8], name: &str, args: &Args) -> io::Result<()> {
        if args.words.len() > 3 {
            let text = format!("usage: {name} remote-directory local-file");
            return say(text.as_bytes());
        }
        let local = args
            .get(2)
            .map_or_else(|| Local::typed(b"-"), |name| self.first(name));
        if !self.agrees(&local)? {
            return Ok(());
        }
        let place = Place::named(&local, Start::New);
        self.receive(verb, args.get(1), place, 0, Kind::Ascii)
    }
    pub fn lists(&mut self, verb: &[u8], name: &str, args: &mut Args) -> io::Result<()> {
        let usage = format!("{name} remote-files local-file");
        if args.words.len() < 2 && !self.need(args, 1, "remote-files", &usage)?
            || !self.need(args, 2, "local-file", &usage)?
        {
            return Ok(());
        }
        let local = self.first(args.words.last().unwrap());
        if !self.agrees(&local)? {
            return Ok(());
        }
        let folders = args.words.len() - 1;
        for (at, folder) in args.words[1..folders].iter().enumerate() {
            let start = if at == 0 { Start::New } else { Start::End };
            let place = Place::named(&local, start);
            let result = self.receive(verb, Some(folder), place, 0, Kind::Ascii);
            self.resume(name, result, at + 2 < folders)?;
        }
        Ok(())
    }

    /// After an interruption, ask whether the command goes on with the other
    /// files. An error that the user knows does not end it.
    fn resume(&mut self, name: &str, result: io::Result<()>, more: bool) -> io::Result<()> {
        let watch = Watch::new();
        match result {
            Err(e) if e.kind() == io::ErrorKind::Interrupted && more => {
                let question = format!("Continue with {name}? ");
                if no(&self.input.ask(question.as_bytes())?) {
                    return Err(broken());
                }
                self.watch = Watch::new();
                Ok(())
            }
            Err(e)
                if self
                    .main
                    .as_ref()
                    .is_some_and(|link| link.session.is_lost()) =>
            {
                Err(e)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            Err(e) => {
                let text = bu_diag::file_error(&e);
                if !text.is_empty() {
                    bu_sys::eprintln!("ftp: {text}");
                }
                watch.check()
            }
            Ok(()) => Ok(()),
        }
    }

    /// The home on the server that `~` or `~NAME` stands for. Only the server knows it, so
    /// this goes there and comes back. The path has no slash at its end, so that of the root
    /// is empty.
    fn home(&mut self, user: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let Some(here) = names::quoted(&self.quietly(b"PWD", None)?) else {
            return Ok(None);
        };
        if self.quietly(b"CWD", Some(user))?[0] != b'2' {
            return Ok(None);
        }
        let home = names::quoted(&self.quietly(b"PWD", None)?);
        let back = self.command(b"CWD", Some(&here));
        if !back.as_ref().is_ok_and(|reply| reply[0] == b'2') {
            // Each relative name, also one of a later command, would mean a file of the home.
            self.leave();
            back?;
            let here = String::from_utf8_lossy(&here).escape_debug().to_string();
            let text = format!("cannot go back to {here} on the server, so the connection ends");
            return Err(io::Error::other(text));
        }
        Ok(home.map(|mut home| {
            let end = home.iter().rposition(|b| *b != b'/').map_or(0, |at| at + 1);
            home.truncate(end);
            home
        }))
    }
    /// The names that patterns stand for on the server, each with the one that the file gets
    /// here. `sure` leaves out those that could be of another file.
    fn remote(&mut self, patterns: &[Vec<u8>], sure: bool) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let same = |name: Vec<u8>| (name.clone(), name);
        if !self.set.glob {
            return Ok(patterns.iter().cloned().map(same).collect());
        }
        let verbose = std::mem::replace(&mut self.set.verbose, false);
        let mut lists = || {
            let mut names = Vec::new();
            for pattern in patterns {
                self.settle(Kind::Ascii)?;
                let watch = Watch::new();
                let Some(stream) = self.begin(b"NLST", Some(pattern), 0, "receive")? else {
                    continue;
                };
                let mut list = Vec::new();
                let from = Side::new(stream.take(NAMES), watch, None);
                let result = bu_ftp::ascii(from, &mut list, false);
                if watch.check().is_err() {
                    return Err(self.stop("receive"));
                }
                let reply = self.link()?.session.end()?;
                if result? == NAMES {
                    return Err(io::Error::other("the list of names is too long"));
                }
                // The last name could be the start of another one.
                if reply[0] != b'2' && !list.is_empty() {
                    complain(
                        pattern,
                        &io::Error::other("the list of names is not complete"),
                    );
                    continue;
                }
                let lines = list.split(|b| *b == b'\n').filter(|name| !name.is_empty());
                let alone = lines.clone().count() == 1;
                // A server that puts a home in the place of `~` answers with whole paths.
                let user = names::tilde(pattern).filter(|_| list.starts_with(b"/"));
                let home = match user {
                    Some(user) => self.home(user)?.map(|home| {
                        let whole = [&home, &pattern[user.len()..]].concat();
                        let whole = if whole.is_empty() {
                            b"/".to_vec()
                        } else {
                            whole
                        };
                        (home, whole)
                    }),
                    None => None,
                };
                let wanted = home.as_ref().map_or(pattern, |(_, whole)| whole);
                for name in lines {
                    match names::listed(wanted, name, alone) {
                        Some(found) if found.sure || !sure => {
                            let below = home.as_ref().and_then(|(home, _)| {
                                let below = found.path.strip_prefix(&home[..])?;
                                let start = below.iter().position(|b| *b != b'/')?;
                                (start > 0).then(|| &below[start..])
                            });
                            let here = below.unwrap_or(&found.path).to_vec();
                            names.push((found.path, here));
                        }
                        Some(_) => {
                            let text = "not certain which file this is, so none is deleted";
                            complain(name, &io::Error::other(text));
                        }
                        None => {
                            let pattern = String::from_utf8_lossy(pattern);
                            let text = format!("not a name that {pattern} stands for");
                            complain(name, &io::Error::other(text));
                        }
                    }
                }
            }
            Ok(names)
        };
        let names = lists();
        self.set.verbose = verbose;
        names
    }
    /// `mget`, `mput`, and `mdelete`.
    pub fn several(&mut self, name: &str, args: &mut Args) -> io::Result<()> {
        let kind = if name == "mput" { "local" } else { "remote" };
        if !self.need(
            args,
            1,
            &format!("{kind}-files"),
            &format!("{name} {kind}-files"),
        )? {
            return Ok(());
        }
        let patterns = &args.words[1..];
        // The server whose files these are. With `proxy`, the first one has
        // those that `mget` takes to the second one.
        let swap = self.proxied && name == "mget";
        let files: Vec<_> = match name {
            "mput" if !self.proxied => {
                let files = patterns.iter().flat_map(|word| self.here(word));
                files.map(|file| (file.name.clone(), file)).collect()
            }
            _ => {
                if swap {
                    std::mem::swap(&mut self.main, &mut self.other);
                }
                let files = self.remote(patterns, name == "mdelete");
                if swap {
                    std::mem::swap(&mut self.main, &mut self.other);
                }
                let names = files?.into_iter();
                names
                    .map(|(name, here)| (name, Local::made(here)))
                    .collect()
            }
        };
        for (at, (file, local)) in files.iter().enumerate() {
            let result = self.one(name, file, local);
            self.resume(name, result, at + 1 < files.len())?;
        }
        Ok(())
    }
    /// One file of them, by its name where it is and its name here.
    fn one(&mut self, name: &str, file: &[u8], local: &Local) -> io::Result<()> {
        if self.set.ask {
            let question = [name.as_bytes(), b" ", file, b"? "].concat();
            if no(&self.input.ask(&question)?) {
                return Ok(());
            }
        }
        match name {
            "mdelete" => self.command(b"DELE", Some(file)).map(|_| ()),
            "mget" => {
                let local = Local::made(self.set.changes.arriving(&local.name));
                if self.proxied {
                    return self.relay(b"RETR", file, &local.name);
                }
                let names = !self.set.ask || local.name != file;
                self.fetch(file, &local, Start::Chosen, names)
            }
            _ => {
                let verb: &[u8] = if self.set.sunique { b"STOU" } else { b"STOR" };
                let remote = self.set.changes.leaving(file);
                if self.proxied {
                    return self.relay(verb, file, &remote);
                }
                let names = !self.set.ask || remote != file;
                self.send(verb, local, &remote, names)
            }
        }
    }

    /// Give a server the type for a transfer to the other one.
    fn agree(&mut self) -> io::Result<()> {
        let kind = self.set.kind;
        match self.link()?.sent == Some(kind) {
            true => Ok(()),
            false => self.choose(kind),
        }
    }
    /// Let one server send a file to the other one. `RETR` takes it from the
    /// first server to the second, and another verb takes it back.
    fn relay(&mut self, verb: &[u8], from: &[u8], to: &[u8]) -> io::Result<()> {
        let back = verb != b"RETR";
        let store = match (back, self.set.sunique) {
            (true, _) => verb,
            (false, true) => b"STOU",
            (false, false) => b"STOR",
        };
        self.set.restart = 0;
        self.agree()?;
        // The second server waits, and the first one connects.
        let Some(address) = self.link()?.session.wait_for_server()? else {
            return Err(io::Error::other("the second server has no PASV"));
        };
        std::mem::swap(&mut self.main, &mut self.other);
        let result = self.cross(store, back, from, to, address.as_bytes());
        std::mem::swap(&mut self.main, &mut self.other);
        if result? {
            self.tell_names(if back { from } else { to }, if back { to } else { from })?;
        }
        Ok(())
    }
    /// The second half of `relay`, with the first server as the main one. The
    /// result tells whether a file went over.
    fn cross(
        &mut self,
        store: &[u8],
        back: bool,
        from: &[u8],
        to: &[u8],
        address: &[u8],
    ) -> io::Result<bool> {
        self.agree()?;
        if self.command(b"PORT", Some(address))?[0] != b'2' {
            return Ok(false);
        }
        let (verb, name) = if back {
            (store, to)
        } else {
            (b"RETR".as_slice(), from)
        };
        if self.command(verb, Some(name))?[0] != b'1' {
            return Ok(false);
        }
        let (verb, name) = if back {
            (b"RETR".as_slice(), from)
        } else {
            (store, to)
        };
        std::mem::swap(&mut self.main, &mut self.other);
        let started = self.command(verb, Some(name));
        let second = match &started {
            Ok(reply) if reply[0] == b'1' => self.link()?.session.end(),
            _ => Err(told()),
        };
        std::mem::swap(&mut self.main, &mut self.other);
        // Without the other half, the first server has nobody to talk to.
        let first = match &second {
            Ok(_) => self.link()?.session.end().map(|_| ()),
            Err(_) => self.link()?.session.abort(),
        };
        started?;
        second.and(first)?;
        Ok(true)
    }
}

/// Close what the bytes went to, and wait for a command to end.
fn end(sink: &mut Sink) {
    if let Sink::Command(child) = sink {
        drop(child.stdin.take());
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn names_from_a_server_stay_below_this_folder() {
        let root = std::env::temp_dir().join(format!("ftp-chosen-{}", std::process::id()));
        fs::create_dir_all(root.join("in/sub")).unwrap();
        fs::create_dir_all(root.join("out")).unwrap();
        for file in ["in/sub/a", "out/a", "in/two"] {
            fs::write(root.join(file), "old").unwrap();
        }
        fs::hard_link(root.join("in/two"), root.join("in/both")).unwrap();
        std::os::unix::fs::symlink("../out", root.join("in/link")).unwrap();
        std::os::unix::fs::symlink("../out/a", root.join("in/file")).unwrap();
        std::env::set_current_dir(root.join("in")).unwrap();
        let open = |name: &str, new| chosen(Path::new(name), new);
        for name in ["link/a", "link/b", "file", "two", "../out/a", "none/a", "."] {
            assert!(open(name, false).is_err(), "{name}");
        }
        assert!(open(root.join("out/a").to_str().unwrap(), false).is_err());
        assert_eq!(fs::read("../out/a").unwrap(), b"old");
        assert!(!root.join("out/b").exists());

        open("./sub/a", false).unwrap().write_all(b"n").unwrap();
        assert_eq!(fs::read("sub/a").unwrap(), b"n");
        let mut file = unique(b"sub/a", Start::Chosen).unwrap();
        file.write_all(b"1").unwrap();
        unique(b"sub/a", Start::New).unwrap();
        assert_eq!(fs::read("sub/a.1").unwrap(), b"1");
        assert!(root.join("in/sub/a.2").exists());

        fs::write("whole", "0123456789").unwrap();
        let mut file = create(b"whole", Start::At(2), false).unwrap();
        file.write_all(b"ab").unwrap();
        assert_eq!(fs::read("whole").unwrap(), b"01ab456789");
        cut(&mut file).unwrap();
        assert_eq!(fs::read("whole").unwrap(), b"01ab");

        // Only a word that the user typed can be a command.
        fs::write("|touch ran", "").unwrap();
        fs::write("-", "").unwrap();
        let client = Client::new(Input::new().unwrap());
        assert!(client.here(b"|*")[0].typed && client.here(b"-")[0].typed);
        for pattern in ["?touch*", "[-]", "{-,x}"] {
            assert!(client.here(pattern.as_bytes()).iter().all(Local::is_file));
        }
        std::env::set_current_dir("/").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn times_count_leap_days() {
        assert_eq!(seconds([1970, 1, 1, 0, 0, 0]), 0);
        assert_eq!(seconds([2000, 2, 29, 12, 0, 1]), 951_825_601);
        assert_eq!(seconds([2026, 12, 24, 1, 2, 3]), 1_798_074_123);
    }
}
