//! What a session runs, what is in its environment, and how long a client may
//! stay silent.
use crate::keywords::INTERNAL_SFTP;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Program {
    Shell,
    Command(Vec<u8>),
    /// The built-in SFTP server, by this command of the configuration.
    Sftp(Vec<u8>),
    /// Only SFTP is allowed, and the client asked for something else.
    SftpOnly,
}
/// What to run when a client asks for ASKED, and the value of
/// SSH_ORIGINAL_COMMAND when ForceCommand puts its command in the place.
pub fn program(forced: Option<&[u8]>, asked: Program) -> (Program, Option<Vec<u8>>) {
    let Some(forced) = forced else {
        return (asked, None);
    };
    let words = bu_ssh::config::words(forced).unwrap_or_default();
    if words.first().is_some_and(|word| word == INTERNAL_SFTP) {
        let program = match asked {
            Program::Sftp(_) => Program::Sftp(forced.to_vec()),
            _ => Program::SftpOnly,
        };
        return (program, None);
    }
    let original = match asked {
        Program::Command(command) | Program::Sftp(command) => Some(command),
        Program::Shell | Program::SftpOnly => None,
    };
    (Program::Command(forced.to_vec()), original)
}

/// Put NAME=VALUE into an environment, in the place of an older value.
pub fn put(environment: &mut Vec<Vec<u8>>, entry: Vec<u8>) {
    let name = entry.split_inclusive(|b| *b == b'=').next();
    let name = name.unwrap_or_default().to_vec();
    match environment.iter_mut().find(|old| old.starts_with(&name)) {
        Some(old) => *old = entry,
        None => environment.push(entry),
    }
}

/// ClientAliveInterval and ClientAliveCountMax: when to ask a silent client
/// for an answer, and when to give it up.
pub struct Pulse {
    interval: Duration,
    most: u32,
    since: Instant,
    asked: u32,
}
#[derive(Debug, PartialEq)]
pub enum Beat {
    Quiet,
    Ask,
    Gone,
}
impl Pulse {
    pub fn new(interval: u32, most: u32, now: Instant) -> Self {
        Self {
            interval: Duration::from_secs(interval.into()),
            most,
            since: now,
            asked: 0,
        }
    }
    pub fn heard(&mut self, now: Instant) {
        self.since = now;
        self.asked = 0;
    }
    /// How long nothing is due.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub fn left(&self, now: Instant) -> Option<Duration> {
        let due = self.since + self.interval;
        (!self.interval.is_zero()).then(|| due.saturating_duration_since(now))
    }
    /// How long a wait for the client may be where it cannot be asked for an answer.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub fn patience(&self) -> Option<Duration> {
        let given = !self.interval.is_zero() && self.most > 0;
        given.then(|| self.interval * self.most.saturating_add(1))
    }
    pub fn beat(&mut self, now: Instant) -> Beat {
        if self.interval.is_zero() || now.duration_since(self.since) < self.interval {
            return Beat::Quiet;
        }
        if self.most > 0 && self.asked >= self.most {
            return Beat::Gone;
        }
        self.since = now;
        self.asked = self.asked.saturating_add(1);
        Beat::Ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forced_command_takes_the_place_of_what_the_client_asked() {
        let command = |text: &str| Program::Command(text.as_bytes().to_vec());
        let sftp = |text: &str| Program::Sftp(text.as_bytes().to_vec());
        let run = |forced: &str, asked| program(Some(forced.as_bytes()), asked);
        assert_eq!(program(None, command("ls")), (command("ls"), None));
        assert_eq!(run("x y", Program::Shell), (command("x y"), None));
        assert_eq!(
            run("x", command("ls -l")),
            (command("x"), Some(b"ls -l".to_vec()))
        );
        assert_eq!(
            run("x", sftp("internal-sftp")),
            (command("x"), Some(b"internal-sftp".to_vec()))
        );
        let own = "internal-sftp -l INFO";
        assert_eq!(run(own, sftp("internal-sftp")).0, sftp(own));
        assert_eq!(run("internal-sftp", command("ls")).0, Program::SftpOnly);
        assert_eq!(run("internal-sftp", Program::Shell).0, Program::SftpOnly);
    }

    #[test]
    fn a_variable_has_one_value() {
        let mut environment = vec![b"HOME=/a".to_vec(), b"HOMER=1".to_vec()];
        put(&mut environment, b"HOMER=2".to_vec());
        put(&mut environment, b"HOME=/b=c".to_vec());
        put(&mut environment, b"NEW=".to_vec());
        assert_eq!(environment, [&b"HOME=/b=c"[..], b"HOMER=2", b"NEW="]);
    }

    // The original gives up a client that says nothing after 4 seconds with an
    // interval of 2 and a count of 1, after 8 with 3, and never with 0.
    #[test]
    fn a_silent_client_is_asked_and_then_given_up() {
        let start = Instant::now();
        let gone = |most| {
            let mut pulse = Pulse::new(2, most, start);
            (1..60).find(|n| pulse.beat(start + Duration::from_secs(*n)) == Beat::Gone)
        };
        assert_eq!((gone(1), gone(3), gone(0)), (Some(4), Some(8), None));
        let mut pulse = Pulse::new(2, 1, start);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(pulse.beat(at(1)), Beat::Quiet);
        assert_eq!(pulse.beat(at(2)), Beat::Ask);
        pulse.heard(at(3));
        assert_eq!(pulse.beat(at(4)), Beat::Quiet);
        assert_eq!(pulse.beat(at(5)), Beat::Ask);
        assert_eq!(Pulse::new(0, 1, start).beat(at(900)), Beat::Quiet);
    }
}
