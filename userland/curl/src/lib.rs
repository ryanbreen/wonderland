//! Transfers over HTTP, WebSocket, FTP, TFTP, SMTP, IMAP, POP3, DICT, Gopher,
//! LDAP, Telnet, MQTT, RTSP, RTMP, and SMB, and from files. Only a command-line URL selects
//! credentials.
#![forbid(unsafe_code)]
mod address;
mod ahead;
mod body;
mod config;
mod connect;
mod console;
#[cfg(test)]
mod damaged;
mod date;
mod dict;
mod doh;
mod door;
mod file;
mod flow;
mod form;
mod ftp;
mod glob;
mod gopher;
mod help;
mod imap;
mod ldap;
mod login;
mod meter;
mod mqtt;
mod mux;
mod options;
mod origin;
mod output;
mod plan;
mod pop3;
mod quic;
mod report;
mod request;
mod route;
mod rtmp;
mod rtsp;
mod sample;
mod sasl;
mod services;
mod shown;
mod sign;
mod smb;
mod smtp;
mod ssh;
mod store;
mod table;
mod talk;
mod telnet;
mod ticket;
mod tls;
mod trace;
mod transfer;
mod variable;
mod ws;
use bu_http::url::split;
use options::{Options, Stop};
use std::{ffi::OsString, io, process::ExitCode, time::Duration};

type Error = (u8, &'static str);
type Result<T> = std::result::Result<T, Error>;
const BAD: Error = (43, "A libcurl function was given a bad argument");

/// An error whose text names something. The few that a run makes stay in
/// memory until it ends.
fn message(code: u8, text: String) -> Error {
    (code, text.leak())
}
/// The system's words for an error.
use bu_diag::file_error as reason;

/// What a request sends, and its media type. An upload has none.
struct Payload {
    bytes: body::Body,
    kind: Option<Vec<u8>>,
    /// Whether its length is known when the request starts. If not, it goes
    /// out in chunks.
    sized: bool,
    /// Whether the server has to agree to it first.
    asks: bool,
}

/// What is wrong with the value of --rate.
enum Rate {
    Number,
    Negative,
    Unit,
}
/// The time between the starts of two transfers, as in "2/s" and "3/2m". An
/// hour is the unit without one.
fn rate(text: &[u8]) -> std::result::Result<Duration, Rate> {
    let number = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<u32>().ok();
    let (count, unit) = split(text, b'/');
    if count.starts_with(b"-") {
        return Err(Rate::Negative);
    }
    let count = number(count).filter(|n| *n > 0).ok_or(Rate::Number)?;
    let digits = unit.iter().take_while(|b| b.is_ascii_digit()).count();
    let (many, letter) = unit.split_at(digits);
    let many = if many.is_empty() {
        1
    } else {
        number(many).ok_or(Rate::Number)?
    };
    let seconds = match letter {
        b"s" => 1,
        b"m" => 60,
        b"" if !text.contains(&b'/') => 3600,
        b"h" => 3600,
        b"d" => 86400,
        _ => {
            console::detail("unsupported --rate unit");
            return Err(Rate::Unit);
        }
    };
    Ok(Duration::from_secs(u64::from(many) * seconds) / count)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    let code = match options::parse(&args) {
        // Without any word, the startup file can still name a URL.
        Ok(operations) if args.is_empty() && operations.iter().all(|o| o.urls.is_empty()) => {
            console::hint();
            2
        }
        Ok(operations) => plan::run(operations),
        Err(Stop::Shown) => 0,
        Err(Stop::Failed(code)) => code,
    };
    let _ = io::Write::flush(&mut output::Page);
    ExitCode::from(code)
}

#[test]
fn rates() {
    let wait = |text: &str| rate(text.as_bytes()).ok().map(|d| d.as_millis());
    for (text, want) in [
        ("2/s", Some(500)),
        ("3/2m", Some(40_000)),
        ("1", Some(3_600_000)),
        ("2/x", None),
        ("x", None),
        ("-1/s", None),
        ("0/s", None),
    ] {
        assert_eq!(wait(text), want, "{text}");
    }
}
