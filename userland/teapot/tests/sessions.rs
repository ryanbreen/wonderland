//! Clients of a stream block and of a mail block, and the servers that get them.
use bu_tls::{Client, Settings, Trust};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const WAIT: Option<Duration> = Some(Duration::from_secs(10));
const PEM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../crates/bu-tls/tests/data/asked.pem"
);

struct Server(Child, PathBuf);
impl Server {
    fn new(name: &str, blocks: &str, port: u16) -> Self {
        let folder = std::env::temp_dir().join(format!("teapot-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let text =
            format!("daemon off; pid pid; error_log error.log info; events {{}}\n{blocks}\n");
        fs::write(folder.join("nginx.conf"), text).unwrap();
        let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-p")
            .arg(&folder)
            .args(["-c", "nginx.conf"])
            .stdin(Stdio::null())
            .spawn();
        let begun = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(begun.elapsed() < Duration::from_secs(20), "the start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(server.unwrap(), folder)
    }
    fn log(&self) -> String {
        fs::read_to_string(self.1.join("error.log")).unwrap()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
        let _ = fs::remove_dir_all(&self.1);
    }
}
/// A server of our own, which has each client in a thread.
fn serve(talk: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let talk = Arc::new(talk);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let talk = Arc::clone(&talk);
            std::thread::spawn(move || talk(stream.unwrap()));
        }
    });
    port
}
fn port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}
fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(WAIT).unwrap();
    stream
}
/// The next line, without its end. The end of the connection is an empty one.
fn line(stream: &mut impl Read) -> String {
    let mut line = Vec::new();
    let mut byte = [0];
    while stream.read(&mut byte).unwrap_or(0) == 1 && byte[0] != b'\n' {
        line.push(byte[0]);
    }
    String::from_utf8(line).unwrap().trim_end().into()
}

/// A server gets all of a client that said first whom it wants, and the end of it, while the
/// client still waits for the answer.
#[test]
fn a_stream_is_whole_both_ways() {
    let echo = |own: &'static [u8]| {
        serve(move |mut stream| {
            stream.write_all(own).unwrap();
            let mut all = Vec::new();
            stream.read_to_end(&mut all).unwrap();
            stream.write_all(&all).unwrap();
        })
    };
    let (own, one, other) = (port(), echo(b"1"), echo(b"2"));
    let blocks = format!(
        "stream {{ map $ssl_preread_server_name $to {{ one.test 127.0.0.1:{one};
        default 127.0.0.1:{other}; }}
        server {{ listen 127.0.0.1:{own}; ssl_preread on; proxy_pass $to; proxy_half_close on;
        proxy_buffer_size 1k; }} }}"
    );
    let _server = Server::new("stream", &blocks, own);
    // A first message of TLS that asks for one.test: RFC 8446 section 4.1.2, and RFC 6066
    // section 3 for the name.
    let name = b"\0\0\0\x0d\0\x0b\0\0\x08one.test";
    let mut hello = [&[3, 3][..], &[7; 32], b"\0\0\x02\x13\x01\x01\0\0\x11", name].concat();
    let size = hello.len() as u8;
    hello.splice(..0, [22, 3, 1, 0, size + 4, 1, 0, 0, size]);
    let text: Vec<u8> = (0..3_000_000u32)
        .map(|number| (number % 251) as u8)
        .collect();
    for (first, wanted) in [(&hello[..], b'1'), (b"GET / HTTP/1.0\r\n\r\n", b'2')] {
        let mut stream = connect(own);
        let mut reader = stream.try_clone().unwrap();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            reader.read_to_end(&mut all).unwrap();
            all
        });
        // In two pieces, and then all the rest.
        stream.write_all(&first[..7]).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        stream.write_all(&first[7..]).unwrap();
        stream.write_all(&text).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let answer = reader.join().unwrap();
        assert_eq!(answer[0], wanted);
        assert!(answer[1..] == [first, &text].concat(), "{}", answer.len());
    }
}

/// A user goes to the server that another one names, with a password that cannot be a command.
/// What comes behind STARTTLS without TLS is no command either.
#[test]
fn a_mail_server_gets_the_user_and_nothing_else() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let own_heard = Arc::clone(&heard);
    let mailer = serve(move |mut stream| {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        stream.write_all(b"* OK hello\r\n").unwrap();
        let mut waits = 3;
        for text in reader.by_ref().lines() {
            let text = text.unwrap();
            own_heard.lock().unwrap().push(text.clone());
            waits -= 1;
            let answer = match waits {
                1.. => "+ go on".into(),
                0 => "a OK in".into(),
                _ => format!("* heard {text}"),
            };
            stream.write_all((answer + "\r\n").as_bytes()).unwrap();
        }
    });
    let asked = Arc::new(Mutex::new(0));
    let own_asked = Arc::clone(&asked);
    let authority = serve(move |mut stream| {
        let mut user = String::new();
        loop {
            let line = line(&mut stream);
            if let Some(name) = line.strip_prefix("Auth-User: ") {
                user = name.into();
            }
            if line.is_empty() {
                break;
            }
        }
        *own_asked.lock().unwrap() += 1;
        let status = match user.as_str() {
            "good" => format!("OK\r\nAuth-Server: 127.0.0.1\r\nAuth-Port: {mailer}"),
            _ => "Who are you?\r\nAuth-Wait: 1".into(),
        };
        let head = format!("HTTP/1.0 200 OK\r\nAuth-Status: {status}\r\n\r\n");
        stream.write_all(head.as_bytes()).unwrap();
    });
    let own = port();
    let blocks = format!(
        "mail {{ server_name mx.test; auth_http 127.0.0.1:{authority}/auth; proxy_pass_error_message on;
        ssl_certificate {PEM}; ssl_certificate_key {PEM}; starttls on;
        server {{ listen 127.0.0.1:{own}; protocol imap; }} }}"
    );
    let server = Server::new("mail", &blocks, own);

    let mut stream = connect(own);
    assert_eq!(line(&mut stream), "* OK IMAP4 ready");
    let mut say = |text: &str| {
        stream.write_all(text.as_bytes()).unwrap();
        line(&mut stream)
    };
    assert_eq!(say("a LOGIN bad x\r\n"), "a NO Who are you?");
    // \0good\0x\r\nb DELETE INBOX
    let plain = "AGdvb2QAeA0KYiBERUxFVEUgSU5CT1g=";
    let refused = "a BAD invalid command";
    assert_eq!(say(&format!("a AUTHENTICATE PLAIN {plain}\r\n")), refused);
    assert_eq!(*asked.lock().unwrap(), 1);
    assert!(heard.lock().unwrap().is_empty());
    // The next command can be there before the server is.
    assert_eq!(say("a LOGIN \"good\" {3+}\r\np w\r\nb NOOP\r\n"), "a OK in");
    assert_eq!(line(&mut stream), "* heard b NOOP");
    let all = ["a LOGIN {4}", "good {3}", "p w", "b NOOP"];
    assert_eq!(*heard.lock().unwrap(), all);

    let mut stream = connect(own);
    assert_eq!(line(&mut stream), "* OK IMAP4 ready");
    stream.write_all(b"a STARTTLS\r\nb LOGOUT\r\n").unwrap();
    assert_eq!(line(&mut stream), "a OK completed");
    let settings = Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(stream, b"mx.test", &settings).unwrap();
    client.write_all(b"c NOOP\r\n").unwrap();
    client.flush().unwrap();
    assert_eq!(line(&mut client), "c OK completed");
    let log = server.log();
    assert!(!log.contains("p w") && !log.contains("DELETE"), "{log}");
}
