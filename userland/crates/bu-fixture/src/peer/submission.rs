//! Scripted loopback peers shared by capture, replay, and the guest.
use super::{check, TIME};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
};

/// Say what came in place of what was due. An empty text is the end of the connection.
fn expect(ok: bool, due: &str, got: &[u8]) -> io::Result<()> {
    if ok {
        return Ok(());
    }
    let got = got.escape_ascii();
    Err(io::Error::other(format!(
        "loopback exchange mismatch: {due} was due, and \"{got}\" came"
    )))
}

fn read(input: &mut BufReader<TcpStream>) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    input.take(4096).read_until(b'\n', &mut line)?;
    expect(line.ends_with(b"\r\n"), "a whole line", &line)?;
    line.truncate(line.len() - 2);
    Ok(line)
}

pub(super) fn ftp(stream: TcpStream, port: u16) -> io::Result<()> {
    let mut input = BufReader::new(stream);
    input.get_mut().write_all(b"220 Ready\r\n")?;
    let files: [(&[u8], &[u8]); 6] = [
        (b"RETR raw", b"\xff\r\n\0"),
        (b"STOR copy", b"\xff\r\n\0"),
        (b"LIST", b"raw\r\n"),
        (b"NLST *.dat", b"a.dat\r\nb.dat\r\n"),
        (b"RETR a.dat", b"a"),
        (b"RETR b.dat", b"b"),
    ];
    let mut data = None;
    let mut count = 0;
    let mut binary = false;
    let mut cwd = false;
    let mut login = false;
    loop {
        let cmd = read(&mut input)?;
        let out = input.get_mut();
        match cmd.as_slice() {
            b"USER sample" => {
                login = true;
                out.write_all(b"230 Welcome\r\n")?;
            }
            b"SYST" => out.write_all(b"215 OTHER\r\n")?,
            b"CWD files" if login => {
                cwd = true;
                out.write_all(b"250 Changed\r\n")?;
            }
            b"CWD archive" if port == 29364 => {
                cwd = true;
                out.write_all(b"250 Changed\r\n")?;
            }
            b"TYPE I" | b"TYPE A" => {
                binary = cmd == b"TYPE I";
                out.write_all(b"200 OK\r\n")?;
            }
            b"PASV" | b"EPSV" if cwd && count < 6 => {
                let p = 29369 + count as u16;
                data = Some(TcpListener::bind((Ipv4Addr::LOCALHOST, p))?);
                if cmd == b"EPSV" {
                    write!(out, "229 Passive (|||{p}|)\r\n")?;
                } else {
                    let ip = Ipv4Addr::LOCALHOST.to_string().replace('.', ",");
                    write!(out, "227 Passive ({ip},{},{})\r\n", p / 256, p % 256)?;
                }
            }
            b"QUIT" => {
                check(match port {
                    29363 => count == 6,
                    29364 => cwd,
                    _ => true,
                })?;
                return out.write_all(b"221 Goodbye\r\n");
            }
            _ => {
                let &(expected, bytes) = files
                    .get(count)
                    .ok_or_else(|| io::Error::other("extra transfer"))?;
                if cmd != expected {
                    return Err(io::Error::other(format!("unexpected FTP command {cmd:?}")));
                }
                check(binary == matches!(&cmd[..4], b"RETR" | b"STOR"))?;
                let listener = data
                    .take()
                    .ok_or_else(|| io::Error::other("passive mode required"))?;
                listener.set_nonblocking(true)?;
                let (mut socket, _) = listener.accept()?;
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(TIME))?;
                socket.set_write_timeout(Some(TIME))?;
                out.write_all(b"150 Start\r\n")?;
                if cmd.starts_with(b"STOR") {
                    let mut payload = Vec::new();
                    socket.take(1024).read_to_end(&mut payload)?;
                    check(payload == bytes)?;
                } else {
                    socket.write_all(bytes)?;
                    drop(socket);
                }
                count += 1;
                out.write_all(b"226 Done\r\n")?;
            }
        }
    }
}

/// ftp remove and remove-verbose: SIZE and DELE of a file that exists, one
/// that does not, and a name that is not UTF-8, whose refusal is not either.
pub(super) fn ftp_remove(stream: TcpStream) -> io::Result<()> {
    let mut input = BufReader::new(stream);
    input.get_mut().write_all(b"220 Ready\r\n")?;
    let script: [(&[u8], &[u8]); 5] = [
        (b"SIZE kept", b"213 5\r\n"),
        (b"SIZE gone", b"550 No such file.\r\n"),
        (b"DELE kept", b"250 Deleted.\r\n"),
        (b"DELE caf\xe9", b"550 No caf\xe9 here.\r\n"),
        (b"DELE gone", b"550 No such file.\r\n"),
    ];
    let mut step = 0;
    loop {
        let cmd = read(&mut input)?;
        let out = input.get_mut();
        match cmd.as_slice() {
            b"USER sample" => out.write_all(b"230 Welcome\r\n")?,
            b"SYST" => out.write_all(b"215 OTHER\r\n")?,
            b"QUIT" => {
                check(step == script.len())?;
                return out.write_all(b"221 Goodbye\r\n");
            }
            _ => {
                let &(expected, reply) = script
                    .get(step)
                    .ok_or_else(|| io::Error::other("extra FTP command"))?;
                if cmd != expected {
                    return Err(io::Error::other(format!("unexpected FTP command {cmd:?}")));
                }
                step += 1;
                out.write_all(reply)?;
            }
        }
    }
}

pub(super) fn smtp(stream: TcpStream, port: u16) -> io::Result<()> {
    let mut input = BufReader::new(stream);
    input.get_mut().write_all(b"220 ready\r\n")?;
    let hello = read(&mut input)?;
    expect(
        hello.starts_with(b"EHLO ") || hello.starts_with(b"HELO "),
        "EHLO",
        &hello,
    )?;
    input.get_mut().write_all(b"250-accepted\r\n250 OK\r\n")?;
    let from = "MAIL FROM:<return@example.invalid>";
    let line = read(&mut input)?;
    expect(line.eq_ignore_ascii_case(from.as_bytes()), from, &line)?;
    let mut recipients = Vec::new();
    loop {
        input.get_mut().write_all(b"250 OK\r\n")?;
        let cmd = read(&mut input)?.to_ascii_lowercase();
        if cmd == b"data" {
            break;
        }
        expect(recipients.len() < 3, "DATA", &cmd)?;
        recipients.push(cmd);
    }
    recipients.sort();
    let mut expected = vec![b"rcpt to:<one@example.invalid>".to_vec()];
    if port == 29366 {
        expected.insert(0, b"rcpt to:<hidden@example.invalid>".to_vec());
        expected.push(b"rcpt to:<two@example.invalid>".to_vec());
    }
    let same = recipients == expected;
    let (expected, recipients) = (expected.join(&b", "[..]), recipients.join(&b", "[..]));
    expect(same, &String::from_utf8_lossy(&expected), &recipients)?;
    input.get_mut().write_all(b"354 Continue\r\n")?;
    let mut subject = false;
    for _ in 0..64 {
        let header = read(&mut input)?;
        if header.is_empty() {
            break;
        }
        expect(
            !header.to_ascii_lowercase().starts_with(b"bcc:")
                && !header.windows(7).any(|s| s == b"hidden@"),
            "a header without the hidden recipient",
            &header,
        )?;
        subject |= header == b"Subject: test";
    }
    expect(subject, "Subject: test", b"a header without it")?;
    let mut line = |due: &str| {
        let line = read(&mut input)?;
        expect(line == due.as_bytes(), due, &line)
    };
    line("..text")?;
    if port != 29368 {
        line("..")?;
        line("after")?;
    }
    line(".")?;
    input.get_mut().write_all(b"250 Accepted\r\n")?;
    let quit = read(&mut input)?;
    expect(quit == b"QUIT", "QUIT", &quit)?;
    input.get_mut().write_all(b"221 Bye\r\n")
}

/// sendmail cron and cron-quiet: a relay that takes one recipient and refuses the
/// other. The first must still get the message, and only then does the sender get
/// a report, which names the other and what the relay said.
pub(super) fn smtp_refusal(stream: TcpStream, report: bool) -> io::Result<()> {
    let mut input = BufReader::new(stream);
    input.get_mut().write_all(b"220 ready\r\n")?;
    let mut messages = Vec::new();
    let mut envelope = Vec::new();
    loop {
        let cmd = read(&mut input)?.to_ascii_lowercase();
        let mut reply: &[u8] = b"250 OK\r\n";
        match cmd.as_slice() {
            b"quit" => {
                input.get_mut().write_all(b"221 Bye\r\n")?;
                break;
            }
            b"rset" => envelope.clear(),
            b"rcpt to:<gone@example.invalid>" => reply = b"550 5.1.1 No such user\r\n",
            b"data" => {
                input.get_mut().write_all(b"354 Continue\r\n")?;
                let mut text = Vec::new();
                for _ in 0..256 {
                    let line = read(&mut input)?;
                    if line == b"." {
                        break;
                    }
                    text.extend_from_slice(&line);
                    text.push(b'\n');
                }
                messages.push((std::mem::take(&mut envelope), text));
            }
            _ if cmd.starts_with(b"ehlo ") => {}
            _ => {
                envelope.extend_from_slice(&cmd);
                envelope.push(b'\n');
            }
        }
        input.get_mut().write_all(reply)?;
    }
    let has = |text: &[u8], part: &[u8]| text.windows(part.len()).any(|w| w == part);
    let all = messages
        .iter()
        .map(|(envelope, text)| [&envelope[..], text].concat());
    let all = all.collect::<Vec<_>>().join(&b"\n"[..]);
    let due = if report {
        "the message and a report"
    } else {
        "one message"
    };
    expect(messages.len() == 1 + usize::from(report), due, &all)?;
    let (envelope, text) = &messages[0];
    expect(
        envelope == b"mail from:<return@example.invalid>\nrcpt to:<one@example.invalid>\n"
            && has(text, b"Subject: Cron\n")
            && has(text, b"\nDate: ") | text.starts_with(b"Date: ")
            && has(text, b"\noutput\n..\nafter\n"),
        "the message for the first recipient",
        &all,
    )?;
    if let Some((envelope, text)) = messages.get(1) {
        expect(
            envelope == b"mail from:<>\nrcpt to:<return@example.invalid>\n"
                && has(text, b"\nAuto-Submitted: auto-")
                && has(text, b"gone@example.invalid\n")
                && has(text, b"550 5.1.1 No such user\n")
                && has(text, b"\nSubject: Cron\n"),
            "a report about the second recipient",
            &all,
        )?;
    }
    Ok(())
}
