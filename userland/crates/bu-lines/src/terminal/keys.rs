//! What a program in a terminal gets for a key: XTerm Control Sequences, PC-Style Function Keys.
use crate::maps::modifiers;
use bu_bytes::ByteSlice;
use libvt::TermEmu;

/// Around text that was pasted, in the form that keys have in a register.
const PASTE: &[u8] = b"\x80PS";
const PASTED: &[u8] = b"\x80PE";

/// The bytes for keys in the form that registers have.
pub(super) fn sent(mut keys: &[u8], vt: &TermEmu) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(unit) = keys.units().next() {
        // The bytes of a character are its own, also where they look like a key.
        let width = unit.width();
        if width > 1 {
            out.extend_from_slice(&keys[..width]);
            keys = &keys[width..];
            continue;
        }
        if let Some(rest) = keys.strip_prefix(PASTE) {
            let end = rest.windows(PASTED.len()).position(|part| part == PASTED);
            let (text, after) = match end {
                Some(end) => (&rest[..end], &rest[end + PASTED.len()..]),
                None => (rest, &b""[..]),
            };
            paste(text, vt, &mut out);
            keys = after;
            continue;
        }
        let (name, bits);
        (name, bits, keys) = match keys {
            [0x80, 0xfc, mask, 0x80, a, b, rest @ ..] => ([*a, *b], modifiers(*mask) & 7, rest),
            [0x80, a, b, rest @ ..] => ([*a, *b], 0, rest),
            [byte, rest @ ..] => {
                out.push(*byte);
                keys = rest;
                continue;
            }
            [] => break,
        };
        special(name, bits, vt, &mut out);
    }
    out
}

/// Text that is pasted, with marks around it for a program that wants to know.
fn paste(text: &[u8], vt: &TermEmu, out: &mut Vec<u8>) {
    let marked = vt.bracketed_paste();
    if marked {
        out.extend(b"\x1b[200~");
    }
    // An end mark in the text would let the rest of it be typed.
    let line = |b: &u8| match b {
        b'\n' => b'\r',
        27 if marked => b' ',
        b => *b,
    };
    out.extend(text.iter().map(line));
    if marked {
        out.extend(b"\x1b[201~");
    }
}

fn special(name: [u8; 2], bits: u8, vt: &TermEmu, out: &mut Vec<u8>) {
    let letter = match &name {
        b"ku" => b'A',
        b"kd" => b'B',
        b"kr" => b'C',
        b"kl" => b'D',
        b"kh" => b'H',
        b"@7" => b'F',
        b"k1" => b'P',
        b"k2" => b'Q',
        b"k3" => b'R',
        b"k4" => b'S',
        b"kB" => return out.extend(b"\x1b[Z"),
        b"kb" => return out.push(8),
        _ => 0,
    };
    if letter != 0 {
        let of_function = (b'P'..=b'S').contains(&letter);
        match bits {
            0 if of_function || vt.application_cursor_keys() => out.extend([27, b'O', letter]),
            0 => out.extend([27, b'[', letter]),
            _ => out.extend(format!("\x1b[1;{}{}", bits + 1, char::from(letter)).bytes()),
        }
        return;
    }
    let number = match &name {
        b"kI" => 2,
        b"kD" => 3,
        b"kP" => 5,
        b"kN" => 6,
        b"k5" => 15,
        b"k6" => 17,
        b"k7" => 18,
        b"k8" => 19,
        b"k9" => 20,
        b"k;" => 21,
        b"F1" => 23,
        b"F2" => 24,
        b"%1" => 28,
        // The mouse, and what stands for no key.
        _ => return,
    };
    let more = match bits {
        0 => String::new(),
        bits => format!(";{}", bits + 1),
    };
    out.extend(format!("\x1b[{number}{more}~").bytes());
}
