//! sendmail, a relay with TLS and logins, and somebody between them.
use bu_tls::fixture::{self, Site};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

/// What the relay offers before and after TLS, and says to a password.
struct Relay {
    first: &'static str,
    then: &'static str,
    verdict: &'static str,
}
const RELAY: Relay = Relay {
    first: "STARTTLS",
    then: "AUTH PLAIN LOGIN",
    verdict: "235 2.7.0 yes",
};

/// Be the relay until the client asks for TLS or goes away. `got` is what it said.
fn converse(
    link: &mut BufReader<impl Read + Write>,
    offers: &str,
    verdict: &str,
    got: &mut Vec<String>,
) -> bool {
    let (mut data, mut steps) = (false, 0);
    loop {
        let mut line = String::new();
        // The client may leave without a word when it does not trust us.
        if !matches!(link.read_line(&mut line), Ok(1..)) {
            return false;
        }
        let line = line.trim_end().to_string();
        let answer = match &line[..] {
            "." => {
                data = false;
                "250 taken"
            }
            _ if data => "",
            "DATA" => {
                data = true;
                "354 go on"
            }
            "STARTTLS" => "220 go on",
            "AUTH LOGIN" => {
                steps = 2;
                "334 VXNlcm5hbWU6"
            }
            "AUTH CRAM-MD5" => {
                steps = 1;
                // The example of RFC 2195.
                "334 PDE4OTYuNjk3MTcwOTUyQHBvc3RvZmZpY2UucmVzdG9uLm1jaS5uZXQ+"
            }
            _ if steps == 2 => {
                steps = 1;
                "334 UGFzc3dvcmQ6"
            }
            _ if steps == 1 => {
                steps = 0;
                verdict
            }
            line if line.starts_with("AUTH PLAIN ") => verdict,
            line if line.starts_with("EHLO") => &format!("250-here\r\n250 {offers}"),
            _ => "250 OK",
        };
        got.push(line);
        if !answer.is_empty() {
            write!(link.get_mut(), "{answer}\r\n").unwrap();
        }
        if answer == "220 go on" {
            return true;
        }
    }
}

struct Post {
    folder: PathBuf,
    relay: TcpListener,
}
impl Post {
    /// The configuration trusts the certificate of the fixture if `trust` says so.
    fn new(name: &str, trust: bool, logins: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sendmail-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let (roots, secret) = (folder.join("roots"), folder.join("authinfo"));
        std::fs::write(&roots, fixture::identity()).unwrap();
        std::fs::write(&secret, logins).unwrap();
        std::fs::set_permissions(&secret, PermissionsExt::from_mode(0o600)).unwrap();
        let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = relay.local_addr().unwrap().port();
        // The period keeps the relay from counting as this host's own.
        let mut text = format!(
            "DS[localhost.]\nMrelay,\tP=[IPC],\n\tA=TCP $h {port}\n\
             Kauthinfo hash -o {}\n",
            secret.display()
        );
        if trust {
            text += &format!("O CACertFile={}\n", roots.display());
        }
        std::fs::write(folder.join("cf"), text).unwrap();
        Self { folder, relay }
    }
    /// Send a message. The result is the exit status, what sendmail printed, and what the
    /// relay heard before and after TLS.
    fn send(&self, relay: &Relay, args: &[&str]) -> (Option<i32>, String, Vec<Vec<String>>) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sendmail"))
            .args(["-i", "-v", "-oeq", "-f", "me@example.invalid"])
            .arg(format!("-C{}", self.folder.join("cf").display()))
            .arg("-oQ/dev/null/queue")
            .args(args)
            .arg("one@example.invalid")
            .env_remove("SMTPHOST")
            .env_remove("SMTPPORT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"\nbody\n").unwrap();
        let (stream, _) = self.relay.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut link = BufReader::new(stream);
        write!(link.get_mut(), "220 ready\r\n").unwrap();
        let mut got = vec![Vec::new()];
        if converse(&mut link, relay.first, relay.verdict, &mut got[0]) {
            if let Ok(server) = fixture::accept(link.into_inner(), &Site::default()) {
                got.push(Vec::new());
                let mut link = BufReader::new(server);
                converse(&mut link, relay.then, relay.verdict, &mut got[1]);
            }
        }
        let out = child.wait_with_output().unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            got,
        )
    }
}
impl Drop for Post {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
fn mail(got: &[String]) -> bool {
    got.iter().any(|line| line.starts_with("MAIL FROM:"))
}

const ANN: &str = "AuthInfo:localhost \"U:ann\" \"P:two words\"\n";

#[test]
fn a_password_goes_to_a_relay_that_is_proven() {
    let post = Post::new("proven", true, ANN);
    let (status, said, got) = post.send(&RELAY, &[]);
    assert_eq!(status, Some(0), "{said}");
    // Without a word about the user to act as, as it is the same one.
    let line = "AUTH PLAIN AGFubgB0d28gd29yZHM=".to_string();
    assert_eq!(got[1][1], line, "{got:?}");
    assert!(mail(&got[1]) && !mail(&got[0]));
    assert!(
        said.contains(">>> AUTH dialogue\n235 2.7.0 yes\n"),
        "{said}"
    );
    assert!(!said.contains("AGFubg"), "{said}");
}

/// Each of them would give the password away, or send without the login.
#[test]
fn a_password_goes_nowhere_else() {
    let quiet = Relay {
        first: "AUTH PLAIN",
        ..RELAY
    };
    for (name, trust, logins, relay) in [
        ("stranger", false, ANN, &RELAY),
        ("open", true, ANN, &quiet),
        ("halved", true, "AuthInfo:localhost \"U:ann\"\n", &RELAY),
    ] {
        let post = Post::new(name, trust, logins);
        let (status, said, got) = post.send(relay, &[]);
        assert_eq!(status, Some(75), "{name}: {said}");
        let said = got.concat();
        assert!(!mail(&said), "{name}: {said:?}");
        assert!(!said.iter().any(|l| l.starts_with("AUTH")), "{name}");
    }
}

#[test]
fn a_file_of_passwords_is_not_for_everybody() {
    let post = Post::new("shown", true, ANN);
    let file = post.folder.join("authinfo");
    std::fs::set_permissions(file, PermissionsExt::from_mode(0o644)).unwrap();
    let (status, said, got) = post.send(&RELAY, &[]);
    assert_eq!(status, Some(75));
    assert!(said.contains("everybody can read the passwords"), "{said}");
    assert!(got.concat().is_empty(), "{got:?}");
}

/// The certificate says little without a login, as nothing keeps the offer of TLS there.
#[test]
fn a_relay_without_a_login_gets_tls_too() {
    let post = Post::new("plain", false, "# nobody\n");
    let (status, said, got) = post.send(&RELAY, &[]);
    assert_eq!(status, Some(0), "{said}");
    assert!(mail(&got[1]) && !mail(&got[0]), "{got:?}");
    assert!(!got[1].iter().any(|line| line.starts_with("AUTH")));
}

#[test]
fn a_wrong_password_keeps_the_message() {
    let logins = "AuthInfo: \"U:root\" \"I:ann\" \"P:no\" \"M:LOGIN\"\n";
    let post = Post::new("wrong", true, logins);
    let relay = Relay {
        verdict: "535 5.7.8 no",
        ..RELAY
    };
    let (status, said, got) = post.send(&relay, &[]);
    assert_eq!(status, Some(75), "{said}");
    assert_eq!(got[1][1..4], ["AUTH LOGIN", "YW5u", "bm8="], "{got:?}");
    assert!(!mail(&got[1]));
    assert!(said.contains("login: 535 5.7.8 no"), "{said}");
}

/// Nobody is between this host and itself. The answer is that of RFC 2195.
#[test]
fn a_challenge_on_this_host() {
    let logins = "AuthInfo:127.0.0.1 \"U:tim\" \"P:tanstaaftanstaaf\"\n";
    let post = Post::new("near", false, logins);
    let file = post.folder.join("cf");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, text.replace("localhost.", "127.0.0.1")).unwrap();
    let relay = Relay {
        first: "AUTH DIGEST-MD5 CRAM-MD5",
        ..RELAY
    };
    let (status, said, got) = post.send(&relay, &[]);
    assert_eq!(status, Some(0), "{said}");
    let answer = "dGltIGI5MTNhNjAyYzdlZGE3YTQ5NWI0ZTZlNzMzNGQzODkw";
    assert_eq!(got[0][1..3], ["AUTH CRAM-MD5", answer], "{got:?}");
    assert!(mail(&got[0]));
}
