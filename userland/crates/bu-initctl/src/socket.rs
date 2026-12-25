//! Requests to the init of Breenix, over its authenticated control socket.
use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::ExitCode,
};

#[cfg(test)]
mod tests;

fn request(level: &[u8]) -> io::Result<&'static str> {
    Ok(match level {
        b"0" => "shutdown halt",
        b"6" => "shutdown reboot",
        b"1" | b"s" | b"S" => "runlevel S",
        b"2" => "runlevel 2",
        b"3" => "runlevel 3",
        b"4" => "runlevel 4",
        b"5" => "runlevel 5",
        b"q" | b"Q" => "reload",
        _ => return Err(io::Error::other("expected a level from 0 to 6, S, or Q")),
    })
}

#[cfg(target_os = "breenix")]
const SOCKET: &str = libbreenix::services::SOCKET;
#[cfg(not(target_os = "breenix"))]
const SOCKET: &str = "/run/breenix/svc.sock";

/// On macOS and FreeBSD another init runs the system, and it takes no requests like these.
fn connect() -> io::Result<UnixStream> {
    UnixStream::connect(SOCKET).map_err(|error| {
        io::Error::other(if cfg!(target_os = "breenix") {
            format!("cannot reach init at {SOCKET}: {error}")
        } else {
            "the init of this system takes no requests".into()
        })
    })
}

pub fn ready() -> io::Result<()> {
    connect().map(drop)
}

pub fn send(line: &str) -> io::Result<()> {
    exchange(connect()?, line)
}

fn exchange(mut stream: UnixStream, line: &str) -> io::Result<()> {
    writeln!(stream, "{line}")?;
    let mut reply = String::new();
    BufReader::new(stream.take(1024)).read_line(&mut reply)?;
    if !reply.ends_with('\n') {
        return Err(io::Error::other("incomplete reply from init"));
    }
    let reply = reply.trim_end();
    let expected = if line == "reload" {
        "ok reloaded ".to_owned()
    } else {
        format!(
            "ok {} accepted",
            line.split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    if reply == expected || (line == "reload" && reply.starts_with(&expected)) {
        Ok(())
    } else {
        Err(io::Error::other(
            reply
                .strip_prefix("error ")
                .unwrap_or("init refused request")
                .to_owned(),
        ))
    }
}
impl crate::Stop {
    /// The time between the signals that end a service is in its definition.
    pub fn ask(self, seconds: Option<i32>) -> io::Result<()> {
        if seconds.is_some() {
            return Err(io::Error::other("this init takes no number of seconds"));
        }
        send(match self {
            Self::Down | Self::Halt => "shutdown halt",
            Self::PowerOff => "shutdown poweroff",
            Self::Restart => "shutdown reboot",
            Self::Maintenance => "runlevel S",
        })
    }
}

pub fn client(name: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let level = argv.nth(1).unwrap_or_default();
    if level == "--help" {
        return bu_sys::finish(name,writeln!(bu_sys::stdout(),"Usage: {name} LEVEL\n0 halts, 6 restarts, and 1 or S selects maintenance mode.\n2 through 5 select multi-user service levels. Q reloads the table."));
    }
    let result = if argv.next().is_some() {
        Err(io::Error::other("expected one level"))
    } else {
        request(level.as_encoded_bytes()).and_then(send)
    };
    bu_sys::finish(name, result)
}
