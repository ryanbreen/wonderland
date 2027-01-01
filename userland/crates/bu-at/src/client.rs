//! at(1), batch(1), atq(1), and atrm(1): put a job into the spool, list what waits, and take
//! a job back.
use crate::{
    job::{is_address, Head, Mail},
    spool::{self, Rights, Spool, State},
    time::{self, Fault},
};
use bu_opt::{Arg, Spec};
use bu_sys::accounts;
use bu_time::{Timestamp, Zone};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

/// Which of the four programs runs. at can do the work of the others.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Program {
    At,
    Batch,
    Atq,
    Atrm,
}
impl Program {
    const fn name(self) -> &'static str {
        match self {
            Self::At => "at",
            Self::Batch => "batch",
            Self::Atq => "atq",
            Self::Atrm => "atrm",
        }
    }
}
const HELP: Spec = Spec::new("help", Some('h'), Arg::Flag);
const VERSION: Spec = Spec::new("version", Some('V'), Arg::Flag);
const SPOOL: Spec = Spec::new("spool", None, Arg::Required);
const AT: &[Spec] = &[
    Spec::short_value("queue", 'q'),
    Spec::short_value("file", 'f'),
    Spec::short_value("user", 'u'),
    Spec::short_only("always", 'm'),
    Spec::short_only("never", 'M'),
    Spec::short_only("verbose", 'v'),
    Spec::short_value("time", 't'),
    Spec::short_only("list", 'l'),
    Spec::short_only("remove", 'r'),
    Spec::short_only("remove", 'd'),
    Spec::short_only("batch", 'b'),
    Spec::short_only("cat", 'c'),
    Spec::short_value("format", 'o'),
    SPOOL,
    HELP,
    VERSION,
];
const ATQ: &[Spec] = &[Spec::short_value("queue", 'q'), Spec::short_value("format", 'o'), SPOOL, HELP, VERSION];
const FEW: &[Spec] = &[SPOOL, HELP, VERSION];
const AT_HELP: &str = "Usage: at [-q QUEUE] [-f FILE] [-u USER] [-mMv] TIME...
       at [-q QUEUE] [-f FILE] [-u USER] [-mMv] -t [[CC]YY]MMDDhhmm[.ss]
       at -c JOB... | -d JOB... | -l [-q QUEUE] [-o FORMAT] [JOB]... | -b
Read commands from standard input, and run them with /bin/sh at TIME.

  -f FILE    read the commands from FILE
  -q QUEUE   a letter: later ones run with less of the processor, and capitals as batch jobs
  -m, -M     send mail even without output, or never
  -u USER    send the mail to USER
  -v         show the time first
  -c JOB     show the text of a job
  -d, -r     remove jobs, as atrm does
  -l         list the jobs, as atq does
  -b         wait until the system has little to do, as batch does
  --spool DIR    use a folder of your own, without any right
  -h, --help     show this help
  -V, --version  show the version

TIME is a time of day (16:00, 4pm, noon, midnight, teatime, now), a day (tomorrow, friday,
Jul 31, 2027-01-02, 12/31/27, 31.12.27), or both, and then a step (+ 3 days, next week).
";
const BATCH_HELP: &str = "Usage: batch
Read commands from standard input, and run them with /bin/sh when the system has little to do.

  --spool DIR    use a folder of your own, without any right
  -h, --help     show this help
  -V, --version  show the version
";
const ATQ_HELP: &str = "Usage: atq [-q QUEUE] [-o FORMAT] [JOB]...
List your jobs that wait or run. Root sees everybody's.

  -q QUEUE   only those in QUEUE, where = has the jobs that run
  -o FORMAT  show the time in this form, as in strftime(3)
  --spool DIR    use a folder of your own, without any right
  -h, --help     show this help
  -V, --version  show the version
";
const ATRM_HELP: &str = "Usage: atrm JOB...
Remove jobs by their numbers.

  --spool DIR    use a folder of your own, without any right
  -h, --help     show this help
  -V, --version  show the version
";

fn bad(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}
/// A message that is at's own words, without the program's name.
#[derive(Debug)]
struct Plain(String);
impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Plain {}
fn plain(text: impl Into<String>) -> io::Error {
    io::Error::other(Plain(text.into()))
}

pub fn main(program: Program, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::rights::begin();
    bu_sys::quiet_sigpipe();
    // At a limit of the caller's, a write has an error, and what there is of the job goes again.
    let _ = bu_sys::signal::sigaction(bu_sys::signal::SIGXFSZ, Some(&bu_sys::signal::Sigaction::ignore()), None);
    let name = program.name();
    let diagnostics = bu_diag::Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let (options, help) = match program {
        Program::At => (AT, AT_HELP),
        Program::Atq => (ATQ, ATQ_HELP),
        Program::Atrm => (FEW, ATRM_HELP),
        Program::Batch => (FEW, BATCH_HELP),
    };
    let parsed = match bu_opt::getopt_native(options, &args) {
        Ok(parsed) => parsed,
        Err(e) => return diagnostics.usage_os(&e, 1),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diagnostics.help(help, 0),
            "version" => return diagnostics.version(version, 0),
            _ => (),
        }
    }
    let mut order = Order { program, ..Order::default() };
    let result = order.read(&parsed).and_then(|()| order.run(&parsed.operands));
    match result {
        Ok(status) => status.into(),
        Err(e) => {
            if e.get_ref().is_some_and(|e| e.is::<Plain>()) {
                bu_sys::eprintln!("{e}");
                return ExitCode::FAILURE;
            }
            diagnostics.error(e, 1)
        }
    }
}

struct Order<'a> {
    program: Program,
    /// `at -c` shows jobs, and no other program does.
    shows: bool,
    queue: Option<u8>,
    file: Option<&'a OsStr>,
    user: Option<&'a OsStr>,
    time: Option<&'a OsStr>,
    format: Option<&'a OsStr>,
    spool: Option<&'a OsStr>,
    mail: Mail,
    is_verbose: bool,
}
impl Default for Order<'_> {
    fn default() -> Self {
        Self {
            program: Program::At,
            shows: false,
            queue: None,
            file: None,
            user: None,
            time: None,
            format: None,
            spool: None,
            mail: Mail::Output,
            is_verbose: false,
        }
    }
}
impl<'a> Order<'a> {
    fn read(&mut self, parsed: &bu_opt::Parsed<'a>) -> io::Result<()> {
        let mut action = None;
        for option in &parsed.options {
            let value = option.value;
            match option.name {
                "queue" => {
                    let queue = value.map(OsStr::as_encoded_bytes).unwrap_or_default();
                    match queue {
                        &[c] if c.is_ascii_alphabetic() || c == spool::RUNNING => self.queue = Some(c),
                        _ => return Err(bad("a queue is one letter")),
                    }
                }
                "file" => self.file = value,
                "user" => self.user = value,
                "time" => self.time = value,
                "format" => self.format = value,
                "spool" => self.spool = value,
                "always" => self.mail = Mail::Always,
                "never" => self.mail = Mail::Never,
                "verbose" => self.is_verbose = true,
                other => {
                    if action.is_some_and(|before| before != other) {
                        return Err(bad("only one of -b, -c, -d, and -l can be given"));
                    }
                    action = Some(other);
                }
            }
        }
        match action {
            Some("list") => self.program = Program::Atq,
            Some("remove") => self.program = Program::Atrm,
            Some("batch") => self.program = Program::Batch,
            Some(_) => self.shows = true,
            None => (),
        }
        Ok(())
    }
    fn run(self, operands: &[&OsStr]) -> io::Result<u8> {
        let rights = Rights::held()?;
        if self.spool.is_some() {
            rights.give_up()?;
        } else if !spool::allowed(rights.uid) {
            return Err(plain(format!("You do not have permission to use {}.", self.program.name())));
        }
        match self.program {
            Program::Atq => self.list(rights, operands),
            Program::Atrm => self.each(rights, operands),
            Program::At if self.shows => self.each(rights, operands),
            Program::Batch if !operands.is_empty() || self.time.is_some() => Err(plain("batch accepts no parameters")),
            _ => self.add(rights, operands),
        }
    }
    fn list(self, rights: Rights, operands: &[&OsStr]) -> io::Result<u8> {
        let wanted = operands
            .iter()
            .map(|text| number(text).ok_or_else(|| bad("invalid job number")))
            .collect::<io::Result<Vec<_>>>()?;
        let format = match self.format {
            Some(format) => format.to_str().ok_or_else(|| bad("the format is not UTF-8"))?,
            None => FORMAT,
        };
        let jobs = Spool::open(self.spool)?.jobs()?;
        rights.give_up()?;
        let zone = local_zone();
        let mut out = io::BufWriter::new(bu_sys::stdout());
        for job in jobs {
            let queue = job.shown_queue();
            if rights.uid != 0 && job.uid != rights.uid
                || self.queue.is_some_and(|wanted| wanted != queue)
                || !wanted.is_empty() && !wanted.contains(&job.number)
            {
                continue;
            }
            let when = shown(&zone, job.minute as i64 * 60, format)?;
            write!(out, "{}\t{when} {} ", job.number, char::from(queue))?;
            match accounts::user_by_id(job.uid) {
                Some(user) => out.write_all(&user.name)?,
                None => write!(out, "{}", job.uid)?,
            }
            writeln!(out)?;
        }
        out.flush().map(|()| 0)
    }
    /// Remove or show the jobs with these numbers.
    fn each(self, rights: Rights, operands: &[&OsStr]) -> io::Result<u8> {
        if operands.is_empty() {
            return Err(bad("no job is given"));
        }
        let mut status = 0;
        let spool = Spool::open(self.spool)?;
        for text in operands {
            let mut trouble = |text: String| {
                bu_sys::eprintln!("{text}");
                status = 1;
            };
            let Some(wanted) = number(text) else {
                trouble(format!("{}: unknown jobid: {}", self.program.name(), bu_diag::option_value(text)));
                continue;
            };
            let Some(job) = spool.jobs()?.into_iter().find(|job| job.number == wanted) else {
                trouble(format!("Cannot find jobid {wanted}"));
                continue;
            };
            // The kernel would not let the caller remove or read it either.
            if rights.uid != 0 && job.uid != rights.uid {
                trouble(format!("{wanted}: Not owner"));
                continue;
            }
            let path = spool.path(&job);
            let done = if self.shows {
                spool::open(&path).and_then(|(file, _)| show(&spool::bounded(file)?))
            } else {
                if job.state == State::Started {
                    bu_sys::eprintln!("Warning: deleting running job");
                }
                std::fs::remove_file(&path).and_then(|()| spool.sync())
            };
            if let Err(e) = done {
                if bu_diag::is_write_error(&e) {
                    return Err(e);
                }
                trouble(format!("{}: {wanted}: {}", self.program.name(), bu_diag::file_error(&e)));
            }
        }
        Ok(status)
    }
    fn add(self, rights: Rights, operands: &[&OsStr]) -> io::Result<u8> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs() as i64;
        // The files of the zone, the job, and the folder are the caller's to choose.
        rights.lower()?;
        let zone = local_zone();
        let when = if self.program == Program::Batch {
            now - now.rem_euclid(60)
        } else {
            let words: Vec<_> = operands.iter().map(|word| word.to_string_lossy()).collect();
            match self.time {
                Some(_) if !words.is_empty() => return Err(plain("Cannot give time twice.")),
                Some(text) => time::digits_only(&text.to_string_lossy(), now, &zone),
                None => time::parse(&words.join(" "), now, &zone),
            }
            .map_err(said)?
        };
        let date = shown(&zone, when, FORMAT)?;
        if self.is_verbose {
            bu_sys::eprintln!("{date}\n");
        }
        let account =
            accounts::user_by_id(rights.uid).ok_or_else(|| bad(format!("user ID {} has no account", rights.uid)))?;
        let to = match self.user {
            Some(name) => {
                accounts::user(name.as_encoded_bytes())
                    .ok_or_else(|| bad(format!("Cannot find username {}", bu_diag::option_value(name))))?
                    .name
            }
            None => account.name.clone(),
        };
        if !is_address(bu_sys::os_str(&to)) {
            return Err(bad("no mail can go to an account with such a name"));
        }
        let folder = std::env::current_dir().map_err(|e| bu_diag::labeled("cannot tell the current folder", e))?;
        // The mask has no effect on what this program still makes.
        let umask = bu_sys::replace_umask(0o077);
        bu_sys::eprintln!("warning: commands will be executed using /bin/sh");
        let commands = match self.file {
            Some(name) => {
                let trouble =
                    |e| plain(format!("Cannot open input file {}: {}", name.display(), bu_diag::file_error(&e)));
                let file = File::open(name).map_err(trouble)?;
                spool::bounded(file).map_err(|e| bu_diag::labeled("Input error", e))?
            }
            None if io::stdin().is_terminal() => typed(&date)?,
            None => spool::bounded(bu_sys::stdin()?).map_err(|e| bu_diag::labeled("Input error", e))?,
        };
        let head = Head { uid: rights.uid, gid: bu_sys::real_gid(), to, mail: self.mail, account: account.name };
        let text = head.text(umask, std::env::vars_os(), &folder, &commands);
        if text.len() as u64 > spool::LIMIT {
            return Err(bad("the job is too large"));
        }
        let queue = self.queue.unwrap_or(if self.program == Program::Batch { b'b' } else { b'a' });
        if queue == spool::RUNNING {
            return Err(bad("queue = is for jobs that run"));
        }
        rights.raise()?;
        let spool = Spool::open(self.spool)?;
        let number = spool.add(queue, (when.max(0) / 60) as u64, &text)?;
        let has_daemon = spool.wake();
        rights.give_up()?;
        bu_sys::eprintln!("job {number} at {date}");
        if !has_daemon {
            bu_sys::eprintln!("Warning: no atd is running, so the job waits until one starts");
        }
        Ok(0)
    }
}
const FORMAT: &str = "%a %b %e %H:%M:%S %Y";
fn number(text: &OsStr) -> Option<u32> {
    let text = text.to_str()?;
    text.bytes().all(|c| c.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}
fn local_zone() -> Zone {
    let name = std::env::var_os("TZ").map(|name| name.to_string_lossy().into_owned());
    Zone::load(name.as_deref()).unwrap_or_else(|_| Zone::utc())
}
fn shown(zone: &Zone, seconds: i64, format: &str) -> io::Result<String> {
    let text = Timestamp::new(seconds, 0).and_then(|t| zone.format(t, format));
    text.map_err(|_| bad("the time cannot be shown"))
}
fn said(fault: Fault) -> io::Error {
    match fault {
        Fault::Text { why, last } => {
            // What was typed goes back to a terminal, so it is made harmless.
            plain(format!("{why}. Last token seen: {}\nGarbled time", bu_diag::option_value(OsStr::new(&last))))
        }
        Fault::Nothing => plain("Garbled time"),
        Fault::Past => bad("refusing to create job destined in the past"),
        Fault::Far => bad("the time is too far ahead"),
        Fault::Digits(text) => plain(format!("invalid date format: {}", bu_diag::option_value(OsStr::new(&text)))),
    }
}
/// Read the commands from a terminal, line by line. Nothing is in the spool until the end of
/// the input, so an interrupt leaves nothing behind.
fn typed(date: &str) -> io::Result<Vec<u8>> {
    bu_sys::eprintln!("at {date}");
    let mut text = Vec::new();
    let mut input = bu_sys::stdin()?;
    loop {
        bu_sys::eprint!("at> ");
        let before = text.len();
        let left = spool::LIMIT + 1 - before as u64;
        if left == 0 {
            return Err(bad("the job is too large"));
        }
        if input.by_ref().take(left).read_until(b'\n', &mut text)? == 0 {
            bu_sys::eprintln!("<EOT>");
            return Ok(text);
        }
    }
}
/// Show the text of a job. Root's terminal does not obey what somebody else wrote.
fn show(text: &[u8]) -> io::Result<()> {
    let mut out = io::BufWriter::new(bu_diag::FilterOutput);
    if io::stdout().is_terminal() {
        for part in bu_utmp::message::printable(text).split_inclusive(|c| *c == 7) {
            match part.split_last() {
                Some((7, before)) => out.write_all(&[before, b"^G"].concat())?,
                _ => out.write_all(part)?,
            }
        }
    } else {
        out.write_all(text)?;
    }
    out.flush()
}
