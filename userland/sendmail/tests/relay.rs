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
    let got = serve(&relay, offers, verdict);
    (child.wait().unwrap().code(), got)
}

/// Be the relay of one connection.
fn serve(relay: &TcpListener, offers: &str, verdict: &str) -> Vec<u8> {
    serve_and(relay, offers, verdict, || ())
}

/// The same, and do something before the answer to DATA.
fn serve_and(relay: &TcpListener, offers: &str, verdict: &str, then: impl Fn()) -> Vec<u8> {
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
                then();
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
    got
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

/// A program can hand over its mail while nobody can read what its senders are called.
#[test]
fn a_table_that_cannot_be_read_keeps_no_mail_out() {
    let folder = std::env::temp_dir().join(format!("sendmail-table-{}", std::process::id()));
    let queue = folder.join("queue");
    std::fs::create_dir_all(&queue).unwrap();
    let cf = folder.join("cf");
    std::fs::write(&cf, format!("Kgenerics hash {}/senders\n", folder.display())).unwrap();
    for (args, text, line, from) in [
        (&["-f", "ann"][..], "To: bob\n\nbody\n", "a", "\nFrom: ann\n"),
        (&["-f", "ann", "-F", "Ann B"], "To: bob\n\nbody\n", "a", "\nFrom: Ann B <ann>\n"),
        (&["-G", "-f", "ann"], "To: bob\n\nbody\n", "f", "\nFrom: ann\n"),
        (&["-G"], "From: ann\nTo: bob\n\nbody\n", "n", "\nFrom: ann\n"),
        (&["-odq"], "From: ann\nTo: bob\n\nbody\n", "a", "\nFrom: ann\n"),
    ] {
        let cf = format!("-C{}", cf.display());
        let mut child = sendmail(&queue, 9, &[&cf[..], "-i"])
            // It is not asked before the table is.
            .env("SMTPHOST", "192.0.2.1")
            .args(args)
            .arg("one@example.invalid")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(0), "{args:?}");
        let mut found = [String::new(), String::new()];
        for file in std::fs::read_dir(&queue).unwrap() {
            let path = file.unwrap().path();
            let is_message = path.file_name().unwrap().to_string_lossy().starts_with("df");
            found[usize::from(is_message)] = std::fs::read_to_string(&path).unwrap();
            std::fs::remove_file(path).unwrap();
        }
        assert!(found[0].contains(&format!("\nG{line}\n")), "{args:?}: {}", found[0]);
        assert!(found[1].contains(from) && found[1].contains("\nTo: bob\n"), "{args:?}: {}", found[1]);
    }
    std::fs::remove_dir_all(folder).unwrap();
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

/// The folder with a queue and aliases, a relay, and a run of the queue. The relay's name
/// is not that of this host, which would do without our aliases, unless a test says so.
struct Post {
    folder: std::path::PathBuf,
    relay: TcpListener,
    host: &'static str,
}
impl Post {
    fn new(name: &str, aliases: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sendmail-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(folder.join("queue")).unwrap();
        let aliases = aliases.replace("LIST", &folder.join("list").display().to_string());
        std::fs::write(folder.join("aliases"), aliases).unwrap();
        let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        Self {
            folder,
            relay,
            host: "0.0.0.0",
        }
    }
    fn command(&self, port: u16, args: &[&str]) -> Command {
        let mut command = sendmail(&self.folder.join("queue"), port, args);
        command
            .arg(format!("-oA{}", self.folder.join("aliases").display()))
            .env("SMTPHOST", self.host);
        command
    }
    /// What the relay got from this command, which gives it one connection.
    fn send(&self, args: &[&str], input: &[u8]) -> Vec<u8> {
        let port = self.relay.local_addr().unwrap().port();
        let mut child = self
            .command(port, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let got = serve(&self.relay, "250 here", "250 OK");
        child.wait().unwrap();
        got
    }
    fn waiting(&self) -> usize {
        std::fs::read_dir(self.folder.join("queue"))
            .unwrap()
            .count()
    }
}
impl Drop for Post {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// An alias that waits for its list leads to somebody who has the message already.
#[test]
fn a_list_that_comes_back_sends_nobody_a_second_copy() {
    let post = Post::new("twice", "team: one@example.invalid, :include:LIST\n");
    let list = post.folder.join("list");
    std::os::unix::fs::symlink(&list, &list).unwrap();
    let args = ["-i", "-f<>", "one@example.invalid", "team"];
    let got = post.send(&args, b"Subject: s\n\nbody\n");
    assert_eq!(count(&got, b"RCPT TO:"), 1);
    assert_eq!(post.waiting(), 2);
    std::fs::remove_file(&list).unwrap();
    std::fs::write(&list, "two@example.invalid\n").unwrap();
    let got = post.send(&["-q"], b"");
    assert_eq!(count(&got, b"RCPT TO:<two@"), 1);
    assert_eq!(count(&got, b"RCPT TO:"), 1, "{}", got.escape_ascii());
    assert_eq!(post.waiting(), 0);
}

/// The mail server of this host took the message for staff, and is away when the alias
/// that it put off is ours to read.
#[test]
fn nobody_gets_a_second_copy_when_the_mail_server_goes_away() {
    let aliases = "staff: :include:LIST\n4team: one@example.invalid, two@example.invalid\n";
    let mut post = Post::new("server", aliases);
    post.host = "127.0.0.1";
    let list = post.folder.join("list");
    std::os::unix::fs::symlink(&list, &list).unwrap();
    let args = ["-i", "-f<>", "staff", "4team"];
    let got = post.send(&args, b"Subject: s\n\nbody\n");
    assert_eq!(count(&got, b"RCPT TO:"), 2);
    let waiting = |port| {
        assert!(post.command(port, &["-q"]).status().unwrap().success());
        let out = post.command(port, &["-bp"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    // Nobody listens at this port. Whom staff led to is not known at first.
    let shown = waiting(9);
    assert!(shown.contains("\t <4team@"), "{shown}");
    std::fs::remove_file(&list).unwrap();
    std::fs::write(&list, "one@example.invalid\n").unwrap();
    let shown = waiting(9);
    assert!(shown.contains("\t <two@example.invalid>\n"), "{shown}");
    assert_eq!(shown.matches("\t <").count(), 1, "{shown}");
    let got = post.send(&["-q"], b"");
    assert_eq!(count(&got, b"RCPT TO:<two@"), 1);
    assert_eq!(count(&got, b"RCPT TO:"), 1, "{}", got.escape_ascii());
    assert_eq!(post.waiting(), 0);
}

/// The aliases change after the mail server of this host took a part of the message.
#[test]
fn whoever_joins_an_alias_later_has_not_had_the_message() {
    let aliases = "staff: :include:LIST\nroot: /dev/null\n\
        4team: one@example.invalid, three@example.invalid, \\root\n";
    let mut post = Post::new("joined", aliases);
    post.host = "127.0.0.1";
    let list = post.folder.join("list");
    std::fs::write(&list, "one@example.invalid\n").unwrap();
    let args = ["-i", "-f<>", "staff", "root", "4team"];
    let got = post.send(&args, b"Subject: s\n\nbody\n");
    assert_eq!(count(&got, b"RCPT TO:"), 3);
    std::fs::write(&list, "one@example.invalid\nthree@example.invalid\n").unwrap();
    // Root would fill the mailbox of root.
    if bu_sys::user_ids().1 != 0 {
        // Nobody listens at this port.
        assert!(post.command(9, &["-q"]).status().unwrap().success());
        let out = post.command(9, &["-bp"]).output().unwrap();
        let shown = String::from_utf8(out.stdout).unwrap();
        assert!(shown.contains("\t <three@example.invalid>\n"), "{shown}");
        assert!(shown.contains("\t <root@"), "{shown}");
        assert!(!shown.contains("<one@"), "{shown}");
    }
    std::fs::remove_dir_all(&post.folder).unwrap();
}

/// The alias that the mail server took and the one that waits have the same list, which is
/// longer than their names.
#[test]
fn whoever_joins_a_list_of_two_aliases_has_not_had_the_message() {
    let mut post = Post::new("shared", "staff: :include:LIST\n4team: :include:LIST\n");
    post.host = "127.0.0.1";
    let list = post.folder.join("list");
    let members = |count| -> String {
        let all = (1..=count).map(|i| format!("member{i}@example.invalid\n"));
        all.collect()
    };
    std::fs::write(&list, members(200)).unwrap();
    let got = post.send(&["-i", "-f<>", "staff", "4team"], b"Subject: s\n\nbody\n");
    assert_eq!(count(&got, b"RCPT TO:"), 2);
    std::fs::write(&list, members(201)).unwrap();
    // Nobody listens at this port.
    assert!(post.command(9, &["-q"]).status().unwrap().success());
    let out = post.command(9, &["-bp"]).output().unwrap();
    let shown = String::from_utf8(out.stdout).unwrap();
    assert!(
        shown.contains("\t <member201@example.invalid>\n"),
        "{shown}"
    );
    assert_eq!(shown.matches("\t <").count(), 1, "{shown}");
}

/// The queue took room for a short note about staff, and the list of staff grows while the mail
/// server has the message. Without a note, the next run would send it to staff again.
#[test]
fn a_list_that_outgrows_its_room_leads_to_no_second_copy() {
    let mut post = Post::new(
        "grown",
        "staff: :include:LIST\n4team: one@example.invalid\n",
    );
    post.host = "127.0.0.1";
    let list = post.folder.join("list");
    std::os::unix::fs::symlink(&list, &list).unwrap();
    let queue = post.folder.join("queue");
    assert_eq!(put(&queue, &["staff", "4team"]), Some(0));
    let port = post.relay.local_addr().unwrap().port();
    let mut child = post.command(port, &["-q"]).spawn().unwrap();
    let got = serve_and(&post.relay, "250 here", "250 OK", || {
        std::fs::remove_file(&list).unwrap();
        let members = (0..30_000).map(|i| format!("member{i}@example.invalid\n"));
        std::fs::write(&list, members.collect::<String>()).unwrap();
    });
    assert!(child.wait().unwrap().success());
    assert_eq!(count(&got, b"RCPT TO:<staff@"), 1);
    let envelope = std::fs::read_dir(&queue).unwrap().find_map(|file| {
        let path = file.unwrap().path();
        let named = path.file_name().unwrap().to_string_lossy();
        named.starts_with("qf").then(|| path.clone())
    });
    let text = std::fs::read_to_string(envelope.unwrap()).unwrap();
    assert!(text.contains("\nBstaff@"), "{}", text.len());
    assert!(text.contains("\nR4team@"), "{}", text.len());
    assert!(!text.contains("\nRstaff@") && text.len() < 1000);
}

/// The limit of the file size is an error that the caller hears of. Its signal would end
/// the program before a word.
#[test]
fn a_message_over_the_file_size_limit_is_refused() {
    let queue = std::env::temp_dir().join(format!("sendmail-limit-{}", std::process::id()));
    std::fs::create_dir(&queue).unwrap();
    let mut child = Command::new("/bin/sh")
        .args(["-c", "ulimit -f 8; exec \"$@\"", "sh"])
        .arg(env!("CARGO_BIN_EXE_sendmail"))
        .args(["-odq", "-i", "-f<>", "one@example.invalid"])
        .arg(format!("-oQ{}", queue.display()))
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let text = [&b"Subject: s\n\n"[..], &b"a line\n".repeat(20_000)].concat();
    let _ = child.stdin.take().unwrap().write_all(&text);
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(75), "{said}");
    assert!(said.ends_with(": File too large\n"), "{said}");
    assert_eq!(std::fs::read_dir(&queue).unwrap().count(), 0);
    std::fs::remove_dir_all(queue).unwrap();
}

/// There is no room to make the report in. The next run makes it, and nobody gets the message again.
#[test]
fn a_report_waits_for_room() {
    let post = Post::new("room", "");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let queue = post.folder.join("queue");
    let none = post.folder.join("none");
    for (to, what) in [("one", "relayed"), ("4two", "delayed"), ("5three", "failed")] {
        let text = format!(
            "Wonderland sendmail 1\nT{}\nSme@example.invalid\nD{to}@example.invalid\n\
             NSUCCESS,DELAY,FAILURE\nV\nEm\nM\n.\n",
            now - 5 * 3600
        );
        std::fs::write(queue.join("qfX1"), text).unwrap();
        std::fs::write(queue.join("dfX1"), "Subject: s\n\nbody\n").unwrap();
        let port = post.relay.local_addr().unwrap().port();
        let mut command = post.command(port, &["-q"]);
        let child = command.env("TMPDIR", &none).stderr(Stdio::piped()).spawn().unwrap();
        let got = serve(&post.relay, "250 here", "250 OK");
        let said = String::from_utf8(child.wait_with_output().unwrap().stderr).unwrap();
        assert!(said.contains("qfX1: No such file or directory"), "{said}");
        assert_eq!((count(&got, b"Action: "), post.waiting()), (0, 2));
        let shown = post.command(9, &["-bp"]).output().unwrap().stdout;
        let owed = count(&shown, b"(Deferred: the report to the sender)");
        assert_eq!(owed, usize::from(to == "one"));
        let got = post.send(&["-q"], b"");
        let action = format!("Action: {what}\r\n");
        assert_eq!(count(&got, action.as_bytes()), 1, "{}", got.escape_ascii());
        assert_eq!(count(&got, b"RCPT TO:<one@"), 0);
        assert_eq!(post.waiting(), if to == "4two" { 2 } else { 0 });
    }
}

/// The sender, postmaster, and root refuse the report.
#[test]
fn a_message_that_nobody_takes_back_ends_when_it_is_old() {
    let aliases = "postmaster: 5a@example.invalid\nroot: 5b@example.invalid\n";
    let post = Post::new("old", aliases);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    for (sender, errors) in [("", 'r'), ("5me@example.invalid", 'p')] {
        for (days, left) in [(4, 2), (6, 0)] {
            let created = now.as_ref().unwrap().as_secs() - days * 24 * 60 * 60;
            let queue = post.folder.join("queue");
            let text = format!(
                "Wonderland sendmail 1\nT{created}\nS{sender}\nD5@example.invalid\nV\nE{errors}\nM\n.\n"
            );
            std::fs::write(queue.join("qfX1"), text).unwrap();
            std::fs::write(queue.join("dfX1"), "Subject: s\n\nbody\n").unwrap();
            let got = post.send(&["-q"], b"");
            assert_eq!(count(&got, b"RCPT TO:<5b@"), 1, "{}", got.escape_ascii());
            assert_eq!(post.waiting(), left, "{sender} after {days} days");
        }
    }
}

/// As the links of sendmail 8.18.1 do: a list of what waits, with sizes that leave the header out,
/// and of what -q selects, and a count of the aliases.
#[test]
fn mailq_and_newaliases_are_names_of_sendmail() {
    let post = Post::new("names", "team: root, daemon\npostmaster: root\n");
    let queue = post.folder.join("queue");
    let run = |name: &str, args: &[&str]| {
        let link = post.folder.join(name);
        let _ = std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_sendmail"), &link);
        let own = [format!("-oQ{}", queue.display()), format!("-oA{}", post.folder.join("aliases").display())];
        let out = Command::new(link).args(own).args(args).output().unwrap();
        (out.status.code(), String::from_utf8([out.stdout, out.stderr].concat()).unwrap())
    };
    let none = format!("{} is empty\n\t\tTotal requests: 0\n", queue.display());
    assert_eq!(run("mailq", &[]), (Some(0), none.clone()));
    for to in ["one@example.invalid", "two@example.invalid"] {
        assert_eq!(put(&queue, &[to]), Some(0));
    }
    let (status, shown) = run("mailq", &[]);
    let start = format!("\t\t{} (2 requests)\n-----Q-ID----- --Size-- -----Q-Time----- ", queue.display());
    assert!(status == Some(0) && shown.starts_with(&start), "{shown}");
    let line = shown.lines().nth(2).unwrap();
    assert!(line.contains("        5 ") && line.ends_with(" <>"), "{shown}");
    assert!(shown.ends_with("\t <two@example.invalid>\n\t\tTotal requests: 2\n"), "{shown}");
    let (_, shown) = run("mailq", &["-qRTWO@"]);
    assert!(shown.contains(" (1 request)\n") && !shown.contains("<one@"), "{shown}");
    assert_eq!(run("mailq", &["-qRnobody"]), (Some(0), none));
    assert!(run("mailq", &["--version"]).1.starts_with("mailq (Wonderland) "));
    assert_eq!(run("mailq", &["-Z"]), (Some(64), "sendmail: illegal option -- Z\n".into()));
    let count = format!("{}: 2 aliases, longest 12 bytes, 30 bytes total\n", post.folder.join("aliases").display());
    assert_eq!(run("newaliases", &[]), (Some(0), count));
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
