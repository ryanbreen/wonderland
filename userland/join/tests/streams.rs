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
