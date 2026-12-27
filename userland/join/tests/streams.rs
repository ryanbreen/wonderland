//! When join writes. GNU join 9.7 in the Debian 13 capture image answers at the
//! same points under stdbuf.
use std::{
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

#[test]
fn a_row_does_not_wait_for_the_next_one_under_stdbuf() {
    let table = std::env::temp_dir().join(format!("join-table-{}", std::process::id()));
    fs::write(&table, "b 1\n").unwrap();
    for mode in ["L", "0"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_join"))
            .args(["-a1", "-"])
            .arg(&table)
            .env("_STDBUF_O", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut row = [0; 4];
            while output.read_exact(&mut row).is_ok() {
                let _ = send.send(row);
            }
        });
        for row in [b"a x\n", b"c y\n", b"d z\n"] {
            input.write_all(row).unwrap();
            // The input stays open, so only the row itself can bring an answer.
            let answer = receive.recv_timeout(Duration::from_secs(10));
            if answer.as_ref() != Ok(row) {
                let _ = child.kill();
                panic!("{mode} {answer:?}");
            }
        }
        drop(input);
        assert!(child.wait().unwrap().success());
        reader.join().unwrap();
    }
    fs::remove_file(table).unwrap();
}

/// As in the original, no row of a key comes before the error about the line after its last
/// one, however many rows it has.
#[test]
fn a_long_key_waits_for_the_order_of_what_follows() {
    let root = std::env::temp_dir().join(format!("join-long-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let many = "b with a value of some length\n".repeat(30_000);
    fs::write(root.join("many"), &many).unwrap();
    fs::write(root.join("wrong"), format!("{many}a\n")).unwrap();
    fs::write(root.join("one"), "b\n").unwrap();
    let join = |files: [&str; 2]| {
        let done = Command::new(env!("CARGO_BIN_EXE_join"))
            .arg("--check-order")
            .args(files)
            .current_dir(&root)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (done.stdout.len(), String::from_utf8(done.stderr).unwrap())
    };
    let error = (0, "join: wrong:30001: is not sorted: a\n".to_owned());
    assert_eq!(join(["wrong", "one"]), error);
    assert_eq!(join(["one", "wrong"]), error);
    assert_eq!(join(["many", "one"]), (many.len(), String::new()));
    fs::remove_dir_all(root).unwrap();
}
