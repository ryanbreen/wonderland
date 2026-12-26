//! A reload to fewer sockets. One that stays open in any process still takes clients, and they
//! then wait for an answer that nobody gives.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

/// The body of an answer, or nothing where no connection comes about.
fn ask(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    Some(answer.rsplit("\r\n\r\n").next().unwrap().into())
}
fn wait_for(what: &str, is_so: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn sockets_that_a_reload_drops_are_closed() {
    let folder = std::env::temp_dir().join(format!("nginx-reload-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let ports = [0; 2].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let [port, other] = ports.map(|socket| socket.local_addr().unwrap().port());
    let configure = |workers: u8, more: &str, text: &str| {
        let text = format!(
            "daemon off; pid pid; error_log error.log; worker_processes {workers}; events {{}}
            http {{ access_log off; server {{ listen 127.0.0.1:{port} reuseport; {more} return 200 {text}; }} }}"
        );
        fs::write(folder.join("nginx.conf"), text).unwrap();
    };
    configure(4, &format!("listen 127.0.0.1:{other};"), "old");
    let server = Command::new(env!("CARGO_BIN_EXE_nginx"))
        .arg("-p")
        .arg(&folder)
        .arg("-c")
        .arg(folder.join("nginx.conf"))
        .stdin(Stdio::null())
        .spawn();
    let server = Server(server.unwrap());
    wait_for("the start", || ask(other).as_deref() == Some("old"));
    configure(1, "", "new");
    let pid = server.0.id().to_string();
    let sent = Command::new("kill").args(["-HUP", &pid]).status();
    assert!(sent.unwrap().success());
    // The old workers close theirs a moment after the new one serves.
    wait_for("the end of the other listener", || ask(other).is_none());
    std::thread::sleep(Duration::from_millis(300));
    for _ in 0..40 {
        assert_eq!(ask(port).as_deref(), Some("new"));
    }
    drop(server);
    fs::remove_dir_all(folder).unwrap();
}
