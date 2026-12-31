//! What crond does as cronie's daemon, whose options it takes: where the output of the jobs goes,
//! whose tables count, and what -x prints. cron(8), Debian's, has none of it.
use crate::{bad, log, Setting, MAILER};
use bu_cron::{mail, spool, Env, Fault, Job};
use bu_opt::Parsed;
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed},
};

pub const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// -x. The first bit is set with any word.
const WORDS: [&str; 8] = ["ext", "sch", "proc", "pars", "load", "misc", "test", "bit"];
static DEBUG: AtomicU8 = AtomicU8::new(0);
static ANY: AtomicU8 = AtomicU8::new(0);
/// So many percent of each RANDOM_DELAY pass before a job.
static DELAY: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
enum Output {
    /// To sendmail, or into the log on a system without it.
    Sendmail,
    Command(OsString),
    Log,
    Nowhere,
}

#[derive(Clone)]
pub struct Ways {
    output: Output,
    words: Option<OsString>,
    pub permit: bool,
    pub cluster: bool,
    pub test: bool,
    seed: u64,
}

impl Ways {
    pub fn new(parsed: &Parsed<'_>) -> io::Result<Self> {
        let find = |key| parsed.options.iter().rev().find(|o| o.name == key);
        let value = |key| find(key).and_then(|o| o.value);
        let words = value("debug").map(OsStr::to_owned);
        if let Some(words) = &words {
            let mut bits = 0;
            for word in words.as_bytes().split(|c| *c == b',') {
                let at = WORDS.iter().position(|known| known.as_bytes() == word);
                bits |= 1 << at.ok_or_else(|| {
                    bad(&format!("-x: {} is not one of {}", OsStr::from_bytes(word).display(), WORDS.join(", ")))
                })?;
            }
            DEBUG.store(bits, Relaxed);
            ANY.store(1, Relaxed);
        }
        let seed = match value("seed") {
            Some(seed) => seed.to_str().and_then(|s| s.parse().ok()).ok_or_else(|| bad("invalid seed"))?,
            None => {
                let mut bytes = [0; 8];
                bu_sys::random_bytes(&mut bytes)?;
                u64::from_ne_bytes(bytes)
            }
        };
        DELAY.store(seed % 100, Relaxed);
        Ok(Self {
            output: match value("mailer") {
                _ if find("syslog").is_some() => Output::Log,
                Some(command) if command == "off" => Output::Nowhere,
                Some(command) if !command.is_empty() => Output::Command(command.to_owned()),
                _ if Path::new(MAILER).exists() => Output::Sendmail,
                _ => Output::Log,
            },
            test: has("test"),
            words,
            permit: find("permit").is_some(),
            cluster: find("cluster").is_some(),
            seed,
        })
    }
    /// What picks the values of `A~B` in a table. Each table has values of its own.
    pub fn seed_of(&self, table: &Path) -> u64 {
        table.as_os_str().as_bytes().iter().fold(self.seed, |seed, &byte| bu_cron::mixed(seed ^ u64::from(byte)))
    }
    /// The same ways for a worker.
    pub fn pass(&self, worker: &mut Command) {
        match &self.output {
            Output::Command(command) => worker.arg("-m").arg(command),
            Output::Nowhere => worker.args(["-m", "off"]),
            Output::Log => worker.arg("-s"),
            Output::Sendmail => worker,
        };
        if self.permit {
            worker.arg("-p");
        }
        if let Some(words) = &self.words {
            worker.arg("-x").arg(words);
        }
        if let Some(from) = std::env::var_os("MAILFROM") {
            worker.env("MAILFROM", from);
        }
        worker.arg("--seed").arg(self.seed.to_string());
    }
    /// A hangup asks for the tables to be read again, as every minute does.
    pub fn begin(&self, program: &str) -> io::Result<()> {
        use bu_sys::signal::{sigaction, Sigaction, SIGHUP};
        sigaction(SIGHUP, Some(&Sigaction::counted()), None)?;
        if matches!(self.output, Output::Log) {
            log(program, b"(CRON) INFO (the log takes what the jobs print)");
        }
        let text = format!("(CRON) INFO (RANDOM_DELAY counts to {}%)", self.seed % 100);
        log(program, text.as_bytes());
        Ok(())
    }
    pub fn logs(&self) -> bool {
        matches!(self.output, Output::Log)
    }
    pub fn mails(&self) -> bool {
        !matches!(self.output, Output::Nowhere)
    }
    /// Hand the message to the mailer, which finds the recipients in it. The command of -m is the
    /// administrator's, and it runs as the owner of the job.
    pub fn send(&self, message: &mail::Message<'_>, own: bool, body: impl BufRead, set: &Setting) -> io::Result<()> {
        let from = message.from.unwrap_or_default();
        for address in [message.to, from] {
            if !(own || address == message.user && mail::named(address)) && !mail::safe(address) {
                set.log(&[b"(", message.user, b") UNSAFE (", address, b")"].concat());
                return Ok(());
            }
        }
        let mut mailer = match &self.output {
            Output::Command(command) => {
                let mut shell = Command::new("/bin/sh");
                shell.arg("-c").arg(command);
                shell
            }
            _ => {
                let mut mailer = Command::new(MAILER);
                mailer.args(["-FCronDaemon", "-i", "-odi", "-oem", "-oi", "-t", "-f"]).arg(OsStr::from_bytes(from));
                mailer
            }
        };
        mailer.env_clear();
        for (key, value) in message.env.iter() {
            mailer.env(OsStr::from_bytes(key), OsStr::from_bytes(value));
        }
        let mut sender = mailer.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let written = sender.stdin.take().map_or(Ok(()), |input| {
            let mut input = io::BufWriter::new(input);
            message.write(body, &mut input).and_then(|()| input.flush())
        });
        let status = sender.wait()?;
        // A mailer that fails says more than the pipe that it closed.
        if !status.success() {
            return Err(bad(&format!("the mailer failed: {status}")));
        }
        written.or_else(|e| if e.kind() == io::ErrorKind::BrokenPipe { Ok(()) } else { Err(e) })
    }
}

/// The sender of the mail about a job.
pub fn sender(env: &Env, user: &[u8]) -> Vec<u8> {
    let inherited = std::env::var_os("MAILFROM").map(|from| from.as_bytes().to_vec());
    let from = env.get(b"MAILFROM").cloned().or(inherited);
    from.map(|from| mail::expand(&from, env)).filter(|from| !from.is_empty()).unwrap_or_else(|| user.to_vec())
}

/// So much of a line goes into one message of the log.
const LINE: usize = 4096;

/// Give each line that comes to the log at once, also a last one without an end.
pub fn lines(mut from: impl BufRead, mut log: impl FnMut(&[u8])) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        let read = io::Read::take(&mut from, (LINE - line.len()) as u64).read_until(b'\n', &mut line)?;
        let whole = line.last() == Some(&b'\n');
        if whole {
            line.pop();
        }
        if whole || line.len() == LINE || read == 0 && !line.is_empty() {
            log(&line);
            line.clear();
        }
        if read == 0 {
            return Ok(());
        }
    }
}

/// How many seconds late a job starts: of its table's RANDOM_DELAY, in minutes, the share that this
/// daemon picked when it began. A day is the most.
pub fn delay(job: &Job) -> i64 {
    let minutes = job.env.get(b"RANDOM_DELAY").and_then(|n| std::str::from_utf8(n).ok());
    let minutes: u64 = minutes.and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    (minutes.min(1440) * DELAY.load(Relaxed) / 100 * 60) as i64
}

/// Whether the personal tables run on this host, as the file in their folder says.
pub fn ours() -> bool {
    let file = Path::new(spool::ROOT).join(".cron.hostname");
    let Ok(text) = spool::read_cronie(&file, 0, false) else {
        return false;
    };
    let name = text.split(|c| *c == b'\n').next().unwrap_or_default().trim_ascii();
    bu_sys::system_fields().is_ok_and(|fields| fields[1].as_bytes() == name)
}

/// Tell the log of the lines that are left out.
pub fn told(tag: &str, path: &Path, faults: &[Fault]) {
    for fault in faults {
        let line = if fault.line == 0 { String::new() } else { format!(" in line {}", fault.line) };
        log(tag, format!("(CRON) {}{line} ({})", fault.reason, path.display()).as_bytes());
    }
}

fn has(word: &str) -> bool {
    WORDS.iter().position(|known| *known == word).is_some_and(|at| DEBUG.load(Relaxed) & (1 << at) != 0)
}

pub fn debug(word: &str, text: impl FnOnce() -> String) {
    if has(word) {
        let _ = io::stderr().write_all(format!("{word}: {}\n", text()).as_bytes());
    }
}

/// With -x the messages of the log are for the standard error too. The answer is whether they were
/// written there.
pub fn echo(tag: &str, message: &[u8]) -> bool {
    ANY.load(Relaxed) != 0 && io::stderr().write_all(&[tag.as_bytes(), b": ", message, b"\n"].concat()).is_ok()
}

pub fn loaded(path: &Path, jobs: &[Job]) {
    debug("load", || format!("{}: jobs: {}", path.display(), jobs.len()));
    for job in jobs {
        debug("pars", || format!("{}: {}", path.display(), String::from_utf8_lossy(&job.text)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_table_picks_values_of_its_own() {
        let ways = Ways { output: Output::Log, words: None, permit: false, cluster: false, test: false, seed: 7 };
        let bits = |table: &str| {
            let seed = ways.seed_of(Path::new(table));
            let (jobs, _) = bu_cron::valid_for(b"0~59 0~23 * * * root true\n", true, true, seed).unwrap();
            (0..1440).find(|minute| jobs[0].due(minute * 60).unwrap()).unwrap()
        };
        let times: std::collections::BTreeSet<_> = (0..20).map(|n| bits(&format!("/etc/cron.d/{n}"))).collect();
        assert!(times.len() > 15, "{times:?}");
        assert_eq!(bits("/etc/cron.d/1"), bits("/etc/cron.d/1"));
    }
    #[test]
    fn a_long_line_is_several_messages() {
        let mut found = Vec::new();
        let long = vec![b'x'; 2 * LINE + 5];
        lines(&[b"a\n\n", &long[..], b"\nend"].concat()[..], |line| found.push(line.len())).unwrap();
        assert_eq!(found, [1, 0, LINE, LINE, 5, 3]);
    }
}
