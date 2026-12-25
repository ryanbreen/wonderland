//! A reply that is not signed as the key asks says so in YAML too, where a
//! program reads it.
use std::{
    net::{Ipv4Addr, UdpSocket},
    process::Command,
    time::Duration,
};
#[test]
fn a_program_hears_of_a_signature_that_fails() {
    let s = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let port = s.local_addr().unwrap().port();
    let worker = std::thread::spawn(move || {
        let mut b = [0; 512];
        let (_, from) = s.recv_from(&mut b).unwrap();
        // The header and the question for the root, with no record of a key.
        b[2..12].copy_from_slice(&[0x84, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        s.send_to(&b[..17], from).unwrap();
    });
    let out = Command::new(env!("CARGO_BIN_EXE_dig"))
        .args(["+yaml", "+nocookie", "-y", "hmac-sha256:key:c2VjcmV0", "-p"])
        .args([&port.to_string(), "@127.0.0.1", ".", "NS"])
        .output()
        .unwrap();
    worker.join().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let error = "- type: DIG_ERROR\n  message: |\n    Couldn't verify signature: \
                 expected a TSIG or SIG(0)\n- type: MESSAGE\n";
    assert!(text.starts_with(error), "{text}");
}
