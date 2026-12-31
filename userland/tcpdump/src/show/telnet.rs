//! The commands of telnet (RFC 854 and RFC 855) at the start of what one end sends: the options
//! that IANA lists, and the details of authentication (RFC 2941) and of encryption (RFC 2946).
use super::*;

const IAC: u8 = 255;
const SE: u8 = 240;
const SB: u8 = 250;

const COMMANDS: [&str; 20] = [
    "EOF", "SUSP", "ABORT", "EOR", "SE", "NOP", "DMARK", "BRK", "IP", "AO", "AYT", "EC", "EL",
    "GA", "SB", "WILL", "WONT", "DO", "DONT", "IAC",
];
const OPTIONS: [&str; 40] = [
    "BINARY",
    "ECHO",
    "RCP",
    "SUPPRESS GO AHEAD",
    "NAME",
    "STATUS",
    "TIMING MARK",
    "RCTE",
    "NAOL",
    "NAOP",
    "NAOCRD",
    "NAOHTS",
    "NAOHTD",
    "NAOFFD",
    "NAOVTS",
    "NAOVTD",
    "NAOLFD",
    "EXTEND ASCII",
    "LOGOUT",
    "BYTE MACRO",
    "DATA ENTRY TERMINAL",
    "SUPDUP",
    "SUPDUP OUTPUT",
    "SEND LOCATION",
    "TERMINAL TYPE",
    "END OF RECORD",
    "TACACS UID",
    "OUTPUT MARKING",
    "TTYLOC",
    "3270 REGIME",
    "X.3 PAD",
    "NAWS",
    "TSPEED",
    "LFLOW",
    "LINEMODE",
    "XDISPLOC",
    "OLD-ENVIRON",
    "AUTHENTICATION",
    "ENCRYPT",
    "NEW-ENVIRON",
];
/// What the first byte of an option's details asks for.
const ASKS: [&str; 4] = ["IS", "SEND", "INFO", "NAME"];
const PROOFS: [&str; 4] = ["IS", "SEND", "REPLY", "NAME"];
const PROOF_KINDS: [&str; 16] = [
    "NULL",
    "KERBEROS_V4",
    "KERBEROS_V5",
    "SPX",
    "MINK",
    "SRP",
    "RSA",
    "SSL",
    "",
    "",
    "LOKI",
    "SSA",
    "KEA_SJ",
    "KEA_SJ_INTEG",
    "DSS",
    "NTLM",
];
const CIPHERS: [&str; 9] = [
    "IS",
    "SUPPORT",
    "REPLY",
    "START",
    "END",
    "REQUEST-START",
    "REQUEST-END",
    "END_KEYID",
    "DEC_KEYID",
];
const CIPHER_KINDS: [&str; 3] = ["", "DES_CFB64", "DES_OFB64"];

/// Where IAC and SE end the details of an option, among bytes in which 255 stands twice.
fn details_end(d: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        match *d.get(at..at + 2)? {
            [IAC, SE] => return Some(at),
            [IAC, IAC] => at += 2,
            _ => at += 1,
        }
    }
}

impl Show {
    /// Only what starts the packet is a command for sure: text may stand behind it.
    pub(super) fn telnet(&mut self, p: Part<'_>) -> Done {
        self.proto = "telnet";
        let mut rest = p;
        let mut first = true;
        while let [IAC, code, ..] = *rest.d {
            let Some(name) = code
                .checked_sub(236)
                .and_then(|n| COMMANDS.get(usize::from(n)))
            else {
                break;
            };
            let size = match code {
                SB => match details_end(&rest.d[2..]) {
                    Some(0) | None => break,
                    Some(n) => n + 4,
                },
                251..=254 => 3,
                _ => 2,
            };
            if size > rest.d.len() {
                break;
            }
            self.o.s(if first { " [telnet " } else { ", " });
            first = false;
            // The byte 255 itself is sent twice.
            self.o.s(if code == IAC { "IAC IAC" } else { name });
            match code {
                SB => self.details(&rest.d[2..size - 2]),
                251..=254 => self.word_of(&OPTIONS, rest.d[2]),
                _ => {}
            }
            rest = rest.skip(size);
        }
        if rest.d.len() < rest.len && matches!(rest.d, [] | [IAC, ..]) {
            return Err(Cut);
        }
        if !first {
            self.o.c(b']');
        }
        Ok(())
    }
    /// What stands between SB and SE: the option, what is asked of it, and the bytes of that.
    fn details(&mut self, d: &[u8]) {
        let [option, ref rest @ ..] = *d else { return };
        self.word_of(&OPTIONS, option);
        let (asks, kinds): (&[&str], &[&str]) = match option {
            37 => (&PROOFS, &PROOF_KINDS),
            38 => (&CIPHERS, &CIPHER_KINDS),
            _ => (&ASKS, &[]),
        };
        for (i, byte) in rest.iter().enumerate() {
            match i {
                0 if usize::from(*byte) < asks.len() => self.word_of(asks, *byte),
                1 if !kinds.is_empty() => self.word_of(kinds, *byte),
                _ => self.word_of(&[], *byte),
            }
        }
        self.o.s(" SE");
    }
    /// A word for a byte, or the byte.
    fn word_of(&mut self, words: &[&str], byte: u8) {
        self.o.c(b' ');
        match words.get(usize::from(byte)) {
            Some(word) if !word.is_empty() => self.o.s(word),
            _ if byte == 0 => self.o.c(b'0'),
            _ => say!(self, "0x{byte:x}"),
        }
    }
}
