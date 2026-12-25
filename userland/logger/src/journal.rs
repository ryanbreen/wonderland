//! An entry for the journal of systemd, by its published Native Journal Protocol: one
//! datagram with NAME=VALUE on a line for each field. A value with a line end in it comes
//! after the name, a line end, and its length in eight bytes, the low one first.
use crate::failed;
use std::{
    io::{self, BufRead, Write},
    os::unix::net::UnixDatagram,
};

const SOCKET: &str = "/run/systemd/journal/socket";

type Field = (Vec<u8>, Vec<u8>);

/// Read NAME=VALUE lines up to an empty one. The lines of the message are one field.
fn read(input: impl BufRead) -> io::Result<Option<Vec<Field>>> {
    let mut fields: Vec<Field> = Vec::new();
    for line in input.split(b'\n') {
        let line = line?;
        let line = line.trim_ascii_end();
        if line.is_empty() {
            break;
        }
        let at = match line.iter().position(|&b| b == b'=') {
            None | Some(0) => return Ok(None),
            Some(at) => at,
        };
        let (name, value) = (&line[..at], &line[at + 1..]);
        match fields
            .iter_mut()
            .find(|(n, _)| n == b"MESSAGE" && n == name)
        {
            Some((_, message)) => {
                message.push(b'\n');
                message.extend_from_slice(value);
            }
            None => fields.push((name.to_vec(), value.to_vec())),
        }
    }
    Ok((!fields.is_empty()).then_some(fields))
}

fn encode(fields: &[Field]) -> Vec<u8> {
    let mut entry = Vec::new();
    for (name, value) in fields {
        entry.extend_from_slice(name);
        if value.contains(&b'\n') {
            entry.push(b'\n');
            entry.extend_from_slice(&(value.len() as u64).to_le_bytes());
        } else {
            entry.push(b'=');
        }
        entry.extend_from_slice(value);
        entry.push(b'\n');
    }
    entry
}

pub fn write(input: impl BufRead, act: bool, stderr: bool) -> io::Result<()> {
    let wrong = "journald entry could not be written";
    let mut fields = read(input)?.ok_or_else(|| failed(wrong))?;
    if stderr {
        let mut out = bu_sys::messages().lock();
        for (name, value) in &fields {
            out.write_all(&[&name[..], b"=", value, b"\n"].concat())?;
        }
    }
    if !fields.iter().any(|(name, _)| name == b"SYSLOG_IDENTIFIER") {
        fields.push((b"SYSLOG_IDENTIFIER".to_vec(), b"logger".to_vec()));
    }
    if !act {
        return Ok(());
    }
    let sent = UnixDatagram::unbound()?.send_to(&encode(&fields), SOCKET);
    sent.map(drop)
        .map_err(|e| failed(format!("{wrong}: {}", bu_diag::file_error(&e))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_of_several_lines_has_its_length() {
        let text = b"MESSAGE=one  \nMESSAGE=two\nCODE_LINE=66\nMESSAGE=\n\nMESSAGE=after\n";
        let fields = read(&text[..]).unwrap().unwrap();
        // The bytes that logger of util-linux 2.41.5 sends for these.
        let entry = b"MESSAGE\n\x08\0\0\0\0\0\0\0one\ntwo\n\nCODE_LINE=66\n";
        assert_eq!(encode(&fields), entry);
        for wrong in ["", "\nMESSAGE=x\n", "MESSAGE\n", "=x\n"] {
            assert!(read(wrong.as_bytes()).unwrap().is_none(), "{wrong:?}");
        }
    }
}
