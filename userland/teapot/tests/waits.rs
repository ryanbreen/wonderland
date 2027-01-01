//! What may take long on a disk holds up no other client of the same worker: a large folder that
//! goes, an upload that waits behind it, and an answer of a cache whose file is slow to open.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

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
        "daemon off; pid pid; error_log error.log; worker_processes 1; events {{}}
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
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let time = Some(Duration::from_secs(60));
    stream.set_read_timeout(time).unwrap();
    let size = body.len();
    write!(
        stream,
        "{method} {path} HTTP/1.0\r\nContent-Length: {size}\r\n\r\n{body}"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    answer[9..12].parse().unwrap()
}
/// The one file below a folder.
fn only(folder: &Path) -> PathBuf {
    let mut entries = fs::read_dir(folder).unwrap();
    let path = entries.next().expect("a file").unwrap().path();
    assert!(entries.next().is_none());
    path
}

#[test]
fn a_large_folder_that_goes_holds_up_no_other() {
    let dav = "location /files/ { alias docs/; dav_methods PUT DELETE; }";
    let (folder, server, port) = start("dav", dav);
    let large = folder.join("docs/large");
    for part in 0..20 {
        let part = large.join(part.to_string());
        fs::create_dir_all(&part).unwrap();
        for number in 0..1000 {
            fs::write(part.join(number.to_string()), "").unwrap();
        }
    }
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
    let behind = TcpListener::bind("127.0.0.1:0").unwrap();
    let back = behind.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut stream in behind.incoming().flatten() {
            thread::spawn(move || {
                let (mut head, mut byte) = (Vec::new(), [0]);
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n > 0) {
                    head.push(byte[0]);
                }
                let _ = stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\nx");
            });
        }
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
    assert!(Command::new("mkfifo")
        .arg(&file)
        .status()
        .unwrap()
        .success());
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
