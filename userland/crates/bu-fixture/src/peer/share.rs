//! A server of SMB 1 ([MS-CIFS]) for curl's cases. It reads the words of each
//! message where the specification has them, and nothing else about the client.
use super::mail::{Link, PASSWORD, USER};
use bu_mac::{digest, hex};
use bu_ntlm::{prove, Challenge, Login};
use std::io;

const NONCE: [u8; 8] = *b"\x01\x23\x45\x67\x89\xab\xcd\xef";
/// The most bytes of a file in one reply.
const PIECE: usize = 0x8000;
/// How long a header is, before the count of the words.
const HEAD: usize = 32;
/// Statuses of the old kind: a class, a zero, and a code.
const DENIED: [u8; 4] = [1, 0, 5, 0];
const MISSING: [u8; 4] = [1, 0, 2, 0];
const NO_SHARE: [u8; 4] = [2, 0, 6, 0];
const NO_LOGIN: [u8; 4] = [2, 0, 2, 0];
/// 2020-05-06 07:08:09 UTC, in tenths of microseconds since 1601.
const TIME: u64 = 132_332_224_890_000_000;

fn number(bytes: &[u8], at: usize, size: usize) -> io::Result<usize> {
    let bytes = bytes.get(at..at + size);
    super::check(bytes.is_some())?;
    let bytes = bytes.unwrap_or_default().iter().rev();
    Ok(bytes.fold(0, |all, byte| all << 8 | usize::from(*byte)))
}
/// The texts of a message, each of which ends with a zero.
fn texts(data: &[u8]) -> Vec<String> {
    let texts = data.split(|byte| *byte == 0);
    texts
        .map(|text| text.escape_ascii().to_string().replace("\\\\", "\\"))
        .collect()
}

/// The share and the file say what the server does. "told" has what the clients
/// said so far.
pub(super) fn smb(link: &mut Link, id: &str) -> io::Result<()> {
    let mut file = Vec::new();
    let (mut writes, mut name) = (false, String::new());
    loop {
        let size = number(
            &link.take(4)?.iter().rev().copied().collect::<Vec<_>>(),
            0,
            4,
        )?;
        let ask = link.take(size)?;
        super::check(ask.starts_with(b"\xffSMB") && ask.len() > HEAD + 2)?;
        let words = ask.get(HEAD + 1..HEAD + 1 + 2 * usize::from(ask[HEAD]));
        super::check(words.is_some())?;
        let words = words.unwrap_or_default();
        let data = &ask[HEAD + 1 + words.len()..];
        super::check(number(data, 0, 2)? == data.len() - 2)?;
        let data = &data[2..];
        let mut status = [0; 4];
        // What the reply has: its words, and what follows them.
        let (mut out, mut rest) = (Vec::new(), Vec::new());
        match ask[4] {
            0x72 => {
                super::check(data == b"\x02NT LM 0.12\0")?;
                if id.ends_with("-modern") {
                    out.extend([0xff; 2]);
                } else {
                    out.extend([0, 0, 3, 50, 0, 1, 0]);
                    out.extend(0x4100_u32.to_le_bytes());
                    out.extend([0; 8]);
                    out.extend(0xc048_u32.to_le_bytes());
                    out.extend([0; 10]);
                    out.push(8);
                    rest.extend(NONCE);
                    rest.extend(b"WG\0LAB\0");
                }
            }
            0x73 => {
                let (old, new) = (number(words, 14, 2)?, number(words, 16, 2)?);
                super::check(data.len() > old + new)?;
                let who = texts(&data[old + new..]);
                link.note(format!("login {} of {}", who[0], who[1]));
                let (flags, info) = (0, Vec::new());
                let nonce = NONCE;
                let challenge = Challenge { flags, nonce, info };
                let login = Login::new(USER.as_bytes(), PASSWORD.as_bytes());
                let proof = prove(&challenge, &login, [0; 8], 0).nt;
                if who[0] != USER || data[old..old + new] != proof {
                    status = NO_LOGIN;
                }
                out.extend([0xff, 0, 0, 0, 0, 0]);
                rest.extend(b"Unix\0lab\0WG\0");
            }
            0x75 => {
                let password = number(words, 6, 2)?;
                let share = texts(&data[password..]).swap_remove(0);
                link.note(format!("share {share}"));
                if !share.ends_with("\\pub") && !share.ends_with("\\my share") {
                    status = NO_SHARE;
                }
                out.extend([0xff, 0, 0, 0, 1, 0]);
                rest.extend(b"A:\0NTFS\0");
            }
            0xa2 => {
                name = texts(data).swap_remove(0);
                writes = number(words, 15, 4)? & 0x4000_0000 != 0;
                link.note(format!("{} {name}", if writes { "write" } else { "read" }));
                file = match &name[..] {
                    _ if writes => Vec::new(),
                    "large" => (0..40_000_u32).map(|at| (at % 251) as u8).collect(),
                    "told" => (link.told().join("\n") + "\n").into_bytes(),
                    "empty" | "folder" => Vec::new(),
                    "a.txt" | "in here\\a.txt" | "cut" | "short" => b"text in a file\n".to_vec(),
                    _ => {
                        status = MISSING;
                        Vec::new()
                    }
                };
                if name == "secret" {
                    status = DENIED;
                }
                let size = file.len() as u64;
                out.extend([0xff, 0, 0, 0, 0, 7, 0, 1, 0, 0, 0]);
                (0..4).for_each(|_| out.extend(TIME.to_le_bytes()));
                out.extend([0x80, 0, 0, 0]);
                out.extend(size.to_le_bytes());
                out.extend(size.to_le_bytes());
                out.extend([0; 5]);
            }
            0x2e => {
                super::check(number(words, 4, 2)? == 7)?;
                if name == "folder" {
                    status = [1, 0, 1, 0];
                }
                let at = number(words, 6, 4)?;
                let count = number(words, 10, 2)?.min(PIECE);
                let bytes = file.get(at..).unwrap_or_default();
                let mut bytes = &bytes[..bytes.len().min(count)];
                match &name[..] {
                    // Less than the size of the file says.
                    "short" => bytes = &bytes[..bytes.len().min(4 * usize::from(at == 0))],
                    "cut" => return link.give(b"\0\0\0\x40\xffSMB\x2e"),
                    _ => {}
                }
                let size = (bytes.len() as u16).to_le_bytes();
                out.extend([0xff, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0]);
                out.extend(size);
                out.extend([(HEAD + 1 + 24 + 2 + 1) as u8, 0]);
                out.extend([0; 10]);
                rest.push(0);
                rest.extend(bytes);
            }
            0x2f => {
                super::check(writes && number(words, 4, 2)? == 7)?;
                let (at, size) = (number(words, 6, 4)?, number(words, 20, 2)?);
                let from = number(words, 22, 2)?;
                let bytes = ask.get(from..from + size);
                super::check(at == file.len() && bytes.is_some())?;
                if name == "full" {
                    status = [3, 0, 39, 0];
                }
                file.extend(bytes.unwrap_or_default());
                out.extend([0xff, 0, 0, 0]);
                out.extend((size as u16).to_le_bytes());
                out.extend([0; 6]);
            }
            4 => {
                super::check(number(words, 0, 2)? == 7)?;
                if writes {
                    let (size, sum) = (file.len(), hex(&digest("md5", &[&file])));
                    link.note(format!("stored {size} bytes, {sum}"));
                }
            }
            0x71 => {}
            other => return Err(io::Error::other(format!("command {other}"))),
        }
        if status != [0; 4] {
            (out, rest) = Default::default();
        }
        let mut reply = [&b"\xffSMB"[..], &ask[4..5], &status, &[0x88, 1, 0]].concat();
        reply.resize(HEAD, 0);
        // The numbers of the share and of the user, which every later message has.
        reply[24] = 5;
        reply[28] = 6;
        super::check(matches!(ask[4], 0x72 | 0x73) || ask[28] == 6)?;
        super::check(matches!(ask[4], 0x72 | 0x73 | 0x75) || ask[24] == 5)?;
        reply.push((out.len() / 2) as u8);
        reply.extend(out);
        reply.extend((rest.len() as u16).to_le_bytes());
        reply.extend(rest);
        link.give(&(reply.len() as u32).to_be_bytes())?;
        link.give(&reply)?;
    }
}
