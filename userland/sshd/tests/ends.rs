//! How a session ends, in each order of the end of its output, the end of its input, the client's
//! close, and the end of the program, and when the client is gone. What is expected here is what
//! OpenSSH's sshd 10.0 of Debian 13 does, but for the cases in `ours`. `SSHD=/usr/sbin/sshd` with
//! `--skip ours` runs them against that one.
#![cfg(any(target_os = "linux", target_os = "freebsd"))]
use bu_ssh::{
    number::{ASK, CLOSE, DATA, EOF, GLOBAL, GLOBAL_NO, GLOBAL_YES, NO, OPEN, OPENED, OPEN_NO},
    sealed,
    wire::{Fields, Put},
    Error, Key, Kind, Line, Link, Offer, Unproven,
};
use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::{fd::OwnedFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

/// How long anything can take on a busy machine.
const LATE: Duration = Duration::from_secs(60);

/// What the client does once its program runs.
#[derive(Clone, Copy)]
enum Step {
    /// Wait until the server has said this.
    See(&'static str),
    Eof,
    Close,
    /// Send this many bytes.
    Send(usize),
    /// Let the program go on. GO in a script waits for this.
    Go,
    /// Open one more session.
    Another,
    /// End the connection, and see that the server is gone.
    Cut,
}
use Step::{Another, Close, Cut, Eof, Go, See, Send};

/// A folder with a key and the settings of a server.
struct Lab {
    folder: PathBuf,
    key: Key,
    user: String,
}
impl Lab {
    fn new(more: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let (pid, next) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        // sshd takes no keys from below a folder that everybody can write.
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let folder = home.join(format!(".sshd-ends-{pid}-{next}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
        };
        mode(&folder, 0o700);
        let key = Key::make(Kind::Ed25519, 0).unwrap();
        let [own, lets] = ["key", "lets"].map(|name| folder.join(name));
        fs::write(&own, sealed::write(&key, b"", None).unwrap().unwrap()).unwrap();
        let public = String::from_utf8(bu_ssh::key::encode(key.public())).unwrap();
        fs::write(&lets, format!("ssh-ed25519 {public}\n")).unwrap();
        mode(&own, 0o600);
        mode(&lets, 0o600);
        let place = folder.display();
        let config = format!(
            "HostKey {place}/key\nAuthorizedKeysFile {place}/lets\nUsePAM no\nPidFile none\n\
             PermitRootLogin yes\n{more}\n"
        );
        fs::write(folder.join("config"), config).unwrap();
        let user = Command::new("id").arg("-un").output().unwrap().stdout;
        let user = String::from_utf8(user).unwrap().trim().into();
        Self { folder, key, user }
    }
    /// Log in to a server that has this connection alone.
    fn enter(&self) -> (Child, Client) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let own = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let other = OwnedFd::from(listener.accept().unwrap().0);
        let sshd = std::env::var_os("SSHD");
        let log = self.folder.join("log");
        let server = Command::new(sshd.unwrap_or_else(|| env!("CARGO_BIN_EXE_sshd").into()))
            .args(["-i", "-e", "-f"])
            .arg(self.folder.join("config"))
            .stdin(other.try_clone().unwrap())
            .stdout(other)
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let line = Line::new(own.into(), Some(Instant::now() + 10 * LATE)).unwrap();
        let mut login = Unproven::open(line, Offer::default()).unwrap().accept();
        login.begin(self.user.as_bytes()).unwrap();
        login.key(&self.key).unwrap();
        let link = login.link();
        let link = link.unwrap_or_else(|| panic!("{}", fs::read_to_string(log).unwrap()));
        let client = Client {
            link,
            theirs: BTreeMap::new(),
            said: BTreeMap::new(),
            answers: 0,
        };
        (server, client)
    }
    /// The command for a script, with the files that it knows.
    fn script(&self, text: &str) -> String {
        let place = self.folder.display();
        let text = text
            .replace(
                "GO",
                &format!("until [ -e {place}/go ]; do sleep 0.05; done"),
            )
            .replace("TRACE", &format!("{place}/trace"));
        fs::write(self.folder.join("script"), text).unwrap();
        // A shell of the account that waits for this one would have the output too.
        format!("exec sh {place}/script")
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A client that says what it is told to, whether that makes sense or not.
struct Client {
    link: Link<Line>,
    /// The numbers that the server has for the channels.
    theirs: BTreeMap<u32, u32>,
    /// What it said about each channel, without what is about windows.
    said: BTreeMap<u32, Vec<String>>,
    /// How many requests about the whole connection have an answer.
    answers: usize,
}
impl Client {
    /// The start of a message about a channel.
    fn message(&self, number: u8, own: u32) -> Vec<u8> {
        let mut message = vec![number];
        message.number(self.theirs[&own]);
        message
    }
    /// A request that gets no answer.
    fn request(&self, own: u32, kind: &str) -> Vec<u8> {
        let mut message = self.message(ASK, own);
        message.string(kind.as_bytes());
        message.push(0);
        message
    }
    /// The server can be gone already.
    fn say(&mut self, message: &[u8]) {
        let _ = self.link.say(message).and_then(|()| self.link.flush());
    }
    fn exec(&mut self, own: u32, command: &str) {
        let mut request = self.request(own, "exec");
        request.string(command.as_bytes());
        self.say(&request);
    }
    fn terminal(&mut self, own: u32) {
        let mut request = self.request(own, "pty-req");
        request.string(b"vt100");
        for number in [80, 24, 0, 0] {
            request.number(number);
        }
        request.string(b"\0");
        self.say(&request);
    }
    fn close(&mut self, own: u32) {
        self.say(&self.message(CLOSE, own));
    }
    fn hear(&mut self) {
        let message = match self.link.recv() {
            Err(Error::Cut) => panic!("the server left: {:?}", self.said),
            message => message.unwrap(),
        };
        let mut fields = Fields(&message[1..]);
        self.answers += usize::from(matches!(message[0], GLOBAL_YES | GLOBAL_NO));
        if message[0] < OPENED {
            return;
        }
        let own = fields.number().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
        let news = match message[0] {
            OPENED => {
                self.theirs.insert(own, fields.number().unwrap());
                "opened".into()
            }
            OPEN_NO => "refused".into(),
            DATA => text(fields.string().unwrap()),
            EOF => "eof".into(),
            CLOSE => "close".into(),
            NO => "no".into(),
            ASK => {
                let kind = text(fields.string().unwrap());
                fields.flag().unwrap();
                match &*kind {
                    "exit-status" => format!("status {}", fields.number().unwrap()),
                    "exit-signal" => format!("signal {}", text(fields.string().unwrap())),
                    _ => kind,
                }
            }
            _ => return,
        };
        self.said.entry(own).or_default().push(news);
    }
    fn heard(&self, own: u32, what: &str) -> bool {
        let said = self.said.get(&own);
        said.is_some_and(|said| said.iter().any(|one| one == what))
    }
    fn see(&mut self, own: u32, what: &str) {
        while !self.heard(own, what) {
            self.hear();
        }
    }
    /// Wait until the server has read all that this side said.
    fn settle(&mut self) {
        let mut message = vec![GLOBAL];
        message.string(b"keepalive@openssh.com");
        message.push(1);
        self.say(&message);
        let before = self.answers;
        while self.answers == before {
            self.hear();
        }
    }
    /// Ask for a session, and wait for the answer.
    fn open(&mut self, own: u32) {
        self.open_to(own, "session", &[]);
    }
    fn open_to(&mut self, own: u32, kind: &str, more: &[u8]) {
        let mut open = vec![OPEN];
        open.string(kind.as_bytes());
        for number in [own, 1 << 20, 32 << 10] {
            open.number(number);
        }
        open.extend(more);
        self.said.remove(&own);
        self.say(&open);
        while !self.said.contains_key(&own) {
            self.hear();
        }
    }
}

/// Run a program, do the steps, and wait until the server closes the session. What comes back is
/// what the server said, and what the program wrote in a file.
fn session(more: &str, typed: bool, script: &str, steps: &[Step]) -> (String, String) {
    let lab = Lab::new(more);
    let go = lab.folder.join("go");
    let (mut server, mut client) = lab.enter();
    client.open(0);
    assert_eq!(client.said.remove(&0).unwrap(), ["opened"]);
    if typed {
        client.terminal(0);
    }
    if !script.is_empty() {
        client.exec(0, &lab.script(script));
    }
    let (mut closed, mut cut) = (false, false);
    for step in steps {
        match *step {
            See(what) => client.see(0, what),
            Eof => {
                client.say(&client.message(EOF, 0));
                client.settle();
            }
            Close => {
                client.close(0);
                client.settle();
                closed = true;
            }
            Send(size) => {
                let mut data = client.message(DATA, 0);
                data.string(&[0; 32 << 10]);
                for _ in 0..size / (32 << 10) {
                    client.say(&data);
                }
            }
            Go => fs::write(&go, "").unwrap(),
            Another => client.open(1),
            Cut => cut = true,
        }
    }
    if !cut {
        client.see(0, "close");
        if !closed {
            client.close(0);
        }
        client.settle();
    }
    let mut said = client.said.remove(&0).unwrap_or_default().join(", ");
    if let Some(other) = client.said.remove(&1) {
        said += &format!("; {}", other.join(", "));
    }
    drop(client);
    // The server leaves with the client, whatever still runs.
    let end = Instant::now() + LATE;
    while server.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "the server stays after: {said}");
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::write(&go, "").unwrap();
    let trace = || fs::read_to_string(lab.folder.join("trace")).unwrap_or_default();
    // A program that goes on without a client says when it has ended.
    while cut && !trace().contains("end") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    (said, trace().trim().replace('\n', ", "))
}

/// Its output is over before it ends.
const SILENT: &str = "echo out; exec >&- 2>&-; GO; exit 7";
const KILLED: &str = "echo out; exec >&- 2>&-; GO; kill -TERM $$";
const WRITES: &str = "trap '' PIPE; echo out; GO; echo more || echo no >TRACE; exit 8";
const READS: &str = "echo out; cat; echo more; GO; exit 9";
const COUNTS: &str = "echo out; GO; echo $(($(wc -c))) >TRACE; exit 2";
/// Another program still has its output when it ends.
const LEAVES: &str = "echo out; (GO) & exit 4";
const HEEDS: &str = "trap 'echo HUP end >TRACE; exit 3' HUP; echo out; GO; exit 5";
const STAYS: &str = "trap '' HUP; echo out; GO; echo end >TRACE; exit 6";
const PLAIN: &str = "echo out; GO; exit 5";
const OUTLIVES: &str = "trap '' PIPE; echo out; cat; echo more || echo no >TRACE; echo end >>TRACE";

/// The script, the steps, what the server says, and what the program finds.
type Case = (&'static str, &'static [Step], &'static str, &'static str);
#[rustfmt::skip]
const CASES: &[Case] = &[
    (SILENT, &[See("eof"), Go], "out, eof, status 7, close", ""),
    (SILENT, &[See("eof"), Eof, Go], "out, eof, status 7, close", ""),
    // This is what the master of a shared connection does.
    (SILENT, &[See("eof"), Eof, Close, Go], "out, eof, status 7, close", ""),
    (SILENT, &[Eof, See("eof"), Close, Go], "out, eof, status 7, close", ""),
    (KILLED, &[See("eof"), Close, Go], "out, eof, signal TERM, close", ""),
    // Nobody reads its output after the close, and all of its input has come.
    (WRITES, &[See("out"), Close, Go], "out, status 8, close", "no"),
    (WRITES, &[See("out"), Eof, Close, Go], "out, status 8, close", "no"),
    (READS, &[See("out"), Eof, See("more"), Go], "out, more, eof, status 9, close", ""),
    (COUNTS, &[See("out"), Send(1 << 20), Close, Go], "out, status 2, close", "1048576"),
    (LEAVES, &[See("status 4"), Go], "out, status 4, eof, close", ""),
    (LEAVES, &[See("status 4"), Close], "out, status 4, close", ""),
    // No program was there.
    ("", &[Close], "close", ""),
    // The client is gone.
    (OUTLIVES, &[See("out"), Cut], "out", "no, end"),
    (STAYS, &[See("out"), Close, Cut], "out", "end"),
];
/// The same with a terminal, for which the close is a hangup, and the end of the input is nothing.
#[rustfmt::skip]
const TYPED: &[Case] = &[
    (HEEDS, &[See("out"), Close], "out, status 3, close", "HUP end"),
    (PLAIN, &[See("out"), Close], "out, signal HUP, close", ""),
    (STAYS, &[See("out"), Close, Go], "out, status 6, close", "end"),
    ("", &[Close], "close", ""),
    (HEEDS, &[See("out"), Cut], "out", "HUP end"),
    (STAYS, &[See("out"), Close, Cut], "out", "end"),
];

#[test]
fn a_session_ends_with_its_program() {
    std::thread::scope(|scope| {
        let plain = CASES.iter().map(|case| (false, case));
        for (typed, case) in plain.chain(TYPED.iter().map(|case| (true, case))) {
            scope.spawn(move || {
                let (script, steps, said, trace) = *case;
                let (got, found) = session("", typed, script, steps);
                assert_eq!((&*got, &*found), (said, trace), "{typed} {script}");
            });
        }
    });
}

#[test]
fn the_end_of_the_input_is_nothing_to_a_terminal() {
    let (said, _) = session("", true, PLAIN, &[See("out"), Eof, Go]);
    // The status and the end of the output come in any order.
    assert_eq!(said.replace("eof, ", ""), "out, status 5, close");
}

/// A session counts for as long as its program runs, and no longer.
#[test]
fn a_session_that_the_client_closed_counts() {
    let during = [See("out"), Close, Another, Go];
    let after = [See("out"), Close, Go, See("close"), Another];
    for typed in [false, true] {
        for (steps, other) in [(&during[..], "refused"), (&after, "opened")] {
            let (said, _) = session("MaxSessions 1", typed, STAYS, steps);
            assert_eq!(said, format!("out, status 6, close; {other}"));
        }
    }
}

/// Eight at a time. The client closes each one as soon as its output is over.
#[test]
fn each_of_many_sessions_has_its_status() {
    let lab = Lab::new("");
    let (mut server, mut client) = lab.enter();
    for round in 0..200 {
        let all: Vec<u32> = (round * 8..round * 8 + 8).collect();
        for own in &all {
            client.open(*own);
        }
        for own in &all {
            client.exec(*own, &format!("echo {own}; exit {}", own % 251));
        }
        let mut open = all.clone();
        while !open.is_empty() {
            client.hear();
            let over = open.iter().position(|own| client.heard(*own, "eof"));
            if let Some(at) = over {
                client.close(open.remove(at));
            }
        }
        for own in &all {
            client.see(*own, "close");
            let said = client.said.remove(own).unwrap();
            // The output and the status come in any order.
            let wrote = said.contains(&own.to_string());
            let status = said.contains(&format!("status {}", own % 251));
            assert!(
                wrote && status && said.last().unwrap() == "close",
                "{own}: {said:?}"
            );
        }
    }
    drop(client);
    server.wait().unwrap();
}

/// Where this server is stricter than the original.
mod ours {
    use super::*;

    /// The program goes on without its channel. It keeps its place and the file that says how the
    /// user logged in, and gives back both when it ends.
    #[test]
    fn a_session_counts_after_its_time_is_up() {
        for typed in [false, true] {
            let lab = Lab::new("MaxSessions 1\nChannelTimeout session:*=1\nExposeAuthInfo yes");
            let (mut server, mut client) = lab.enter();
            client.open(0);
            if typed {
                client.terminal(0);
            }
            let script = "trap '' HUP; echo out; GO; cat $SSH_USER_AUTH >TRACE";
            client.exec(0, &lab.script(script));
            client.see(0, "close");
            assert!(client.heard(0, "out"));
            client.close(0);
            client.open(1);
            assert!(client.heard(1, "refused"));
            fs::write(lab.folder.join("go"), "").unwrap();
            let end = Instant::now() + LATE;
            while !client.heard(1, "opened") {
                assert!(Instant::now() < end, "the session counts for ever");
                client.open(1);
            }
            let trace = fs::read_to_string(lab.folder.join("trace")).unwrap();
            assert!(trace.starts_with("publickey ssh-ed25519 "), "{trace}");
            drop(client);
            server.wait().unwrap();
        }
    }

    /// The program still runs, but the client's display is out of its reach.
    #[test]
    fn the_display_goes_with_the_channel() {
        // The server only looks whether xauth is there.
        let lab = Lab::new("X11Forwarding yes\nXAuthLocation /usr/bin/true");
        let (mut server, mut client) = lab.enter();
        client.open(0);
        let mut request = client.request(0, "x11-req");
        request.push(0);
        request.string(b"MIT-MAGIC-COOKIE-1");
        request.string(b"0123456789abcdef0123456789abcdef");
        request.number(0);
        client.say(&request);
        client.exec(0, &lab.script("echo $DISPLAY; echo out; GO"));
        while !client.said[&0].iter().any(|one| one.ends_with("out")) {
            client.hear();
        }
        let said = client.said[&0].join(" ");
        let number = said.split_once("localhost:").unwrap().1;
        let port = 6000 + number.split_once('.').unwrap().0.parse::<u16>().unwrap();
        let reach = || TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        reach().unwrap();
        client.close(0);
        client.settle();
        assert!(!client.heard(0, "close") && reach().is_err());
        fs::write(lab.folder.join("go"), "").unwrap();
        client.see(0, "close");
        drop(client);
        server.wait().unwrap();
    }

    /// A client that never closes its side of the channels gets no more of them at some point, and
    /// again one when it has closed one.
    #[test]
    fn channels_that_the_client_does_not_close_have_a_limit() {
        const MOST: u32 = 4096;
        let lab = Lab::new("");
        let (mut server, mut client) = lab.enter();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut place = Vec::new();
        for port in [listener.local_addr().unwrap().port(), 0] {
            place.string(b"127.0.0.1");
            place.number(port.into());
        }
        for own in 0..MOST {
            client.open_to(own, "direct-tcpip", &place);
            assert!(client.heard(own, "opened"), "{own}");
            drop(listener.accept().unwrap());
            client.say(&client.message(EOF, own));
            client.see(own, "close");
        }
        client.open_to(MOST, "direct-tcpip", &place);
        assert!(client.heard(MOST, "refused"));
        client.open(MOST);
        assert!(client.heard(MOST, "refused"));
        client.close(7);
        client.open(MOST);
        assert!(client.heard(MOST, "opened"));
        client.exec(MOST, "exit 3");
        client.see(MOST, "status 3");
        drop(client);
        server.wait().unwrap();
    }
}
