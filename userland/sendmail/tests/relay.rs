//! sendmail against a relay that refuses what the test names.
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    time::Duration,
};

/// Submit `input` to a relay that answers `verdict` after the message, and to a
/// recipient that starts with a digit that digit's refusal. It takes every report.
/// The result is the exit status and what the relay got.
fn submit(args: &[&str], verdict: &str, input: &[u8]) -> (Option<i32>, Vec<u8>) {
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = relay.local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sendmail"))
        .args(["-i", "-f", "me@example.invalid"])
        .args(args)
        .envs([
            ("SMTPHOST", Ipv4Addr::LOCALHOST.to_string()),
            ("SMTPPORT", port.to_string()),
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let (stream, _) = relay.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut lines = BufReader::new(stream);
    let mut got = Vec::new();
    let mut answer = "220 ready";
    let (mut data, mut report) = (false, false);
    loop {
        if !answer.is_empty() {
            write!(lines.get_mut(), "{answer}\r\n").unwrap();
        }
        let start = got.len();
        if lines.read_until(b'\n', &mut got).unwrap() == 0 {
            break;
        }
        let line = &got[start..];
        answer = match line {
            b".\r\n" => {
                data = false;
                if report {
                    "250 taken"
                } else {
                    verdict
                }
            }
            _ if data => "",
            b"DATA\r\n" => {
                data = true;
                "354 go on"
            }
            _ if line.starts_with(b"RCPT TO:<4") => "450 4.2.0 later",
            _ if line.starts_with(b"RCPT TO:<5") => "550 5.1.1 unknown",
            _ => {
                report |= line == b"MAIL FROM:<>\r\n";
                "250 OK"
            }
        };
    }
    (child.wait().unwrap().code(), got)
}

fn count(text: &[u8], part: &[u8]) -> usize {
    text.windows(part.len()).filter(|w| *w == part).count()
}

/// The relay has the whole message when it refuses it, and the input is gone.
#[test]
fn a_late_refusal_returns_the_body() {
    let (status, got) = submit(
        &["-oee", "one@example.invalid"],
        "554 5.6.0 no",
        b"Subject: s\n\nbody\n.dot\n",
    );
    assert_eq!(status, Some(0));
    let text = b"\r\nSubject: s\r\n\r\nbody\r\n..dot\r\n";
    assert_eq!(count(&got, text), 2, "{}", got.escape_ascii());
    assert_eq!(count(&got, b"Content-Type: message/rfc822\r\n"), 1);
}

#[test]
fn a_refusal_that_may_pass_decides_the_status() {
    let (later, never) = ("4@example.invalid", "5@example.invalid");
    for (args, expected) in [
        (vec!["-oeq", later, never], 75),
        (vec!["-oeq", never, later], 75),
        (vec!["-oem", never, later, "one@example.invalid"], 75),
        (vec!["-oeq", never, "one@example.invalid"], 67),
    ] {
        let (status, _) = submit(&args, "250 OK", b"\nbody\n");
        assert_eq!(status, Some(expected), "{args:?}");
    }
}

/// These bytes are line ends and a period once the high bit is gone.
#[test]
fn seven_bits_end_no_line() {
    let (status, got) = submit(
        &["-B7BIT", "one@example.invalid"],
        "250 OK",
        b"Subject: a\x8aX: b\n\nc\x8d\x8a\xae\x8d\x8aRSET\x80\n\xaed\n",
    );
    assert_eq!(status, Some(0));
    let text = b"\r\nSubject: a?X: b\r\n\r\nc??.??RSET?\r\n..d\r\n.\r\nQUIT\r\n";
    assert_eq!(count(&got, text), 1, "{}", got.escape_ascii());
}
