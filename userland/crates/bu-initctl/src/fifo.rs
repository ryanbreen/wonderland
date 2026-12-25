//! The requests that init of sysvinit reads from a FIFO, as telinit(8) and shutdown(8)
//! write them. On Debian, systemd reads them there too.
use bu_sys::{
    handlers::caught,
    signal::{SIGINT, SIGTERM},
};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{FileTypeExt, OpenOptionsExt},
    process::ExitCode,
    time::{Duration, Instant},
};

const PATH: &str = "/run/initctl";
/// How long to wait for an init that is about to open the FIFO, as one that starts
/// itself again does.
const PATIENCE: Duration = Duration::from_secs(3);

const MAGIC: i32 = 0x0309_1969;
const LEVEL: i32 = 1;
const ENVIRONMENT: i32 = 6;
/// The seconds between SIGTERM and SIGKILL, when none are named.
const DELAY: i32 = 3;

type Message = [u8; 384];

/// Four numbers in the byte order of the machine, and then text.
fn message(numbers: [i32; 4], text: &[u8]) -> Message {
    let mut out = [0; 384];
    for (slot, number) in out.chunks_exact_mut(4).zip(numbers) {
        slot.copy_from_slice(&number.to_ne_bytes());
    }
    out[16..16 + text.len()].copy_from_slice(text);
    out
}

fn level(level: u8, seconds: Option<i32>) -> Message {
    message([MAGIC, LEVEL, level.into(), seconds.unwrap_or(DELAY)], b"")
}

/// Set variables for the commands that init starts, or remove those without a value.
fn environment(variables: &[Vec<u8>]) -> Option<Message> {
    let mut text = variables.join(&0);
    text.push(0);
    (text.len() < 368).then(|| message([MAGIC, ENVIRONMENT, 0, 0], &text))
}

/// Do this until it neither waits for init nor would block.
fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + PATIENCE;
    loop {
        match action() {
            // Nobody reads the FIFO, or it is full.
            Err(e)
                if e.raw_os_error() == Some(bu_sys::errno::ENXIO)
                    || e.kind() == io::ErrorKind::WouldBlock => {}
            result => return result,
        }
        // shutdown(8) counts these, and has not asked for anything yet.
        if [SIGINT, SIGTERM].into_iter().any(|sig| caught(sig) != 0) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Instant::now() >= end {
            return Err(io::Error::other(format!(
                "timeout opening/writing control channel {PATH}"
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open() -> io::Result<File> {
    let named = |e: io::Error| match e.raw_os_error() {
        Some(_) => io::Error::other(format!("{PATH}: {}", bu_sys::errno::reason(&e))),
        None => e,
    };
    let file = patiently(|| {
        OpenOptions::new()
            .write(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(PATH)
    })
    .map_err(named)?;
    if !file.metadata()?.file_type().is_fifo() {
        return Err(io::Error::other(format!("{PATH}: not a FIFO")));
    }
    Ok(file)
}

fn send(messages: &[Message]) -> io::Result<()> {
    let mut init = open()?;
    for message in messages {
        // The kernel writes a message whole or not at all, for it is short.
        patiently(|| init.write_all(message))?;
    }
    Ok(())
}

pub fn ready() -> io::Result<()> {
    open().map(drop)
}

impl crate::Stop {
    fn messages(self, seconds: Option<i32>) -> [Message; 2] {
        // The scripts that init runs last read the variable. No value removes it.
        let (variable, digit): (&[u8], _) = match self {
            Self::Down => (b"INIT_HALT\0", b'0'),
            Self::Halt => (b"INIT_HALT=HALT\0", b'0'),
            Self::PowerOff => (b"INIT_HALT=POWEROFF\0", b'0'),
            Self::Restart => (b"INIT_HALT\0", b'6'),
            Self::Maintenance => (b"INIT_HALT\0", b'1'),
        };
        [
            message([MAGIC, ENVIRONMENT, 0, 0], variable),
            level(digit, seconds),
        ]
    }
    pub fn ask(self, seconds: Option<i32>) -> io::Result<()> {
        send(&self.messages(seconds))
    }
}

const HELP: &str = "[-t SECONDS] LEVEL
       NAME -e VARIABLE[=VALUE]...
Ask init for another run level, or change what its commands find in the environment.
0 halts, 6 restarts, 1 or S selects maintenance, and 2 to 9 select the other levels.
A, B, and C start the on-demand entries of that name. Q reads the table again, and U
starts init again.
-t names the seconds that processes have to end before init kills them.
-e sets a variable, or removes one that has no value.";

fn usage(name: &str) -> String {
    format!("Usage: {name} {}\n", HELP.replace("NAME", name))
}

/// Why the arguments are refused. The usage follows a reason, or stands alone.
#[derive(Debug, PartialEq)]
enum Refusal {
    Usage(Option<String>),
    Plain(&'static str),
}

/// Options may stand after the level too.
fn parse(argv: impl Iterator<Item = OsString>) -> Result<Message, Refusal> {
    let mut argv = argv.map(OsString::into_encoded_bytes);
    let (mut seconds, mut variables, mut words) = (None, Vec::new(), Vec::new());
    let mut ended = false;
    while let Some(arg) = argv.next() {
        if ended || arg.len() < 2 || arg[0] != b'-' {
            words.push(arg);
            continue;
        }
        if arg == b"--" {
            ended = true;
            continue;
        }
        let flag = arg[1];
        if !matches!(flag, b't' | b'e') {
            let flag = flag.escape_ascii();
            return Err(Refusal::Usage(Some(format!("invalid option -- '{flag}'"))));
        }
        let value = match &arg[2..] {
            [] => argv.next().ok_or_else(|| {
                Refusal::Usage(Some(format!(
                    "option requires an argument -- '{}'",
                    char::from(flag)
                )))
            })?,
            rest => rest.to_vec(),
        };
        if flag == b'e' {
            variables.push(value);
            continue;
        }
        seconds = Some(crate::seconds(&value).ok_or(Refusal::Plain("invalid number of seconds"))?);
    }
    match &words[..] {
        [] if !variables.is_empty() => {
            environment(&variables).ok_or(Refusal::Plain("-e option data too large"))
        }
        [word] if variables.is_empty() => match word[..] {
            [digit @ (b'0'..=b'9' | b'a'..=b'c' | b'A'..=b'C')]
            | [digit @ (b's' | b'S' | b'q' | b'Q' | b'u' | b'U')] => Ok(level(digit, seconds)),
            _ => Err(Refusal::Usage(None)),
        },
        _ => Err(Refusal::Usage(None)),
    }
}

pub fn client(name: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut argv = argv.skip(1).peekable();
    if argv.peek().is_some_and(|arg| arg == "--help") {
        return bu_sys::finish(name, bu_sys::stdout().write_all(usage(name).as_bytes()));
    }
    let result = match parse(argv) {
        Ok(message) => send(&[message]),
        Err(Refusal::Plain(reason)) => Err(io::Error::other(reason)),
        Err(Refusal::Usage(reason)) => {
            let reason = reason.map_or_else(String::new, |r| format!("{name}: {r}\n"));
            bu_sys::eprint!("{reason}{}", usage(name));
            return ExitCode::FAILURE;
        }
    };
    bu_sys::finish(name, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stop;

    fn asked(words: &[&str]) -> Result<([i32; 4], String), Refusal> {
        parse(words.iter().map(OsString::from)).map(show)
    }
    fn show(message: Message) -> ([i32; 4], String) {
        let mut numbers = [0; 4];
        for (number, bytes) in numbers.iter_mut().zip(message.chunks_exact(4)) {
            *number = i32::from_ne_bytes(bytes.try_into().unwrap());
        }
        let text = String::from_utf8(message[16..].to_vec()).unwrap();
        (numbers, text.trim_end_matches('\0').to_owned())
    }

    // What init of sysvinit 3.14 is asked by its own telinit and shutdown.
    #[test]
    fn telinit_requests() {
        let level = |c: char, seconds| Ok(([0x0309_1969, 1, c as i32, seconds], String::new()));
        assert_eq!(asked(&["3"]), level('3', 3));
        assert_eq!(asked(&["-t5", "q"]), level('q', 5));
        assert_eq!(asked(&["a", "-t", "0"]), level('a', 0));
        assert_eq!(
            asked(&["-e", "A=1", "-eB=two words", "-t", "5", "-e", "C"]),
            Ok(([0x0309_1969, 6, 0, 0], "A=1\0B=two words\0C".into()))
        );
        for words in [&[][..], &["33"], &["x"], &["3", "4"], &["-e", "A=1", "3"]] {
            assert_eq!(asked(words), Err(Refusal::Usage(None)), "{words:?}");
        }
        for words in [["-t", "5s", "3"], ["-t", "-1", "3"], ["-t", "", "3"]] {
            assert!(matches!(asked(&words), Err(Refusal::Plain(_))), "{words:?}");
        }
        let (short, long) = ("x".repeat(265), "x".repeat(266));
        assert!(asked(&["-e", &"x".repeat(100), "-e", &short]).is_ok());
        assert!(asked(&["-e", &"x".repeat(100), "-e", &long]).is_err());
    }

    #[test]
    fn shutdown_requests() {
        for (stop, variable, digit) in [
            (Stop::Down, "INIT_HALT", '0'),
            (Stop::Halt, "INIT_HALT=HALT", '0'),
            (Stop::PowerOff, "INIT_HALT=POWEROFF", '0'),
            (Stop::Restart, "INIT_HALT", '6'),
            (Stop::Maintenance, "INIT_HALT", '1'),
        ] {
            let [first, second] = stop.messages(Some(9)).map(show);
            assert_eq!(first, ([0x0309_1969, 6, 0, 0], variable.into()));
            assert_eq!(second, ([0x0309_1969, 1, digit as i32, 9], String::new()));
        }
    }
}
