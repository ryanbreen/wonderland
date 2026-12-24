//! Servers of MQTT 3.1.1 and RTSP (RFC 2326) for curl's cases.
use super::{
    mail::{Link, PASSWORD, USER},
    mailbox::redirected,
};
use std::io;

/// A packet of MQTT: its first byte, and the rest without the length.
fn packet(link: &mut Link) -> io::Result<(u8, Vec<u8>)> {
    let kind = link.take(1)?[0];
    let mut size = 0;
    for place in 0..4 {
        let byte = link.take(1)?[0];
        size |= usize::from(byte & 0x7f) << (7 * place);
        if byte < 0x80 {
            break;
        }
    }
    Ok((kind, link.take(size)?))
}
/// Send one, whose length has as many bytes as it needs.
fn send(link: &mut Link, kind: u8, body: &[u8]) -> io::Result<()> {
    let mut all = vec![kind];
    let mut left = body.len();
    while left > 127 {
        all.push(left as u8 | 0x80);
        left >>= 7;
    }
    all.push(left as u8);
    all.extend(body);
    link.give(&all)
}
fn message(topic: &str, text: &[u8]) -> Vec<u8> {
    let size = (topic.len() as u16).to_be_bytes();
    [&size, topic.as_bytes(), text].concat()
}

/// The topic of a subscription says what the server does. A client that
/// subscribes to "told" gets what the clients before it said.
pub(super) fn mqtt(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "mqtt://127.0.0.1:29483/told")? {
        return Ok(());
    }
    let (kind, mut hello) = packet(link)?;
    // The name of the client is a random one.
    let start = b"\0\x04MQTT\x04";
    super::check(kind == 0x10 && hello.starts_with(start) && hello.len() >= 24)?;
    let name: Vec<u8> = hello.drain(12..24).collect();
    super::check(name.starts_with(b"curl") && name.iter().all(u8::is_ascii_alphanumeric))?;
    link.note(format!("CONNECT {}", hello.escape_ascii()));
    let guest = hello.len() == 12;
    let known = hello.ends_with(format!("\0\x03{USER}\0\x02{PASSWORD}").as_bytes());
    if !guest && !known {
        return send(link, 0x20, &[0, 5]);
    }
    send(link, 0x20, &[0, 0])?;
    let (kind, body) = packet(link)?;
    if kind == 0x30 {
        link.note(format!("PUBLISH {}", body.escape_ascii()));
        let (kind, rest) = packet(link)?;
        return super::check(kind == 0xe0 && rest.is_empty());
    }
    super::check(kind == 0x82 && body.len() > 5)?;
    link.note(format!("SUBSCRIBE {}", body.escape_ascii()));
    let topic = String::from_utf8_lossy(&body[4..body.len() - 1]).into_owned();
    let answer: &[u8] = if topic == "no" {
        &[0, 1, 0x80]
    } else {
        &[0, 1, 0]
    };
    send(link, 0x90, answer)?;
    match &topic[..] {
        "cut" => return link.give(b"\x30\x10\0\x03cut12"),
        "gone" => return Ok(()),
        "large" => {
            let text = vec![b'x'; 20_000];
            send(link, 0x30, &message("large", &text))?;
        }
        "told" => {
            let told = link.told().join("\n") + "\n";
            send(link, 0x30, &message("told", told.as_bytes()))?;
        }
        _ => {
            send(link, 0x30, &message(&topic, b"one\n"))?;
            send(link, 0x31, &message("other", b"\0two\n"))?;
        }
    }
    send(link, 0xe0, &[])
}

/// The name of the client says what the server does, as the request has no path.
/// The reply tells the request, a line for a field.
pub(super) fn rtsp(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "rtsp://127.0.0.1:29484/film")? {
        return Ok(());
    }
    loop {
        let mut fields = Vec::new();
        while let Some(line) = link.unnoted()?.filter(|line| !line.is_empty()) {
            fields.push(line.escape_ascii().to_string());
        }
        let field = |name: &str| fields.iter().find_map(|line| line.strip_prefix(name));
        let Some(number) = field("CSeq: ") else {
            return Ok(());
        };
        let number = number.to_string();
        link.note(number.clone());
        let does = field("User-Agent: ").unwrap_or_default().to_string();
        let login = field("Authorization: ").is_some();
        let told: String = fields
            .iter()
            .map(|line| format!("X-Got: {line}\r\n"))
            .collect();
        let head = |status: &str| format!("RTSP/1.0 {status}\r\nCSeq: {number}\r\n{told}");
        match &does[..] {
            "ask" if !login => {
                let ask = "WWW-Authenticate: Digest realm=\"r\", nonce=\"n\"\r\n\r\n";
                link.say(&(head("401 Who?") + ask))?;
                continue;
            }
            // Media can come before a reply.
            "media" => {
                link.give(b"$\0\0\x04ab\r\n")?;
                link.say(&(head("100 Wait") + "\r\n"))?;
            }
            "other" => return link.say("RTSP/1.0 200 OK\r\nCSeq: 7\r\n\r\n"),
            "none" => return link.say("RTSP/1.0 200 OK\r\n\r\n"),
            "word" => return link.say("RTSP/1.0 200 OK\r\nCSeq: x\r\n\r\n"),
            "later" => return link.say("RTSP/2.0 200 OK\r\nCSeq: 1\r\n\r\n"),
            "mute" => return Ok(()),
            _ => {}
        }
        let status = match &does[..] {
            "missing" => "404 Not Found",
            _ => "200 OK",
        };
        let head = head(status);
        let body = "v=0\r\ns=film\r\n";
        let size = body.len();
        let kind = "Content-Type: application/sdp";
        // The reference ends a connection after a body.
        return link.say(&format!(
            "{head}{kind}\r\nContent-Length: {size}\r\n\r\n{body}"
        ));
    }
}
