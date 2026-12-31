//! Key servers and web pages, of which a thread of the test is the only one that is ever asked.
mod home;
use bu_damage::{changed, Random};
use home::Home;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

/// What it says to a request, which it writes down.
struct Server {
    port: u16,
    says: Arc<Mutex<(u16, Vec<u8>)>>,
    heard: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
}
impl Server {
    fn new() -> Self {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let own = Self {
            port: door.local_addr().unwrap().port(),
            says: Arc::default(),
            heard: Arc::default(),
        };
        let (says, heard) = (Arc::clone(&own.says), Arc::clone(&own.heard));
        std::thread::spawn(move || {
            for socket in door.incoming().flatten() {
                let _ = answer(socket, &says, &heard);
            }
        });
        own
    }
    fn says(&self, status: u16, body: &[u8]) {
        *self.says.lock().unwrap() = (status, body.to_vec());
    }
    fn heard(&self) -> Vec<(String, Vec<u8>)> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
    /// The options that let a program ask this server, and no other one.
    fn args(&self, args: &str) -> String {
        let port = self.port;
        format!("--batch --status-fd 2 --keyserver hkp://127.0.0.1:{port} {args}")
    }
}
fn answer(
    socket: TcpStream,
    says: &Mutex<(u16, Vec<u8>)>,
    heard: &Mutex<Vec<(String, Vec<u8>)>>,
) -> std::io::Result<()> {
    let mut from = BufReader::new(&socket);
    let (mut first, mut size) = (String::new(), 0);
    from.read_line(&mut first)?;
    loop {
        let mut line = String::new();
        from.read_line(&mut line)?;
        let line = line.trim_end().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(own) = line.strip_prefix("content-length:") {
            size = own.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; size];
    from.read_exact(&mut body)?;
    let first = first.split(' ').take(2).collect::<Vec<_>>().join(" ");
    heard.lock().unwrap().push((first, body));
    let (status, body) = says.lock().unwrap().clone();
    let size = body.len();
    write!(
        &socket,
        "HTTP/1.1 {status} x\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
    )?;
    (&socket).write_all(&body)
}
/// A key without a passphrase, and its fingerprint.
fn make(home: &Home, name: &str) -> String {
    let args = "--batch --status-fd 2 --pinentry-mode loopback --passphrase= --quick-gen-key";
    let (code, _, err) = home.run(&format!("{args} {name}"), b"");
    assert_eq!(code, 0, "{err}");
    let own = err.lines().find(|own| own.contains("KEY_CREATED")).unwrap();
    own.split(' ').nth(3).unwrap().to_owned()
}
fn keys(home: &Home) -> Vec<String> {
    let all = home.good("--batch --with-colons -k", b"");
    let all = all.lines().filter(|own| own.starts_with("pub:"));
    all.map(|own| own.split(':').nth(4).unwrap().to_owned())
        .collect()
}

#[test]
fn a_server_gives_what_was_asked_for_and_no_more() {
    let (home, others) = (Home::new("asks"), Home::new("others"));
    let server = Server::new();
    let [una, eve] = ["una@example.org", "eve@example.org"].map(|own| make(&others, own));
    let id = una[24..].to_owned();
    let raw = others.raw("--batch -a --export", b"").1;
    server.says(200, &raw);

    // One key was asked for, and the server sends two.
    let (code, _, err) = home.run(&server.args(&format!("--receive-keys {una}")), b"");
    assert!(
        code == 2 && err.contains("rejected by import screener"),
        "{err}"
    );
    assert_eq!(keys(&home), [id]);
    let target = format!("GET /pks/lookup?op=get&options=mr&search=0x{una}");
    assert_eq!(server.heard()[0].0, target);
    // An address that a message is for, whose key comes alone.
    server.says(
        200,
        &others.raw(&format!("--batch -a --export {eve}"), b"").1,
    );
    let args = "--auto-key-locate local,keyserver --trust-model always -e -r";
    let (code, _, err) = home.raw(&server.args(&format!("{args} eve@example.org")), b"x");
    assert_eq!(code, 0, "{err}");
    assert!(server.heard()[0].0.contains("search=eve@example.org"));
    assert_eq!(keys(&home).len(), 2);
    assert!(keys(&home).contains(&eve[24..].to_owned()));

    // The server has the key of another person for an address, which the keyring may have already.
    let args = "--auto-key-locate local,keyserver --trust-model always -e -r una@example.net";
    let (code, _, err) = home.raw(&server.args(args), b"x");
    assert!(
        code == 2 && err.contains("no valid user ID with the address"),
        "{err}"
    );
    let stranger = Home::new("stranger");
    assert_eq!(stranger.raw(&server.args(args), b"x").0, 2);
    assert_eq!(keys(&stranger).len(), 0);

    // Only servers with TLS.
    server.heard();
    fs::write(stranger.path("dirmngr.conf"), "disable-http\n").unwrap();
    let args = format!("--receive-keys {una}");
    let (code, _, err) = stranger.run(&server.args(&args), b"");
    assert!(code == 2 && server.heard().is_empty(), "{err}");

    // Nobody is asked by a command that has no need of it, nor where that is not wanted.
    server.heard();
    home.good(&server.args("--auto-key-retrieve -k"), b"");
    let args = format!("--disable-dirmngr --receive-keys {una}");
    let (code, _, err) = home.run(&server.args(&args), b"");
    assert!(code == 2 && server.heard().is_empty(), "{err}");

    for (status, body) in [(404, &b"none"[..]), (200, b""), (500, b"")] {
        server.says(status, body);
        let (code, _, err) = home.run(&server.args(&format!("--recv-keys {una}")), b"");
        assert_eq!(code, 2, "{status}: {err}");
    }
    server.says(
        200,
        b"info:1:1\npub:A1B2C3D4E5F60718:22:256:1700000000::\nuid:Una%20%1b[2J:1::\n",
    );
    let (code, out, err) = home.run(&server.args("--search-keys una"), b"");
    assert!(!out.contains('\x1b'), "{code}: {out}{err}");
}

#[test]
fn a_key_goes_to_a_server_and_what_is_new_comes_back() {
    let (home, others) = (Home::new("sends"), Home::new("refreshes"));
    let server = Server::new();
    let una = make(&home, "una@example.org");
    server.says(200, b"");
    home.good(&server.args(&format!("--send-keys {una}")), b"");
    let (target, body) = server.heard().remove(0);
    assert_eq!(target, "POST /pks/add");
    let sent = bu_http::url::decode(body.strip_prefix(b"keytext=").unwrap());
    assert!(!String::from_utf8_lossy(&sent).contains("PRIVATE"));
    others.good("--batch --import", &sent);
    assert_eq!(keys(&others), [una[24..].to_owned()]);

    // It is taken back, and the others learn of that.
    let own = home.path(&format!("openpgp-revocs.d/{una}.rev"));
    let own = fs::read_to_string(own).unwrap().replace(":-----", "-----");
    home.good("--batch --import", own.as_bytes());
    server.says(200, &home.raw("--batch -a --export", b"").1);
    others.good(&server.args("--refresh-keys"), b"");
    let all = others.good("--batch --with-colons -k", b"");
    assert!(all.lines().any(|own| own.starts_with("pub:r:")), "{all}");
}

/// Whatever a server says, the program ends and the keyring is whole.
#[test]
fn a_bad_server_does_no_harm() {
    let (home, others) = (Home::new("bad-server"), Home::new("good-keys"));
    let server = Server::new();
    let mine = make(&home, "me@example.org");
    let una = make(&others, "una@example.org");
    let key = others.raw("--batch --export", b"").1;
    let index = format!("info:1:1\npub:{una}:22:256:1700000000::\nuid:Una:1700000000::\n");
    let mut random = Random(11);
    for (good, args) in [
        (key.clone(), format!("--receive-keys {una}")),
        (
            key,
            "--locate-external-keys --auto-key-locate keyserver una@example.org".into(),
        ),
        (index.into_bytes(), "--with-colons --search-keys una".into()),
    ] {
        let good = [good];
        for _ in 0..40 {
            server.says(200, &changed(&good, &mut random));
            let (code, _, err) = home.raw(&server.args(&args), b"");
            assert!([0, 2].contains(&code), "{code}: {err}");
        }
    }
    assert!(keys(&home).contains(&mine[24..].to_owned()));
    // What came for the key that was asked for, and is another one, was not taken.
    let first = Home::new("asked");
    server.says(200, &home.raw("--batch --export", b"").1);
    let args = format!("--receive-keys {una}");
    first.run(&server.args(&args), b"");
    assert!(keys(&first).iter().all(|own| **own == una[24..]));
}
