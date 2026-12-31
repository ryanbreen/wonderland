//! The mail server between a client of its own kind and a relay.
use bu_tls::fixture;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct House {
    folder: PathBuf,
    port: u16,
    server: Child,
}
impl House {
    /// A server that gives its messages to a relay at this port.
    fn new(relay: u16) -> Self {
        let folder = std::env::temp_dir().join(format!("sendmail-server-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("queue")).unwrap();
        std::fs::write(folder.join("certificate"), fixture::identity()).unwrap();
        std::fs::write(folder.join("key"), fixture::key()).unwrap();
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let own = folder.display();
        let text = format!(
            "DS[localhost.]\nMrelay, P=[IPC], A=TCP $h {relay}\n\
             O DaemonPortOptions=Addr=127.0.0.1, Port={port}\nO PidFile={own}/pid\n\
             O MinFreeBlocks=0\nO ServerCertFile={own}/certificate\nO ServerKeyFile={own}/key\n"
        );
        std::fs::write(folder.join("cf"), text).unwrap();
        let server = Command::new(env!("CARGO_BIN_EXE_sendmail"))
            .arg("-bD")
            .arg(format!("-C{own}/cf"))
            .arg(format!("-oQ{own}/queue"))
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(20), "no server");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self { folder, port, server }
    }
}
impl Drop for House {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// What a relay hears that takes everything.
fn hear(relay: &TcpListener) -> String {
    let (stream, _) = relay.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut link = BufReader::new(stream);
    let mut got = String::new();
    write!(link.get_mut(), "220 ready\r\n").unwrap();
    let mut data = false;
    loop {
        let start = got.len();
        if link.read_line(&mut got).unwrap() == 0 {
            return got;
        }
        let answer = match got[start..].trim_end() {
            "." => {
                data = false;
                "250 taken"
            }
            _ if data => continue,
            "DATA" => {
                data = true;
                "354 go on"
            }
            line if line.starts_with("EHLO") => "250-here\r\n250 DSN",
            _ => "250 OK",
        };
        write!(link.get_mut(), "{answer}\r\n").unwrap();
    }
}

#[test]
fn a_message_goes_through_the_server() {
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let house = House::new(relay.local_addr().unwrap().port());
    let mut client = Command::new(env!("CARGO_BIN_EXE_sendmail"))
        .args(["-i", "-v", "-f", "me@far.example", "-Ndelay", "-Vk+2B", "you@far.example"])
        .arg(format!("-oQ{}/none", house.folder.display()))
        .env("SMTPHOST", "127.0.0.1")
        .env("SMTPPORT", house.port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let text = "Subject: s\nTo: you\n\nbody\n.\n..two\ncaf\u{e9}\n";
    client.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    let got = hear(&relay);
    let out = client.wait_with_output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{said}");
    // The client greets a second time, inside TLS.
    assert_eq!(said.matches(">>> EHLO").count(), 2, "{said}");
    assert!(said.contains("Message accepted for delivery"), "{said}");
    assert!(got.contains(" ENVID=k+2B\r\nRCPT TO:<you@far.example> NOTIFY=DELAY\r\n"), "{got}");
    assert!(got.contains(" with ESMTPS id "), "{got}");
    assert!(got.contains("\r\n\r\nbody\r\n..\r\n...two\r\ncaf\u{e9}\r\n.\r\n"), "{got}");
    // The queue is empty once the relay has the message.
    let start = Instant::now();
    while std::fs::read_dir(house.folder.join("queue")).unwrap().count() > 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "it stays in the queue");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// -bs: a program of this host talks over a pipe, and may end its lines as files do.
#[test]
fn a_program_talks_over_a_pipe() {
    let folder = std::env::temp_dir().join(format!("sendmail-pipe-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_sendmail"))
        .args(["-bs", "-odq", "-OMinFreeBlocks=0"])
        .arg(format!("-oQ{}", folder.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = "HELO here\nMAIL FROM:<me@far.example>\nRCPT TO:<you@far.example>\nDATA\n\
        Subject: s\n\nbody\n.\nQUIT\n";
    program.stdin.take().unwrap().write_all(said.as_bytes()).unwrap();
    let mut got = String::new();
    program.stdout.take().unwrap().read_to_string(&mut got).unwrap();
    assert!(program.wait().unwrap().success(), "{got}");
    let codes: Vec<_> = got.lines().map(|line| &line[..3]).collect();
    assert_eq!(codes, ["220", "250", "250", "250", "354", "250", "221"], "{got}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    std::fs::remove_dir_all(folder).unwrap();
}
