//! The checks of the system itself, in the order of each round.
use crate::{
    log::{cause, meaning, say, DEBUG, ERR, WARNING},
    path,
    programs::{no_process, number_and_text, Trial},
    Daemon, Down, FORK, HOT, KILLED, LATE, LOAD, NO_LOAD, UNCHANGED, UNREACHABLE,
};
use bu_sys::signal::SIGKILL;
use bu_proc::Proc;
use std::{
    fs::{self, File},
    io::{self, Read},
    net::{Ipv4Addr, UdpSocket},
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    sync::{
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// What is known of one target from the rounds before.
#[derive(Default)]
pub struct Retry {
    /// When it first failed.
    pub since: Option<Instant>,
    /// The repairs since it last passed.
    pub repairs: i32,
}
#[derive(Default)]
pub struct Target {
    pub name: Vec<u8>,
    pub retry: Retry,
}
impl Target {
    pub fn list(names: &[Vec<u8>]) -> Vec<Self> {
        let new = |name: &Vec<u8>| Self { name: name.clone(), ..Self::default() };
        names.iter().map(new).collect()
    }
}

type Answer = io::Result<Option<SystemTime>>;
pub struct Watched {
    pub target: Target,
    /// The seconds within which it has to change, or zero.
    pub change: i32,
    /// Its last time of change, and when the daemon first saw that one.
    changed: Option<(Option<SystemTime>, Instant)>,
    /// A question that a dead file server has yet to answer.
    pending: Option<Receiver<Answer>>,
}
impl Watched {
    pub fn new(name: &[u8], change: i32) -> Self {
        Self {
            target: Target { name: name.to_vec(), ..Target::default() },
            change,
            changed: None,
            pending: None,
        }
    }
}

pub struct Sensor {
    pub name: Vec<u8>,
    /// How many of the three warnings the last temperature was above.
    level: usize,
    broken: bool,
}
impl Sensor {
    pub fn new(name: &[u8]) -> Self {
        Self { name: name.to_vec(), level: 0, broken: false }
    }
}

pub struct Ping {
    pub target: Target,
    pub address: Ipv4Addr,
}

pub struct Test {
    pub target: Target,
    /// It came from the test directory, so it is its own repair.
    pub repairs: bool,
    running: Option<Running>,
    /// Why it could not be started, until that counts as its result.
    refused: Option<i32>,
    result: Option<i32>,
}
struct Running {
    trial: Arc<Mutex<Trial>>,
    start: Instant,
    /// It took too long, and got SIGKILL.
    killed: bool,
    /// The clock stops when this goes.
    _clock: Sender<()>,
}
impl Running {
    /// Start the clock of a test. It has a thread of its own, because a round can take longer
    /// than the test may, such as in a sync, and nobody could then say when the test ended.
    fn new(trial: Trial, limit: Option<Duration>, proc: &Arc<Proc>) -> Self {
        let start = Instant::now();
        let trial = Arc::new(Mutex::new(trial));
        let (clock, stopped) = channel();
        if let Some(limit) = limit {
            let (trial, proc) = (trial.clone(), proc.clone());
            let watch = move || {
                if stopped.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    let mut trial = held(&trial);
                    if !trial.ended(&proc) {
                        trial.late = true;
                    }
                }
            };
            // Without a thread, the rounds alone find what is late.
            let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(watch);
        }
        Self { trial, start, killed: false, _clock: clock }
    }
}
fn held(trial: &Mutex<Trial>) -> MutexGuard<'_, Trial> {
    trial.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Test {
    pub fn new(name: &[u8], repairs: bool) -> Self {
        Self {
            target: Target { name: name.to_vec(), ..Target::default() },
            repairs,
            running: None,
            refused: None,
            result: None,
        }
    }
}

/// The time between two moments in whole seconds. A round does not wake to the microsecond.
fn seconds(time: Duration) -> i64 {
    (time.as_secs_f64() + 0.5) as i64
}

/// How long a file system gets to say that a file is there.
const PATIENCE: Duration = Duration::from_secs(5);

/// The page that the numbers of watchdog.conf(5) count in. Debian's watchdog for ARM64 takes
/// the largest that a kernel for it can have.
pub const PAGE: u64 = if cfg!(all(target_arch = "aarch64", not(target_os = "macos"))) { 65536 } else { 4096 };

/// The file that shows whether the system can open one more.
const ANY_FILE: &str = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    "/proc/uptime"
} else {
    "/dev/null"
};

impl Daemon {
    pub fn check_all(&mut self) -> Result<(), Down> {
        if self.options.sync {
            bu_sys::sync_storage();
        }
        self.check_file_table()?;
        self.check_load()?;
        self.check_memory()?;
        self.check_temperature()?;
        self.check_files()?;
        self.check_processes()?;
        self.check_interfaces()?;
        self.check_pings()?;
        self.check_tests()
    }

    /// Every message that comes with a round shows only in one of `logtick` rounds.
    fn round_shows(&self) -> bool {
        self.verbose() && self.config.logtick > 0 && self.round % i64::from(self.config.logtick) == 0
    }

    /// Settle the result of a check: let it pass, let the target have more time, repair it, or
    /// stop the machine.
    fn judge(&mut self, target: &mut Target, code: i32, own: bool) -> Result<(), Down> {
        const NOT_YET: i32 = 245;
        let Target { name, retry } = target;
        match code {
            0 => {
                *retry = Retry::default();
                return Ok(());
            }
            NOT_YET => return Ok(()),
            // The rest of the round needs no repair any more.
            _ if self.stopped => return Ok(()),
            HOT | crate::RESET | FORK => return self.down(code),
            _ => (),
        }
        let limit = i64::from(self.config.retry_timeout);
        if limit > 0 {
            let Some(since) = retry.since else {
                retry.since = Some(Instant::now());
                return Ok(());
            };
            let spent = seconds(since.elapsed());
            if spent <= limit {
                if self.verbose() {
                    say!(self.log, DEBUG, format!("Retry at {spent} seconds for "), name);
                }
                return Ok(());
            }
            say!(self.log, WARNING, format!("Retry timed-out at {spent} seconds for "), name);
        }
        retry.repairs = retry.repairs.saturating_add(1);
        let most = self.config.repair_maximum;
        if most > 0 {
            if retry.repairs > most {
                say!(self.log, WARNING, format!("Repair count exceeded ({} for ", retry.repairs), name, ")");
                return self.down(code);
            }
            // Only a repair that counts gives the check its time again.
            retry.since = None;
            if self.verbose() {
                say!(self.log, DEBUG, format!("Repair attempt {} for ", retry.repairs), name);
            }
        }
        let number = code.to_string();
        if own {
            return self.mend(&name.clone(), &[b"repair", number.as_bytes(), name]);
        }
        match self.config.repair.clone() {
            Some(program) => self.mend(&program, &[number.as_bytes(), name]),
            None => self.down(code),
        }
    }
    fn mend(&mut self, program: &[u8], words: &[&[u8]]) -> Result<(), Down> {
        let result = self.repair(program, words)?;
        if result == 0 || self.stopped {
            return Ok(());
        }
        say!(self.log, ERR, "repair binary ", program, format!(" returned {result} = '{}'", meaning(result)));
        self.down(result)
    }

    fn check_file_table(&mut self) -> Result<(), Down> {
        let Err(e) = File::open(ANY_FILE) else {
            return Ok(());
        };
        say!(self.log, ERR, "cannot open ", ANY_FILE, " (", cause(&e), ")");
        const TABLE_FULL: i32 = 23;
        let code = e.raw_os_error().unwrap_or(FORK);
        if code == TABLE_FULL {
            say!(self.log, ERR, "file table overflow detected!");
            return self.down(FORK);
        }
        match self.config.repair.clone() {
            Some(program) => self.mend(&program, &[code.to_string().as_bytes()]),
            None => self.down(code),
        }
    }

    fn check_load(&mut self) -> Result<(), Down> {
        let most = self.config.load;
        if self.no_load || most.iter().all(|&n| n <= 0) {
            return Ok(());
        }
        let text = match self.proc.read("loadavg") {
            Ok(text) => text,
            Err(e) => {
                say!(self.log, ERR, "cannot open /proc/loadavg (", cause(&e), ")");
                self.no_load = true;
                return Ok(());
            }
        };
        let numbers: Vec<i64> = String::from_utf8_lossy(&text)
            .split_whitespace()
            .map_while(|word| word.parse::<f64>().ok())
            .map(|load| load as i64)
            .take(3)
            .collect();
        let mut target = std::mem::take(&mut self.load);
        let code = if let [one, five, fifteen] = numbers[..] {
            if self.round_shows() {
                say!(self.log, DEBUG, format!("current load is {one} {five} {fifteen}"));
            }
            let over = numbers.iter().zip(most).any(|(&load, most)| most > 0 && load > most.into());
            if over {
                let [a, b, c] = most;
                let text = format!(
                    "loadavg {one} {five} {fifteen} is higher than the given threshold {a} {b} {c}!"
                );
                say!(self.log, ERR, text);
            }
            if over { LOAD } else { 0 }
        } else {
            say!(self.log, ERR, "/proc/loadavg does not contain any data (read = ", text, ")");
            NO_LOAD
        };
        let result = self.judge(&mut target, code, false);
        self.load = target;
        result
    }

    fn check_memory(&mut self) -> Result<(), Down> {
        let (least, most) = (self.config.min_memory, self.config.max_swap);
        let block = u64::try_from(self.config.allocatable).unwrap_or(0) * PAGE;
        if self.no_memory || (least <= 0 && most <= 0 && block == 0) {
            return Ok(());
        }
        let text = match self.proc.read("meminfo") {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(e) => {
                say!(self.log, ERR, "cannot open /proc/meminfo (", cause(&e), ")");
                self.no_memory = true;
                return Ok(());
            }
        };
        let size = |key: &str| -> u64 {
            let mut lines = text.lines();
            let value = lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(':'));
            value.and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0)
        };
        let pages = |n: i32| u64::try_from(n).unwrap_or(0) * (PAGE / 1024);
        let mut short = false;
        if least > 0 || most > 0 {
            let free = size("MemFree") + size("Buffers") + size("Cached");
            let swap = size("SwapFree");
            let used = size("SwapTotal").saturating_sub(swap);
            if self.round_shows() {
                let text = format!("currently there are {free} kB usable memory and {used} of {swap} swap used");
                say!(self.log, DEBUG, text);
            }
            if least > 0 && free < pages(least) {
                say!(self.log, ERR, format!("memory available {free} kB is less than {least} pages"));
                short = true;
            }
            if most > 0 && used > pages(most) {
                say!(self.log, ERR, format!("swap used {used} kB is more than {most} pages"));
                short = true;
            }
        }
        // To write to more than there is would have the kernel end some program for it. So the
        // block is only tried where the kernel says that it has the room.
        if block > 0 {
            let room = (size("MemAvailable") + size("SwapFree")) * 1024;
            let mut memory: Vec<u8> = Vec::new();
            if block > room || memory.try_reserve_exact(block as usize).is_err() {
                let text = format!("cannot allocate {block} bytes (errno = 12 = 'Cannot allocate memory')");
                say!(self.log, ERR, text);
                short = true;
            } else {
                memory.resize(block as usize, 0);
                std::hint::black_box(&memory);
            }
        }
        const NO_MEMORY: i32 = 12;
        if short { self.down(NO_MEMORY) } else { Ok(()) }
    }

    /// The temperature that a sensor gives, in thousandths of a degree.
    fn temperature(&self, sensor: &Sensor) -> Option<i64> {
        let name = &sensor.name;
        let text = match fs::read(path(name)) {
            Ok(text) => text,
            Err(e) => {
                say!(self.log, ERR, "failed to open ", name, " (", bu_sys::errno::reason(&e), ")");
                return None;
            }
        };
        if text.is_empty() {
            say!(self.log, ERR, "failed to read ", name, " (it is empty)");
            return None;
        }
        let text = String::from_utf8_lossy(&text);
        let text = text.trim();
        let digits = text.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || i == 0 && "+-".contains(c)));
        let heat = text[..digits.map_or(text.len(), |(i, _)| i)].parse().unwrap_or(0);
        if self.round_shows() || self.round == 0 && self.verbose() {
            say!(self.log, DEBUG, format!("current temperature is {:.3} for ", heat as f64 / 1000.0), name);
        }
        Some(heat)
    }
    /// A sensor that cannot be read at the start is not there on this machine.
    pub fn find_sensors(&mut self) {
        let mut sensors = std::mem::take(&mut self.sensors);
        for sensor in &mut sensors {
            if self.temperature(sensor).is_none() {
                say!(self.log, WARNING, "Disabling temperature check for ", sensor.name);
                sensor.broken = true;
            }
        }
        self.sensors = sensors;
    }
    fn check_temperature(&mut self) -> Result<(), Down> {
        let most = i64::from(self.config.max_temperature);
        let steps = [90, 95, 98].map(|percent| most * percent / 100);
        let mut sensors = std::mem::take(&mut self.sensors);
        let mut result = Ok(());
        for sensor in sensors.iter_mut().filter(|sensor| !sensor.broken) {
            let Some(heat) = self.temperature(sensor) else {
                continue;
            };
            let heat = heat / 1000;
            let level = steps.iter().filter(|&&step| heat > step).count();
            if level > sensor.level {
                let text = format!("temperature increases above {} (", steps[level - 1]);
                say!(self.log, WARNING, text, sensor.name, ")");
            } else if level == 0 && sensor.level > 0 {
                say!(self.log, WARNING, "temperature now OK again for ", sensor.name);
            }
            sensor.level = level;
            if heat >= most {
                let text = format!("it is too hot inside (temperature = {heat} >= {most} for ");
                say!(self.log, ERR, text, sensor.name, ")");
                result = result.and(self.down(HOT));
            }
        }
        self.sensors = sensors;
        result
    }

    /// Ask for the time of a file. The answer comes through a thread, because a file system
    /// whose server is gone may never give one.
    fn ask(&mut self, file: &mut Watched) -> Result<Option<Answer>, Down> {
        let answers = file.pending.take().unwrap_or_else(|| {
            let (give, take) = channel();
            let name = path(&file.target.name).to_owned();
            let question = move || {
                let _ = give.send(fs::metadata(name).map(|m| m.modified().ok()));
            };
            // Without a thread the channel closes, which counts as no answer.
            let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(question);
            take
        });
        let start = Instant::now();
        loop {
            match answers.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) => return Ok(Some(answer)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) => (),
            }
            self.nap(Duration::ZERO)?;
            if start.elapsed() >= PATIENCE {
                file.pending = Some(answers);
                return Ok(None);
            }
        }
    }
    fn check_files(&mut self) -> Result<(), Down> {
        let mut files = std::mem::take(&mut self.files);
        for file in &mut files {
            let answer = self.ask(file)?;
            let name = &file.target.name;
            let code = match answer {
                None => {
                    say!(self.log, ERR, "timeout getting file status for ", name);
                    LATE
                }
                Some(Err(e)) => {
                    say!(self.log, ERR, "cannot stat ", name, " (", cause(&e), ")");
                    e.raw_os_error().unwrap_or(LATE)
                }
                Some(Ok(_)) if file.change == 0 => {
                    if self.round_shows() {
                        say!(self.log, DEBUG, "file ", name, " status OK");
                    }
                    0
                }
                Some(Ok(time)) => {
                    let seen = match file.changed {
                        Some((last, seen)) if last == time => seen,
                        _ => Instant::now(),
                    };
                    file.changed = Some((time, seen));
                    let still = seconds(seen.elapsed());
                    let most = i64::from(file.change);
                    if still > most {
                        let text = format!(" was not changed in {still} seconds (more than {most})");
                        say!(self.log, ERR, "file ", name, text);
                        UNCHANGED
                    } else {
                        if self.round_shows() {
                            let when = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                            let when = when.map_or(0, |t| t.as_secs() as i64);
                            let when = bu_utmp::date(&bu_utmp::zone(), when, "%a %b %e %H:%M:%S %Y");
                            say!(self.log, DEBUG, "file ", name, format!(" was last changed at {when} ({still}s ago)"));
                        }
                        0
                    }
                }
            };
            self.judge(&mut file.target, code, false)?;
        }
        self.files = files;
        self.feed()
    }

    fn check_processes(&mut self) -> Result<(), Down> {
        let mut targets = std::mem::take(&mut self.pidfiles);
        for target in &mut targets {
            let name = &target.name;
            let code = match pid_in(path(name)) {
                Err(e) => {
                    say!(self.log, ERR, "cannot open ", name, " (", cause(&e), ")");
                    e.raw_os_error().unwrap_or(FORK)
                }
                Ok(pid) => {
                    match bu_sys::process::kill(pid, 0) {
                        // Another account's process is there all the same.
                        Err(e) if e.raw_os_error() != Some(bu_sys::errno::EPERM) => {
                            say!(self.log, ERR, format!("pinging process {pid} ("), name, ") gave ", cause(&e));
                            e.raw_os_error().unwrap_or(FORK)
                        }
                        _ => {
                            if self.round_shows() {
                                say!(self.log, DEBUG, format!("was able to ping process {pid} ("), name, ")");
                            }
                            0
                        }
                    }
                }
            };
            self.judge(target, code, false)?;
        }
        self.pidfiles = targets;
        Ok(())
    }

    fn check_interfaces(&mut self) -> Result<(), Down> {
        let mut interfaces = std::mem::take(&mut self.interfaces);
        for (target, last) in &mut interfaces {
            let name = &target.name;
            let code = match self.proc.read("net/dev") {
                Err(e) => {
                    say!(self.log, ERR, "cannot open /proc/net/dev (", cause(&e), ")");
                    e.raw_os_error().unwrap_or(FORK)
                }
                Ok(table) => match received(&table, name) {
                    None => 0,
                    Some(bytes) => {
                        if self.round_shows() {
                            say!(self.log, DEBUG, "device ", name, format!(" received {bytes} bytes"));
                        }
                        let same = *last == bytes;
                        *last = bytes;
                        if same {
                            say!(self.log, ERR, "device ", name, " did not receive anything since last check");
                            UNREACHABLE
                        } else {
                            0
                        }
                    }
                },
            };
            self.judge(target, code, false)?;
        }
        self.interfaces = interfaces;
        Ok(())
    }

    fn check_pings(&mut self) -> Result<(), Down> {
        let Some(socket) = self.socket.take() else {
            return Ok(());
        };
        let mut pings = std::mem::take(&mut self.pings);
        for (index, ping) in pings.iter_mut().enumerate() {
            let code = self.ping(&socket, index, ping)?;
            if self.stopped {
                break;
            }
            self.judge(&mut ping.target, code, false)?;
        }
        self.pings = pings;
        self.socket = Some(socket);
        Ok(())
    }
    /// Send one request after another, and wait for an answer to each.
    fn ping(&mut self, socket: &UdpSocket, index: usize, ping: &Ping) -> Result<i32, Down> {
        let name = &ping.target.name;
        let tries = u32::try_from(self.config.ping_count).unwrap_or(0);
        let share = Duration::from_secs(self.config.interval as u64) / tries.max(1);
        let id = std::process::id() as u16;
        for sequence in 1..=tries as u16 {
            let request = echo(id, sequence, index as u32, self.round as u32);
            let start = Instant::now();
            if let Err(e) = socket.send_to(&request, (ping.address, 0)) {
                if e.kind() == io::ErrorKind::NetworkUnreachable {
                    say!(self.log, ERR, "network is unreachable (target: ", name, ")");
                    return Ok(UNREACHABLE);
                }
                say!(self.log, ERR, "cannot send a ping (", cause(&e), ", target: ", name, ")");
                return Ok(e.raw_os_error().unwrap_or(UNREACHABLE));
            }
            while let Some(left) = share.checked_sub(start.elapsed()).filter(|left| !left.is_zero()) {
                let _ = socket.set_read_timeout(Some(left.min(Duration::from_millis(500))));
                let mut packet = [0; 256];
                if let Ok((length, _)) = socket.recv_from(&mut packet) {
                    if answers(&packet[..length], &request) {
                        if self.round_shows() {
                            let time = start.elapsed().as_secs_f64() * 1000.0;
                            let shown = String::from_utf8_lossy(name);
                            let text = format!("got answer on ping={sequence} from target {shown:<15} time={time:.3}ms");
                            say!(self.log, DEBUG, text);
                        }
                        return Ok(0);
                    }
                }
                // No signal waits longer than this, and neither does the device.
                self.nap(Duration::ZERO)?;
                if self.stopped {
                    return Ok(0);
                }
            }
        }
        if tries == 0 {
            return Ok(0);
        }
        say!(self.log, ERR, "no response from ping (target: ", name, ")");
        Ok(UNREACHABLE)
    }

    /// Note which tests have ended, and kill those that take too long. The answer is the time
    /// that is left to the next one.
    pub fn watch_tests(&mut self) -> Option<Duration> {
        let limit = self.test_limit();
        let mut next: Option<Duration> = None;
        let mut tests = std::mem::take(&mut self.tests);
        for test in tests.iter_mut().filter_map(|test| test.running.as_mut()) {
            let mut trial = held(&test.trial);
            let ended = trial.ended(&self.proc);
            let Some(limit) = limit.filter(|_| !ended && !test.killed) else {
                continue;
            };
            let left = limit.saturating_sub(test.start.elapsed());
            if trial.late || left.is_zero() {
                trial.late = true;
                test.killed = true;
                self.end_tree(&trial.child, SIGKILL);
                trial.reap(&self.proc);
            } else {
                next = Some(next.map_or(left, |next| next.min(left)));
            }
        }
        self.tests = tests;
        next
    }
    /// Whether a test has not ended yet.
    pub fn tests_run(&self) -> bool {
        let mut running = self.tests.iter().filter_map(|test| test.running.as_ref());
        running.any(|test| held(&test.trial).ended.is_none())
    }
    /// Take the results of the tests that have ended, or that took too long.
    pub fn poll_tests(&mut self) {
        self.watch_tests();
        let mut tests = std::mem::take(&mut self.tests);
        for test in &mut tests {
            let name = &test.target.name;
            if let Some(code) = test.refused.take() {
                self.tested(name, code);
                test.result = Some(code);
            }
            let Some(running) = &test.running else {
                continue;
            };
            let mut trial = held(&running.trial);
            let (ended, late) = (trial.ended, trial.late);
            self.left.extend(trial.left.take());
            drop(trial);
            if ended.is_some() {
                test.running = None;
            }
            if late {
                // One that even SIGKILL does not end is late again in each round.
                if test.result.replace(LATE).is_none() {
                    let text = format!(" exceeded time limit {}", self.config.test_timeout);
                    say!(self.log, ERR, "test-binary ", name, text);
                }
                continue;
            }
            let Some(status) = ended else {
                continue;
            };
            test.result = Some(match status.code() {
                Some(code) => {
                    self.tested(name, code);
                    code
                }
                None => {
                    let signal = status.signal().unwrap_or_default();
                    let text = format!(" was killed by uncaught signal {signal}");
                    say!(self.log, ERR, "test binary ", name, text);
                    KILLED
                }
            });
        }
        self.tests = tests;
        if !self.left.is_empty() {
            let all = self.processes();
            self.left.retain_mut(|group| group.runs(&all));
        }
    }
    fn test_limit(&self) -> Option<Duration> {
        let limit = u64::try_from(self.config.test_timeout).ok().filter(|&n| n > 0);
        limit.map(Duration::from_secs)
    }
    /// Leave no test behind, and nothing that one left in its group.
    pub fn end_tests(&mut self) {
        self.watch_tests();
        let tests = std::mem::take(&mut self.tests);
        let running = tests.iter().filter_map(|test| test.running.as_ref());
        let mut trials: Vec<_> = running.map(|test| held(&test.trial)).collect();
        let mut left = std::mem::take(&mut self.left);
        left.extend(trials.iter_mut().filter_map(|trial| trial.left.take()));
        let running = trials.iter_mut().filter(|trial| trial.ended.is_none());
        let mut children: Vec<_> = running.map(|trial| &mut trial.child).collect();
        self.finish(&mut children, left);
    }
    fn tested(&self, name: &[u8], code: i32) {
        if code != 0 || self.verbose() {
            let text = format!(" returned {code} = '{}'", meaning(code));
            say!(self.log, DEBUG, "test binary ", name, text);
        }
    }
    /// Settle the results of the tests, and start each again.
    fn check_tests(&mut self) -> Result<(), Down> {
        self.poll_tests();
        // A repair takes time, in which the other tests are still watched.
        for index in 0..self.tests.len() {
            let repairs = self.tests[index].repairs;
            if let Some(code) = self.tests[index].result.take() {
                let mut target = std::mem::take(&mut self.tests[index].target);
                let result = self.judge(&mut target, code, repairs);
                self.tests[index].target = target;
                result?;
            }
            if self.tests[index].running.is_some() || self.stopped {
                continue;
            }
            let words: &[&[u8]] = if repairs { &[b"test"] } else { &[] };
            match self.start(&self.tests[index].target.name, words, "test") {
                Ok(child) => {
                    let running = Running::new(Trial::new(child), self.test_limit(), &self.proc);
                    self.tests[index].running = Some(running);
                }
                Err(e) if no_process(&e) => {
                    say!(self.log, ERR, "process fork failed with error = ", number_and_text(&e));
                    self.down(FORK)?;
                }
                Err(e) => {
                    self.tests[index].refused = e.raw_os_error().or(Some(KILLED));
                }
            }
        }
        self.feed()
    }

    pub fn show_round(&self) {
        if self.round_shows() {
            say!(self.log, DEBUG, format!("still alive after {} interval(s)", self.round));
        }
    }
}

/// EINVAL.
const INVALID: i32 = 22;

/// The number in a PID file, or zero, which passes as it does for Debian's watchdog: that is the
/// group of this daemon. A service may own the file, so it must not be able to keep the daemon
/// waiting, or to feed it without an end.
fn pid_in(name: &std::path::Path) -> io::Result<i32> {
    let flags = bu_sys::OpenFlags::NONBLOCK as i32;
    let file = File::options().read(true).custom_flags(flags).open(name)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::from_raw_os_error(INVALID));
    }
    let mut text = Vec::new();
    file.take(64).read_to_end(&mut text)?;
    let text = String::from_utf8_lossy(&text);
    Ok(text.split_whitespace().next().and_then(|word| word.parse().ok()).unwrap_or(0))
}

/// The bytes that an interface has received, from /proc/net/dev.
pub fn received(table: &[u8], name: &[u8]) -> Option<u64> {
    table.split(|&b| b == b'\n').find_map(|line| {
        // An alias has a colon in its name, and the last one ends the name.
        let end = line.iter().rposition(|&b| b == b':')?;
        if line[..end].trim_ascii() != name {
            return None;
        }
        std::str::from_utf8(&line[end + 1..]).ok()?.split_whitespace().next()?.parse().ok()
    })
}

/// An echo request of ICMP, RFC 792: 64 bytes, of which the first of the data tell the target
/// and the round.
pub fn echo(id: u16, sequence: u16, target: u32, round: u32) -> [u8; 64] {
    let mut packet = [0; 64];
    packet[0] = 8;
    packet[4..6].copy_from_slice(&id.to_be_bytes());
    packet[6..8].copy_from_slice(&sequence.to_be_bytes());
    packet[8..12].copy_from_slice(&target.to_be_bytes());
    packet[12..16].copy_from_slice(&round.to_be_bytes());
    let sum: u32 = packet.chunks(2).map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]]))).sum();
    let sum = (sum & 0xffff) + (sum >> 16);
    let sum = (sum & 0xffff) + (sum >> 16);
    packet[2..4].copy_from_slice(&(!sum as u16).to_be_bytes());
    packet
}
/// Whether a packet, with its IPv4 header, is the reply to a request. Its data say which
/// target it is for, so any machine behind a broadcast address may answer.
pub fn answers(packet: &[u8], request: &[u8; 64]) -> bool {
    let header = packet.first().map_or(0, |b| usize::from(b & 15) * 4);
    let reply = packet.get(header..).unwrap_or_default();
    reply.len() >= request.len() && reply[..2] == [0, 0] && reply[4..request.len()] == request[4..]
}
