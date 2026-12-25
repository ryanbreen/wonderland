//! The server's side of the Network Virtual Terminal (RFC 854, 855, 857, and 858). The
//! client's side is in the program telnet.
#![forbid(unsafe_code)]
pub mod server;
const IAC: u8 = 255;
const DO: u8 = 253;
const DONT: u8 = 254;
const WILL: u8 = 251;
const WONT: u8 = 252;
#[derive(Default)]
enum State {
    #[default]
    Text,
    Command,
    Option(u8),
    Sub,
    SubCommand,
}
fn quote(out: &mut Vec<u8>, b: u8) {
    out.push(b);
    if b == IAC {
        out.push(b)
    }
}
fn suboption(out: &mut Vec<u8>, code: u8, bytes: &[u8]) {
    out.extend([IAC, 250, code]);
    for &b in bytes {
        quote(out, b)
    }
    out.extend([IAC, 240])
}
