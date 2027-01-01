//! anacrontab(5) uses civil dates, including across offset changes.
use super::{invalid, mail, token, Env, Timestamp, Zone};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            process::ExitStatusExt,
        },
    },
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Copy, PartialEq)]
enum Period {
    Days(u32),
    Month,
    Year,
}
impl Period {
    /// The days that must pass. Debian's anacron 2.3-43, run under other dates, takes
    /// the shorter of this month and the last for a month, and 365 days for a year.
    fn days(self, today: &[u8]) -> io::Result<i64> {
        let first = |back: i64| -> io::Result<i64> {
            let month = i64::from(number(&today[..4])?) * 12 + i64::from(number(&today[4..6])?) - 1;
            let at = month - back;
            day(format!("{:04}{:02}01", at.div_euclid(12), at.rem_euclid(12) + 1).as_bytes())
        };
        Ok(match self {
            Self::Days(n) => n.into(),
            Self::Month => (first(-1)? - first(0)?).min(first(0)? - first(1)?),
            Self::Year => 365,
        })
    }
}
pub struct Job {
    period: Period,
    delay: u32,
    id: Vec<u8>,
    command: Vec<u8>,
    env: Env,
}
fn number(v: &[u8]) -> io::Result<u32> {
    std::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)
}
/// The hours of START_HOURS_RANGE, from the first up to the last, which is not one.
fn hours(range: &[u8]) -> Option<std::ops::Range<u32>> {
    let i = range.iter().position(|b| *b == b'-')?;
    let first = number(range[..i].trim_ascii()).ok()?;
    let end = number(range[i + 1..].trim_ascii()).ok()?;
    (first < end && end <= 24).then_some(first..end)
}
/// The jobs of a table, and a complaint about each line that is left out. A line that
/// is wrong does not stop the others, as with the reference.
pub fn parse(data: &[u8], name: &str) -> (Vec<Job>, Vec<String>) {
    let mut env = Env::new();
    let mut jobs = Vec::<Job>::new();
    let mut complaints = Vec::new();
    let mut lines = data.split(|b| *b == b'\n').enumerate();
    while let Some((n, first)) = lines.next() {
        let mut whole = first.to_vec();
        // A backslash at the end of a line continues it on the next.
        while whole.ends_with(b"\\") {
            whole.pop();
            match lines.next() {
                Some((_, more)) => whole.extend_from_slice(more),
                None => break,
            }
        }
        let line = whole.trim_ascii_start();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        if let Some(i) = line.iter().position(|b| *b == b'=') {
            let key = line[..i].trim_ascii_end();
            if !line.contains(&0)
                && !key.is_empty()
                && key.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                env.insert(key.to_vec(), line[i + 1..].to_vec());
                continue;
            }
        }
        match entry(line, &env) {
            Ok(job) if jobs.iter().any(|j| j.id == job.id) => complaints.push(format!(
                "Job `{}' in {name} on line {} has the name of an earlier job - skipping this line",
                String::from_utf8_lossy(&job.id),
                n + 1
            )),
            Ok(job) => jobs.push(job),
            Err(Wrong::Period) => complaints.push(format!(
                "{name}: Unknown named period on line {}, skipping",
                n + 1
            )),
            Err(Wrong::Line) => complaints.push(format!(
                "Invalid syntax in {name} on line {} - skipping this line",
                n + 1
            )),
        }
    }
    (jobs, complaints)
}
enum Wrong {
    Period,
    Line,
}
fn entry(mut line: &[u8], env: &Env) -> Result<Job, Wrong> {
    if line.contains(&0) {
        return Err(Wrong::Line);
    }
    let period = match token(&mut line).ok_or(Wrong::Line)? {
        b"@monthly" => Period::Month,
        b"@yearly" => Period::Year,
        // The reference knows only the two above.
        b"@daily" => Period::Days(1),
        b"@weekly" => Period::Days(7),
        v if v.starts_with(b"@") => return Err(Wrong::Period),
        v => Period::Days(number(v).map_err(|_| Wrong::Line)?),
    };
    let delay = token(&mut line).and_then(|v| number(v).ok());
    let delay = delay.ok_or(Wrong::Line)?;
    let id = token(&mut line).ok_or(Wrong::Line)?;
    // The name is a file in the spool.
    if id.contains(&b'/') || matches!(id, b"." | b"..") || line.is_empty() {
        return Err(Wrong::Line);
    }
    Ok(Job {
        period,
        delay,
        id: id.to_vec(),
        command: line.to_vec(),
        env: env.clone(),
    })
}
fn day(date: &[u8]) -> io::Result<i64> {
    if date.len() != 8 || !date.iter().all(u8::is_ascii_digit) {
        return Err(invalid());
    }
    let date = format!(
        "{:04}-{:02}-{:02}",
        number(&date[..4])?,
        number(&date[4..6])?,
        number(&date[6..])?
    );
    let epoch = Timestamp::new(0, 0).map_err(|_| invalid())?;
    Ok(Zone::utc()
        .parse(&date, epoch)
        .map_err(|_| invalid())?
        .seconds()
        .div_euclid(86400))
}
fn today(fmt: &str) -> io::Result<String> {
    let sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    Zone::load(std::env::var("TZ").ok().as_deref())
        .and_then(|z| z.format(Timestamp::new(sec as i64, 0)?, fmt))
        .map_err(|_| invalid())
}
pub struct Options<'a> {
    pub spool: &'a Path,
    pub patterns: &'a [&'a OsStr],
    pub update: bool,
    pub force: bool,
    pub serial: bool,
    pub now: bool,
    pub quiet: bool,
    pub version: &'a str,
    /// The lock on the spool, which stands for the date files that a full disk has no room for.
    pub folder: OnceLock<Option<File>>,
}
/// Run in the background or with -d, a message goes to the log and to standard error.
pub fn tell(quiet: bool, message: &str) {
    // LOG_CRON | LOG_NOTICE
    let tag = format!("anacron[{}]", std::process::id());
    let _ = bu_syslog::local(77, tag.as_bytes(), message.as_bytes());
    if !quiet {
        let _ = writeln!(io::stderr(), "{message}");
    }
}
const MAILER: &str = "/usr/sbin/sendmail";
/// Mail what a job wrote to MAILTO, or to the account that runs anacron.
fn deliver(job: &Job, mut output: File, to: &[u8], user: &str) -> io::Result<()> {
    // The reference checks no address here.
    if !mail::named(to) || !Path::new(MAILER).exists() {
        return Err(io::Error::other("no mail address or no mail program"));
    }
    let host = bu_sys::system_fields()?[1].clone();
    let mut sender = Command::new(MAILER)
        .args(["-FAnacron", "-odi"])
        .arg(OsStr::from_bytes(to))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = sender.stdin.take().unwrap();
    output.rewind()?;
    let written = (|| {
        writeln!(input, "From: Anacron <{user}>")?;
        for (part, end) in [(&b"To: "[..], to), (b"Subject: Anacron job '", &job.id)] {
            input.write_all(part)?;
            input.write_all(end)?;
            if part.starts_with(b"To") {
                input.write_all(b"\n")?;
            }
        }
        writeln!(input, "' on {}", host.display())?;
        input.write_all(b"Content-Type: text/plain; charset=US-ASCII\n\n")?;
        io::copy(&mut output, &mut input).map(|_| ())
    })();
    drop(input);
    let status = sender.wait()?;
    written?;
    if !status.success() {
        return Err(io::Error::other("the mail program failed"));
    }
    Ok(())
}
/// A file without a name, which holds a job's output until the job ends.
fn anonymous() -> io::Result<File> {
    let mut bytes = [0u8; 16];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let path = std::env::temp_dir().join(format!(".anacron-{:032x}", u128::from_ne_bytes(bytes)));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}
impl Options<'_> {
    fn tell(&self, message: &str) {
        tell(self.quiet, message)
    }
    /// The jobs to consider: in the order of the patterns, or else of the table.
    fn chosen(&self, jobs: Vec<Job>) -> Vec<Job> {
        if self.patterns.is_empty() {
            return jobs;
        }
        let mut left: Vec<_> = jobs.into_iter().map(Some).collect();
        let mut out = Vec::new();
        for p in self.patterns {
            for slot in &mut left {
                if slot
                    .as_ref()
                    .is_some_and(|j| bu_walk::matches_bytes(p.as_bytes(), &j.id, false))
                {
                    out.extend(slot.take());
                }
            }
        }
        out
    }
    fn lock_folder(&self) -> io::Result<File> {
        let folder = File::open(self.spool)?;
        bu_sys::lock_exclusive(folder.as_fd()).map(|()| folder)
    }
    /// Whether this is the only anacron that runs jobs without a date file.
    fn is_alone(&self) -> bool {
        self.folder.get_or_init(|| self.lock_folder().ok()).is_some()
    }
    /// Whether another anacron does that.
    fn has_other(&self) -> bool {
        !matches!(self.folder.get(), Some(Some(_)))
            && self.lock_folder().is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
    }
    /// Open and lock the job's date file. If another anacron has the lock, the error is `WouldBlock`.
    fn date_file(&self, job: &Job) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
            .open(self.spool.join(OsStr::from_bytes(&job.id)))?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(invalid());
        }
        bu_sys::lock_exclusive(file.as_fd()).map(|()| file)
    }
    /// The job's date file, locked, unless the job is not due or runs already. On a full disk it can
    /// have none, and counts as due.
    fn claim(&self, job: &Job, date: &str) -> io::Result<Option<Option<File>>> {
        let busy = || {
            self.tell(&format!(
                "Job `{}' locked by another anacron - skipping",
                String::from_utf8_lossy(&job.id)
            ));
            Ok(None)
        };
        let mut file = self.date_file(job);
        let is_full = matches!(&file, Err(e) if e.kind() == io::ErrorKind::StorageFull);
        let alone = is_full && !self.update && self.is_alone();
        if alone {
            // Another one can have made it just before it could see the lock on the folder.
            file = self.date_file(job);
        }
        let mut file = match file {
            Err(e) if alone && e.kind() == io::ErrorKind::StorageFull => {
                self.tell(&format!(
                    "Job `{}' runs without a timestamp file: {}",
                    String::from_utf8_lossy(&job.id),
                    bu_diag::file_error(&e)
                ));
                return Ok(Some(None));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return busy(),
            file => file?,
        };
        let mut previous = Vec::new();
        Read::by_ref(&mut file)
            .take(32)
            .read_to_end(&mut previous)?;
        // A date that cannot be read counts as none, and so does one in the future.
        let last = day(previous.trim_ascii());
        // A job without one can be waiting or running in an anacron that had no room for the file.
        if last.is_err() && !self.update && self.has_other() {
            return busy();
        }
        if !self.force && !self.update {
            if let Ok(then) = last {
                let elapsed = day(date.as_bytes())? - then;
                if elapsed >= 0 && elapsed < job.period.days(date.as_bytes())? {
                    return Ok(None);
                }
            }
        }
        Ok(Some(Some(file)))
    }
    /// Wait for the delay, run the command, mail its output, and record the date.
    fn run(&self, job: &Job, file: Option<File>, start: Instant) -> io::Result<bool> {
        let name = String::from_utf8_lossy(&job.id);
        if !self.now {
            let delay = Duration::from_secs(u64::from(job.delay) * 60);
            if let Some(left) = delay.checked_sub(start.elapsed()) {
                bu_sys::screen::poll_input(None, left)?;
            }
            if let Some(range) = job.env.get(b"START_HOURS_RANGE") {
                match hours(range) {
                    Some(hours) => {
                        if !hours.contains(&number(today("%H")?.as_bytes())?) {
                            return Ok(false);
                        }
                    }
                    None => self.tell(&format!(
                        "START_HOURS_RANGE `{}' is not a range of hours - job `{name}' starts at any hour",
                        String::from_utf8_lossy(range).escape_debug()
                    )),
                }
            }
        }
        self.tell(&format!("Job `{name}' started"));
        let mut cmd = Command::new(
            job.env
                .get(b"SHELL")
                .map_or(OsStr::new("/bin/sh"), |x| OsStr::from_bytes(x)),
        );
        for (k, v) in job.env.iter() {
            cmd.env(OsStr::from_bytes(k), OsStr::from_bytes(v));
        }
        cmd.arg("-c")
            .arg(OsStr::from_bytes(&job.command))
            .current_dir("/")
            .stdin(Stdio::null());
        // Without a file for the output it is lost, and the job runs all the same.
        let output = anonymous();
        match &output {
            Ok(file) => cmd.stdout(file.try_clone()?).stderr(file.try_clone()?),
            Err(_) => cmd.stdout(Stdio::null()).stderr(Stdio::null()),
        };
        let status = cmd.status()?;
        let mut how = match (status.code(), status.signal()) {
            (Some(0), _) => String::new(),
            (Some(n), _) => format!(" (exit status: {n})"),
            (None, n) => format!(" due to signal {}", n.unwrap_or_default()),
        };
        let output = match output {
            Ok(file) => Some(file).filter(|file| file.metadata().is_ok_and(|meta| meta.len() > 0)),
            Err(e) => {
                how.push_str(&format!(" (cannot keep output: {})", bu_diag::file_error(&e)));
                None
            }
        };
        if let Some(output) = output {
            let user =
                bu_sys::identity::session::account_by_uid(Path::new("/"), bu_sys::user_ids().0)
                    .map_or_else(
                        || "root".to_owned(),
                        |a| OsStr::new(&a.name).to_string_lossy().into_owned(),
                    );
            let to = job.env.get(b"MAILTO").map_or(user.as_bytes(), |v| v);
            if to.is_empty() {
                how.push_str(" (output discarded)");
            } else if let Err(e) = deliver(job, output, to, &user) {
                how.push_str(&format!(
                    " (cannot mail output: {})",
                    bu_diag::file_error(&e)
                ));
            } else {
                how.push_str(" (mailing output)");
            }
        }
        self.tell(&format!("Job `{name}' terminated{how}"));
        // The job may have made room for it.
        let recorded = match file {
            Some(file) => Ok(file),
            None => self.date_file(job),
        };
        recorded.and_then(|mut file| self.record(&mut file)).inspect_err(|e| {
            let why = bu_diag::file_error(e);
            self.tell(&format!("Cannot write timestamp file for job `{name}', so it runs again the next time: {why}"));
        })?;
        Ok(true)
    }
    fn record(&self, file: &mut File) -> io::Result<()> {
        file.rewind()?;
        writeln!(file, "{}", today("%Y%m%d")?)?;
        file.set_len(9)
    }
    pub fn execute(&self, jobs: Vec<Job>) -> io::Result<()> {
        let start = Instant::now();
        let date = today("%Y%m%d")?;
        let shown = today("%Y-%m-%d")?;
        let mut jobs = self.chosen(jobs);
        // One job that cannot start does not keep the others from running. The
        // first failure is the result.
        let mut result = Ok(());
        let claim = |job: &Job, result: &mut io::Result<()>| {
            self.claim(job, &date).unwrap_or_else(|e| {
                self.tell(&format!(
                    "Cannot open timestamp file for job `{}': {}",
                    String::from_utf8_lossy(&job.id),
                    bu_diag::file_error(&e)
                ));
                keep(result, Err(e));
                None
            })
        };
        if self.update {
            for job in &jobs {
                if let Some(Some(mut file)) = claim(job, &mut result) {
                    let done = self.record(&mut file);
                    if done.is_ok() {
                        self.tell(&format!(
                            "Updated timestamp for job `{}' to {shown}",
                            String::from_utf8_lossy(&job.id)
                        ));
                    }
                    keep(&mut result, done);
                }
            }
            return result;
        }
        self.tell(&format!(
            "Anacron (Wonderland) {} started on {shown}",
            self.version
        ));
        if !self.now {
            jobs.sort_by_key(|j| j.delay);
        }
        let mut ready = Vec::new();
        for job in jobs {
            if let Some(file) = claim(&job, &mut result) {
                let name = String::from_utf8_lossy(&job.id);
                self.tell(&if self.now {
                    format!("Will run job `{name}'")
                } else {
                    format!("Will run job `{name}' in {} min.", job.delay)
                });
                ready.push((job, file));
            }
        }
        if self.serial && !ready.is_empty() {
            self.tell("Jobs will be executed sequentially");
        }
        let mut count = 0;
        let mut settle =
            |ran: io::Result<bool>| keep(&mut result, ran.map(|ran| count += u32::from(ran)));
        if self.serial {
            for (job, file) in ready {
                settle(self.run(&job, file, start));
            }
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = ready
                    .into_iter()
                    .map(|(job, file)| scope.spawn(move || self.run(&job, file, start)))
                    .collect();
                for h in handles {
                    settle(
                        h.join()
                            .unwrap_or_else(|_| Err(io::Error::other("job worker failed"))),
                    );
                }
            });
        }
        self.tell(&format!(
            "Normal exit ({count} job{} run)",
            if count == 1 { "" } else { "s" }
        ));
        result
    }
}
/// Keep the first failure.
fn keep(result: &mut io::Result<()>, next: io::Result<()>) {
    if result.is_ok() {
        *result = next
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_and_names() {
        assert_eq!(day(b"20240301").unwrap() - day(b"20240228").unwrap(), 2);
        assert_eq!(parse(b"1 0 ../escape echo x\n", "t").0.len(), 0);
        assert_eq!(
            parse(b"1 0 a\xff echo \xfe\n", "t").0[0].command,
            b"echo \xfe"
        );
    }
    #[test]
    fn months_and_years() {
        for (today, days) in [
            ("20260315", 28),
            ("20260410", 30),
            ("20260831", 31),
            ("20280229", 29),
            ("20290105", 31),
        ] {
            assert_eq!(
                Period::Month.days(today.as_bytes()).unwrap(),
                days,
                "{today}"
            );
            assert_eq!(Period::Year.days(today.as_bytes()).unwrap(), 365);
        }
    }
    /// For the tests that start jobs, and the one that gives a lock back: between fork and exec, a
    /// child of another thread has every open file of this process, and with it every lock.
    static CHILDREN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn options(spool: &Path) -> Options<'_> {
        Options {
            spool,
            patterns: &[],
            update: false,
            force: false,
            serial: false,
            now: true,
            quiet: true,
            version: "",
            folder: OnceLock::new(),
        }
    }
    /// The first one had no room for the date file, and there is room now.
    #[test]
    fn a_job_that_waits_without_a_date_file_does_not_run_in_a_second_one() {
        let _children = CHILDREN.lock();
        let spool = std::env::temp_dir().join(format!("anacron-second-{}", std::process::id()));
        std::fs::create_dir_all(&spool).unwrap();
        std::fs::write(spool.join("old"), "20200101\n").unwrap();
        let (first, second) = (options(&spool), options(&spool));
        assert!(first.is_alone());
        let jobs = parse(b"1 0 new true\n1 0 old true\n", "t").0;
        let claims = |by: &Options<'_>| {
            [0, 1].map(|n| by.claim(&jobs[n], "20260101").unwrap().is_some())
        };
        let during = claims(&second);
        drop(first);
        let after = claims(&second);
        std::fs::remove_dir_all(&spool).unwrap();
        assert_eq!((during, after), ([false, true], [true, true]));
    }
    #[test]
    fn a_late_date_goes_into_no_other_file() {
        let _children = CHILDREN.lock();
        let spool = std::env::temp_dir().join(format!("anacron-late-{}", std::process::id()));
        std::fs::create_dir_all(&spool).unwrap();
        let other = spool.join("other");
        std::fs::write(&other, "something of somebody\n").unwrap();
        std::fs::hard_link(&other, spool.join("job")).unwrap();
        let options = options(&spool);
        let jobs = parse(b"1 0 job true\n1 0 free true\n", "t").0;
        let ran = [0, 1].map(|n| options.run(&jobs[n], None, Instant::now()).is_ok());
        let text = std::fs::read_to_string(&other).unwrap();
        let date = std::fs::read(spool.join("free")).unwrap();
        std::fs::remove_dir_all(&spool).unwrap();
        assert_eq!((ran, text.as_str(), date.len()), ([false, true], "something of somebody\n", 9));
    }
    #[test]
    fn a_date_file_that_cannot_be_opened_does_not_stop_the_others() {
        let _children = CHILDREN.lock();
        let spool = std::env::temp_dir().join(format!("anacron-{}", std::process::id()));
        std::fs::create_dir_all(spool.join("bad")).unwrap();
        let mut options = options(&spool);
        let table = b"1 0 good true\n1 0 bad true\n1 0 last true\n";
        for update in [false, true] {
            options.update = update;
            assert!(options.execute(parse(table, "t").0).is_err());
            for name in ["good", "last"] {
                let date = std::fs::read(spool.join(name)).unwrap();
                assert_eq!(date.len(), 9, "{name}");
                std::fs::remove_file(spool.join(name)).unwrap();
            }
        }
        std::fs::remove_dir_all(spool).unwrap();
    }
    #[test]
    fn ranges_of_hours() {
        assert_eq!(hours(b"3-22"), Some(3..22));
        assert_eq!(hours(b" 0 - 24 "), Some(0..24));
        for wrong in [
            "", "x", "3", "3-", "-5", "22-3", "5-5", "0-25", "0-3-24", "5-x",
        ] {
            assert_eq!(hours(wrong.as_bytes()), None, "{wrong}");
        }
    }
    #[test]
    fn a_wrong_line_does_not_stop_the_others() {
        let (jobs, complaints) = parse(b"@yearly 1 y a \\\n b\n@often 1 x a\nword\n7 2 w c\n", "t");
        assert!(jobs[0].period == Period::Year && jobs[0].command == b"a  b");
        assert!(jobs[1].period == Period::Days(7) && jobs.len() == 2);
        assert_eq!(
            complaints,
            [
                "t: Unknown named period on line 3, skipping",
                "Invalid syntax in t on line 4 - skipping this line"
            ]
        );
    }
}
