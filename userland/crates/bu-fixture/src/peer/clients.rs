//! Loopback peers for the network client suites' daily and failing cases.
use super::{check, TIME};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
};

/// The end of the question name and the question type. The type and
/// class (four bytes) must follow the name, since callers echo both.
fn question(q: &[u8]) -> io::Result<(usize, u16)> {
    let mut end = 12;
    loop {
        let len = *q.get(end).ok_or_else(|| io::Error::other("short query"))?;
        end += 1;
        if len == 0 {
            break;
        }
        end += len as usize;
    }
    let ty = q
        .get(end..end + 4)
        .ok_or_else(|| io::Error::other("short query"))?;
    Ok((end, u16::from_be_bytes([ty[0], ty[1]])))
}

/// dig +trace: the root query asks for recursion and gets one NS record
/// whose name is the loopback address, with no glue, so the client
/// resolves it without the system resolver. The second query goes to that
/// server without recursion and gets an authoritative MX answer.
pub(super) fn trace(s: UdpSocket) -> io::Result<()> {
    s.set_read_timeout(Some(TIME))?;
    let mut packet = [0; 4096];
    let steps: [(&[u8], u16, bool); 2] = [(b"\0", 2, true), (b"\x04test\0", 15, false)];
    for (name, ty, recursive) in steps {
        let (n, client) = s.recv_from(&mut packet)?;
        let q = &packet[..n];
        let (end, kind) = question(q)?;
        check(&q[12..end] == name && kind == ty && (q[2] & 1 == 1) == recursive)?;
        let mut a = q[..end + 4].to_vec();
        if recursive {
            a[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
            a.extend([192, 12, 0, 2, 0, 1, 0, 0, 0, 60, 0, 11]);
            a.extend(b"\x03127\x010\x010\x011\0");
        } else {
            a[2..12].copy_from_slice(&[0x84, 0x00, 0, 1, 0, 1, 0, 0, 0, 0]);
            a.extend([192, 12, 0, 15, 0, 1, 0, 0, 0, 60, 0, 3, 0, 5, 0]);
        }
        s.send_to(&a, client)?;
    }
    Ok(())
}

/// nc -z: accept the probe and close.
pub(super) fn probe(stream: TcpStream) -> io::Result<()> {
    drop(stream);
    Ok(())
}

/// telnet end-of-input: say nothing and read until the client closes,
/// which it must do without sending anything.
pub(super) fn telnet_silent(stream: TcpStream) -> io::Result<()> {
    let mut data = Vec::new();
    stream.take(1024).read_to_end(&mut data)?;
    check(data.is_empty())
}

/// telnet hangup: one line, then, once the client sends a line of its own
/// (after the case has seen the terminal in session mode), the server closes
/// its side first.
pub(super) fn telnet_hangup(mut stream: TcpStream) -> io::Result<()> {
    stream.write_all(b"welcome\r\n")?;
    let mut byte = [0];
    let mut seen = 0;
    while seen < 1024 {
        check(stream.read(&mut byte)? == 1)?;
        seen += 1;
        if matches!(byte[0], b'\r' | b'\n') {
            break;
        }
    }
    stream.shutdown(Shutdown::Write)?;
    io::copy(&mut stream.take(1024), &mut io::sink()).map(drop)
}

/// telnet options: ask the client for all that it can do, and then show it what it said, so that
/// its screen holds the exchange. What it says about encryption (option 38) stays out of that.
pub(super) fn telnet_options(mut stream: TcpStream) -> io::Result<()> {
    const QUESTIONS: &[&[u8]] = &[
        // DO type, speed, size, variables, flow, echo, and an option that nobody has.
        b"\xff\xfd\x18\xff\xfd\x20\xff\xfd\x1f\xff\xfd\x27\xff\xfd\x21\xff\xfd\x01\xff\xfd\x63",
        // WILL binary, status, and that option, and then no binary after all.
        b"\xff\xfb\x00\xff\xfb\x05\xff\xfb\x63\xff\xfc\x00",
        // Send the type, the speed, and all variables.
        b"\xff\xfa\x18\x01\xff\xf0\xff\xfa\x20\x01\xff\xf0\xff\xfa\x27\x01\xff\xf0",
        // Send three variables: one the client has, one it keeps to itself, and one it has not.
        b"\xff\xfa\x27\x01\x00USER\x00HOME\x03NONE\xff\xf0",
        // Linemode, with lines and signals, a new key for the interruption, and a mark at the end.
        b"\xff\xfd\x22\xff\xfa\x22\x01\x03\xff\xf0\xff\xfa\x22\x03\x03\x62\x18\xff\xf0\xff\xfd\x06",
    ];
    stream.write_all(&QUESTIONS.concat())?;
    let mut data = Vec::new();
    let mut bytes = [0; 512];
    while !data.ends_with(&[255, 251, 6]) {
        let count = stream.read(&mut bytes)?;
        check(count > 0 && data.len() < 4096)?;
        data.extend(&bytes[..count]);
    }
    let (mut words, mut at) = (Vec::new(), 0);
    while at < data.len() {
        check(data[at] == 255)?;
        let end = if data[at + 1] == 250 {
            let rest = &data[at..];
            let end = rest.windows(2).position(|two| two == [255, 240]);
            at + end.ok_or_else(|| io::Error::other("no end"))? + 2
        } else {
            at + 3
        };
        if data[at + 2] != 38 {
            let word = data[at + 1..end].iter().map(|byte| format!("{byte:02x}"));
            words.push(word.collect::<String>());
        }
        at = end;
    }
    let mut width = 0;
    for word in words {
        let space = if width + word.len() > 77 { "\r\n" } else { " " };
        width = if space == " " { width } else { 0 } + word.len() + 1;
        write!(stream, "{space}{word}")?;
    }
    stream.write_all(b"\r\nready\r\n")?;
    let mut line = Vec::new();
    while !line.ends_with(b"\n") {
        let count = stream.read(&mut bytes)?;
        check(count > 0 && line.len() < 1024)?;
        line.extend(&bytes[..count]);
    }
    let line: String = line.iter().map(|byte| format!("{byte:02x}")).collect();
    write!(stream, "{line}\r\n")
}

/// tftp missing: refuse a netascii read of `gone` with error 1, from a new
/// transfer ID as RFC 1350 section 4 has it. The message is not UTF-8.
pub(super) fn tftp_missing(q: &[u8], client: SocketAddr) -> io::Result<()> {
    check(q == b"\0\x01gone\0netascii\0")?;
    let tid = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    tid.send_to(b"\0\x05\0\x01File \xffnot found\0", client)?;
    Ok(())
}

/// wget --spider -S: a HEAD request for an existing plain file.
pub(super) fn spider(stream: TcpStream, _listener: TcpListener) -> io::Result<()> {
    let mut stream = stream;
    super::download::fields(&stream, b"HEAD", b"/here")?;
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n")
}

#[cfg(test)]
mod tests {
    use super::question;

    #[test]
    fn question_needs_its_type_and_class() {
        let mut q = vec![0; 12];
        q.extend([4, b't', b'e', b's', b't', 0, 0, 15]);
        assert!(question(&q).is_err(), "class missing");
        q.push(0);
        assert!(question(&q).is_err(), "class truncated");
        q.push(1);
        assert_eq!(question(&q).unwrap(), (18, 15));
    }
}
