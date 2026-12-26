//! Options and urgent data of sockets, over the loopback.
#![cfg(not(target_os = "breenix"))]
use bu_sys::socket::{ahead_of_urgent, reset_on_close, send_urgent, set_bytes};
use std::{
    io::{ErrorKind, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    os::fd::AsFd,
};

/// An option whose value could hold an address does not reach the kernel.
#[test]
fn an_unknown_option_takes_no_long_value() {
    let one = UdpSocket::bind("127.0.0.1:0").unwrap();
    let refused = |option, len: usize| {
        let result = set_bytes(one.as_fd(), 1, option, &vec![0; len]);
        result.is_err_and(|e| e.kind() == ErrorKind::InvalidInput && e.raw_os_error().is_none())
    };
    // SO_ATTACH_FILTER and SO_ATTACH_REUSEPORT_CBPF of Linux, and a number of nobody.
    for option in [26, 51, 9999] {
        assert!(refused(option, 16) && refused(option, 5) && !refused(option, 4));
    }
    reset_on_close(one.as_fd()).unwrap();
}

/// select(2) of Linux writes the time that is left into the time that it was given. With glibc
/// this ended the process when that time was in read-only memory.
#[test]
fn a_read_can_be_ahead_of_urgent_data() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (receiver, _) = listener.accept().unwrap();
    assert!(!ahead_of_urgent(receiver.as_fd()).unwrap());
    sender.write_all(b"text").unwrap();
    send_urgent(sender.as_fd(), b"!").unwrap();
    // The urgent byte may arrive after the text.
    while !ahead_of_urgent(receiver.as_fd()).unwrap() {
        std::thread::yield_now();
    }
}
