use super::*;
use sockets::{Detail, Socket};

fn numbers(text: &str) -> Result<Vec<u32>, String> {
    let mut list = Vec::new();
    pids(text.as_bytes(), &mut list).map(|()| list).map_err(Option::unwrap_or_default)
}

#[test]
fn process_ids_stand_between_commas_or_blanks() {
    assert_eq!(numbers(" 12,, 7\n+3, "), Ok(vec![12, 7, 3]));
    assert_eq!(numbers(""), Ok(vec![]));
    for (text, bad) in [(",7", ",7"), ("7,x,8", "x,8"), ("7;8", ";8"), ("-", "-")] {
        assert_eq!(numbers(text), Err(format!("garbage at the end of pid specification: {bad}")));
    }
    assert_eq!(numbers("1 -5"), Err("out of range value for pid specification: -5".into()));
}

/// The sockets of the lines, by the tables of proc_pid_net(5).
fn socket(found: Option<(u64, Socket)>) -> (u64, Socket) {
    found.expect("the line holds a socket")
}

#[test]
fn addresses_are_words_in_the_order_of_the_host() {
    let line = b"   1: 0000000000000000FFFF00000100007F:AA5F 00000000000000000000000001000000:BE06 01 \
        00000000:00000000 00:00000000 00000000     0        0 37526585 1 0000000000000000 20 4 30 10 -1";
    let (inode, socket) = socket(sockets::internet(sockets::Internet::Tcp, 9, line));
    assert_eq!((inode, socket.state, socket.namespace), (37526585, Some("established"), 9));
    let Detail::Internet { local, remote, .. } = socket.detail else { panic!("not an internet socket") };
    if cfg!(target_endian = "little") {
        assert_eq!((local.0.to_string(), local.1), ("::ffff:127.0.0.1".into(), 0xaa5f));
        assert_eq!((remote.0.to_string(), remote.1), ("::1".into(), 0xbe06));
    }
}

#[test]
fn a_unix_socket_keeps_blanks_in_its_path() {
    let line = b"0000000000000000: 00000002 00000000 00010000 0001 01 37526563 /run/a  b ";
    let (inode, socket) = socket(sockets::unix(9, line));
    assert_eq!((inode, socket.state, socket.kind), (37526563, Some("listen"), Some("stream")));
    assert!(matches!(socket.detail, Detail::Unix { path, .. } if path == b"/run/a  b "));
}

/// vsock_diag_msg of sock_diag(7). A container cannot open such a socket.
#[test]
fn a_vsock_names_the_contexts_that_are_known() {
    let mut message = vec![40, 1, 10, 0];
    for n in [u32::MAX, 1024, 2, u32::MAX, 77, 0, 0] {
        message.extend(n.to_ne_bytes());
    }
    let (inode, socket) = socket(sockets::vsock(9, &message));
    assert_eq!((inode, socket.state, socket.kind), (77, Some("listen"), Some("stream")));
    let address = |column| cells::address(&socket, column);
    assert_eq!((address("VSOCK.LADDR"), address("VSOCK.RADDR")), ("*:1024".into(), "host:*".into()));
    assert_eq!((address("VSOCK.LPORT"), address("VSOCK.RCID")), ("1024".into(), "2".into()));
}

#[test]
fn a_link_holds_only_what_a_url_can() {
    assert_eq!(link(b"host", "/tmp/a \x1b[é".as_bytes()), "file://host/tmp/a%20%1B%5B%C3%A9");
}
