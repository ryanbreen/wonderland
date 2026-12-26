use super::{
    control::Control,
    login::{accept_session, SESSIONS_OF_ONE},
    session::{Event, Session, Who},
    transfer::Kind,
    Log, Options,
};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::unix::ffi::OsStrExt,
};

/// Serve a client that has logged in, in this directory.
fn serve(stream: TcpStream, kind: Kind) {
    let mut session = Session::new(Control::new(stream), Options::default(), Log::open()).unwrap();
    session.who = Who::User("u".into());
    session.kind = kind;
    session.home = std::env::current_dir().unwrap();
    if let Ok(Event::Quit) = session.talk(None) {
        session.reply(b"221 Goodbye.\r\n").unwrap();
    }
}

#[test]
fn active_store_and_passive_retrieve_binary_path() {
    let mut path = std::env::temp_dir().into_os_string();
    path.push(format!("/ftpd-{}-", std::process::id()));
    // The file systems of macOS refuse a name that is not UTF-8.
    if !cfg!(target_os = "macos") {
        path.push(std::ffi::OsStr::from_bytes(b"\xff"));
    }
    let name = path.as_bytes();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let ctl = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        (&stream).write_all(b"220 test\r\n").unwrap();
        serve(stream, Kind::Ascii);
    });
    let mut ftp = bu_ftp::Session::new(ctl);
    ftp.greeting().unwrap();
    ftp.expect(b"TYPE", Some(b"I"), b'2').unwrap();
    ftp.transfer(b"STOR", Some(name), |mut data| {
        data.write_all(b"\x00\xff\r\n")
    })
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"\x00\xff\r\n");
    ftp.expect(b"EPSV", Some(b"ALL"), b'2').unwrap();
    ftp.expect(b"PASV", None, b'5').unwrap();
    (ftp.passive, ftp.extended) = (true, true);
    let mut result = Vec::new();
    ftp.transfer(b"RETR", Some(name), |mut data| {
        data.read_to_end(&mut result)
    })
    .unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(result, b"\x00\xff\r\n");
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}

fn control() -> (bu_ftp::Session, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let ctl = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        (&stream).write_all(b"220 test\r\n").unwrap();
        serve(stream, Kind::Ascii);
    });
    let mut ftp = bu_ftp::Session::new(ctl);
    ftp.greeting().unwrap();
    (ftp, server)
}

#[test]
fn missing_retr_refused_before_preliminary_reply() {
    let (mut ftp, server) = control();
    ftp.expect(b"EPSV", None, b'2').unwrap();
    ftp.expect(b"RETR", Some(b"Cargo.toml/missing"), b'5')
        .unwrap();
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}

#[test]
fn status_uses_control_connection() {
    let (mut ftp, server) = control();
    ftp.expect(b"STAT", None, b'2').unwrap();
    ftp.expect(b"STAT", Some(b"Cargo.toml"), b'2').unwrap();
    ftp.expect(b"STAT", Some(b"Cargo.toml/missing"), b'2')
        .unwrap();
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}

#[test]
fn failed_fork_does_not_end_daemon() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let first = TcpStream::connect(address).unwrap();
    let second = TcpStream::connect(address).unwrap();
    let mut fail = true;
    let accepted = accept_session(
        listener,
        || {
            if std::mem::take(&mut fail) {
                Err(std::io::ErrorKind::WouldBlock.into())
            } else {
                Ok(bu_sys::shell::Fork::Child)
            }
        },
        |_| Ok(None),
    )
    .unwrap();
    assert_ne!(first.local_addr().unwrap(), accepted.peer_addr().unwrap());
    assert_eq!(second.local_addr().unwrap(), accepted.peer_addr().unwrap());
}

#[test]
fn list_flags_and_remote_patterns() {
    let (mut ftp, server) = control();
    for (verb, arg, name) in [
        (
            b"NLST",
            b"src/t*.rs".as_slice(),
            b"src/transfer.rs".as_slice(),
        ),
        (b"LIST", b"-la", b"Cargo.toml"),
    ] {
        let mut result = Vec::new();
        ftp.transfer(verb, Some(arg), |mut stream| {
            stream.read_to_end(&mut result)
        })
        .unwrap();
        assert!(result.windows(name.len()).any(|s| s == name));
    }
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}

#[test]
fn followup_admission() {
    use bu_sys::shell::Fork;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let clients: Vec<_> = (0..48).map(|_| TcpStream::connect(addr).unwrap()).collect();
    let mut forks = 0;
    let mut calls = 0;
    let result = accept_session(
        listener,
        || {
            forks += 1;
            Ok(Fork::Parent(forks))
        },
        |hang| {
            assert!(!hang, "full daemon must keep accepting");
            calls += 1;
            if calls == clients.len() - 1 {
                return Err(std::io::ErrorKind::Other.into());
            }
            Ok(None)
        },
    );
    assert!(result.is_err());
    assert_eq!(forks as usize, SESSIONS_OF_ONE);
    for mut stream in &clients[forks as usize..clients.len() - 1] {
        let mut code = [0; 4];
        stream.read_exact(&mut code).unwrap();
        assert_eq!(&code, b"421 ");
    }
}

fn raw_control() -> std::io::BufReader<TcpStream> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let stream = listener.accept().unwrap().0;
    std::thread::spawn(move || serve(stream, Kind::Image));
    std::io::BufReader::new(client)
}

#[test]
fn followup_telnet() {
    let mut c = raw_control();
    c.get_mut()
        .write_all(b"\xff\xfd\x03\xff\xfb\x01NOOP\r\n\xff\xf4\xff\xf2ABOR\r\n")
        .unwrap();
    let mut response = [0; 6];
    c.read_exact(&mut response).unwrap();
    assert_eq!(response, [255, 252, 3, 255, 254, 1]);
    c.get_mut().write_all(b"\xff\xf4\xf2ABOR\r\n").unwrap();
    for code in [b"200", b"225", b"225"] {
        assert!(bu_ftp::reply(&mut c, std::io::sink())
            .unwrap()
            .starts_with(code));
    }
}

#[test]
fn pipelined_commands_follow_transfer_reply() {
    let mut c = raw_control();
    c.get_mut().write_all(b"EPSV\r\n").unwrap();
    let port = bu_ftp::passive_port(&bu_ftp::reply(&mut c, std::io::sink()).unwrap()).unwrap();
    let mut data = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    c.get_mut()
        .write_all(b"RETR Cargo.toml\r\nNOOP\r\nQUIT\r\n")
        .unwrap();
    let mut got = Vec::new();
    data.read_to_end(&mut got).unwrap();
    assert_eq!(got, fs::read("Cargo.toml").unwrap());
    for code in [b"150", b"226", b"200", b"221"] {
        let line = bu_ftp::reply(&mut c, std::io::sink()).unwrap();
        assert_eq!(&line[..3], code);
    }
    assert_eq!(c.read(&mut [0]).unwrap(), 0);
}

#[test]
fn followup_interrupt() {
    let path = format!("big-{}", std::process::id());
    fs::File::create(&path).unwrap().set_len(40 << 30).unwrap();
    let mut c = raw_control();
    c.get_mut().write_all(b"EPSV\r\n").unwrap();
    let port = bu_ftp::passive_port(&bu_ftp::reply(&mut c, std::io::sink()).unwrap()).unwrap();
    let mut data = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    data.set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    write!(c.get_mut(), "RETR {path}\r\n").unwrap();
    assert!(bu_ftp::reply(&mut c, std::io::sink())
        .unwrap()
        .starts_with(b"150"));
    fs::remove_file(path).unwrap();
    data.read_exact(&mut [0; 1]).unwrap();
    c.get_mut().write_all(b"STAT\r\n").unwrap();
    let progress = bu_ftp::reply(&mut c, std::io::sink()).unwrap();
    assert!(progress.starts_with(b"213 ") && progress.windows(5).any(|w| w == b"bytes"));
    // TCP may have removed the urgent DM octet from the in-band stream.
    c.get_mut()
        .write_all(b"\xff\xf4\xffABOR\r\nPWD\r\n")
        .unwrap();
    for code in [b"426", b"226", b"257"] {
        assert!(bu_ftp::reply(&mut c, std::io::sink())
            .unwrap()
            .starts_with(code));
    }
    c.get_mut().write_all(b"EPSV\r\n").unwrap();
    let port = bu_ftp::passive_port(&bu_ftp::reply(&mut c, std::io::sink()).unwrap()).unwrap();
    let mut small = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    c.get_mut().write_all(b"RETR Cargo.toml\r\n").unwrap();
    assert!(bu_ftp::reply(&mut c, std::io::sink())
        .unwrap()
        .starts_with(b"150"));
    let mut got = Vec::new();
    small.read_to_end(&mut got).unwrap();
    assert_eq!(got, fs::read("Cargo.toml").unwrap());
    assert!(bu_ftp::reply(&mut c, std::io::sink())
        .unwrap()
        .starts_with(b"226"));
}

#[test]
fn followup_directory_status() {
    let mut c = raw_control();
    c.get_mut().write_all(b"STAT src\r\nNOOP\r\n").unwrap();
    let mut status = Vec::new();
    bu_ftp::reply(&mut c, &mut status).unwrap();
    assert!(status.windows(12).any(|w| w == b" transfer.rs"));
    assert!(bu_ftp::reply(&mut c, std::io::sink())
        .unwrap()
        .starts_with(b"200"));
}

#[test]
fn followup_list_names() {
    let name = format!("x[1]-{}.txt", std::process::id());
    fs::write(&name, []).unwrap();
    let (mut ftp, server) = control();
    for verb in [b"LIST", b"NLST"] {
        for (arg, names) in [
            (name.as_str(), vec![name.as_str()]),
            ("src/{lib,main}.rs", vec!["src/lib.rs", "src/main.rs"]),
            ("s*/main.rs", vec!["src/main.rs"]),
            ("~", vec!["Cargo.toml"]),
            ("-lt", vec!["Cargo.toml"]),
            ("-R", vec!["Cargo.toml"]),
        ] {
            let mut result = Vec::new();
            let reply = ftp.transfer(verb, Some(arg.as_bytes()), |mut stream| {
                stream.read_to_end(&mut result)
            });
            if reply.is_err() {
                fs::remove_file(&name).unwrap()
            }
            reply.unwrap();
            for n in names {
                assert!(result.windows(n.len()).any(|w| w == n.as_bytes()), "{arg}");
            }
        }
    }
    fs::remove_file(name).unwrap();
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}

#[test]
fn login_deadline_covers_buffered_commands() {
    use std::time::{Duration, Instant};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut input = Control::new(listener.accept().unwrap().0);
    client.write_all(b"NOOP\r\nNOOP\r\n").unwrap();
    let line = input.next(Some(Instant::now() + Duration::from_secs(60)));
    assert_eq!(line.unwrap().unwrap().unwrap(), b"NOOP");
    let late = input.next(Some(Instant::now())).unwrap_err();
    assert_eq!(late.kind(), std::io::ErrorKind::TimedOut);
}

/// USER in a session goes to the process that can check another password,
/// with everything that the client sent after it.
#[test]
fn a_new_user_takes_the_rest_of_the_talk_along() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let stream = listener.accept().unwrap().0;
    let mut child = Control::new(stream.try_clone().unwrap());
    client.write_all(b"USER a\r\nPASS b\r\nN\0\r\nPW").unwrap();
    let first = child.next(None).unwrap().unwrap().unwrap();
    let rest = child.rest(&first);
    client.write_all(b"D\r\n").unwrap();
    let mut parent = Control::new(stream);
    parent.resume(&rest);
    let lines: Vec<_> = (0..4)
        .map(|_| parent.next(None).unwrap().unwrap())
        .collect();
    let line = |text: &[u8]| Some(text.to_vec());
    assert_eq!(
        lines,
        [line(b"USER a"), line(b"PASS b"), None, line(b"PWD")]
    );
}

#[test]
fn wildcard_crosses_private_directory() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("glob-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for dir in ["a", "b", "c"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    for file in ["a/d.txt", "c/d.txt"] {
        fs::write(root.join(file), []).unwrap();
    }
    fs::set_permissions(root.join("b"), fs::Permissions::from_mode(0o000)).unwrap();
    let results = ["*/d.txt", "*/*.txt"].map(|pattern| {
        let pattern = root.join(pattern).into_os_string().into_encoded_bytes();
        super::listing::names(&pattern, &root)
    });
    fs::set_permissions(root.join("b"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(&root).unwrap();
    for result in results {
        let out = result.unwrap();
        for name in [b"a/d.txt\n", b"c/d.txt\n"] {
            assert!(out.windows(name.len()).any(|w| w == name));
        }
    }
}

/// A resumed upload never leaves a hole in a file, and one at an offset within it
/// replaces what follows.
#[test]
fn an_upload_past_the_end_is_refused() {
    let path = std::env::temp_dir().join(format!("ftpd-rest-{}", std::process::id()));
    fs::write(&path, b"0123").unwrap();
    let name = path.as_os_str().as_bytes();
    let (mut ftp, server) = control();
    ftp.expect(b"TYPE", Some(b"I"), b'2').unwrap();
    ftp.expect(b"EPSV", None, b'2').unwrap();
    ftp.expect(b"REST", Some(b"9"), b'3').unwrap();
    ftp.expect(b"STOR", Some(name), b'5').unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"0123");
    fs::remove_file(&path).unwrap();
    ftp.expect(b"QUIT", None, b'2').unwrap();
    server.join().unwrap();
}
