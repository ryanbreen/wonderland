//! What may take long on a disk holds up no other client of the same worker: a large folder that
//! goes, an upload that waits behind it, and an answer of a cache whose file is slow to open. And what
//! waits has an end, also where its client does not stay for it.
use bu_sys::accounts::lock_whole_file;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

/// How many clients the worker can have, and how many changes can wait for a thread.
const CONNECTIONS: usize = 64;
/// How many threads there are for changes.
const THREADS: usize = 32;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}
/// One worker for all clients, with SETTINGS in its server, and its port.
fn start(name: &str, settings: &str) -> (PathBuf, Server, u16) {
    let folder = std::env::temp_dir().join(format!("teapot-{name}-{}", std::process::id()));
    fs::create_dir_all(folder.join("docs")).unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let port = port.unwrap().port();
    let text = format!(
        "daemon off; pid pid; error_log error.log; worker_processes 1;
        thread_pool one threads=1;
        events {{ worker_connections {CONNECTIONS}; }}
        http {{ access_log off; client_body_temp_path b; proxy_temp_path p;
        proxy_cache_path cache keys_zone=z:1m; server {{ listen 127.0.0.1:{port}; root docs;
        location = /other {{ return 200 other; }} {settings} }} }}"
    );
    fs::write(folder.join("nginx.conf"), text).unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_teapot"))
        .arg("-p")
        .arg(&folder)
        .arg("-c")
        .arg(folder.join("nginx.conf"))
        .stdin(Stdio::null())
        .spawn();
    let server = Server(server.unwrap());
    let begun = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(begun.elapsed() < Duration::from_secs(20), "the start");
        thread::sleep(Duration::from_millis(20));
    }
    (folder, server, port)
}
/// The code of an answer.
fn ask(port: u16, method: &str, path: &str, body: &str) -> u16 {
    ask_as("a", port, method, path, body)
}
/// The same of a client with a name, which is in the field X.
fn ask_as(name: &str, port: u16, method: &str, path: &str, body: &str) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let time = Some(Duration::from_secs(60));
    stream.set_read_timeout(time).unwrap();
    let size = body.len();
    write!(
        stream,
        "{method} {path} HTTP/1.0\r\nX: {name}\r\nContent-Length: {size}\r\n\r\n{body}"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    answer[9..12].parse().unwrap()
}
/// A folder with many files, which needs its time to go.
fn make_large(folder: &Path) {
    for part in 0..20 {
        let part = folder.join(part.to_string());
        fs::create_dir_all(&part).unwrap();
        for number in 0..1000 {
            fs::write(part.join(number.to_string()), "").unwrap();
        }
    }
}
/// A server that gives each of its connections to a thread for one answer, and the port of it.
fn serve(answer: impl Fn(&mut TcpStream) + Clone + Send + 'static) -> u16 {
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = behind.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut stream in behind.incoming().flatten() {
            let answer = answer.clone();
            thread::spawn(move || {
                let (mut head, mut byte) = (Vec::new(), [0]);
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n > 0) {
                    head.push(byte[0]);
                }
                answer(&mut stream);
            });
        }
    });
    port
}
/// The one file below a folder.
fn only(folder: &Path) -> PathBuf {
    let mut entries = fs::read_dir(folder).unwrap();
    let path = entries.next().expect("a file").unwrap().path();
    assert!(entries.next().is_none());
    path
}

fn make_pipe(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

#[test]
fn a_large_folder_that_goes_holds_up_no_other() {
    let dav = "location /files/ { alias docs/; dav_methods PUT DELETE; }";
    let (folder, server, port) = start("dav", dav);
    let large = folder.join("docs/large");
    make_large(&large);
    let done = AtomicU32::new(0);
    thread::scope(|scope| {
        scope.spawn(|| {
            assert_eq!(ask(port, "DELETE", "/files/large/", ""), 204);
            done.fetch_add(1, Ordering::SeqCst);
        });
        // The folder begins to go.
        while fs::read_dir(&large).is_ok_and(|parts| parts.count() == 20) {
            thread::sleep(Duration::from_micros(100));
        }
        scope.spawn(|| {
            assert_eq!(ask(port, "PUT", "/files/new", "text"), 201);
            done.fetch_add(1, Ordering::SeqCst);
        });
        let mut slowest = Duration::ZERO;
        let mut count = 0;
        while done.load(Ordering::SeqCst) == 0 {
            let begun = Instant::now();
            assert_eq!(ask(port, "GET", "/other", ""), 200);
            slowest = slowest.max(begun.elapsed());
            count += 1;
        }
        println!("{count} other answers meanwhile, the slowest one after {slowest:?}");
        // The one that was on its way at the end does not count.
        assert!(count > 1, "nobody else had an answer meanwhile");
    });
    assert!(!large.exists());
    assert_eq!(fs::read(folder.join("docs/new")).unwrap(), b"text");
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_cache_on_a_slow_disk_holds_up_no_other() {
    let back = serve(|stream| {
        let _ = stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\nx");
    });
    let settings = format!(
        "location / {{ proxy_pass http://127.0.0.1:{back}; proxy_cache z; proxy_cache_valid 1h;
        aio threads; }}"
    );
    let (folder, server, port) = start("slow", &settings);
    assert_eq!(ask(port, "GET", "/kept", ""), 200);
    // Nobody can open a pipe for reading until somebody writes, so that is a disk as slow as one likes.
    let file = only(&folder.join("cache"));
    fs::remove_file(&file).unwrap();
    make_pipe(&file);
    thread::scope(|scope| {
        let waits = scope.spawn(|| ask(port, "GET", "/kept", ""));
        for _ in 0..20 {
            assert_eq!(ask(port, "GET", "/other", ""), 200);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!waits.is_finished());
        // It is no answer of a cache after all, so the server behind has to give one.
        drop(fs::OpenOptions::new().write(true).open(&file).unwrap());
        assert_eq!(waits.join().unwrap(), 200);
    });
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A client is gone once it has the old answers, while the one thread still has to read two files for
/// each update. The first of them has a head that takes its time.
#[test]
fn a_cache_goes_on_without_the_client() {
    const COUNT: u32 = 24;
    let count = Arc::new(AtomicU32::new(0));
    let own = Arc::clone(&count);
    let back = serve(move |stream| {
        let fill = match own.fetch_add(1, Ordering::SeqCst) {
            0 => "A: b\r\n".repeat(200_000),
            _ => String::new(),
        };
        let head = format!("HTTP/1.0 200 OK\r\nVary: X\r\nContent-Length: 1\r\n{fill}\r\nx");
        let _ = stream.write_all(head.as_bytes());
    });
    let settings = format!(
        "http2 on; location / {{ proxy_pass http://127.0.0.1:{back}; proxy_cache z; proxy_cache_valid 1s;
        proxy_buffer_size 2m; proxy_buffers 4 2m; proxy_cache_use_stale updating;
        proxy_cache_background_update on; aio threads=one; }}"
    );
    let (folder, server, port) = start("gone", &settings);
    for name in 0..=COUNT {
        assert_eq!(ask_as(&name.to_string(), port, "GET", "/", ""), 200);
    }
    assert_eq!(count.load(Ordering::SeqCst), COUNT + 1);
    thread::sleep(Duration::from_millis(2100));
    let mut client = Hasty::new(port);
    for name in 1..=COUNT {
        client.ask("GET", "/", &name.to_string());
    }
    // The last frame of each answer, in DATA.
    for _ in 0..COUNT {
        while client.frame() != (0, 1) {}
    }
    drop(client);
    let begun = Instant::now();
    loop {
        let found = count.load(Ordering::SeqCst) - COUNT - 1;
        if found == COUNT {
            break;
        }
        let is_early = begun.elapsed() < Duration::from_secs(40);
        assert!(is_early, "{found} updates of {COUNT}");
        thread::sleep(Duration::from_millis(10));
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// The time of a server and its workers on a processor, in hundredths of a second.
#[cfg(target_os = "linux")]
fn used(server: &Server) -> u64 {
    let own = server.0.id().to_string();
    let entries = fs::read_dir("/proc").unwrap().flatten();
    let stats = entries.filter_map(|entry| fs::read_to_string(entry.path().join("stat")).ok());
    let times = stats.filter_map(|stat| {
        let words: Vec<&str> = stat.rsplit(')').next()?.split_whitespace().collect();
        let is_own = stat.starts_with(&format!("{own} ")) || words[1] == own;
        is_own.then(|| words[11].parse::<u64>().unwrap() + words[12].parse::<u64>().unwrap())
    });
    times.sum()
}
/// A request waits for the answer to another one, and then for a thread that reads its file. The worker
/// has nothing to do meanwhile.
#[cfg(target_os = "linux")]
#[test]
fn a_worker_rests_while_a_thread_reads() {
    let (count, is_held) = (AtomicU32::new(0), Arc::new(Mutex::new(())));
    let (count, held) = (Arc::new(count), is_held.lock().unwrap());
    let (own, gate) = (Arc::clone(&count), Arc::clone(&is_held));
    let back = serve(move |stream| {
        if own.fetch_add(1, Ordering::SeqCst) > 0 {
            drop(gate.lock());
        }
        let _ = stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\nx");
    });
    let settings = format!(
        "location / {{ proxy_pass http://127.0.0.1:{back}; proxy_cache z; proxy_cache_valid 1h;
        proxy_cache_lock on; proxy_cache_lock_timeout 1m; proxy_cache_lock_age 1m; aio threads; }}"
    );
    let (folder, server, port) = start("rest", &settings);
    assert_eq!(ask(port, "GET", "/", ""), 200);
    let file = only(&folder.join("cache"));
    fs::remove_file(&file).unwrap();
    thread::scope(|scope| {
        let first = scope.spawn(|| ask(port, "GET", "/", ""));
        while count.load(Ordering::SeqCst) < 2 {
            thread::sleep(Duration::from_millis(5));
        }
        let second = scope.spawn(|| ask(port, "GET", "/", ""));
        thread::sleep(Duration::from_millis(200));
        // The next look finds a disk as slow as one likes.
        make_pipe(&file);
        thread::sleep(Duration::from_millis(300));
        let before = used(&server);
        thread::sleep(Duration::from_secs(1));
        let time = used(&server) - before;
        assert!(time < 30, "{time} hundredths of a second");
        assert!(!second.is_finished());
        drop(fs::OpenOptions::new().write(true).open(&file).unwrap());
        drop(held);
        assert_eq!((first.join().unwrap(), second.join().unwrap()), (200, 200));
    });
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}

/// A client of HTTP/2 that does not wait for its answers.
struct Hasty(TcpStream, u32);
impl Hasty {
    fn new(port: u16) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let time = Some(Duration::from_secs(60));
        stream.set_read_timeout(time).unwrap();
        stream
            .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")
            .unwrap();
        let mut own = Self(stream, 1);
        own.send(4, 0, 0, &[]);
        own
    }
    fn send(&mut self, kind: u8, flags: u8, id: u32, bytes: &[u8]) {
        let mut frame = (bytes.len() as u32).to_be_bytes()[1..].to_vec();
        frame.extend([kind, flags]);
        frame.extend(id.to_be_bytes());
        frame.extend(bytes);
        self.0.write_all(&frame).unwrap();
    }
    fn delete(&mut self, path: &str) {
        self.ask("DELETE", path, "a");
    }
    /// A request with a value for the field X.
    fn ask(&mut self, method: &str, path: &str, name: &str) {
        let mut fields = Vec::new();
        for (name, value) in [
            (":method", method),
            (":scheme", "http"),
            (":path", path),
            (":authority", "a"),
            ("x", name),
        ] {
            fields.extend([0, name.len() as u8]);
            fields.extend(name.bytes());
            fields.push(value.len() as u8);
            fields.extend(value.bytes());
        }
        self.send(1, 5, self.1, &fields);
        self.1 += 2;
    }
    fn cancel(&mut self) {
        self.send(3, 0, self.1 - 2, &8u32.to_be_bytes());
    }
    /// Wait until the server knows of all that.
    fn settle(&mut self) {
        self.send(6, 0, 0, &[0; 8]);
        while self.frame() != (6, 1) {}
    }
    /// The kind and the flags of the next frame.
    fn frame(&mut self) -> (u8, u8) {
        let mut head = [0; 9];
        self.0.read_exact(&mut head).unwrap();
        let size = u32::from_be_bytes([0, head[0], head[1], head[2]]);
        self.0.read_exact(&mut vec![0; size as usize]).unwrap();
        (head[3], head[4])
    }
}
/// The file whose lock is the turn to change files. It has no name, and the server has it open.
#[cfg(target_os = "linux")]
fn turn_of(server: &Server) -> fs::File {
    let folder = PathBuf::from(format!("/proc/{}/fd", server.0.id()));
    let entries = fs::read_dir(folder).unwrap().flatten();
    let is_it = |path: &PathBuf| {
        let to = fs::read_link(path).unwrap_or_default();
        to.to_string_lossy().ends_with(" (deleted)")
    };
    let mut files = entries.map(|entry| entry.path()).filter(is_it);
    let path = files.next().expect("a file without a name");
    assert!(files.next().is_none());
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}
/// While nobody can change files, changes whose clients are gone do not pile up, and nobody makes them
/// afterwards.
#[cfg(target_os = "linux")]
#[test]
fn changes_that_nobody_waits_for() {
    let dav = "http2 on; location /files/ { alias docs/; dav_methods DELETE; }";
    let (folder, server, port) = start("hasty", dav);
    let docs = folder.join("docs");
    for number in 0..100 {
        fs::write(docs.join(format!("a{number}")), "").unwrap();
        fs::write(docs.join(format!("b{number}")), "").unwrap();
    }
    let left = |name: &str| {
        let entries = fs::read_dir(&docs).unwrap().flatten();
        let names = entries.map(|entry| entry.file_name().into_string().unwrap());
        names.filter(|own| own.starts_with(name)).count()
    };
    let turn = turn_of(&server);
    lock_whole_file(turn.as_fd(), true).unwrap();
    // One connection has one change that waits.
    let mut one = Hasty::new(port);
    for number in 0..100 {
        one.delete(&format!("/files/a{number}"));
        one.cancel();
    }
    one.settle();
    // All threads have one that waits for its turn, and the queue is full.
    for number in 0..THREADS - 1 + CONNECTIONS {
        let mut own = Hasty::new(port);
        own.delete(&format!("/files/b{number}"));
        own.settle();
    }
    assert_eq!(ask(port, "DELETE", "/files/b99", ""), 503);
    lock_whole_file(turn.as_fd(), false).unwrap();
    // The queue comes to its end.
    let begun = Instant::now();
    while ask(port, "DELETE", "/files/b99", "") != 204 {
        assert!(begun.elapsed() < Duration::from_secs(20), "the queue");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((left("a"), left("b")), (100, 99));
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}
