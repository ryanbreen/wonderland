//! What no shell has a client for: a network that loses datagrams, sends them twice, and changes
//! their order, clients that move to another address, a reload and the end of a worker under
//! them, and clients that send what makes no sense.
use bu_damage::{changed, Random};
use bu_fixture::relay::{Relay, Weather};
use bu_http::h2::Got;
use bu_http3::{Fault, Mux};
use bu_quic::{Connection, Endpoint, Read, Wire};
use bu_tls::{quic::Client, Identity, Settings, Trust};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::{self, Read as _, Write as _},
    net::{SocketAddr, TcpListener, UdpSocket},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

/// One test at a time, since each takes a port that is free for the moment.
static TURN: Mutex<()> = Mutex::new(());
const PATIENCE: Duration = Duration::from_secs(20);

/// What a client does with its network.
#[derive(Default)]
struct Ways {
    /// It loses all that comes.
    is_deaf: Cell<bool>,
    /// It sends from here, and never looks at what comes back there.
    forged: RefCell<Option<UdpSocket>>,
}
/// The client's end of the network.
struct Line(UdpSocket, Rc<Ways>);
impl Wire for Line {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        // The network may lose it, and so may this.
        let _ = match &*self.1.forged.borrow() {
            Some(other) => other.send(datagram),
            None => self.0.send(datagram),
        };
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        let is_over = wait > PATIENCE;
        let wait = wait.clamp(Duration::from_micros(100), PATIENCE);
        self.0.set_read_timeout(Some(wait))?;
        match self.0.recv(buffer) {
            Ok(_) if self.1.is_deaf.get() => Ok(None),
            Ok(size) => Ok(Some(size)),
            Err(_) if is_over => Err(io::ErrorKind::TimedOut.into()),
            Err(_) => Ok(None),
        }
    }
}
fn connect(to: SocketAddr, ways: &Rc<Ways>) -> io::Result<Endpoint<Line, Client<'static>>> {
    connect_as(to, ways, None)
}
fn connect_as(
    to: SocketAddr,
    ways: &Rc<Ways>,
    identity: Option<&'static Identity>,
) -> io::Result<Endpoint<Line, Client<'static>>> {
    let settings = Settings {
        identity,
        trust: Trust::Anyone,
        protocols: &[bu_http3::NAME],
        ..Settings::default()
    };
    let connection = Connection::start(Instant::now())?;
    let (tls, events) = Client::start(b"one.test", settings, &connection.parameters())?;
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.connect(to)?;
    let line = Line(socket, Rc::clone(ways));
    let mut end = Endpoint::new(line, tls, connection, events);
    end.meet()?;
    Ok(end)
}
type Requests = Mux<Line>;
fn meet(to: SocketAddr) -> io::Result<Requests> {
    meet_by(to, &Rc::default())
}
fn meet_by(to: SocketAddr, ways: &Rc<Ways>) -> io::Result<Requests> {
    Mux::new(connect(to, ways)?.with(|line| line, Client::settled))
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
        let log = fs::read(self.folder.join("error.log")).unwrap_or_default();
        let _ = fs::remove_dir_all(&self.folder);
        let log = String::from_utf8_lossy(&log);
        let is_stuck = log.contains("a time limit passed");
        assert!(!is_stuck || thread::panicking(), "{log}");
    }
}
/// In MORE, ADDRESS stands for the address of the server.
fn configure(folder: &Path, address: SocketAddr, workers: u8, more: &str) {
    let more = more.replace("ADDRESS", &address.to_string());
    let text = format!(
        "daemon off; pid pid; error_log error.log info; worker_processes {workers};
        events {{ worker_connections 64; }}
        http {{ access_log off; client_body_temp_path body; ssl_certificate one.pem; ssl_certificate_key one.key; quic_retry on;
        server {{ listen {address} quic {more}; server_name one.test; root site;
        client_max_body_size 0; dav_methods PUT; location /pid {{ return 200 $pid; }}
        location /port {{ return 200 $remote_port; }}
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

/// A request with a forged address counts as one from where the client has shown to be.
#[test]
fn a_forged_address() {
    let _turn = TURN.lock();
    let server = Server::new("forged", 1, "");
    let ways = Rc::new(Ways::default());
    let mut mux = meet_by(server.address, &ways).unwrap();
    let port = ask(&mut mux, "/port", b"").unwrap();
    let other = UdpSocket::bind("127.0.0.1:0").unwrap();
    other.connect(server.address).unwrap();
    assert!(port != other.local_addr().unwrap().port().to_string().as_bytes());
    *ways.forged.borrow_mut() = Some(other);
    let id = mux.ask(PORT, false, |_| ()).unwrap();
    mux.flush().unwrap();
    // The request is there by now, and the client goes on from its own address.
    thread::sleep(Duration::from_millis(20));
    *ways.forged.borrow_mut() = None;
    let answer = finish(&mut mux, id).unwrap();
    assert!(answer.ends_with(&port), "{}", answer.escape_ascii());
}
const PORT: &[u8] = b"GET /port HTTP/1.1\r\nHost: one.test\r\n\r\n";
/// Wait for the end of an answer.
fn finish(mux: &mut Requests, id: u64) -> io::Result<Vec<u8>> {
    let mut answer = Vec::new();
    loop {
        match mux.read(id, &mut answer)? {
            Got::Bytes => (),
            Got::End => return Ok(answer),
            Got::Nothing => drop(mux.turn(PATIENCE * 2)?),
        }
    }
}

/// The last answer of a connection comes also when the network loses it at first.
#[test]
fn the_last_answer_gets_lost() {
    let _turn = TURN.lock();
    let server = Server::new("lost", 1, "; keepalive_timeout 0; lingering_timeout 1s");
    let ways = Rc::new(Ways::default());
    let mut mux = meet_by(server.address, &ways).unwrap();
    let id = mux.ask(PORT, false, |_| ()).unwrap();
    ways.is_deaf.set(true);
    mux.flush().unwrap();
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_millis(100) {
        mux.turn(Duration::from_millis(10)).unwrap();
    }
    ways.is_deaf.set(false);
    assert!(!finish(&mut mux, id).unwrap().is_empty());
    // Then the server ends the connection by itself.
    while mux.turn(Duration::from_secs(1)).is_ok() {
        assert!(begun.elapsed() < Duration::from_secs(5), "no end");
    }
}

/// Look how many seconds of a processor a worker took.
fn is_at_rest(worker: &[u8]) {
    let worker = str::from_utf8(worker).unwrap();
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", worker])
        .output();
    let out = String::from_utf8(out.unwrap().stdout).unwrap();
    let parts = out.trim().split(':').map(|part| part.parse::<f64>());
    let time = parts.fold(0.0, |all, part| 60.0 * all + part.expect("a time"));
    assert!(time < 0.4, "{time} seconds of a processor");
}
/// Once a client has all answers and knows that its connection ends, the end comes in time, and
/// costs nothing until then, also where the client begins another request and never says more.
#[test]
fn a_request_behind_the_last_answer() {
    let _turn = TURN.lock();
    let more = "; location /status { stub_status; } keepalive_requests 1; lingering_timeout 1s";
    let server = Server::new("more", 1, more);
    let worker = ask(&mut meet(server.address).unwrap(), "/pid", b"").unwrap();
    let ways = Rc::new(Ways::default());
    let mut end = connect(server.address, &ways).unwrap();
    let pump = |end: &mut Endpoint<Line, Client<'static>>, time: u64| {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(time) {
            end.pump(Duration::from_millis(10)).unwrap();
        }
    };
    let control = end.connection.open_stream(false).unwrap();
    end.connection.write(control, b"\0\x04\0");
    let id = end.connection.open_stream(true).unwrap();
    let request = b"\x01\x14\0\0\xd1\xd7\x50\x08one.test\x51\x04/pid";
    end.connection.write(id, request);
    end.connection.finish(id);
    let mut answer = Vec::new();
    while end.connection.read(id, &mut answer) != Read::End {
        end.pump(PATIENCE).unwrap();
    }
    pump(&mut end, 300);
    let id = end.connection.open_stream(true).unwrap();
    end.connection.write(id, b"\x01");
    end.pump(Duration::ZERO).unwrap();
    ways.is_deaf.set(true);
    pump(&mut end, 3000);
    is_at_rest(&worker);
    let status = ask(&mut meet(server.address).unwrap(), "/status", b"").unwrap();
    let status = String::from_utf8(status).unwrap();
    assert!(status.starts_with("Active connections: 1 "), "{status}");
}
/// A reload that comes when a client has waited nearly as long as it may gives it the time to
/// close the connection, and costs nothing until then.
#[test]
fn a_reload_near_the_end_of_the_wait() {
    let _turn = TURN.lock();
    let server = Server::new("near", 1, "; keepalive_timeout 3s; lingering_timeout 3s");
    let mut mux = meet(server.address).unwrap();
    let worker = ask(&mut mux, "/pid", b"").unwrap();
    let begun = Instant::now();
    let mut until = |time: u64| {
        while begun.elapsed() < Duration::from_millis(time) {
            mux.turn(Duration::from_millis(50))?;
        }
        io::Result::Ok(())
    };
    until(2500).unwrap();
    server.signal("-HUP", &server.child.id().to_string());
    until(5000).unwrap();
    is_at_rest(&worker);
    assert!(until(8000).is_err(), "no end");
}

/// The numbers of the configuration count as they stand there.
#[test]
fn requests_up_to_the_limits() {
    let _turn = TURN.lock();
    let more = "; keepalive_requests 2; lingering_timeout 1s; large_client_header_buffers 8 16k; \
                http3_stream_buffer_size 32m";
    let server = Server::new("limits", 1, more);
    let mut mux = meet(server.address).unwrap();
    // The fields are larger than those that a client has to take.
    let field = format!("X-Long: {}\r\n", "v".repeat(14 << 10)).repeat(5);
    let large = format!("GET /port HTTP/1.1\r\nHost: one.test\r\n{field}\r\n");
    // Those on their way when the connection has had enough of them get their answers as well.
    let ids = [large.as_bytes(), PORT, PORT, PORT].map(|own| mux.ask(own, false, |_| ()).unwrap());
    mux.flush().unwrap();
    for id in ids {
        assert!(finish(&mut mux, id).unwrap().starts_with(b"HTTP/3 200"));
    }
    // A client that sends one after the other hears of the end along with the last answer.
    let mut other = meet(server.address).unwrap();
    for _ in 0..2 {
        let id = other.ask(PORT, false, |_| ()).unwrap();
        other.flush().unwrap();
        assert!(finish(&mut other, id).unwrap().starts_with(b"HTTP/3 200"));
    }
    let begun = Instant::now();
    for mux in [&mut other, &mut mux] {
        while mux.turn(Duration::from_secs(1)).is_ok() {
            assert!(begun.elapsed() < Duration::from_secs(8), "no end");
        }
    }
}
/// A browser can show an answer only once it has sent all, so the rest of a body that nobody wants
/// may come behind the answer.
#[test]
fn a_body_behind_its_answer() {
    let _turn = TURN.lock();
    let server = Server::new("behind", 1, "");
    let mut mux = meet(server.address).unwrap();
    let body = text(3_000_000, 0);
    let head = "PUT /pid HTTP/1.1\r\nHost: one.test\r\nContent-Length: 3000000\r\n\r\n";
    let id = mux.ask(head.as_bytes(), true, |_| ()).unwrap();
    let mut answer = Vec::new();
    while mux.read(id, &mut answer).unwrap() != Got::End {
        mux.turn(PATIENCE).unwrap();
    }
    assert!(answer.starts_with(b"HTTP/3 200"), "{answer:?}");
    let (mut sent, begun) = (0, Instant::now());
    while sent < body.len() {
        let room = mux.room(id).expect("the server stopped the body");
        let room = room.min(body.len() - sent).min(1 << 16);
        mux.part(id, &body[sent..sent + room]);
        sent += room;
        mux.flush().unwrap();
        let wait = if room > 0 { Duration::ZERO } else { PATIENCE };
        mux.turn(wait).unwrap();
        assert!(begun.elapsed() < PATIENCE, "{sent} bytes");
    }
    mux.finish(id);
    mux.leave(id);
    assert!(ask(&mut mux, "/pid", b"").is_ok());
}

/// Large files end in the order that the client wants. A frame can say so ahead of a request, and
/// counts more than its field.
#[test]
fn answers_in_order() {
    let _turn = TURN.lock();
    let server = Server::new("order", 1, "");
    fs::write(server.folder.join("site/big"), text(1 << 20, 1)).unwrap();
    let mut end = connect(server.address, &Rc::default()).unwrap();
    // Settings, and u=0 for the stream with the number 12.
    let control = end.connection.open_stream(false).unwrap();
    let update = b"\0\x04\0\x80\x0f\x07\0\x04\x0cu=0";
    end.connection.write(control, update);
    let mut left = Vec::new();
    for priority in ["u=5", "", "u=1", "u=6", "u=5"] {
        let mut request = b"\0\0\xd1\xd7\x50\x08one.test\x51\x04/big".to_vec();
        if !priority.is_empty() {
            request.extend(b"\x27\x01priority\x03");
            request.extend(priority.as_bytes());
        }
        let id = end.connection.open_stream(true).unwrap();
        end.connection.write(id, &[1, request.len() as u8]);
        end.connection.write(id, &request);
        end.connection.finish(id);
        left.push(id);
    }
    let (mut order, mut part) = (Vec::new(), Vec::new());
    while !left.is_empty() {
        end.pump(PATIENCE).unwrap();
        left.retain(|id| loop {
            part.clear();
            match end.connection.read(*id, &mut part) {
                Read::Data => (),
                Read::Wait => return true,
                Read::End => {
                    order.push(*id);
                    return false;
                }
                Read::Reset(code) => panic!("{id} {code}"),
            }
        });
    }
    assert_eq!(order, [12, 8, 4, 0, 16]);
}

/// While a responder says what the certificate of a client is worth, the client has the time of the
/// server that it named, and not that of the first one at the address.
#[test]
fn a_responder_that_takes_its_time() {
    let _turn = TURN.lock();
    let own = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../crates/bu-tls/tests/data/asked.pem"
    );
    let text = fs::read(own).unwrap();
    let identity: &Identity = Box::leak(Box::new(Identity::read(&text, &text).unwrap()));
    let texts = bu_cipher::pem::texts(&text);
    let good = texts
        .iter()
        .find(|(label, _)| *label == b"OCSP RESPONSE")
        .unwrap();
    let good = bu_cipher::pem::decode(good.1).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            thread::sleep(Duration::from_secs(2));
            let head = b"HTTP/1.0 200 OK\r\nContent-Type: application/ocsp-response\r\n\r\n";
            let _ = stream.write_all(&[head, &good[..]].concat());
        }
    });
    let more = format!(
        "; server_name first.test; client_header_timeout 1s; }}
        server {{ listen ADDRESS quic; client_header_timeout 20s; ssl_client_certificate {own};
        ssl_verify_client optional; ssl_ocsp leaf; ssl_ocsp_responder http://127.0.0.1:{port}/"
    );
    let server = Server::new("responder", 1, &more);
    let begun = Instant::now();
    let end = connect_as(server.address, &Rc::default(), Some(identity)).unwrap();
    let mut mux = Mux::new(end.with(|line| line, Client::settled)).unwrap();
    assert!(!ask(&mut mux, "/pid", b"").unwrap().is_empty());
    assert!(begun.elapsed() >= Duration::from_secs(2));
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
        let mut end = connect(server.address, &Rc::default()).unwrap();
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
