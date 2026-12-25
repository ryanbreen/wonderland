//! What the user can watch: the options, and the bytes on both sides.
use crate::{environ, keys, options::*};
use std::{
    fs::File,
    io::{self, Write},
};

/// The other options have other names on both lists.
fn sub_name(code: u8) -> Option<&'static str> {
    Some(match code {
        TYPE => "TERMINAL-TYPE",
        SPEED => "TERMINAL-SPEED",
        FLOW => "TOGGLE-FLOW-CONTROL",
        SIZE => "NAWS",
        LINEMODE => "LINEMODE",
        STATUS => "STATUS",
        DISPLAY => "X-DISPLAY-LOCATION",
        ENVIRON => "NEW-ENVIRON",
        AUTH => "AUTHENTICATION",
        _ => return None,
    })
}

pub fn printable(text: &[u8]) -> String {
    let one = |&byte: &u8| match byte {
        b' '..=b'~' => char::from(byte).to_string(),
        _ => format!("\\{byte:o}"),
    };
    text.iter().map(one).collect()
}

fn numbers(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!(" {byte}")).collect()
}

/// The names of the bits of the mode of linemode, from the first.
const MODE: [&str; 5] = ["EDIT", "TRAPSIG", "ACK", "SOFT_TAB", "LIT_ECHO"];

/// The bytes between SB and SE in words.
pub fn describe(bytes: &[u8]) -> String {
    let Some((&code, rest)) = bytes.split_first() else {
        return " (empty)".into();
    };
    let Some(name) = sub_name(code) else {
        return format!(" {code} (unknown){}", numbers(rest));
    };
    let text = |kind: &str, text: &[u8]| format!(" {kind} \"{}\"", printable(text));
    let rest = match (code, rest) {
        (SIZE, &[a, b, c, d]) => {
            let (width, height) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
            format!(" {a} {b} ({width}) {c} {d} ({height})")
        }
        (FLOW, &[command]) => match command {
            0 => " OFF".into(),
            1 => " ON".into(),
            2 => " RESTART-ANY".into(),
            3 => " RESTART-XON".into(),
            _ => format!(" {command} (unknown)"),
        },
        (LINEMODE, &[1, mode, ..]) => {
            let bits = MODE
                .iter()
                .enumerate()
                .filter(|(at, _)| mode >> at & 1 != 0);
            let bits: Vec<_> = bits.map(|(_, name)| *name).collect();
            format!(
                " MODE {}",
                if bits.is_empty() {
                    "0".into()
                } else {
                    bits.join("|")
                }
            )
        }
        (LINEMODE, [3, keys @ ..]) => {
            " SLC".to_string() + &keys.chunks_exact(3).map(keys::describe).collect::<String>()
        }
        (LINEMODE, &[command @ WILL..=DONT, 2, ref mask @ ..]) => {
            format!(" {} Forward Mask{}", command_name(command), numbers(mask))
        }
        (STATUS, [0, list @ ..]) => " IS".to_string() + &status(list),
        (ENVIRON, [kind @ 0..=2, list @ ..]) => {
            format!(
                " {}{}",
                ["IS", "SEND", "INFO"][usize::from(*kind)],
                environ::describe(list)
            )
        }
        (AUTH, [kind @ 0..=1, list @ ..]) => {
            let pair = |pair: &[u8]| {
                let kind = match pair[0] {
                    0 => "NULL".into(),
                    2 => "KERBEROS_V5".into(),
                    kind => kind.to_string(),
                };
                let way = pair.get(1).copied().unwrap_or(0);
                format!(
                    " {kind} {}|{}",
                    if way & 1 == 0 { "CLIENT" } else { "SERVER" },
                    if way & 2 == 0 { "ONE-WAY" } else { "MUTUAL" }
                )
            };
            let list: String = list.chunks(2).map(pair).collect();
            format!(" {}{list}", ["IS", "SEND"][usize::from(*kind)])
        }
        (SPEED, [0, value @ ..]) => format!(" IS {}", printable(value)),
        (TYPE | DISPLAY, [0, value @ ..]) => text("IS", value),
        (TYPE | DISPLAY | SPEED | STATUS, [1]) => " SEND".into(),
        (_, rest) => format!(" (unknown){}", numbers(rest)),
    };
    format!(" {name}{rest}")
}

/// What a server says of its options (RFC 859), on a line each.
fn status(mut list: &[u8]) -> String {
    let mut text = String::new();
    loop {
        list = match *list {
            [command @ WILL..=DONT, option, ref rest @ ..] => {
                text += &format!("\n {} {}", command_name(command), name(option));
                rest
            }
            [SB, ref rest @ ..] => {
                let end = rest
                    .iter()
                    .position(|&byte| byte == SE)
                    .unwrap_or(rest.len());
                // A status in a status has no meaning, and a server could nest them without end.
                let inner = match &rest[..end] {
                    [STATUS, inner @ ..] => format!(" STATUS{}", numbers(inner)),
                    inner => describe(inner),
                };
                text += &format!("\n SB{inner} SE");
                &rest[(end + 1).min(rest.len())..]
            }
            [] => return text,
            [other, ref rest @ ..] => {
                text += &format!("\n {other}");
                rest
            }
        };
    }
}

#[derive(Default)]
pub struct Trace {
    /// Where it goes, if not to standard output.
    pub file: Option<(Vec<u8>, File)>,
    pub network: bool,
    pub pretty: bool,
    pub options: bool,
    pub terminal: bool,
}
impl Trace {
    /// A line. The terminal of a session needs both of its ends.
    fn line(&mut self, text: &str) -> io::Result<()> {
        match &mut self.file {
            Some((_, file)) => writeln!(file, "{text}"),
            None => write!(bu_sys::stdout(), "{}\r\n", text.replace('\n', "\r\n")),
        }
    }
    pub fn option(&mut self, way: &str, command: u8, option: u8) -> io::Result<()> {
        if !self.options {
            return Ok(());
        }
        self.line(&format!("{way} {} {}", command_name(command), name(option)))
    }
    pub fn command(&mut self, way: &str, command: u8) -> io::Result<()> {
        if !self.options {
            return Ok(());
        }
        self.line(&format!("{way} IAC {}", command_name(command)))
    }
    pub fn sub(&mut self, way: &str, bytes: &[u8]) -> io::Result<()> {
        if !self.options {
            return Ok(());
        }
        self.line(&format!("{way} IAC SB{}", describe(bytes)))
    }
    /// Bytes in base 16, 32 on a line.
    pub fn dump(&mut self, way: char, bytes: &[u8]) -> io::Result<()> {
        let mut command = false;
        for (at, row) in bytes.chunks(32).enumerate() {
            let mut text = format!("{way} {:#x}\t", at * 32);
            for &byte in row {
                // A star is at the start of what is not text.
                command = byte == IAC && !command;
                match self.pretty {
                    true => text += &format!("{}{byte:02x}", if command { '*' } else { ' ' }),
                    false => text += &format!("{byte:02x}"),
                }
            }
            self.line(&text)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_has_a_line_for_each_option() {
        let bytes = [STATUS, 0, WILL, TYPE, DONT, 99, SB, TYPE, 0, b'A', SE];
        assert_eq!(
            describe(&bytes),
            " STATUS IS\n WILL TERMINAL TYPE\n DONT 99\n SB TERMINAL-TYPE IS \"A\" SE"
        );
    }

    #[test]
    fn a_status_in_a_status_goes_no_deeper() {
        let bytes = [STATUS, 0, SB, STATUS, 0, SB, STATUS, 0];
        assert_eq!(describe(&bytes), " STATUS IS\n SB STATUS 0 250 5 0 SE");
    }

    #[test]
    fn broken_lists_are_no_trouble() {
        for bytes in [
            &[][..],
            &[STATUS, 0, WILL],
            &[STATUS, 0, SB],
            &[AUTH, 1, 2],
            &[LINEMODE],
            &[LINEMODE, 1],
            &[LINEMODE, 3, 1],
            &[SIZE, 1],
            &[ENVIRON, 1, 2],
        ] {
            assert!(!describe(bytes).is_empty());
        }
    }
}
