//! watchdog.conf(5).
use crate::log::{say, Log, DEBUG, WARNING};

/// Whether the device is fed by setting its timeout again.
#[derive(Clone, Copy, PartialEq)]
pub enum Refresh {
    No,
    Yes,
    /// Only for the driver that needs it.
    Auto,
}

pub struct Config {
    pub interval: i32,
    pub logtick: i32,
    /// For 1, 5, and 15 minutes. Zero checks nothing.
    pub load: [i32; 3],
    pub min_memory: i32,
    pub allocatable: i32,
    pub max_swap: i32,
    pub device: Option<Vec<u8>>,
    pub refresh: Refresh,
    pub ignore_errors: bool,
    pub timeout: i32,
    pub sensors: Vec<Vec<u8>>,
    pub max_temperature: i32,
    pub power_off: bool,
    /// Each file, and the seconds within which it has to change, if it has to.
    pub files: Vec<(Vec<u8>, i32)>,
    pub pidfiles: Vec<Vec<u8>>,
    pub pings: Vec<Vec<u8>>,
    pub ping_count: i32,
    pub interfaces: Vec<Vec<u8>>,
    pub tests: Vec<Vec<u8>>,
    pub test_timeout: i32,
    pub repair: Option<Vec<u8>>,
    pub repair_timeout: i32,
    pub retry_timeout: i32,
    pub repair_maximum: i32,
    pub softboot: bool,
    pub admin: Option<Vec<u8>>,
    pub realtime: bool,
    pub priority: i32,
    pub test_directory: Option<Vec<u8>>,
    pub log_directory: Option<Vec<u8>>,
    pub sigterm_delay: i32,
    pub verbose: i32,
    pub heartbeat: Option<Vec<u8>>,
    pub stamps: i32,
    pub log_killed: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            interval: 1,
            logtick: 1,
            load: [0; 3],
            min_memory: 0,
            allocatable: 0,
            max_swap: 0,
            device: None,
            refresh: Refresh::Auto,
            ignore_errors: false,
            timeout: 60,
            sensors: Vec::new(),
            max_temperature: 90,
            power_off: true,
            files: Vec::new(),
            pidfiles: Vec::new(),
            pings: Vec::new(),
            ping_count: 3,
            interfaces: Vec::new(),
            tests: Vec::new(),
            test_timeout: 60,
            repair: None,
            repair_timeout: 60,
            retry_timeout: 60,
            repair_maximum: 1,
            softboot: false,
            admin: Some(b"root".to_vec()),
            realtime: false,
            priority: 1,
            test_directory: Some(b"/etc/watchdog.d".to_vec()),
            log_directory: Some(b"/var/log/watchdog".to_vec()),
            sigterm_delay: 5,
            verbose: 0,
            heartbeat: None,
            stamps: 300,
            log_killed: false,
        }
    }
}

/// Where the value of a setting goes.
enum Place<'a> {
    Number(&'a mut i32),
    Text(&'a mut Option<Vec<u8>>),
    List(&'a mut Vec<Vec<u8>>),
    Switch(&'a mut bool),
    /// These two need more than their value.
    Refresh,
    File,
    Change,
}

/// The number that a value starts with, as an int of 32 bits.
fn number(value: &[u8]) -> Option<i32> {
    let (sign, digits) = match value {
        [b'-', rest @ ..] => (-1, rest),
        [b'+', rest @ ..] => (1, rest),
        _ => (1, value),
    };
    let digits = &digits[..digits.iter().take_while(|b| b.is_ascii_digit()).count()];
    let whole = std::str::from_utf8(digits).ok()?;
    if whole.is_empty() {
        return None;
    }
    // Past an int nothing is meant any more, so the farthest one stands for it.
    let size = whole.parse::<i32>().unwrap_or(i32::MAX);
    Some(sign * size)
}

/// A comment is a # at the start of a line or after a blank: a value may hold one.
fn without_comment(line: &[u8]) -> &[u8] {
    let start = (0..line.len()).find(|&i| line[i] == b'#' && (i == 0 || line[i - 1].is_ascii_whitespace()));
    line[..start.unwrap_or(line.len())].trim_ascii()
}

impl Config {
    fn place(&mut self, key: &[u8]) -> Option<Place<'_>> {
        use Place::*;
        Some(match key {
            b"interval" => Number(&mut self.interval),
            b"logtick" => Number(&mut self.logtick),
            b"max-load-1" => Number(&mut self.load[0]),
            b"max-load-5" => Number(&mut self.load[1]),
            b"max-load-15" => Number(&mut self.load[2]),
            b"min-memory" => Number(&mut self.min_memory),
            b"allocatable-memory" => Number(&mut self.allocatable),
            b"max-swap" => Number(&mut self.max_swap),
            b"watchdog-device" => Text(&mut self.device),
            b"watchdog-refresh-use-settimeout" => Refresh,
            b"watchdog-refresh-ignore-errors" => Switch(&mut self.ignore_errors),
            b"watchdog-timeout" => Number(&mut self.timeout),
            b"temperature-sensor" => List(&mut self.sensors),
            b"max-temperature" => Number(&mut self.max_temperature),
            b"temp-power-off" => Switch(&mut self.power_off),
            b"file" => File,
            b"change" => Change,
            b"pidfile" => List(&mut self.pidfiles),
            b"ping" => List(&mut self.pings),
            b"ping-count" => Number(&mut self.ping_count),
            b"interface" => List(&mut self.interfaces),
            b"test-binary" => List(&mut self.tests),
            b"test-timeout" => Number(&mut self.test_timeout),
            b"repair-binary" => Text(&mut self.repair),
            b"repair-timeout" => Number(&mut self.repair_timeout),
            b"retry-timeout" => Number(&mut self.retry_timeout),
            b"repair-maximum" => Number(&mut self.repair_maximum),
            b"softboot-option" => Switch(&mut self.softboot),
            b"admin" => Text(&mut self.admin),
            b"realtime" => Switch(&mut self.realtime),
            b"priority" => Number(&mut self.priority),
            b"test-directory" => Text(&mut self.test_directory),
            b"log-dir" => Text(&mut self.log_directory),
            b"sigterm-delay" => Number(&mut self.sigterm_delay),
            b"verbose" => Number(&mut self.verbose),
            b"heartbeat-file" => Text(&mut self.heartbeat),
            b"heartbeat-stamps" => Number(&mut self.stamps),
            b"log-killed-pids" => Switch(&mut self.log_killed),
            _ => return None,
        })
    }

    /// Take the settings from the text of a file. What is wrong with a line is logged, and
    /// the line does nothing.
    pub fn read(&mut self, text: &[u8], log: &Log) {
        for (index, line) in text.split(|&b| b == b'\n').enumerate() {
            let line = without_comment(line);
            if line.is_empty() {
                continue;
            }
            let at = (index + 1).to_string();
            let Some(equals) = line.iter().position(|&b| b == b'=') else {
                say!(log, WARNING, "Warning: no '=' assignment at line ", at, " of config file");
                continue;
            };
            let (key, value) = (line[..equals].trim_ascii(), line[equals + 1..].trim_ascii());
            self.set(key, value, &at, log);
        }
        let [one, five, fifteen] = &mut self.load;
        if *one != 0 {
            if *five == 0 {
                *five = (i64::from(*one) * 3 / 4) as i32;
            }
            if *fifteen == 0 {
                *fifteen = *one / 2;
            }
        }
    }

    fn set(&mut self, key: &[u8], value: &[u8], at: &str, log: &Log) {
        let mut found: Vec<Vec<u8>> = Vec::new();
        let shown = |parts: &[&[u8]]| parts.concat();
        let expected = |what: &str| say!(log, WARNING, "Warning: ", what, " expected for '", key, "'");
        let whole = number(value);
        let Some(place) = self.place(key) else {
            say!(log, WARNING, "Ignoring invalid option at line ", at, " of config file: ", key, "=", value);
            return;
        };
        let integer = |n: i32| shown(&[b"Integer '", key, b"' found = ", n.to_string().as_bytes()]);
        let switch = |on: i32| {
            shown(&[b"Variable '", key, b"' found as '", value, b"' = ", on.to_string().as_bytes()])
        };
        let unmatched = || match value {
            [] => shown(&[b"Variable '", key, b"' found as blank"]),
            _ => shown(&[b"Variable '", key, b"' not matched for '", value, b"'"]),
        };
        let added = || shown(&[b"List '", key, b"' added as '", value, b"'"]);
        let word = |text: &str| value.eq_ignore_ascii_case(text.as_bytes());
        match place {
            Place::Number(to) => match whole {
                None => expected("number"),
                Some(n) => {
                    *to = n;
                    found.push(integer(n));
                }
            },
            Place::Text(to) => {
                *to = (!value.is_empty()).then(|| value.to_vec());
                found.push(match value {
                    [] => shown(&[b"String '", key, b"' found as blank (NULL)"]),
                    _ => shown(&[b"String '", key, b"' found as '", value, b"'"]),
                });
            }
            Place::List(_) | Place::File if value.is_empty() => expected("string"),
            Place::List(to) => {
                to.push(value.to_vec());
                found.push(added());
            }
            Place::File => {
                self.files.push((value.to_vec(), 0));
                found.push(added());
            }
            Place::Change => match whole {
                None => expected("number"),
                Some(n) => {
                    found.push(integer(n));
                    match self.files.last_mut() {
                        Some(file) => file.1 = n,
                        None => {
                            if self.verbose != 0 {
                                say!(log, DEBUG, found.remove(0));
                            }
                            say!(log, WARNING, "Warning: file change interval, but no file (yet) at line ", at, " of config file");
                        }
                    }
                }
            },
            Place::Switch(to) => {
                found.push(match (word("yes"), word("no")) {
                    (false, false) => unmatched(),
                    (yes, _) => {
                        *to = yes;
                        switch(yes.into())
                    }
                });
            }
            Place::Refresh => {
                let choice = [("no", Refresh::No), ("yes", Refresh::Yes), ("auto", Refresh::Auto)];
                found.push(match choice.iter().position(|(name, _)| word(name)) {
                    None => unmatched(),
                    Some(i) => {
                        self.refresh = choice[i].1;
                        switch(i as i32)
                    }
                });
            }
        }
        if self.verbose != 0 {
            found.iter().for_each(|line| say!(log, DEBUG, line));
        }
    }
}
