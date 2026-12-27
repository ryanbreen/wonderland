//! Connections where GNU Awk names another error, ends what another process uses, or waits for
//! ever, so the suite cannot hold this.
use std::{
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    process::Command,
    thread,
    time::Duration,
};

#[test]
fn a_failed_connection_says_why() {
    let name = "/inet/tcp/0/127.0.0.1/1";
    // Nothing listens at port 1.
    let refused = "Connection refused";
    for (program, out, err) in [
        (
            r#"BEGIN { print (N |& getline x), x, ERRNO }"#,
            format!("-1  {refused}\n"),
            String::new(),
        ),
        (
            r#"BEGIN { print (getline x < N), x, ERRNO }"#,
            format!("-1  {refused}\n"),
            String::new(),
        ),
        (
            r#"BEGIN { print "x" |& N }"#,
            String::new(),
            format!("cannot open two way pipe `{name}' for input/output: {refused}\n"),
        ),
        (
            r#"BEGIN { print "x" > N }"#,
            String::new(),
            format!("cannot redirect to `{name}': {refused}\n"),
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_gawk"))
            .args(["-v", &format!("N={name}"), program])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), out, "{program}");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(text.ends_with(&err), "{program}: {text}");
        assert_eq!(err.is_empty(), text.is_empty(), "{program}: {text}");
        let status = if err.is_empty() { 0 } else { 2 };
        assert_eq!(output.status.code(), Some(status), "{program}");
    }
}

/// What PROGRAM prints, with the connection NAME as N.
fn run(name: &str, program: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args(["-l", "fork", "-v", &format!("N={name}"), program])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{program}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_process_that_ends_leaves_the_connection_to_the_other() {
    for program in [
        r#"BEGIN {
            print "one" |& N; if (fork() == 0) exit
            wait(); print "two" |& N; close(N, "to"); N |& getline; print
        }"#,
        r#"BEGIN {
            print "one" |& N; if (fork() == 0) {close(N); exit}
            wait(); print "two" |& N; close(N, "to"); N |& getline; print
        }"#,
        // Here the old one ends first.
        r#"BEGIN {
            print "one" |& N; if (fork()) exit
            system("sleep 0.3"); print "two" |& N; close(N, "to"); N |& getline; print
        }"#,
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let name = format!("/inet/tcp/0/{}", address(&listener.local_addr().unwrap()));
        let server = thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            writeln!(stream, "{}", text.replace('\n', " ")).unwrap();
        });
        assert_eq!(run(&name, program), "one two \n", "{program}");
        server.join().unwrap();
    }
}

fn address(at: &std::net::SocketAddr) -> String {
    format!("{}/{}", at.ip(), at.port())
}

#[test]
fn a_server_waits_no_longer_than_it_may() {
    let program = r#"BEGIN {
        PROCINFO[N, "READ_TIMEOUT"] = 50
        print (N |& getline), ERRNO; print (N |& getline); close(N)
        PROCINFO[N, "RETRY"]
        print (N |& getline), ERRNO; print (N |& getline); print close(N)
    }"#;
    let late = "Connection timed out";
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    for (kind, at) in [("udp", udp), ("tcp", tcp)] {
        let name = format!("/inet4/{kind}/{}/0/0", at.unwrap().port());
        let out = run(&name, program);
        assert_eq!(out, format!("-1 {late}\n0\n-2 {late}\n-2\n0\n"), "{name}");
    }
}

#[test]
fn a_process_can_end_the_output_of_both_after_its_own_input() {
    let program = r#"BEGIN {
        print "one" |& N
        if (fork() == 0) {close(N, "from"); close(N, "to"); exit}
        N |& getline; print; wait()
    }"#;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let name = format!("/inet/tcp/0/{}", address(&listener.local_addr().unwrap()));
    let server = thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        let limit = Some(Duration::from_secs(10));
        stream.set_read_timeout(limit).unwrap();
        let mut text = String::new();
        let ended = stream.read_to_string(&mut text).is_ok();
        writeln!(stream, "{ended} {text}").unwrap();
    });
    assert_eq!(run(&name, program), "true one\n");
    server.join().unwrap();
}

#[test]
fn an_empty_datagram_can_begin() {
    let free = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr();
    let port = free.unwrap().port();
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client.connect(("127.0.0.1", port)).unwrap();
    let client = thread::spawn(move || {
        // Each is refused until the server is there. The first that is not begins.
        let begun = || {
            let _ = client.send(b"");
            thread::sleep(Duration::from_millis(100));
            client.send(b"data\n").is_ok()
        };
        (0..100).any(|_| begun())
    });
    let program = r#"BEGIN {
        PROCINFO[N, "READ_TIMEOUT"] = 9000; print (N |& getline line), line
    }"#;
    let name = format!("/inet4/udp/{port}/0/0");
    assert_eq!(run(&name, program), "1 data\n");
    assert!(client.join().unwrap());
}

#[test]
fn a_server_can_start_later() {
    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let at = free.unwrap();
    let server = thread::spawn(move || {
        thread::sleep(Duration::from_millis(700));
        writeln!(TcpListener::bind(at).unwrap().accept().unwrap().0, "late").unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .env("GAWK_MSEC_SLEEP", "200")
        .args(["-v", &format!("N=/inet/tcp/0/{}", address(&at))])
        .arg("BEGIN { r = (N |& getline line); print r, line; exit r != 1 }")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1 late\n");
    server.join().unwrap();
}
