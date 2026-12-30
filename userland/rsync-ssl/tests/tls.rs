//! The connection that `--HELPER` makes, with a server of this test at the other end.
use bu_tls::{
    server::{Server, Site, Sites},
    Identity,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Output, Stdio},
    rc::Rc,
    thread,
};

const FILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../batteries/web-server/input");

struct One(Rc<Site>);
impl Sites for One {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(self.0.clone())
    }
}
/// Say a greeting, and send back all that comes.
fn echo(mut stream: TcpStream) -> std::io::Result<()> {
    let file = |name: &str| std::fs::read(format!("{FILES}/{name}")).unwrap();
    let identity = Identity::open(&file("one.pem"), &file("one.key"), &mut || None).unwrap();
    let site = One(Rc::new(Site::new(vec![(Rc::new(identity), None)])));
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
        stream.write_all(&std::mem::take(&mut server.out))?;
        if server.is_over() {
            return Ok(());
        }
    }
}
/// What the helper gives for DATA, which another thread writes while this one reads.
fn ask(data: Vec<u8>, variables: &[(&str, &str)]) -> Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || echo(listener.accept().unwrap().0));
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsync-ssl"));
    command.args(["--HELPER", "-l", "me", "127.0.0.1", "rsync", "--server", "--daemon", "."]);
    command.env("RSYNC_PORT", port.to_string()).envs(variables.iter().copied());
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let most = data.len() + 6;
    let writes = thread::spawn(move || {
        // A helper that has refused the server reads none of it.
        let _ = input.write_all(&data);
        input
    });
    let mut got = Vec::new();
    let _ = output.by_ref().take(most as u64).read_to_end(&mut got);
    drop(writes.join().unwrap());
    let mut result = child.wait_with_output().unwrap();
    result.stdout = got;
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
        let got = ask(data.clone(), variables);
        assert_eq!(String::from_utf8_lossy(&got.stderr), "");
        assert!(got.stdout == [b"hello\n", &data[..]].concat());
        assert_eq!(got.status.code(), Some(0));
    }
}
#[test]
fn a_server_that_nobody_vouches_for_gets_nothing() {
    for (file, why) in [("one.pem", "another name"), ("authority.pem", "self-signed")] {
        let got = ask(b"secret".to_vec(), &[("RSYNC_SSL_CA_CERT", &format!("{FILES}/{file}"))]);
        assert!(String::from_utf8_lossy(&got.stderr).contains(why), "{got:?}");
        assert_eq!((got.status.code(), &got.stdout[..]), (Some(1), &b""[..]));
    }
}
