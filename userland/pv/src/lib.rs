#![forbid(unsafe_code)]
mod copy;
mod display;
mod options;
mod watch;

use copy::{Copy, Shared};
use display::{columns, Layout, Reading};
use options::Options;
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fs::{File, Metadata, OpenOptions},
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{atomic::Ordering::Relaxed, mpsc, PoisonError},
    time::{Duration, Instant},
};

/// Say what failed. A name stays raw bytes.
fn complain(what: &[&[u8]], e: &io::Error) {
    let error = bu_diag::file_error(e);
    let line = [&b"pv: "[..], &what.concat(), b": ", error.as_bytes(), b"\n"].concat();
    let _ = io::stderr().write_all(&line);
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("pv");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut parsed = match bu_opt::getopt_native(options::OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 64),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(options::HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    if let Err(e) = bu_sys::ignore_sigpipe() {
        return diag.error(e, 1);
    }
    let options = match options::read(&parsed) {
        Ok(options) => options,
        Err(e) => return diag.error(e, 64),
    };
    if parsed.operands.is_empty() {
        parsed.operands.push(OsStr::new("-"));
    }
    let pid_file = options.pid_file.as_deref();
    let inputs = inputs(&parsed.operands);
    if let Some(meta) = pid_file.and_then(|path| std::fs::metadata(path).ok()) {
        if refuses(&inputs, &[&meta]) {
            return ExitCode::from(4);
        }
    }
    let _pid = match options.pid_file.as_deref().map(PidFile::new) {
        Some(Err(e)) => {
            let file = options.pid_file.as_deref().unwrap_or(Path::new(""));
            complain(&[file.as_os_str().as_encoded_bytes()], &e);
            return ExitCode::from(1);
        }
        Some(Ok(file)) => Some(file),
        None => None,
    };
    let status = run(&options, &parsed.operands, &inputs);
    // For the caller a failed write is one of the errors on the way.
    let failed = if status & UNWRITTEN != 0 { 16 } else { 0 };
    ExitCode::from(status & !UNWRITTEN | failed)
}

/// In a status until the program ends: the output takes no more.
const UNWRITTEN: u8 = 32;

type Input<'a> = (&'a OsStr, Metadata);

/// The inputs that exist. Looked up before a file to write is opened, because that can
/// take the last free descriptor.
fn inputs<'a>(operands: &[&'a OsStr]) -> Vec<Input<'a>> {
    let look = |&operand: &&'a OsStr| {
        let meta = if operand == "-" {
            copy::standard_input().and_then(|file| file.metadata())
        } else {
            std::fs::metadata(operand)
        };
        Some((operand, meta.ok()?))
    };
    operands.iter().filter_map(look).collect()
}

/// Say of each input that is one of the files to write that it is, and whether
/// there is one. Called before any of them is emptied.
fn refuses(inputs: &[Input], written: &[&Metadata]) -> bool {
    let mut any = false;
    for (operand, input) in inputs {
        if written.iter().any(|file| copy::same(input, file)) {
            copy::refuse(operand);
            any = true;
        }
    }
    any
}

/// The file of -P, which goes when this ends.
struct PidFile(PathBuf);
impl PidFile {
    fn new(path: &Path) -> io::Result<Self> {
        // Nobody sees the file before it is complete.
        let id = std::process::id();
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{id}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&name)?;
        let done = writeln!(file, "{id}").and_then(|()| std::fs::rename(&name, path));
        if let Err(e) = done {
            let _ = std::fs::remove_file(&name);
            return Err(e);
        }
        Ok(Self(path.to_owned()))
    }
}
impl Drop for PidFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn run(o: &Options, operands: &[&OsStr], inputs: &[Input]) -> u8 {
    if !o.watch.is_empty() {
        let layout = layout(o);
        let shown = shown(o);
        return watch::run(o, &layout, shown).unwrap_or_else(|e| {
            let _ = writeln!(io::stderr(), "pv: {e}");
            2
        });
    }
    let output = match &o.output {
        _ if o.discard => None,
        Some(path) => match create(path, 0o600) {
            Ok(file) => Some(file),
            Err(e) => return unopened(path, &e),
        },
        None => match io::stdout().as_fd().try_clone_to_owned() {
            Ok(fd) => Some(File::from(fd)),
            Err(e) => {
                complain(&[b"standard output"], &e);
                return UNWRITTEN;
            }
        },
    };
    let staged = match o.store.as_deref().map(|path| (path, stage(path))) {
        Some((path, Err(e))) => return unopened(path, &e),
        Some((path, Ok((file, again)))) => Some((path, file, again)),
        None => None,
    };
    let named = output.as_ref().filter(|_| o.output.is_some());
    if let Err(status) = empty(named, &staged, inputs) {
        return status;
    }
    let total = o
        .size
        .filter(|&n| n > 0)
        .or_else(|| copy::total(o, operands));
    let Some((store, file, again)) = staged else {
        return transfer(o, o.name.as_deref(), total, &mut 0, |shared| {
            Copy::new(o, shared, output, total, false).all(operands)
        });
    };
    let mut drawn = 0;
    let status = transfer(o, Some(b"(input)"), total, &mut drawn, |shared| {
        Copy::new(o, shared, Some(file), total, true).all(operands)
    });
    if status & UNWRITTEN != 0 {
        return status;
    }
    let total = again.metadata().ok().map(|m| m.len());
    let total = o
        .size
        .filter(|_| o.stop)
        .or(total)
        .filter(|_| o.item.is_none());
    status
        | transfer(o, o.name.as_deref(), total, &mut drawn, |shared| {
            Copy::new(o, shared, output, total, false).one(store.as_os_str(), again)
        })
}

/// A file to write, with what it holds still there.
fn create(path: &Path, mode: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(mode)
        .open(path)
}

fn unopened(path: &Path, e: &io::Error) -> u8 {
    complain(&[path.as_os_str().as_encoded_bytes()], e);
    2
}

/// Empty the files of -o and -U, unless one of them is also read. The error is
/// the status to end with.
fn empty(
    output: Option<&File>,
    staged: &Option<(&Path, File, File)>,
    inputs: &[Input],
) -> Result<(), u8> {
    let failed = |e| {
        complain(&[b"cannot empty the output"], &e);
        2
    };
    let store = staged.as_ref().map(|(_, file, _)| file);
    let files: Vec<&File> = output.into_iter().chain(store).collect();
    let metas: Vec<Metadata> = files
        .iter()
        .map(|file| file.metadata())
        .collect::<Result<_, _>>()
        .map_err(failed)?;
    if let ([to, through], Some((path, ..))) = (&metas[..], staged) {
        if copy::same(to, through) {
            copy::refuse(path.as_os_str());
            return Err(4);
        }
    }
    // Both are checked before the first one is emptied.
    if refuses(inputs, &metas.iter().collect::<Vec<_>>()) {
        return Err(4);
    }
    for (file, meta) in files.iter().zip(&metas) {
        if meta.is_file() {
            file.set_len(0).map_err(failed)?;
        }
    }
    Ok(())
}

/// The file of -U, to write and to read again. A dash is a scratch file
/// that has no name any more.
fn stage(path: &Path) -> io::Result<(File, File)> {
    if path != Path::new("-") {
        return Ok((create(path, 0o600)?, File::open(path)?));
    }
    let mut random = [0; 8];
    bu_sys::random_bytes(&mut random)?;
    let name = format!("pv.{:016x}", u64::from_ne_bytes(random));
    let (scratch, file) = bu_sys::ScratchFile::create(std::env::temp_dir().join(name))?;
    let again = File::open(scratch.path())?;
    drop(scratch);
    Ok((file, again))
}

fn shown(o: &Options) -> bool {
    !o.quiet && (o.force || o.numeric || io::stderr().is_terminal())
}

fn layout(o: &Options) -> Layout<'_> {
    Layout {
        pieces: &o.pieces,
        units: o.units,
        style: o.style,
        gauge: o.gauge,
        width: o
            .width
            .or_else(|| bu_sys::terminal_columns(io::stderr().as_fd()).map(usize::from))
            .filter(|&w| w > 0)
            .unwrap_or(80),
    }
}

/// How often -W looks for the first byte.
const POLL: Duration = Duration::from_millis(50);

/// Do the work on another thread, and show how it goes until it is done.
/// `drawn` is how long the line before was.
fn transfer(
    o: &Options,
    name: Option<&[u8]>,
    total: Option<u64>,
    drawn: &mut usize,
    work: impl FnOnce(&Shared) -> u8 + Send,
) -> u8 {
    let shared = Shared::default();
    let mut meter = Meter::new(o, name, total, &shared);
    meter.drawn = *drawn;
    let status = std::thread::scope(|scope| {
        let (sender, done) = mpsc::channel();
        let shared = &shared;
        scope.spawn(move || {
            let _ = sender.send(work(shared));
        });
        let mut next = Instant::now() + o.interval;
        let mut waiting = o.wait;
        let status = loop {
            if o.wait && waiting {
                // The first interval starts with the first byte.
                waiting = shared.first.get().is_none();
                next = shared.first.get().copied().unwrap_or_else(Instant::now) + o.interval;
            }
            let pause = next.saturating_duration_since(Instant::now());
            let pause = if waiting { pause.min(POLL) } else { pause };
            match done.recv_timeout(pause) {
                Ok(status) => break status,
                Err(mpsc::RecvTimeoutError::Timeout) if waiting => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    meter.tick(false);
                    next = (next + o.interval).max(Instant::now());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break 1,
            }
        };
        meter.tick(true);
        meter.stats();
        status
    });
    *drawn = meter.drawn;
    status
}

struct Meter<'a> {
    options: &'a Options,
    name: Option<&'a [u8]>,
    total: Option<u64>,
    shared: &'a Shared,
    shown: bool,
    start: Instant,
    /// The amounts at earlier times, back to the start of the window.
    history: VecDeque<(Duration, u64)>,
    rates: Vec<f64>,
    highest: f64,
    /// The bytes at the last step, and how many steps there were.
    bytes: u64,
    steps: usize,
    drawn: usize,
}

impl<'a> Meter<'a> {
    fn new(o: &'a Options, name: Option<&'a [u8]>, total: Option<u64>, shared: &'a Shared) -> Self {
        Self {
            options: o,
            name,
            total,
            shared,
            shown: shown(o),
            start: Instant::now(),
            history: VecDeque::from([(Duration::ZERO, 0)]),
            rates: Vec::new(),
            highest: 0.,
            bytes: 0,
            steps: 0,
            drawn: 0,
        }
    }

    fn tick(&mut self, done: bool) {
        let o = self.options;
        let first = self.shared.first.get();
        if o.wait {
            match first {
                Some(first) => self.start = *first,
                None if !done => return,
                None => {}
            }
        }
        let elapsed = self.start.elapsed();
        let moved = self.shared.moved.load(Relaxed);
        let (before, amount) = self.history.back().copied().unwrap_or_default();
        let speed = |amount: u64, time: Duration| amount as f64 / time.as_secs_f64().max(1e-9);
        let mut rate = speed(moved - amount, elapsed.saturating_sub(before));
        // A copy that ends before the first interval has no rate to speak of.
        if !done || !self.rates.is_empty() {
            self.rates.push(rate);
        }
        self.history.push_back((elapsed, moved));
        while self
            .history
            .get(1)
            .is_some_and(|(time, _)| *time + o.window <= elapsed)
        {
            self.history.pop_front();
        }
        let (before, amount) = self.history.front().copied().unwrap_or_default();
        let average = speed(moved - amount, elapsed.saturating_sub(before));
        self.highest = self.highest.max(rate);
        if done {
            rate = speed(moved, elapsed);
        }
        let opened = self.shared.opened.load(Relaxed) || !done;
        if !self.shown || !opened || elapsed < o.delay {
            return;
        }
        let bytes = self.shared.bytes.load(Relaxed);
        if bytes > self.bytes {
            self.bytes = bytes;
            self.steps += 1;
        }
        let recent = self
            .shared
            .recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let capacity = o.buffer.unwrap_or(copy::BUFFER) as u64;
        let reading = Reading {
            name: self.name,
            done,
            moved,
            total: self.total,
            elapsed,
            rate,
            average,
            highest: Some(self.highest),
            steps: self.steps,
            buffer: self.shared.waiting.load(Relaxed).min(capacity) * 100 / capacity,
            last: &recent.bytes,
            line: &recent.line,
        };
        let layout = layout(o);
        let mut line = if o.numeric {
            (layout.numbers(&reading) + "\n").into_bytes()
        } else {
            let mut line = layout.line(&reading);
            let columns = columns(&line);
            // Blanks cover what is left of a longer line.
            line.resize(line.len() + self.drawn.saturating_sub(columns), b' ');
            self.drawn = columns;
            line.push(b'\r');
            line
        };
        if done && !o.numeric {
            line.push(b'\n');
        }
        let _ = io::stderr().write_all(&line);
    }

    /// The line of -v.
    fn stats(&self) {
        if !self.options.stats {
            return;
        }
        let rates = &self.rates;
        let line = if rates.is_empty() {
            "rate not measured\n".to_owned()
        } else {
            let scale = self.options.units.scale() as f64;
            let mean = rates.iter().sum::<f64>() / rates.len() as f64;
            let square = rates.iter().map(|r| (r - mean).powi(2)).sum::<f64>();
            let spread = (square / rates.len() as f64).sqrt() * scale;
            let low = rates.iter().copied().fold(f64::INFINITY, f64::min) * scale;
            let high = rates.iter().copied().fold(0., f64::max) * scale;
            let unit = self.options.units.rate();
            format!(
                "rate min/avg/max/mdev = {low:.3}/{:.3}/{high:.3}/{spread:.3} {unit}\n",
                mean * scale
            )
        };
        let _ = io::stderr().write_all(line.as_bytes());
    }
}
