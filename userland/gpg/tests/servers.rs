//! Key servers and web pages, of which a thread of the test is the only one that is ever asked.
mod home;
use bu_damage::{changed, Random};
use bu_ldap::{frame, number, value, Values};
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
/// A server that speaks LDAP: what it has for one attribute of a key, and how a search for keys
/// ends. It counts the entries that it got.
#[derive(Default)]
struct Directory {
    has: Vec<(&'static str, Vec<u8>)>,
    got: Vec<Vec<u8>>,
    /// One of three answers is damaged with these numbers, and nothing follows it.
    random: Option<Random>,
}
fn directory() -> (u16, Arc<Mutex<Directory>>) {
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = door.local_addr().unwrap().port();
    let own = Arc::new(Mutex::new(Directory::default()));
    let all = Arc::clone(&own);
    std::thread::spawn(move || {
        for socket in door.incoming().flatten() {
            let _ = looked_up(socket, &all);
        }
    });
    (port, own)
}
fn looked_up(mut socket: TcpStream, own: &Mutex<Directory>) -> std::io::Result<()> {
    let entry = |has: &[(&str, Vec<u8>)]| {
        let has = has.iter().map(|(name, own)| {
            let own = value(0x31, &[&value(4, &[own])]);
            value(0x30, &[&value(4, &[name.as_bytes()]), &own])
        });
        value(0x64, &[&value(4, &[b"cn=x"]), &value(0x30, &[&has.collect::<Vec<_>>().concat()])])
    };
    let end = |kind, code| value(kind, &[&value(10, &[&[code]]), &value(4, &[]), &value(4, &[])]);
    let mut raw = Vec::new();
    loop {
        let size = match frame(&raw)? {
            Some((_, _, size)) if raw.len() >= size => size,
            _ => {
                let mut more = [0; 4096];
                let count = socket.read(&mut more)?;
                if count == 0 {
                    return Ok(());
                }
                raw.extend(&more[..count]);
                continue;
            }
        };
        let message: Vec<u8> = raw.drain(..size).collect();
        let mut message = Values(Values(&message).take(0x30)?);
        let id = number(message.number(2)?);
        let Some((kind, request)) = message.next()? else {
            return Ok(());
        };
        let mut own = own.lock().unwrap();
        let out = match kind {
            0x63 => {
                let base = Values(request).take(4)?.to_ascii_lowercase();
                let place = b"dc=example".to_vec();
                match &base[..] {
                    b"" => vec![entry(&[("namingContexts", place)]), end(0x65, 0)],
                    own if own.starts_with(b"cn=pgpserverinfo") => {
                        vec![entry(&[("pgpBaseKeySpaceDN", place)]), end(0x65, 0)]
                    }
                    _ => vec![entry(&own.has), end(0x65, 0)],
                }
            }
            // No such entry, and then it is there.
            0x66 => vec![end(0x67, 32)],
            0x68 => {
                own.got.push(request.to_vec());
                vec![end(0x69, 0)]
            }
            _ => return Ok(()),
        };
        let out = out.iter().map(|own| value(0x30, &[&id, own]));
        let out = out.collect::<Vec<_>>().concat();
        let mut random = own.random.as_mut();
        if let Some(random) = random.take_if(|own| own.below(3) == 0) {
            socket.write_all(&changed(&[out], random))?;
            return Ok(());
        }
        drop(own);
        socket.write_all(&out)?;
    }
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

/// The same for one that speaks LDAP.
#[test]
fn a_directory_gives_and_takes_keys() {
    let (home, others) = (Home::new("directory"), Home::new("its-keys"));
    let (port, server) = directory();
    let args = |own: &str| {
        format!("--batch --status-fd 2 --keyserver ldap://127.0.0.1:{port} {own}")
    };
    let mine = make(&home, "me@example.org");
    let una = make(&others, "una@example.org");
    let key = others.raw("--batch --armor --export", b"").1;
    server.lock().unwrap().has = vec![("pgpKey", key)];
    let (code, _, err) = home.run(&args(&format!("--receive-keys {una}")), b"");
    assert!(code == 0 && err.contains("IMPORT_OK 1"), "{err}");
    let (code, _, err) = home.run(&args(&format!("--send-keys {una}")), b"");
    assert_eq!(code, 0, "{err}");
    let got = std::mem::take(&mut server.lock().unwrap().got);
    let has = |text: &str| got[0].windows(text.len()).any(|own| own == text.as_bytes());
    assert!(got.len() == 1 && has(&una[24..]) && has("PGP PUBLIC KEY BLOCK"));

    // Another key than the one that was asked for is not taken.
    let first = Home::new("asked-of-it");
    let args_of = format!("--receive-keys {mine}");
    first.run(&args(&args_of), b"");
    assert!(keys(&first).iter().all(|own| **own == mine[24..]));

    server.lock().unwrap().has.push(("pgpCertID", una[24..].into()));
    let (_, out, err) = home.run(&args("--with-colons --search-keys una"), b"");
    assert!(out.contains(&format!("pub:{}:", &una[24..])), "{out}{err}");
    server.lock().unwrap().random = Some(Random(3));
    for own in [format!("--receive-keys {una}"), "--with-colons --search-keys una".into()] {
        for _ in 0..60 {
            let (code, _, err) = home.raw(&args(&own), b"");
            assert!([0, 2].contains(&code), "{code}: {err}");
        }
    }
    assert!(keys(&home).contains(&mine[24..].to_owned()));
}
