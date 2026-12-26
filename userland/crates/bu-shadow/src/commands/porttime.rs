//! logoutd(8), a daemon that ends the logins that porttime(5) does not allow. With -R, one look
//! that ends nothing.
use super::*;
use bu_proc::Proc;
use bu_sys::{
    launch, process, shell,
    terminal::{oflag, O_NOCTTY},
    OpenFlags,
};
use bu_utmp as ut;
use std::{
    fs::File,
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    thread,
    time::Duration,
};

/// The time between two looks at the logins.
const ROUND: Duration = Duration::from_secs(60);
/// The time from the message to SIGHUP, and from that to SIGKILL.
const GRACE: Duration = Duration::from_secs(10);
/// authpriv, as the original logs.
const NOTICE: u8 = 85;
const WARNING: u8 = 84;

fn log(priority: u8, text: &str) {
    let tag = format!("logoutd[{}]", std::process::id());
    // Without a syslogd there is nobody to tell.
    let _ = bu_syslog::local(priority, tag.as_bytes(), text.as_bytes());
}

/// A range of times. A time is a number such as 1730, and the days are bits from Sunday on.
#[derive(Debug, PartialEq)]
struct Window {
    days: u8,
    from: u32,
    to: u32,
}
impl Window {
    fn holds(&self, day: u32, time: u32) -> bool {
        let inside = if self.from <= self.to {
            (self.from..=self.to).contains(&time)
        } else {
            time >= self.from || time <= self.to
        };
        self.days & 1 << day != 0 && inside
    }
}

/// How a line can be wrong. The original skips one kind, and reads no further at the other.
#[derive(Debug, PartialEq)]
enum Wrong {
    Skipped,
    Last,
}

struct Rule {
    lines: Vec<Vec<u8>>,
    users: Vec<Vec<u8>>,
    times: Vec<Window>,
}
impl Rule {
    fn parse(line: &[u8]) -> std::result::Result<Self, Wrong> {
        let mut fields = line.splitn(3, |b| *b == b':');
        let (lines, users) = match (fields.next(), fields.next()) {
            (Some(lines), Some(users)) => (lines, users),
            _ => return Err(Wrong::Skipped),
        };
        let times = fields.next().ok_or(Wrong::Last)?;
        let list = |field| members(field).map(<[u8]>::to_vec).collect();
        let times = match times.strip_suffix(b",").unwrap_or(times) {
            [] if times.is_empty() => Vec::new(),
            times => times
                .split(|b| *b == b',')
                .map(window)
                .collect::<std::result::Result<_, _>>()?,
        };
        Ok(Self {
            lines: list(lines),
            users: list(users),
            times,
        })
    }
    fn is_for(&self, record: &ut::Record) -> bool {
        // In the name of a terminal, a star stands for all that follows.
        let line = self
            .lines
            .iter()
            .any(|item| match item.iter().position(|b| *b == b'*') {
                Some(star) => record.line.starts_with(&item[..star]),
                None => *item == record.line,
            });
        line && self
            .users
            .iter()
            .any(|item| item == b"*" || *item == record.user)
    }
}

/// One of the times of a rule, such as WkSa0900-1700.
fn window(mut text: &[u8]) -> std::result::Result<Window, Wrong> {
    const DAYS: [(&[u8], u8); 9] = [
        (b"Su", 1),
        (b"Mo", 2),
        (b"Tu", 4),
        (b"We", 8),
        (b"Th", 16),
        (b"Fr", 32),
        (b"Sa", 64),
        (b"Wk", 62),
        (b"Al", 127),
    ];
    let mut days = 0;
    while text.first().is_some_and(u8::is_ascii_alphabetic) {
        let (day, rest) = text.split_at_checked(2).ok_or(Wrong::Skipped)?;
        days |= DAYS
            .iter()
            .find(|(name, _)| *name == day)
            .ok_or(Wrong::Last)?
            .1;
        text = rest;
    }
    let dash = text.iter().position(|b| *b == b'-').ok_or(Wrong::Skipped)?;
    let time = |digits: &[u8]| {
        let time = number(digits).map_err(|_| Wrong::Skipped)?;
        if time <= 2400 && time % 100 < 60 {
            Ok(time)
        } else {
            Err(Wrong::Skipped)
        }
    };
    Ok(Window {
        days: if days == 0 { 127 } else { days },
        from: time(&text[..dash])?,
        to: time(&text[dash + 1..])?,
    })
}

/// The rules of porttime(5), and a line for each mistake in them.
fn rules(text: &[u8]) -> (Vec<Rule>, Vec<String>) {
    let (mut rules, mut wrong) = (Vec::new(), Vec::new());
    for (index, line) in text.split(|b| *b == b'\n').enumerate() {
        let start = line.trim_ascii_start();
        if start.is_empty() || start.starts_with(b"#") {
            continue;
        }
        match Rule::parse(line) {
            Ok(rule) => rules.push(rule),
            Err(kind) => {
                let effect = match kind {
                    Wrong::Skipped => "it does nothing",
                    Wrong::Last => "neither it nor the lines after it do anything",
                };
                wrong.push(format!(
                    "/etc/porttime: line {} is wrong, so {effect}",
                    index + 1
                ));
                if kind == Wrong::Last {
                    break;
                }
            }
        }
    }
    (rules, wrong)
}

/// The first rule for a login decides, and one that no rule is for may stay.
fn allowed(rules: &[Rule], record: &ut::Record, day: u32, time: u32) -> bool {
    let rule = rules.iter().find(|rule| rule.is_for(record));
    rule.is_none_or(|rule| rule.times.iter().any(|window| window.holds(day, time)))
}

/// The logins that the rules do not allow now.
fn denied_now(root: &Path, rules: &[Rule], records: &[u8]) -> Result<Vec<ut::Record>> {
    let clock = ut::date(&zone(root), ut::now(), "%w%H%M");
    let (day, time) = clock.as_bytes().split_first().ok_or("missing clock")?;
    let (day, time) = (number(&[*day])?, number(time)?);
    let mut found = ut::read(records).map_err(ioerr)?;
    found.retain(|record| record.active() && !allowed(rules, record, day, time));
    Ok(found)
}

/// Read a file that ends logins, unless another account than root could have written it.
fn trusted_file(path: &Path, writers: u32) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let found = file.metadata()?;
    if !found.is_file() || found.uid() != 0 || found.mode() & writers != 0 {
        return Err(io::Error::other("others than root can write it"));
    }
    let mut text = Vec::new();
    io::Read::read_to_end(&mut file, &mut text)?;
    Ok(text)
}

fn tell(record: &ut::Record) -> io::Result<()> {
    let path = Path::new("/dev").join(OsStr::from_bytes(&record.line));
    let mut terminal = File::options()
        .write(true)
        .custom_flags(O_NOCTTY | OpenFlags::NONBLOCK as i32 | OpenFlags::NOFOLLOW as i32)
        .open(path)?;
    // This fails for all that is no terminal, such as the display of a desktop.
    let modes = bu_sys::terminal_attributes(terminal.as_fd())?;
    let text = fs::read("/etc/logoutd.mesg").unwrap_or(b"login time exceeded\n\n".to_vec());
    // A full-screen program may have told the terminal not to start its lines at the left.
    let returns = oflag::OPOST | oflag::ONLCR;
    let end: &[u8] = if modes.c_oflag & returns == returns {
        b"\n"
    } else {
        b"\r\n"
    };
    terminal.write_all(&text.split(|b| *b == b'\n').collect::<Vec<_>>().join(end))
}

/// When a process started, in the clock ticks of proc_pid_stat(5).
fn start(files: &Proc, pid: i32) -> Option<i128> {
    files.stat(u32::try_from(pid).ok()?).ok()?.field(22)
}

/// When the process of a record started, if it is still the one that logged in: a record can
/// outlive it, and the numbers of the process and of the terminal then go to others.
fn login_start(root: &Path, record: &ut::Record) -> Option<i128> {
    let files = Proc::new(root);
    let pid = u32::try_from(record.pid).ok().filter(|pid| *pid > 1)?;
    let started = start(&files, record.pid)?;
    let path = root.join("dev").join(OsStr::from_bytes(&record.line));
    let is_device = fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device());
    // A terminal goes with its login. Only what never was one, such as the display :0 of a
    // desktop or the session of an FTP server, has no device all the same.
    let is_terminal = [&b"pts/"[..], b"tty", b"console"]
        .iter()
        .any(|name| record.line.starts_with(name));
    if is_terminal && !is_device {
        return None;
    }
    let owner = |pid| -> Option<u32> {
        let status = files.status(pid).ok()?;
        let mut ids = status.get(b"Uid")?.split(u8::is_ascii_whitespace);
        let id = ids.find(|word| !word.is_empty())?;
        std::str::from_utf8(id).ok()?.parse().ok()
    };
    let is_user = |id| files.user(id).is_ok_and(|name| name == record.user);
    let id = owner(pid)?;
    // The process of a terminal window has no terminal itself, so the user is what counts.
    if is_user(id) && (id != 0 || !is_device) {
        return Some(started);
    }
    if id != 0 || !is_device {
        return None;
    }
    // Many programs are root's, and so is login(1), which waits for the shell. It is known by
    // that shell: the user's, on this terminal, with nobody else's process in between.
    let all = files.select(|_| true).ok()?;
    let mut below = vec![pid];
    let mut next = 0;
    while let Some(&pid) = below.get(next) {
        next += 1;
        let (Some(id), Some(stat)) = (owner(pid), all.iter().find(|stat| stat.pid == pid)) else {
            continue;
        };
        // The console has a second name, which is the one that its processes show.
        let is_there = bu_proc::terminal(stat.tty).as_bytes() == record.line
            || stat.tty != 0 && record.line == b"console";
        if is_user(id) && is_there {
            return Some(started);
        }
        if is_user(id) || id == 0 {
            below.extend(all.iter().filter(|stat| stat.ppid == pid).map(|stat| stat.pid));
        }
    }
    None
}

/// End one login, whose process started at this time: a message, SIGHUP, and SIGKILL.
fn log_off(record: &ut::Record, started: i128) {
    // SIGHUP may take the terminal away, but not the start of the process.
    let runs = || start(&Proc::new("/"), record.pid) == Some(started);
    if tell(record).is_ok() {
        thread::sleep(GRACE);
    }
    if !runs() {
        // It ended by itself.
        return;
    }
    let _ = process::kill(-record.pid, bu_sys::Signal::HUP.number());
    thread::sleep(GRACE);
    let gone = bu_sys::process_gone(record.pid);
    if gone || runs() {
        // Where the shell is gone, what it left in its group may still be there.
        let _ = process::kill(-record.pid, bu_sys::Signal::KILL.number());
    }
    let (user, line) = (shown(&record.user), String::from_utf8_lossy(&record.line));
    log(
        NOTICE,
        &format!("logged off user '{user}' on '/dev/{line}'"),
    );
}

/// Become a daemon. The parent leaves with the answer `true`.
fn detach() -> io::Result<bool> {
    if let shell::Fork::Parent(_) = shell::fork()? {
        return Ok(true);
    }
    process::setsid()?;
    std::env::set_current_dir("/")?;
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for fd in 0..3 {
        launch::redirect(&null, fd)?;
    }
    Ok(false)
}

fn serve() -> Result<()> {
    let root = Path::new("/");
    // The last text of the rules, and the last trouble with a file: each is logged once.
    let mut known = Vec::new();
    let mut trouble = String::new();
    let mut current = Vec::new();
    loop {
        let mut read = |name: &str, writers| match trusted_file(Path::new(name), writers) {
            Ok(text) => text,
            // Without rules or without logins, there is nothing to end.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                let text = format!("cannot use {name}: {}", bu_sys::errno::reason(&e));
                if text != trouble {
                    log(WARNING, &text);
                    trouble = text;
                }
                Vec::new()
            }
        };
        let text = read("/etc/porttime", 0o022);
        // The group utmp may write the login records on Debian.
        let records = read("/run/utmp", 0o002);
        if text != known {
            let (rules, wrong) = rules(&text);
            wrong.iter().for_each(|line| log(WARNING, line));
            (current, known) = (rules, text);
        }
        for record in denied_now(root, &current, &records).unwrap_or_default() {
            if let Some(started) = login_start(root, &record) {
                // Without a thread, the next round tries again.
                let _ = thread::Builder::new()
                    .stack_size(128 << 10)
                    .spawn(move || log_off(&record, started));
            }
        }
        thread::sleep(ROUND);
    }
}

pub(super) fn run(root: &Path, offline: bool) -> Result<()> {
    if offline {
        let text = read(root, "porttime", 0o644)?.ok_or("missing porttime")?;
        let (rules, wrong) = rules(&text);
        for line in wrong {
            let _ = writeln!(io::stderr(), "logoutd: {line}");
        }
        let live = root.join("run/utmp");
        if !fs::symlink_metadata(&live).map_err(ioerr)?.is_file() {
            return Err("unsafe login records".into());
        }
        for record in denied_now(root, &rules, &fs::read(&live).map_err(ioerr)?)? {
            let line = [record.user.as_slice(), b" ", &record.line, b"\n"].concat();
            io::stdout().write_all(&line).map_err(ioerr)?;
        }
        return Ok(());
    }
    if cfg!(target_os = "freebsd") {
        return Err(
            "FreeBSD keeps no login records in /run/utmp, so there is nothing to watch".into(),
        );
    }
    if detach().map_err(ioerr)? {
        return Ok(());
    }
    serve()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who may stay of ann on pts/0 and bob on pts/1.
    fn stay(text: &str, day: u32, time: u32) -> String {
        let (rules, _) = rules(text.as_bytes());
        let mut names = Vec::new();
        for (line, user) in [("pts/0", "ann"), ("pts/1", "bob")] {
            let record = ut::Record {
                line: line.into(),
                user: user.into(),
                ..Default::default()
            };
            if allowed(&rules, &record, day, time) {
                names.push(user);
            }
        }
        names.join(" ")
    }

    // What the logoutd of shadow 4.13 does with the same lines, a clock of ours, and two
    // terminals. It is the last version whose lists work: 4.17.4, the one in Debian 13, passes
    // over the last item of each.
    #[test]
    fn the_first_rule_for_a_login_decides() {
        for (rules, expected) in [
            ("", "ann bob"),
            ("*:*:", ""),
            ("*:*:Al0000-1159", ""),
            ("*:*:Al0000-1200", "ann bob"),
            ("*:*:1201-1300", ""),
            ("*:*:Wk0900-1700", "ann bob"),
            ("*:*:SaSu0000-2400", ""),
            ("*:*:Fr0000-2400,Th1100-1300", "ann bob"),
            ("*:*:Al1700-0900", ""),
            ("*:*:Al1300-1200", "ann bob"),
            ("*:*:Al12-13", ""),
            ("*:ann:Al0000-2400\n*:*:", "ann"),
            ("*:ann:Al1300-1400\n*:ann:Al0000-2400", "bob"),
            ("tty1,pts/1:*:", "ann"),
            ("pts/*:*:", ""),
            ("/dev/pts/0:*:", "ann bob"),
            ("*:an*:", "ann bob"),
            ("# *:*:\n\n*:bob:", "ann"),
        ] {
            assert_eq!(stay(rules, 4, 1200), expected, "{rules}");
        }
        // A range over midnight belongs to the day that it is now, not to the evening before.
        assert_eq!(stay("*:*:We1700-0900", 4, 800), "");
        assert_eq!(stay("*:*:Th1700-0900", 4, 800), "ann bob");
    }

    /// A record can outlive its login, and the number of the process then goes to another.
    #[test]
    fn a_record_ends_only_its_own_login() {
        let root = std::env::temp_dir().join(format!("logoutd-{}", std::process::id()));
        for directory in ["proc/70", "proc/71", "etc", "dev/pts"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        // The files of /dev only have to be of the right kind.
        std::os::unix::fs::symlink("/dev/null", root.join("dev/pts/3")).unwrap();
        let file = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
        file(
            "etc/passwd",
            "ann:x:1000:1000::/:/bin/sh\nbob:x:1001:1001::/:/bin/sh\n",
        );
        // Field 7 is the terminal, and 136 is the major number of pts/0.
        let program = |pid: u32, parent: u32, uid: u32, terminal: u32| {
            let zeros = "0 ".repeat(14);
            file(
                &format!("proc/{pid}/stat"),
                &format!("{pid} (sh) S {parent} {pid} {pid} {terminal} {zeros}900 0 0\n"),
            );
            file(
                &format!("proc/{pid}/status"),
                &format!("Name:\tsh\nPid:\t{pid}\nUid:\t{uid}\t{uid}\n"),
            );
        };
        const PTS_3: u32 = 136 << 8 | 3;
        // Another program of hers on the terminal, which the process of the record did not start.
        let process = |uid, terminal| {
            program(70, 1, uid, terminal);
            program(71, 1, 1000, PTS_3);
        };
        let ends = |line: &str| {
            let record = ut::Record {
                pid: 70,
                line: line.into(),
                user: "ann".into(),
                ..Default::default()
            };
            login_start(&root, &record)
        };
        // Her window, whose program has no terminal itself, her desktop, and login, as root.
        process(1000, 0);
        assert_eq!((ends("pts/3"), ends(":0")), (Some(900), Some(900)));
        process(0, PTS_3);
        program(71, 70, 1000, PTS_3);
        assert_eq!(ends("pts/3"), Some(900));
        // The number and the terminal are now those of a login of bob: his shell, login as root
        // above his shell, and that shell with one of hers below it, from su.
        process(1001, PTS_3);
        assert_eq!(ends("pts/3"), None);
        process(0, PTS_3);
        assert_eq!(ends("pts/3"), None);
        program(71, 70, 1001, PTS_3);
        assert_eq!(ends("pts/3"), None);
        fs::create_dir_all(root.join("proc/72")).unwrap();
        program(72, 71, 1000, PTS_3);
        assert_eq!(ends("pts/3"), None);
        fs::remove_dir_all(root.join("proc/72")).unwrap();
        // The terminal is gone, or the number is that of a process of bob.
        process(1000, 0);
        assert_eq!((ends("pts/4"), ends("tty9")), (None, None));
        process(1001, 0);
        assert_eq!((ends("pts/3"), ends("pts/4"), ends(":0")), (None, None, None));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_wrong_line_is_skipped_or_ends_the_rules() {
        // The line after each of these allows nobody.
        for (line, expected) in [
            ("*", ""),
            ("*:bob:x", ""),
            ("*:bob:Mo,Al0000-2400", ""),
            ("*:bob:Al0000-2400 ", ""),
            ("*:bob:Al0000-2400:x", ""),
            ("*:bob:Al0000-2500", ""),
            ("*:bob:Al2360-2400", ""),
            ("*:bob:Al0000--2400", ""),
            ("*:bob:Al1300-1400,,Al0000-2400", ""),
            ("*:bob:Al0000-2400,", "bob"),
            ("*:bob:Al0-02400", "bob"),
            ("*:bob", "ann bob"),
            ("*:bob:al0000-2400", "ann bob"),
            ("x:*:Xx0000-2400", "ann bob"),
        ] {
            assert_eq!(stay(&format!("{line}\n*:*:"), 4, 1200), expected, "{line}");
        }
        let (_, wrong) = rules(b"# hours\n*:bob:x\n*:bob\nx\n");
        assert_eq!(
            wrong,
            [
                "/etc/porttime: line 2 is wrong, so it does nothing",
                "/etc/porttime: line 3 is wrong, so neither it nor the lines after it do anything",
            ]
        );
    }
}
