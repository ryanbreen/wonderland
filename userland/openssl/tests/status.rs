//! A responder of `openssl ocsp`, and clients that ask it over HTTP.
use bu_case::Fixture;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

const AUTHORITY: &str = "-index index.txt -CA ca.pem -rsigner who.pem -rkey who.key";

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Folder {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("openssl-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        let files = Fixture::parse(include_str!("../suite/fixtures/status.json"));
        files.unwrap().materialize(&own).unwrap();
        Self(own)
    }
    fn command(&self, line: &str) -> Command {
        let mut own = Command::new(env!("CARGO_BIN_EXE_openssl"));
        own.arg("ocsp").args(line.split_whitespace());
        own.current_dir(&self.0).stdin(Stdio::null());
        for name in ["http_proxy", "HTTP_PROXY"] {
            own.env_remove(name);
        }
        own
    }
    /// The status, and what goes to standard output.
    fn run(&self, line: &str) -> (i32, String) {
        let own = self.command(line).output().unwrap();
        let text = String::from_utf8(own.stdout).unwrap();
        (own.status.code().unwrap(), text)
    }
    /// Start a responder at a port that is free, and tell which one that is.
    fn serve(&self, more: &str) -> (Server, u16) {
        let mut own = self.command(&format!("{AUTHORITY} -port 0 {more}"));
        let own = own.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut server = Server(own.spawn().unwrap());
        let mut line = String::new();
        let mut out = BufReader::new(server.0.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        let place = line.split(" PID=").next().unwrap();
        let port = place.rsplit_once(':').unwrap().1.parse().unwrap();
        (server, port)
    }
}
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn told(port: u16, raw: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(raw).unwrap();
    let mut own = Vec::new();
    stream.read_to_end(&mut own).unwrap();
    own
}

#[test]
fn a_responder_answers() {
    let folder = Folder::new("responder");
    let (mut server, port) = folder.serve("-nrequest 4 -ndays 2");
    let ask = format!("-url http://127.0.0.1:{port}/a -CAfile ca.pem -issuer ca.pem");
    let (status, text) = folder.run(&format!("{ask} -cert good.pem -sha256 -serial 0x12"));
    assert_eq!(status, 0, "{text}");
    assert!(
        text.starts_with("good.pem: good\n\tThis Update: "),
        "{text}"
    );
    assert!(text.contains("\tNext Update: "), "{text}");
    let revoked = "\tReason: superseded\n\tRevocation Time: Mar  2 12:00:00 2024 GMT\n";
    assert!(
        text.contains("0x12: revoked\n") && text.ends_with(revoked),
        "{text}"
    );
    // It signs for this authority, and for no other one.
    let other = ask.replace("-CAfile ca.pem", "-CAfile any.pem");
    assert_eq!(folder.run(&format!("{other} -cert good.pem")).0, 1);

    // The database counts as it is now.
    let (status, text) = folder.run(&format!("{ask} -serial 0x98"));
    assert_eq!((status, text.lines().next()), (0, Some("0x98: unknown")));
    let path = folder.0.join("index.txt");
    let index = fs::read_to_string(&path).unwrap();
    let line = "V\t491231235959Z\t\t98\tunknown\t/O=Example/CN=newer\n";
    fs::write(&path, index + line).unwrap();
    let (status, text) = folder.run(&format!("{ask} -serial 0x98"));
    assert_eq!((status, text.lines().next()), (0, Some("0x98: good")));
    assert_eq!(server.0.wait().unwrap().code(), Some(0));
}
#[test]
fn a_responder_goes_on() {
    let folder = Folder::new("goes-on");
    let (_server, port) = folder.serve("-multi 2 -ignore_err -timeout 20");
    // One that says nothing keeps nobody waiting.
    let _silent = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let malformed = b"\x30\x03\x0a\x01\x01";
    for (raw, first, last) in [
        (&b"nonsense\r\n\r\n"[..], "HTTP/1.0 400 ", &b"\r\n\r\n"[..]),
        (b"PUT / HTTP/1.1\r\n\r\n", "HTTP/1.0 405 ", b"\r\n\r\n"),
        (b"GET / HTTP/1.1\r\n\r\n", "HTTP/1.0 200 ", malformed),
        (
            b"POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc",
            "HTTP/1.0 200 ",
            malformed,
        ),
    ] {
        let own = told(port, raw);
        assert!(own.starts_with(first.as_bytes()), "{own:?}");
        assert!(own.ends_with(last), "{own:?}");
    }
    let ask = format!("-host 127.0.0.1:{port} -CAfile ca.pem -issuer ca.pem -cert good.pem");
    assert_eq!(folder.run(&ask).0, 0);

    // One that ends at a damaged request says so.
    let (mut server, port) = folder.serve("");
    told(port, b"GET / HTTP/1.1\r\n\r\n");
    assert_eq!(server.0.wait().unwrap().code(), Some(1));
}
#[test]
fn stored_answers_are_checked() {
    let folder = Folder::new("stored");
    for (signs, good) in [
        ("-signer other.pem -signkey other.key", true),
        ("-signer curve.pem -signkey curve.key -no_certs", true),
        ("-signer other.pem -signkey who.key", false),
    ] {
        let line = format!("-issuer ca.pem -cert reason.pem {signs} -reqout q.der");
        assert_eq!(folder.run(&line).0 == 0, good, "{line}");
    }
    for (signs, checks, status) in [
        ("", "-CAfile ca.pem", 0),
        ("-badsig", "-CAfile ca.pem", 1),
        ("-badsig", "-noverify", 0),
        ("-resp_no_certs -resp_key_id", "-CAfile ca.pem", 1),
        ("-resp_no_certs -resp_key_id", "-VAfile who.pem", 0),
        (
            "-rmd sha512 -rsigopt rsa_padding_mode:pss",
            "-CAfile ca.pem",
            0,
        ),
        ("-rcid sha384", "-CAfile ca.pem", 0),
        ("-rsigner other.pem -rkey other.key", "-CAfile ca.pem", 1),
        ("-rsigner ca.pem -rkey ca.key", "-CAfile ca.pem", 0),
    ] {
        let line = format!("{AUTHORITY} {signs} -reqin q.der -respout r.der");
        assert_eq!(folder.run(&line).0, 0, "{line}");
        let line = format!("-reqin q.der -respin r.der {checks}");
        assert_eq!(folder.run(&line).0, status, "{signs}: {line}");
    }
    // A response to one request is none to another.
    let line = "-respin r.der -CAfile ca.pem -issuer ca.pem -cert reason.pem";
    assert_eq!(folder.run(line), (1, String::new()));
}
