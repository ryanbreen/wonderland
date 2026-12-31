//! What a server sends, damaged, to each parser of it.
use super::{
    cipher::Cipher,
    fixture::{inside, known_key, line, serve, Node, Site},
    host::{self, Kind},
    kex::Lists,
    scp, sftp,
    transport::Transport,
    wire::Put,
    Key, Line, Login, Offer, Stream, Unproven,
};
use bu_damage::run;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    thread,
};

/// What comes from a server, whatever the client says.
pub(crate) struct Script<'a>(pub &'a [u8]);
impl Read for Script<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Write for Script<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Stream for Script<'_> {
    fn read_now(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.read(out)
    }
    fn write_now(&mut self, data: &[u8]) -> io::Result<usize> {
        self.write(data)
    }
    fn either(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// A stream that keeps what came.
pub(crate) struct Kept<'a>(pub Line, pub &'a mut Vec<u8>);
impl Read for Kept<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = self.0.read(out)?;
        self.1.extend(&out[..count]);
        Ok(count)
    }
}
impl Write for Kept<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Stream for Kept<'_> {
    fn read_now(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = self.0.read_now(out)?;
        self.1.extend(&out[..count]);
        Ok(count)
    }
    fn write_now(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write_now(data)
    }
    fn either(&mut self) -> io::Result<()> {
        self.0.either()
    }
}

/// The messages of packets without keys, each with its size before it.
pub(crate) fn parts(mut packets: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((head, rest)) = packets.split_first_chunk::<4>() {
        let size = u32::from_be_bytes(*head) as usize;
        let (packet, rest) = rest.split_at(size);
        let message = &packet[1..size - usize::from(packet[0])];
        out.extend((message.len() as u16).to_be_bytes());
        out.extend(message);
        packets = rest;
    }
    out
}
/// The packets for such messages.
pub(crate) fn packets(mut parts: &[u8]) -> Vec<u8> {
    let (mut out, mut cipher) = (Vec::new(), Cipher::plain());
    while let Some((head, rest)) = parts.split_first_chunk::<2>() {
        let size = usize::from(u16::from_be_bytes(*head)).min(rest.len());
        let (message, rest) = rest.split_at(size);
        if cipher.seal(message, &mut out).is_err() {
            break;
        }
        parts = rest;
    }
    out
}

fn list<S: Stream>(stream: S) -> std::result::Result<(), sftp::Error> {
    let mut login = Login::new(Transport::new(stream, Offer::default()));
    login.begin(b"user")?;
    login.password(b"wrong")?;
    login.interactive(&mut |_| b"secret".to_vec())?;
    let Some(session) = login.enter() else {
        return Ok(());
    };
    let mut sftp = sftp::Sftp::new(session)?;
    sftp.real(b".")?;
    let dir = sftp.open_dir(b"/home/user")?;
    while !sftp.entries(&dir)?.is_empty() {}
    sftp.close(dir)?;
    let _ = (sftp.stat(b"b", true)?, sftp.read_link(b"b"));
    let _ = sftp.space(b"/");
    let (mut file, _) = sftp.look(b"a", 0)?;
    file.choose(2, Some(9))?;
    while !file.piece()?.is_empty() {}
    file.close()?;
    let (mut file, _) = sftp.look(b"a", 0)?;
    while !file.piece()?.is_empty() {}
    file.close()?;
    sftp.bye();
    Ok(())
}
fn copy<S: Stream>(stream: S) -> std::result::Result<(), scp::Failed> {
    let mut login = Login::new(Transport::new(stream, Offer::default()));
    login.begin(b"user")?;
    login.password(b"secret")?;
    let Some(mut session) = login.enter() else {
        return Ok(());
    };
    let mut file = scp::download(&mut session, b"a")?;
    while !file.piece()?.is_empty() {}
    file.close()?;
    let mut file = scp::upload(&mut session, b"c", 0o644, 3)?;
    file.write(b"abc")?;
    file.close()?;
    scp::download(&mut session, b"none").map(|_| ())
}

fn site() -> Site {
    let site = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    site.put(b"home/user/a", Node::File(b"hello there\n".to_vec()), 0o644);
    site.put(b"home/user/b", Node::Link(b"a".to_vec()), 0o777);
    site
}
/// What the server of the fixture sends in the clear while a client does this.
fn sent(client: impl FnOnce(Kept)) -> Vec<u8> {
    let (own, theirs) = UnixStream::pair().unwrap();
    let own = line(own);
    let mut all = Vec::new();
    let server = thread::spawn(move || {
        let mut line = Transport::new(line(theirs), Offer::default());
        line.serves = true;
        let _ = inside(line, &site());
    });
    client(Kept(own, &mut all));
    server.join().unwrap();
    parts(&all)
}

#[test]
fn damaged_sessions() {
    let good = [sent(|stream| list(stream).unwrap())];
    run("SFTP", 2000, 2 << 20, &good, |bytes| {
        let _ = list(Script(&packets(bytes)));
    });
    let good = [sent(|stream| assert!(copy(stream).is_err()))];
    run("SCP", 2000, 2 << 20, &good, |bytes| {
        let _ = copy(Script(&packets(bytes)));
    });
}

#[test]
fn damaged_exchanges() {
    let offer = || Offer {
        hosts: vec![Kind::Ed25519],
        exchanges: vec!["curve25519-sha256"],
        ..Offer::default()
    };
    let recorded = |offer: Offer| {
        let mut all = Vec::new();
        let (own, theirs) = UnixStream::pair().unwrap();
        let own = line(own);
        let server = thread::spawn(move || serve(theirs, &site()));
        drop(Unproven::open(Kept(own, &mut all), offer).unwrap());
        let _ = server.join();
        all
    };
    let all = recorded(offer());
    run("SSH exchanges", 150, 2 << 20, &[all.clone()], |bytes| {
        let _ = Unproven::open(Script(bytes), offer());
    });
    let grouped = || Offer {
        exchanges: vec!["diffie-hellman-group-exchange-sha256"],
        ..offer()
    };
    let good = [recorded(grouped())];
    run("SSH groups", 30, 2 << 20, &good, |bytes| {
        let _ = Unproven::open(Script(bytes), grouped());
    });
    // The bytes that do not depend on keys, message by message.
    let start = all.iter().position(|b| *b == b'\n').unwrap() + 1;
    let (name, rest) = all.split_at(start);
    let size = 4 + u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
    let next = size + 4 + u32::from_be_bytes(rest[size..size + 4].try_into().unwrap()) as usize;
    let good = [parts(&rest[..next])];
    run("SSH messages", 200, 2 << 20, &good, |bytes| {
        let _ = Unproven::open(Script(&[name, &packets(bytes)].concat()), offer());
        let _ = Lists::read(bytes);
    });
}

#[test]
fn damaged_keys_of_hosts() {
    let text = include_str!("../tests/data/keys.txt");
    let own = |nth: usize| {
        let part = text.split("-----BEGIN").nth(nth + 1).unwrap();
        Key::read(format!("-----BEGIN{part}").as_bytes(), None).unwrap()
    };
    for (key, algorithm, count) in [
        (own(0), "ssh-ed25519", 200),
        (own(1), "ecdsa-sha2-nistp256", 400),
        (own(2), "rsa-sha2-512", 400),
    ] {
        // The size of the key goes before it and the signature.
        let mut good = Vec::new();
        good.string(key.public());
        good.extend(key.sign(algorithm, b"text").unwrap());
        run("SSH keys", count, 1 << 18, &[good], |bytes| {
            let mut fields = super::wire::Fields(bytes);
            let checked = fields
                .string()
                .and_then(|key| host::check(key, algorithm.as_bytes(), b"text", fields.0));
            let _ = checked;
        });
    }
}
