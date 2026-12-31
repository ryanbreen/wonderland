//! The hosts of a domain that take a message in turn, and the reports that a run which ends too
//! early leaves to the next.
use crate::{
    options::{self, Run},
    queue::{Envelope, Had, WRITES},
    relay::{Reply, Route},
    saved::Saved,
    seconds, Outcome, Recipient, Role, Service,
};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

/// A server for as long as the tests run. `says` answers a line in place of the usual reply, or a
/// connection as if it were the line 220. After no words, and after 421, it hangs up.
struct Stand {
    port: u16,
    got: Arc<Mutex<String>>,
}
impl Stand {
    fn new(says: impl Fn(&str) -> Option<&'static str> + Send + 'static) -> Self {
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = door.local_addr().unwrap().port();
        let got = Arc::new(Mutex::new(String::new()));
        let all = Arc::clone(&got);
        std::thread::spawn(move || {
            for client in door.incoming() {
                talk(BufReader::new(client.unwrap()), &says, &all);
            }
        });
        Self { port, got }
    }
    fn count(&self, text: &str) -> usize {
        self.got.lock().unwrap().matches(text).count()
    }
}
fn talk(
    mut link: BufReader<std::net::TcpStream>,
    says: &impl Fn(&str) -> Option<&'static str>,
    all: &Mutex<String>,
) {
    let mut line = "220".to_string();
    loop {
        let usual = match line.trim_end() {
            "." => "250 taken",
            "220" => "220 ready",
            "DATA" => "354 go on",
            // The client goes on without TLS after this.
            "STARTTLS" => "502 no",
            line if line.starts_with("EHLO") => "250-stand\r\n250 STARTTLS",
            _ => "250 OK",
        };
        let answer = says(line.trim_end()).unwrap_or(usual);
        if answer.is_empty()
            || write!(link.get_mut(), "{answer}\r\n").is_err()
            || answer.starts_with("421")
        {
            return;
        }
        loop {
            line.clear();
            if link.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            all.lock().unwrap().push_str(&line);
            if !answer.starts_with("354") || line == ".\r\n" {
                break;
            }
        }
    }
}

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sendmail-{name}-{}", std::process::id()));
        std::fs::create_dir_all(path.join("queue")).unwrap();
        std::fs::write(path.join("aliases"), "").unwrap();
        Self(path)
    }
    /// A mail server with this queue, and with a relay at this port.
    fn service(&self, port: u16) -> Service {
        let own = self.0.display();
        let text = format!("DS[127.0.0.1]\nMrelay, P=[IPC], A=TCP $h {port}\n");
        std::fs::write(self.0.join("cf"), text).unwrap();
        let words = [
            "sendmail".to_string(),
            format!("-C{own}/cf"),
            format!("-oQ{own}/queue"),
            format!("-oA{own}/aliases"),
            "-q".to_string(),
        ];
        let set = options::read(&words.map(Into::into)).unwrap().unwrap();
        Service::with(&set, Role::Server).unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn envelope(to: &[&str], notify: Option<&str>, age: i64) -> Envelope {
    Envelope {
        id: "X1".into(),
        created: seconds() - age,
        sender: b"me@example.invalid".to_vec(),
        recipients: to.iter().map(|to| Recipient::new(to.as_bytes().to_vec(), true)).collect(),
        had: Had::default(),
        notify: notify.map(Into::into),
        headers: None,
        key: Vec::new(),
        errors: b'm',
        reason: String::new(),
        warned: false,
        owed: Vec::new(),
        held: None,
    }
}

/// Give a message for one@ and two@ to two servers of a domain. The results are who has it, and
/// who was refused.
fn pass_on(service: &Service, ports: [u16; 2]) -> (String, Vec<(String, Reply)>) {
    let name = |r: &Recipient| String::from_utf8_lossy(&r.address[..3]).into_owned();
    let envelope = envelope(&["one@example.invalid", "two@example.invalid"], None, 0);
    let mut message = Saved::from(b"Subject: s\n\nbody\n").unwrap();
    let mut outcome = Outcome::default();
    // The servers of a domain have different names.
    let ways = || -> Result<Vec<Route>, Reply> {
        let way = |name: &str, port| service.route.exchange(name.as_bytes(), b"me.example").at(port);
        Ok(vec![way("127.0.0.1", ports[0]), way("localhost", ports[1])])
    };
    let to = envelope.recipients.clone();
    service.pass_on(b"example.invalid", ways, &envelope, to, &mut message, &mut outcome);
    let mut sent: Vec<_> = outcome.sent.iter().map(|(r, _)| name(r)).collect();
    sent.sort();
    (sent.join(" "), outcome.refused.into_iter().map(|(r, reply)| (name(&r), reply)).collect())
}

/// RFC 5321, section 5.1: what one server puts off, the next one gets in the same try.
#[test]
fn a_backup_takes_what_the_first_server_puts_off() {
    let folder = Folder::new("backup");
    let service = folder.service(9);
    for (place, reply, both) in [
        ("220", "421 4.3.2 busy", true),
        ("220", "451 4.3.2 busy", true),
        ("220", "", true),
        ("EHLO", "451 4.3.2 busy", true),
        // These say that the host takes no mail at all.
        ("220", "554 5.3.2 no", true),
        ("EHLO", "550 5.7.1 no", true),
        ("STARTTLS", "421 4.7.0 busy", true),
        ("STARTTLS", "", true),
        ("MAIL", "451 4.3.0 later", true),
        ("MAIL", "", true),
        ("RCPT TO:<", "450 4.2.0 later", true),
        ("RCPT TO:<two@", "450 4.2.0 later", false),
        // It hangs up after this, and nobody has the message yet.
        ("RCPT TO:<two@", "421 4.3.2 busy", true),
        ("DATA", "451 4.3.0 later", true),
        ("DATA", "", true),
        (".", "452 4.3.1 no room", true),
    ] {
        let first = Stand::new(move |line| line.starts_with(place).then_some(reply));
        let second = Stand::new(|_| None);
        service.lost.borrow_mut().clear();
        let case = format!("{place} {reply}");
        assert_eq!(pass_on(&service, [first.port, second.port]), ("one two".into(), vec![]), "{case}");
        assert_eq!(second.count("RCPT TO:<one@"), usize::from(both), "{case}");
        assert_eq!(second.count("RCPT TO:<two@"), 1, "{case}");
        assert_eq!(second.count("\r\nbody\r\n.\r\n"), 1, "{case}");
        service.close();
    }
}

#[test]
fn a_backup_gets_nothing_that_the_first_server_refused_or_may_have() {
    let folder = Folder::new("final");
    let service = folder.service(9);
    for (place, reply, code) in [
        ("MAIL", "550 5.7.1 no", 550),
        ("RCPT", "550 5.1.1 no", 550),
        ("DATA", "554 5.6.0 no", 554),
        (".", "554 5.6.0 no", 554),
        // The message is over, and nobody knows what the server did with it.
        (".", "", 0),
        (".", "what?", 0),
    ] {
        let first = Stand::new(move |line| line.starts_with(place).then_some(reply));
        let second = Stand::new(|_| None);
        service.lost.borrow_mut().clear();
        let (sent, refused) = pass_on(&service, [first.port, second.port]);
        let codes: Vec<_> = refused.iter().map(|(_, reply)| reply.code).collect();
        assert_eq!((sent.as_str(), &codes[..]), ("", &[code, code][..]), "{place} {reply}");
        assert_eq!(second.count("MAIL"), 0, "{place} {reply}");
        service.close();
    }
    // Who is refused for good stays so when the server hangs up after that.
    let first = Stand::new(|line| match line {
        "RCPT TO:<one@example.invalid>" => Some("550 5.1.1 no"),
        "RCPT TO:<two@example.invalid>" => Some(""),
        _ => None,
    });
    let second = Stand::new(|_| None);
    service.lost.borrow_mut().clear();
    let (sent, refused) = pass_on(&service, [first.port, second.port]);
    assert_eq!((sent.as_str(), refused.len(), refused[0].1.code), ("two", 1, 550));
    assert_eq!(second.count("RCPT TO:<one@"), 0);
}

/// What no host of a domain wants goes back at once, and waits while one of them is only busy.
#[test]
fn hosts_that_take_no_mail() {
    let folder = Folder::new("nowhere");
    let service = folder.service(9);
    let no = "554 5.3.2 no";
    for (replies, code) in [([no, no], 554), ([no, "421 4.3.2 busy"], 421), (["421 4.3.2 busy", no], 421)] {
        let [first, second] = replies.map(|reply| Stand::new(move |line| (line == "220").then_some(reply)));
        service.lost.borrow_mut().clear();
        let (sent, refused) = pass_on(&service, [first.port, second.port]);
        let codes: Vec<_> = refused.iter().map(|(_, reply)| reply.code).collect();
        assert_eq!((sent.as_str(), &codes[..]), ("", &[code, code][..]), "{replies:?}");
    }
}

/// The next message goes to the best server first again, and one that gives no service is not asked
/// a second time in one run.
#[test]
fn the_best_server_is_kept() {
    let folder = Folder::new("kept");
    let service = folder.service(9);
    let busy = Arc::new(AtomicBool::new(true));
    let is_busy = Arc::clone(&busy);
    let first = Stand::new(move |line| {
        let late = line.starts_with("RCPT TO:<two@") && is_busy.load(Ordering::SeqCst);
        late.then_some("450 4.2.0 later")
    });
    let second = Stand::new(|_| None);
    let ports = [first.port, second.port];
    assert_eq!(pass_on(&service, ports).0, "one two");
    busy.store(false, Ordering::SeqCst);
    assert_eq!(pass_on(&service, ports).0, "one two");
    assert_eq!((first.count("EHLO"), first.count("RSET")), (1, 1));
    assert_eq!((second.count("MAIL"), second.count("QUIT")), (1, 1));
    service.close();

    let first = Stand::new(|line| (line == "220").then_some("421 4.3.2 busy"));
    let second = Stand::new(|line| line.starts_with("RCPT TO:<two@").then_some("450 4.2.0 later"));
    for _ in 0..2 {
        let (sent, refused) = pass_on(&service, [first.port, second.port]);
        assert_eq!((sent.as_str(), refused.len()), ("one", 1));
    }
    assert_eq!((second.count("EHLO"), second.count("RSET")), (1, 1));
}

/// Wherever a run ends, the next one makes the report that the sender did not get. Nobody gets the
/// message twice, because each end here comes after a write.
#[test]
fn a_run_that_ends_loses_no_report() {
    let folder = Folder::new("ends");
    let queue = folder.0.join("queue");
    let busy = Arc::new(AtomicBool::new(false));
    let is_busy = Arc::clone(&busy);
    let relay = Stand::new(move |line| match line {
        "MAIL FROM:<>" if is_busy.load(Ordering::SeqCst) => Some("451 4.3.0 later"),
        line if line.starts_with("RCPT TO:<4") => Some("450 4.2.0 later"),
        line if line.starts_with("RCPT TO:<5") => Some("550 5.1.1 no"),
        _ => None,
    });
    let all = ["one@example.invalid", "4two@example.invalid", "5three@example.invalid"];
    for (to, reports) in [
        (&all[..1], &["relayed"][..]),
        (&all[1..2], &["delayed"]),
        (&all[2..], &["failed"]),
        (&all, &["relayed", "delayed", "failed"]),
    ] {
        // The relay takes the reports at once, or they wait in the queue first.
        for wait in [false, true] {
            for writes in 1.. {
                relay.got.lock().unwrap().clear();
                let service = folder.service(relay.port);
                let mut message = Saved::from(b"Subject: s\n\nbody\n").unwrap();
                let first = envelope(to, Some("SUCCESS,FAILURE,DELAY"), 5 * 3600);
                service.queue.keep(&first, &mut message).unwrap();
                busy.store(wait, Ordering::SeqCst);
                WRITES.set(writes);
                let run = || service.run(&Run::default()).unwrap();
                let ended = catch_unwind(AssertUnwindSafe(run)).is_err();
                WRITES.set(usize::MAX);
                // The connection ends with the process.
                service.open.take();
                busy.store(false, Ordering::SeqCst);
                for _ in 0..2 {
                    let service = folder.service(relay.port);
                    // Another test that starts a program at this moment has the locks too, until
                    // that program runs.
                    for id in service.queue.list().unwrap() {
                        while matches!(service.queue.take(&id), Ok(None)) {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                    }
                    service.run(&Run::default()).unwrap();
                }
                let got = relay.got.lock().unwrap().clone();
                let case = format!("{to:?}, {wait}, the end after {writes}: {got}");
                for what in reports {
                    let count = got.matches(&format!("\r\nAction: {what}\r\n")).count();
                    // It can come twice, unless the run went to its own end.
                    let most = if ended { 2 } else { 1 };
                    assert!((1..=most).contains(&count), "{what} {count} {case}");
                }
                let copies = got.matches("RCPT TO:<one@").count();
                assert_eq!(copies, usize::from(to.contains(&all[0])), "{case}");
                let left = service.queue.list().unwrap();
                assert_eq!(left.len(), usize::from(to.contains(&all[1])), "{case}");
                for id in left {
                    let left = service.queue.envelope(&id).unwrap();
                    assert!(left.warned && left.owed.is_empty() && left.recipients.len() == 1, "{case}");
                }
                std::fs::remove_dir_all(&queue).unwrap();
                std::fs::create_dir(&queue).unwrap();
                if !ended {
                    assert!(writes > 2, "{case}");
                    break;
                }
            }
        }
    }
}
