use super::*;
#[test]
fn client_requests() {
    assert_eq!(request(b"0").unwrap(), "shutdown halt");
    assert_eq!(request(b"6").unwrap(), "shutdown reboot");
    assert_eq!(request(b"q").unwrap(), "reload");
    assert_eq!(request(b"s").unwrap(), "runlevel S");
    assert_eq!(request(b"4").unwrap(), "runlevel 4");
    assert!(request(b"6\n").is_err());
}

#[test]
fn requests_and_replies() {
    let ask = |line: &str, reply: &'static str| {
        let (ours, init) = UnixStream::pair().unwrap();
        let answering = std::thread::spawn(move || {
            let mut request = String::new();
            let mut init = BufReader::new(init);
            init.read_line(&mut request).unwrap();
            init.get_mut().write_all(reply.as_bytes()).unwrap();
            request
        });
        let result = exchange(ours, line).map_err(|error| error.to_string());
        (answering.join().unwrap(), result)
    };
    assert_eq!(
        ask("shutdown reboot force", "ok shutdown reboot accepted\n"),
        ("shutdown reboot force\n".into(), Ok(()))
    );
    assert_eq!(ask("runlevel S", "ok runlevel S accepted\n").1, Ok(()));
    assert_eq!(ask("reload", "ok reloaded 12 services\n").1, Ok(()));
    // What init could not record comes after the answer.
    let noted = "ok shutdown poweroff accepted\ndone, but not recorded: No space left on device\n";
    assert_eq!(ask("shutdown poweroff", noted).1, Ok(()));
    // Anything but the answer to this request is an error.
    for (reply, error) in [
        ("error only root may do that\n", "only root may do that"),
        ("ok shutdown halt accepted\n", "init refused request"),
        ("ok shutdown reboot acc", "incomplete reply from init"),
        ("", "incomplete reply from init"),
    ] {
        assert_eq!(ask("shutdown reboot", reply).1, Err(error.into()));
    }
}
