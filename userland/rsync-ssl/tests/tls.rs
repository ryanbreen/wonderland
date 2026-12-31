//! The connection that `--HELPER` makes, with a server of this test at the other end.
use bu_tls::{
    server::{Server, Site, Sites},
    Identity,
};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::fd::AsFd,
    process::{Child, Command, Output, Stdio},
    rc::Rc,
    thread,
    time::Duration,
};

const FILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");

struct One(Rc<Site>);
impl Sites for One {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(self.0.clone())
    }
}
/// How the server ends once the client has.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Whole,
    /// It says one more thing after a while.
    Late,
    /// The same, but the connection ends without the end of TLS.
    Cut,
}
fn site() -> One {
    let file = |name: &str| std::fs::read(format!("{FILES}/{name}")).unwrap();
    let identity = Identity::open(&file("one.pem"), &file("one.key"), &mut || None).unwrap();
    One(Rc::new(Site::new(vec![(Rc::new(identity), None)])))
}
/// Say a greeting, and send back all that comes.
fn echo(mut stream: TcpStream, end: End) -> std::io::Result<()> {
    let site = site();
    let mut server = Server::default();
    let mut buffer = vec![0; 1 << 16];
    let mut greeted = false;
    loop {
        let size = stream.read(&mut buffer)?;
        if size == 0 || server.take(&buffer[..size], &site).is_err() {
            return stream.write_all(&server.out);
        }
        if server.is_open() && !greeted {
            server.send(b"hello\n", 16384)?;
            greeted = true;
        }
        let plain = std::mem::take(&mut server.plain);
        if !plain.is_empty() {
            server.send(&plain, 16384)?;
        }
        if server.is_over() {
            if end != End::Whole {
                stream.write_all(&std::mem::take(&mut server.out))?;
                thread::sleep(Duration::from_millis(300));
                server.send(b"status", 16384)?;
            }
            if end != End::Cut {
                server.close();
            }
            return stream.write_all(&server.out);
        }
        stream.write_all(&std::mem::take(&mut server.out))?;
    }
}
/// What the helper gives for DATA, which another thread writes while this one reads.
fn ask(data: Vec<u8>, variables: &[(&str, &str)], end: End) -> Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || echo(listener.accept().unwrap().0, end));
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsync-ssl"));
    command.args(["--HELPER", "-l", "me", "127.0.0.1", "rsync", "--server", "--daemon", "."]);
    command.env("RSYNC_PORT", port.to_string()).envs(variables.iter().copied());
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let writes = thread::spawn(move || {
        // A helper that has refused the server reads none of it.
        let _ = input.write_all(&data);
    });
    let result = child.wait_with_output().unwrap();
    writes.join().unwrap();
    result
}

#[test]
fn both_ways_at_once() {
    let data: Vec<u8> = (0..6_000_000_u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let own = format!("{FILES}/one.pem");
    for variables in [
        &[("RSYNC_SSL_CA_CERT", &*own), ("RSYNC_SSL_SKIP_HOSTNAME_CHECK", "1")][..],
        &[("RSYNC_SSL_CA_CERT", "")],
    ] {
        let got = ask(data.clone(), variables, End::Whole);
        assert_eq!(String::from_utf8_lossy(&got.stderr), "");
        assert!(got.stdout == [b"hello\n", &data[..]].concat());
        assert_eq!(got.status.code(), Some(0));
    }
}
#[test]
fn a_server_that_nobody_vouches_for_gets_nothing() {
    for (file, why) in [("one.pem", "another name"), ("authority.pem", "self-signed")] {
        let got = ask(b"secret".to_vec(), &[("RSYNC_SSL_CA_CERT", &format!("{FILES}/{file}"))], End::Whole);
        assert!(String::from_utf8_lossy(&got.stderr).contains(why), "{got:?}");
        assert_eq!((got.status.code(), &got.stdout[..]), (Some(1), &b""[..]));
    }
}
/// The status of the daemon comes after all that rsync says.
#[test]
fn what_the_server_says_last_arrives() {
    for (end, status) in [(End::Late, 0), (End::Cut, 1)] {
        let got = ask(b"last".to_vec(), &[("RSYNC_SSL_CA_CERT", "")], end);
        assert_eq!((&got.stdout[..], got.status.code()), (&b"hello\nlaststatus"[..], Some(status)), "{got:?}");
        let said = String::from_utf8_lossy(&got.stderr);
        assert_eq!(said.contains("the connection ended before TLS did"), end == End::Cut, "{said}");
    }
}
/// rsync can go without a word, also while the server says more than it takes.
#[test]
fn nobody_waits_for_an_rsync_that_has_gone() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || echo(listener.accept().unwrap().0, End::Late));
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsync-ssl"));
    command.args(["--HELPER", "127.0.0.1"]).env("RSYNC_PORT", port.to_string()).env("RSYNC_SSL_CA_CERT", "");
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    child.stdout.as_mut().unwrap().read_exact(&mut [0; 6]).unwrap();
    drop(child.stdout.take());
    input.write_all(&vec![b'a'; 3_000_000]).unwrap();
    drop(input);
    let got = child.wait_with_output().unwrap();
    assert_eq!((got.status.code(), &got.stderr[..]), (Some(0), &b""[..]), "{got:?}");
}

/// The helper alone, with no name to check, and the connection that it makes.
fn alone() -> (Child, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsync-ssl"));
    command.args(["--HELPER", "127.0.0.1"]).env("RSYNC_PORT", port.to_string()).env("RSYNC_SSL_CA_CERT", "");
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    (child, listener.accept().unwrap().0)
}
/// Shake hands, and say so many bytes without a look at what comes.
fn talk(stream: &mut TcpStream, size: usize) -> Server {
    let (site, mut server) = (site(), Server::default());
    let mut buffer = vec![0; 1 << 16];
    while !server.is_open() {
        let size = stream.read(&mut buffer).unwrap();
        server.take(&buffer[..size], &site).unwrap();
        stream.write_all(&std::mem::take(&mut server.out)).unwrap();
    }
    server.send(&vec![b's'; size], 16384).unwrap();
    stream.write_all(&std::mem::take(&mut server.out)).unwrap();
    server
}
/// rsync can write a long request before it reads. By then the server has said more than a pipe holds, and was cut off.
#[test]
fn a_cut_answer_does_not_hold_up_a_request() {
    let (mut child, mut stream) = alone();
    let far = thread::spawn(move || {
        talk(&mut stream, 150_000);
        stream.shutdown(Shutdown::Write).unwrap();
        stream
    });
    let mut input = child.stdin.take().unwrap();
    input.write_all(&vec![b'r'; 8_000_000]).unwrap();
    let got = child.wait_with_output().unwrap();
    assert_eq!((got.stdout.len(), got.status.code()), (150_000, Some(1)));
    assert!(String::from_utf8_lossy(&got.stderr).contains("the connection ended before TLS did"), "{got:?}");
    drop(far.join().unwrap());
}
/// rsync goes while the server cannot get its answer out, and so reads nothing. All that rsync said still gets there, and
/// only if it does not is that an error.
#[test]
fn what_rsync_said_arrives_after_it_has_gone() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Ends,
        Closes,
        Leaves,
    }
    for (then, status) in [(Then::Ends, 0), (Then::Closes, 0), (Then::Leaves, 1)] {
        let (mut child, mut stream) = alone();
        let far = thread::spawn(move || {
            let mut server = talk(&mut stream, 16_000_000);
            let (site, mut buffer, mut heard) = (site(), vec![0; 1 << 16], 0);
            while then != Then::Leaves && !server.is_over() {
                let size = stream.read(&mut buffer).unwrap();
                assert!(size > 0 && server.take(&buffer[..size], &site).is_ok());
                heard += std::mem::take(&mut server.plain).len();
            }
            if then == Then::Ends {
                server.close();
                stream.write_all(&server.out).unwrap();
            }
            heard
        });
        let mut input = child.stdin.take().unwrap();
        bu_sys::nonblocking(input.as_fd()).unwrap();
        let (mut said, mut full) = (0, 0);
        while full < 30 {
            match input.write(&[b'r'; 4096]) {
                Ok(size) => (said, full) = (said + size, 0),
                Err(_) => full += 1,
            }
            if full > 0 {
                thread::sleep(Duration::from_millis(10));
            }
        }
        drop((child.stdout.take(), input));
        let got = child.wait_with_output().unwrap();
        assert_eq!((got.status.code(), got.stderr.is_empty()), (Some(status), status == 0), "{then:?} {got:?}");
        let heard = far.join().unwrap();
        assert!(heard == said || then == Then::Leaves, "{then:?}: {heard} of {said}");
    }
}
