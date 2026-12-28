//! What no shell has a client for: a network that loses datagrams, sends them twice, and changes
//! their order, clients that move to another address, a reload and the end of a worker under
//! them, and clients that send what makes no sense.
use bu_damage::{changed, Random};
use bu_fixture::relay::{Relay, Weather};
use bu_http::h2::Got;
use bu_http3::{Fault, Mux};
use bu_quic::{Connection, Endpoint, Wire};
use bu_tls::{quic::Client, Settings, Trust};
use std::{
    fs, io,
    net::{SocketAddr, UdpSocket},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

/// One test at a time, since each takes a port that is free for the moment.
static TURN: Mutex<()> = Mutex::new(());
const PATIENCE: Duration = Duration::from_secs(20);

/// The client's end of the network.
struct Line(UdpSocket);
impl Wire for Line {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        // The network may lose it, and so may this.
        let _ = self.0.send(datagram);
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        let is_over = wait > PATIENCE;
        let wait = wait.clamp(Duration::from_micros(100), PATIENCE);
        self.0.set_read_timeout(Some(wait))?;
        match self.0.recv(buffer) {
            Ok(size) => Ok(Some(size)),
            Err(_) if is_over => Err(io::ErrorKind::TimedOut.into()),
            Err(_) => Ok(None),
        }
    }
}
fn connect(to: SocketAddr) -> io::Result<Endpoint<Line, Client<'static>>> {
    let settings = Settings {
        trust: Trust::Anyone,
        protocols: &[bu_http3::NAME],
        ..Settings::default()
    };
    let connection = Connection::start(Instant::now())?;
    let (tls, events) = Client::start(b"one.test", settings, &connection.parameters())?;
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.connect(to)?;
    let mut end = Endpoint::new(Line(socket), tls, connection, events);
    end.meet()?;
    Ok(end)
}
type Requests = Mux<Line>;
fn meet(to: SocketAddr) -> io::Result<Requests> {
    Mux::new(connect(to)?.with(|line| line, Client::settled))
}
/// The body of the answer to a request with this body.
fn ask(mux: &mut Requests, path: &str, body: &[u8]) -> io::Result<Vec<u8>> {
    let method = if body.is_empty() { "GET" } else { "PUT" };
    let size = body.len();
    let head =
        format!("{method} {path} HTTP/1.1\r\nHost: one.test\r\nContent-Length: {size}\r\n\r\n");
    while !mux.open() {
        mux.turn(PATIENCE)?;
    }
    let id = mux.ask(head.as_bytes(), size > 0, |_| ())?;
    let (mut sent, mut answer, mut part) = (0, Vec::new(), Vec::new());
    loop {
        let room = mux.room(id).unwrap_or(0).min(size - sent).min(1 << 16);
        if room > 0 {
            mux.part(id, &body[sent..sent + room]);
            sent += room;
            if sent == size {
                mux.finish(id);
            }
        }
        mux.flush()?;
        part.clear();
        match mux.read(id, &mut part)? {
            Got::Bytes => answer.extend_from_slice(&part),
            Got::End => break,
            Got::Nothing => {
                mux.turn(if room > 0 {
                    Duration::ZERO
                } else {
                    PATIENCE * 2
                })?;
            }
        }
    }
    mux.leave(id);
    let end = answer.windows(4).position(|at| at == b"\r\n\r\n");
    let end = end.ok_or_else(|| io::Error::other("no head"))?;
    Ok(answer.split_off(end + 4))
}

struct Server {
    child: Child,
    folder: PathBuf,
    address: SocketAddr,
}
impl Server {
    fn new(name: &str, workers: u8, more: &str) -> Self {
        let folder = format!("teapot-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let site = folder.join("site");
        fs::create_dir_all(&site).unwrap();
        // Workers of root's server run as another user.
        fs::set_permissions(site, PermissionsExt::from_mode(0o777)).unwrap();
        let certificate = include_bytes!("../../batteries/web-server/input/one.pem");
        let key = include_bytes!("../../batteries/web-server/input/one.key");
        fs::write(folder.join("one.pem"), certificate).unwrap();
        fs::write(folder.join("one.key"), key).unwrap();
        let free = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        configure(&folder, address, workers, more);
        let child = Command::new(env!("CARGO_BIN_EXE_teapot"))
            .arg("-p")
            .arg(&folder)
            .arg("-c")
            .arg(folder.join("nginx.conf"))
            .stdin(Stdio::null())
            .spawn();
        let child = child.unwrap();
        let new = Self {
            child,
            folder,
            address,
        };
        let begun = Instant::now();
        while !meet(address).is_ok_and(|mut mux| ask(&mut mux, "/pid", b"").is_ok()) {
            assert!(begun.elapsed() < PATIENCE, "no answer");
        }
        new
    }
    fn signal(&self, name: &str, to: &str) {
        let sent = Command::new("kill").args([name, to]).status();
        assert!(sent.unwrap().success());
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.signal("-TERM", &self.child.id().to_string());
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}
fn configure(folder: &Path, address: SocketAddr, workers: u8, more: &str) {
    let text = format!(
        "daemon off; pid pid; error_log error.log info; worker_processes {workers};
        events {{ worker_connections 64; }}
        http {{ access_log off; client_body_temp_path body; ssl_certificate one.pem; ssl_certificate_key one.key; quic_retry on;
        server {{ listen {address} quic {more}; server_name one.test; root site;
        client_max_body_size 0; dav_methods PUT; location /pid {{ return 200 $pid; }}
        location /slow/ {{ limit_rate 1m; alias site/; }} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
}
fn text(size: usize, seed: usize) -> Vec<u8> {
    (0..size).map(|at| (at * 31 % 251 + seed) as u8).collect()
}

/// Files go both ways whole while the network does what it can, clients seem to be somewhere
/// else all the time, and half of the workers go in the middle of it.
#[test]
fn a_bad_network_and_a_reload() {
    let _turn = TURN.lock();
    for more in ["", "reuseport"] {
        let server = Server::new("weather", 4, more);
        let body = text(300_000, 0);
        fs::write(server.folder.join("site/file"), &body).unwrap();
        let weather = Weather {
            lost: 20,
            twice: 20,
            late: 50,
        };
        let relay = Relay::new(server.address, weather, 1).unwrap();
        thread::scope(|scope| {
            let clients = [0, 1, 2, 3].map(|number| {
                let (server, body, to) = (&server, &body, relay.address);
                scope.spawn(move || {
                    // A client that moves during its handshake has to begin again.
                    let meet = || (0..20).find_map(|_| meet(to).ok()).expect("a handshake");
                    let mut mux = meet();
                    let mut ask = |path: &str, body: &[u8]| loop {
                        if !mux.open() {
                            mux = meet();
                        }
                        match ask(&mut mux, path, body) {
                            Ok(answer) => return answer,
                            // The worker said that it goes, and did not look at this.
                            Err(error) => match Fault::of(&error) {
                                Some(Fault::Refused(_)) => (),
                                _ => panic!("{path}: {error}"),
                            },
                        }
                    };
                    let own = text(100_000, number);
                    for round in 0..3 {
                        let slow = if round == 1 { "/slow/file" } else { "/file" };
                        assert!(ask(slow, b"") == *body);
                        let name = format!("up-{number}-{round}");
                        ask(&format!("/{name}"), &own);
                        let there = fs::read(server.folder.join("site").join(name));
                        assert!(there.unwrap() == own);
                    }
                })
            });
            thread::sleep(Duration::from_millis(500));
            let mut is_told = false;
            while !clients.iter().all(|client| client.is_finished()) {
                relay.move_clients();
                thread::sleep(Duration::from_millis(100));
                if !std::mem::replace(&mut is_told, true) {
                    configure(&server.folder, server.address, 2, more);
                    server.signal("-HUP", &server.child.id().to_string());
                }
            }
        });
    }
}

/// The clients of a worker that is gone hear so at once, from any other one.
#[test]
fn the_end_of_a_worker() {
    let _turn = TURN.lock();
    for more in ["", "reuseport"] {
        let server = Server::new("end", 2, more);
        let mut mux = meet(server.address).unwrap();
        let worker = ask(&mut mux, "/pid", b"").unwrap();
        let worker = String::from_utf8(worker).unwrap();
        server.signal("-KILL", &worker);
        let begun = Instant::now();
        // Until the next one is there, nobody listens where each worker has its own socket.
        while ask(&mut mux, "/pid", b"").is_ok() {
            assert!(
                begun.elapsed() < Duration::from_secs(1),
                "it is still there"
            );
        }
        assert!(begun.elapsed() < Duration::from_secs(5), "no word of it");
        let mut mux = meet(server.address).unwrap();
        assert!(ask(&mut mux, "/pid", b"").unwrap() != worker.as_bytes());
    }
}

/// Whatever comes on a stream, the worker goes on for the others.
#[test]
fn streams_that_make_no_sense() {
    let _turn = TURN.lock();
    let server = Server::new("nonsense", 1, "");
    let mut other = meet(server.address).unwrap();
    let worker = ask(&mut other, "/pid", b"").unwrap();
    // "GET / HTTP/3" with a body, and settings, instructions for a table, and a farewell.
    let mut request = b"\x01\x0f\0\0\xd1\xd7\xc1\x50\x08one.test".to_vec();
    request.extend(b"\0\x03abc\0\x01d");
    let good = [
        request,
        b"\0\x04\x04\x01\x50\0\x07\x40\x64".to_vec(),
        b"\x02\x3f\xbd\x01\xc0\x03abc\x41a\x01b".to_vec(),
        b"\0\x04\0\x07\x01\0".to_vec(),
    ];
    let mut random = Random(1);
    for round in 0..40 {
        let mut end = connect(server.address).unwrap();
        for _ in 0..8 {
            let data = changed(&good, &mut random);
            let is_whole = random.below(4) > 0;
            let Some(id) = end.connection.open_stream(random.below(3) > 0) else {
                break;
            };
            end.connection.write(id, &data);
            match random.below(4) {
                0 => end.connection.reset_stream(id, 7),
                _ if is_whole => end.connection.finish(id),
                _ => (),
            }
            // The server may have had enough.
            if end.pump(Duration::from_millis(1)).is_err() {
                break;
            }
        }
        let same = ask(&mut other, "/pid", b"").unwrap();
        assert!(same == worker, "another worker after round {round}");
    }
}
