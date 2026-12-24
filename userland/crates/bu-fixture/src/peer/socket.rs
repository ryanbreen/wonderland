//! A WebSocket server for curl's cases (RFC 6455). The path of the URL says what
//! it sends.
use super::mail::Link;
use bu_http::auth::{base64, unbase64};
use bu_mac::digest;
use std::io;

/// A frame of a server, with a length of one byte.
fn frame(first: u8, text: &[u8]) -> Vec<u8> {
    [&[first, text.len() as u8], text].concat()
}

pub(super) fn serve(link: &mut Link, id: &str) -> io::Result<()> {
    if super::mailbox::redirected(link, id, "ws://ann:pw@127.0.0.1:29476/log")? {
        return Ok(());
    }
    let mut key = Vec::new();
    let mut size = 0;
    let mut path = String::new();
    while let Some(line) = link.unnoted()? {
        let line = line.escape_ascii().to_string();
        let (name, value) = line.split_once(": ").unwrap_or((&line, ""));
        match &name.to_ascii_lowercase()[..] {
            "" if path.starts_with("h.test") => {
                link.note(line);
                // A proxy that makes a tunnel.
                link.say("HTTP/1.1 200 Go on\r\n\r\n")?;
                path.clear();
                continue;
            }
            "" => {
                link.note(line);
                break;
            }
            "content-length" => size = value.parse().unwrap_or(0),
            "sec-websocket-key" => {
                // Every one differs.
                let known = unbase64(value.as_bytes()).unwrap_or_default();
                key = value.into();
                link.note(format!("{name}: ({} bytes)", known.len()));
                continue;
            }
            _ if path.is_empty() => {
                let target = line.split(' ').nth(1).unwrap_or_default();
                path = target.trim_start_matches("ws://h.test").into();
            }
            _ => {}
        }
        link.note(line);
    }
    if size > 0 {
        link.body(size)?;
    }
    if path == "/refused" || path == "/moved" {
        let status = match &path[1..] {
            "moved" => "302 Found\r\nLocation: /text",
            _ => "404 Not Found",
        };
        link.say(&format!(
            "HTTP/1.1 {status}\r\nContent-Length: 3\r\n\r\nno\n"
        ))?;
        return link.line().map(drop);
    }
    key.extend(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let proof = base64(&digest("sha1", &[&key]));
    link.say(&format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\r\n",
        String::from_utf8_lossy(&proof)
    ))?;
    let hello = frame(0x81, b"hello\n");
    link.give(&match &path[..] {
        "/parts" => [
            &frame(1, b"one ")[..],
            &frame(0x89, b"ping"),
            &frame(0, b"message "),
            &frame(0x80, b"in parts\n"),
            // The length takes two bytes, and then eight.
            &[0x82, 126, 0, 200],
            &[b"a".repeat(199), b"\n".to_vec()].concat(),
            &[0x82, 127, 0, 0, 0, 0, 0, 0, 0, 2, 0, b'\n'],
        ]
        .concat(),
        "/close" => [
            &hello[..],
            &frame(0x8a, b"pong"),
            &frame(0x88, b"\x03\xe8bye"),
        ]
        .concat(),
        "/mask" => [&hello[..], &[0x81, 0x81, 1, 2, 3, 4, 5]].concat(),
        "/bits" => frame(0xc1, b"a"),
        "/kind" => frame(0x83, b"a"),
        "/alone" => frame(0x80, b"a"),
        "/again" => [frame(1, b"one "), frame(0x82, b"two")].concat(),
        "/ping" => frame(9, b"a"),
        "/large" => frame(0x89, &[b'a'; 126]),
        "/log" => {
            let log = link.told().join("\n") + "\n";
            let size = (log.len() as u16).to_be_bytes();
            [&[0x81, 126], &size[..], log.as_bytes()].concat()
        }
        _ => hello,
    })?;
    if path == "/parts" {
        // Two bytes, the mask, and the text.
        let answer = link.take(10)?;
        let text = answer[6..].iter().zip(&answer[2..6]).map(|(b, m)| b ^ m);
        let right = answer[..2] == [0x8a, 0x84] && text.eq(*b"ping");
        link.give(&frame(0x81, if right { b"thanks\n" } else { b"what?\n" }))?;
    }
    Ok(())
}
