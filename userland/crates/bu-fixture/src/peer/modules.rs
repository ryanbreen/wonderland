//! The daemon of rsync's cases that go over TCP, and the web proxy ahead of it. Both only tell lists of modules.
use super::check;
use std::{
    io::{self, BufRead, BufReader, Write},
    net::TcpStream,
};

pub(super) const DAEMON: u16 = 29496;
/// The same over IPv6.
pub(super) const SIX: u16 = 29497;
/// Proxies: one that lets anyone through, one that wants a name and a password, and one that refuses.
pub(super) const PROXY: u16 = 29498;
pub(super) const LOGIN: u16 = 29499;
pub(super) const REFUSES: u16 = 29500;

pub(super) fn serve(stream: &TcpStream, port: u16) -> io::Result<()> {
    let mut from = BufReader::new(stream);
    let mut line = |wanted: &str| {
        let mut line = String::new();
        from.read_line(&mut line)?;
        check(line == wanted)
    };
    let mut to = stream;
    if port >= PROXY {
        let place = if port == PROXY { 9000 } else { 873 };
        line(&format!("CONNECT there.example:{place} HTTP/1.0\r\n"))?;
        if port == LOGIN {
            line("Proxy-Authorization: Basic bWU6ZmlzaCBhbmQgY2hpcHM=\r\n")?;
        }
        line("\r\n")?;
        if port == REFUSES {
            return to.write_all(b"HTTP/1.0 403 Not from here\r\nServer: a proxy\r\n\r\n");
        }
        to.write_all(b"HTTP/1.1 200 Go on\r\nServer: a proxy\r\n\r\n")?;
    }
    let greeting = "@RSYNCD: 32.0 sha512 sha256 sha1 md5 md4\n";
    to.write_all(greeting.as_bytes())?;
    line(greeting)?;
    line("\n")?;
    to.write_all(b"Welcome.\n\nbox            \tFiles for all\n@RSYNCD: EXIT\n")
}
