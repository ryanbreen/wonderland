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
    submit_to("250 here", args, verdict, input)
}

/// The same, to a relay that greets with these offers.
fn submit_to(offers: &str, args: &[&str], verdict: &str, input: &[u8]) -> (Option<i32>, Vec<u8>) {
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = relay.local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sendmail"))
        .args(["-i", "-f", "me@example.invalid", "-oQ/dev/null/queue"])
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
            _ if line.starts_with(b"EHLO") => offers,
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

/// A relay that has DSN tells the sender what became of the message, and knows it later.
#[test]
fn only_one_side_reports_success() {
    for (offers, reports) in [("250 here", 1), ("250 DSN", 0)] {
        let args = ["-Nsuccess", "one@example.invalid"];
        let (status, got) = submit_to(offers, &args, "250 OK", b"\nbody\n");
        assert_eq!(status, Some(0));
        assert_eq!(count(&got, b"Action: relayed\r\n"), reports);
        assert_eq!(count(&got, b" NOTIFY=SUCCESS\r\n"), 1 - reports);
    }
}

#[test]
fn postmaster_gets_a_report_that_the_sender_does_not() {
    let args = ["-f", "5me@example.invalid", "5@example.invalid"];
    let (status, got) = submit(&args, "250 OK", b"\nbody\n");
    assert_eq!(status, Some(67));
    assert_eq!(count(&got, b"RCPT TO:<postmaster@"), 1);
    assert_eq!(count(&got, b"Final-Recipient: rfc822; 5me@"), 1);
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

/// A command with a relay at a port where nobody listens, or the one given.
fn sendmail(queue: &std::path::Path, port: u16, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sendmail"));
    command
        .arg(format!("-oQ{}", queue.display()))
        .args(args)
        .env("SMTPHOST", Ipv4Addr::LOCALHOST.to_string())
        .env("SMTPPORT", port.to_string());
    command
}

/// Submit a message that goes to the queue only, if there.
fn put(queue: &std::path::Path, args: &[&str]) -> Option<i32> {
    let mut child = sendmail(queue, 9, &["-odq", "-i", "-f", "<>"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let text = b"Subject: s\n\nbody\n";
    child.stdin.take().unwrap().write_all(text).unwrap();
    child.wait().unwrap().code()
}

#[test]
fn the_queue_gets_what_it_must_know() {
    let queue = std::env::temp_dir().join(format!("sendmail-put-{}", std::process::id()));
    std::fs::create_dir(&queue).unwrap();
    // Nobody hears of these later.
    assert_eq!(put(&queue, &["-t"]), Some(64));
    assert_eq!(put(&queue, &["-h26", "root"]), Some(69));
    assert_eq!(std::fs::read_dir(&queue).unwrap().count(), 0);
    // The queue run does not have the -n of the submission.
    assert_eq!(put(&queue, &["-n", "root"]), Some(0));
    let files = std::fs::read_dir(&queue).unwrap().map(|e| e.unwrap());
    let envelope = files
        .into_iter()
        .find(|e| e.file_name().to_string_lossy().starts_with("qf"));
    let text = std::fs::read_to_string(envelope.unwrap().path()).unwrap();
    assert!(text.contains("\nDroot@"), "{text}");
    std::fs::remove_dir_all(queue).unwrap();
}

/// Without room for the new envelope every run would send the message again.
#[test]
fn a_queue_that_cannot_be_written_sends_nothing() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};
    if bu_sys::user_ids().1 == 0 {
        return;
    }
    let queue = std::env::temp_dir().join(format!("sendmail-full-{}", std::process::id()));
    std::fs::create_dir(&queue).unwrap();
    assert_eq!(put(&queue, &["one@example.invalid"]), Some(0));
    std::fs::set_permissions(&queue, Permissions::from_mode(0o500)).unwrap();
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    relay.set_nonblocking(true).unwrap();
    let port = relay.local_addr().unwrap().port();
    let out = sendmail(&queue, port, &["-q"]).output().unwrap();
    std::fs::set_permissions(&queue, Permissions::from_mode(0o700)).unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.ends_with(": Permission denied\n"), "{said}");
    assert!(relay.accept().is_err());
    assert_eq!(std::fs::read_dir(&queue).unwrap().count(), 2);
    std::fs::remove_dir_all(queue).unwrap();
}

#[test]
fn a_message_waits_for_the_relay() {
    let queue = std::env::temp_dir().join(format!("sendmail-wait-{}", std::process::id()));
    std::fs::create_dir(&queue).unwrap();
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = relay.local_addr().unwrap().port();
    drop(relay);
    let to = "one@example.invalid";
    let mut child = sendmail(&queue, port, &["-i", "-f", "me@example.invalid", to])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let text = b"Subject: s\n\nbody\n.\nend";
    child.stdin.take().unwrap().write_all(text).unwrap();
    assert!(child.wait().unwrap().success());
    let list = || {
        let out = sendmail(&queue, port, &["-bp"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let shown = list();
    assert!(
        shown.contains("(Deferred: Connection refused by ["),
        "{shown}"
    );
    assert!(shown.contains("\t <one@example.invalid>\n"), "{shown}");
    assert!(shown.ends_with("\t\tTotal requests: 1\n"), "{shown}");

    // Nobody runs the message that another recipient's name does not select.
    assert!(sendmail(&queue, port, &["-qRtwo@"])
        .status()
        .unwrap()
        .success());
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    let mut child = sendmail(&queue, port, &["-q"]).spawn().unwrap();
    let (stream, _) = relay.accept().unwrap();
    let mut lines = BufReader::new(stream);
    let mut got = Vec::new();
    let mut data = false;
    lines.get_mut().write_all(b"220 ready\r\n").unwrap();
    loop {
        let start = got.len();
        if lines.read_until(b'\n', &mut got).unwrap() == 0 {
            break;
        }
        let line = &got[start..];
        data = (data || line == b"DATA\r\n") && line != b".\r\n";
        let answer: &[u8] = match line {
            b"DATA\r\n" => b"354 go on\r\n",
            _ if data => b"",
            _ if line.starts_with(b"EHLO") => b"250-here\r\n250-8BITMIME\r\n250 SIZE 10000\r\n",
            _ => b"250 OK\r\n",
        };
        lines.get_mut().write_all(answer).unwrap();
    }
    assert!(child.wait().unwrap().success());
    let shown = String::from_utf8_lossy(&got);
    assert!(
        shown.contains("MAIL FROM:<me@example.invalid> SIZE="),
        "{shown}"
    );
    let end = "\r\nSubject: s\r\n\r\nbody\r\n..\r\nend\r\n.\r\nQUIT\r\n";
    assert!(shown.ends_with(end), "{shown}");
    assert_eq!(
        list(),
        format!("{} is empty\n\t\tTotal requests: 0\n", queue.display())
    );
    std::fs::remove_dir(queue).unwrap();
}
