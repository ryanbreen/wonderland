//! The names of commands and settings, and their help.
use crate::{
    keys::*,
    options::{self, *},
};

/// What a word stands for in a list of names.
#[derive(Debug, PartialEq)]
pub enum Choice {
    None,
    One(usize),
    Several,
}

/// Find a name, or the only one that begins with the word.
pub fn find<'a>(names: impl Iterator<Item = &'a str>, word: &[u8]) -> Choice {
    let mut found = Choice::None;
    for (at, name) in names.enumerate() {
        let start = name.as_bytes().get(..word.len());
        if word.is_empty() || !start.is_some_and(|start| start.eq_ignore_ascii_case(word)) {
            continue;
        }
        if name.len() == word.len() {
            return Choice::One(at);
        }
        found = match found {
            Choice::None => Choice::One(at),
            _ => Choice::Several,
        };
    }
    found
}

/// Whether a word asks for help, which may be shortened as well.
pub fn asks(word: &[u8]) -> bool {
    word == b"?" || find(["help"].into_iter(), word) != Choice::None
}

/// Whether the word is the start of the name of a character.
pub fn starts_a_key(word: &[u8]) -> bool {
    find(KEYS.iter().map(|key| key.0), word) != Choice::None
}

/// The name of a character, or of a toggle if no character has it.
pub fn setting(word: &[u8]) -> Result<&'static str, Choice> {
    let keys = || KEYS.iter().map(|key| key.0);
    let found = |names: &mut dyn Iterator<Item = &'static str>, at| names.nth(at).unwrap_or("");
    match find(keys(), word) {
        Choice::One(at) => Ok(found(&mut keys(), at)),
        Choice::None => match find(toggles(), word) {
            Choice::One(at) => Ok(found(&mut toggles(), at)),
            other => Err(other),
        },
        other => Err(other),
    }
}

/// Older names, and what to use instead.
pub const DEPRECATED: [(&str, &str); 2] = [
    ("crmod", "deprecated command -- use 'toggle crmod' instead"),
    ("escape", "deprecated command -- use 'set escape' instead"),
];
pub const COMMANDS: [(&str, &str); 18] = [
    ("close", "close current connection"),
    (
        "logout",
        "forcibly logout remote user and close the connection",
    ),
    ("display", "display operating parameters"),
    (
        "mode",
        "try to enter line or character mode ('mode ?' for more)",
    ),
    ("open", "connect to a site"),
    ("quit", "exit telnet"),
    ("send", "transmit special characters ('send ?' for more)"),
    ("set", "set operating parameters ('set ?' for more)"),
    ("unset", "unset operating parameters ('unset ?' for more)"),
    ("status", "print status information"),
    (
        "toggle",
        "toggle operating parameters ('toggle ?' for more)",
    ),
    (
        "slc",
        "change state of special characters ('slc ?' for more)",
    ),
    ("auth", "turn on (off) authentication ('auth ?' for more)"),
    ("encrypt", "turn on (off) encryption ('encrypt ?' for more)"),
    ("z", "suspend telnet"),
    ("!", "invoke a subshell"),
    (
        "environ",
        "change environment variables ('environ ?' for more)",
    ),
    ("?", "print help information"),
];

/// The settings that have a value: the name, the function of RFC 1184, and the help.
pub const KEYS: [(&str, Option<usize>, &str); 19] = [
    ("echo", None, "character to toggle local echoing on/off"),
    (
        "escape",
        None,
        "character to escape back to telnet command mode",
    ),
    ("rlogin", None, "rlogin escape character"),
    ("tracefile", None, "file to write trace information to"),
    (
        "flushoutput",
        Some(OUTPUT),
        "character to cause an Abort Output",
    ),
    (
        "interrupt",
        Some(INTERRUPT),
        "character to cause an Interrupt Process",
    ),
    ("quit", Some(QUIT), "character to cause an Abort process"),
    ("eof", Some(END), "character to cause an EOF"),
    (
        "erase",
        Some(ERASE),
        "character to use to erase a character",
    ),
    ("kill", Some(KILL), "character to use to erase a line"),
    ("lnext", Some(NEXT), "character to use for literal next"),
    (
        "susp",
        Some(SUSPEND),
        "character to cause a Suspend Process",
    ),
    (
        "reprint",
        Some(REPRINT),
        "character to use for line reprint",
    ),
    ("worderase", Some(WORD), "character to use to erase a word"),
    ("start", Some(START), "character to use for XON"),
    ("stop", Some(STOP), "character to use for XOFF"),
    ("forw1", Some(FORWARD), "alternate end of line character"),
    ("forw2", Some(FORWARD2), "alternate end of line character"),
    ("ayt", Some(THERE), "alternate AYT character"),
];

/// The settings that are on or off: the name, the help, and what they do. Those that are not
/// in the list of the command display have no text for that.
pub const TOGGLES: [(&str, &str, &str); 15] = [
    (
        "autoflush",
        "flushing of output when sending interrupt characters",
        "flush output when sending interrupt characters",
    ),
    (
        "autosynch",
        "automatic sending of interrupt characters in urgent mode",
        "send interrupt characters in urgent mode",
    ),
    (
        "autologin",
        "automatic sending of login and/or authentication info",
        "send login name and/or authentication information",
    ),
    (
        "skiprc",
        "don't read ~/.telnetrc file",
        "skip reading of ~/.telnetrc file",
    ),
    ("binary", "sending and receiving of binary data", ""),
    ("inbinary", "receiving of binary data", ""),
    ("outbinary", "sending of binary data", ""),
    ("crlf", "sending carriage returns as telnet <CR><LF>", ""),
    (
        "crmod",
        "mapping of received carriage returns",
        "map carriage return on output",
    ),
    (
        "localchars",
        "local recognition of certain control characters",
        "recognize certain control characters",
    ),
    ("debug", "debugging", "turn on socket level debugging"),
    (
        "netdata",
        "printing of hexadecimal network data (debugging)",
        "print hexadecimal representation of network traffic",
    ),
    (
        "prettydump",
        "output of \"netdata\" to user readable format (debugging)",
        "print user readable output for \"netdata\"",
    ),
    (
        "options",
        "viewing of options processing (debugging)",
        "show option processing",
    ),
    (
        "termdata",
        "(debugging) toggle printing of hexadecimal terminal data",
        "print hexadecimal representation of terminal traffic",
    ),
];
pub fn toggles() -> impl Iterator<Item = &'static str> {
    TOGGLES.iter().map(|toggle| toggle.0)
}

/// The help of set, unset, and toggle.
pub fn settings_help(verb: &str, values: bool) -> String {
    let mut text = String::new();
    let blank = " ".repeat(16);
    if values {
        for (name, _, help) in KEYS {
            match name {
                "flushoutput" => {
                    text +=
                        &format!("\n{blank}The following need 'localchars' to be toggled true\n");
                }
                "erase" => {
                    text += &format!("\n{blank}The following are for local editing in linemode\n");
                }
                _ => {}
            }
            text += &format!("{name:16}{help}\n");
        }
        text += "\n";
    }
    for (name, help, _) in TOGGLES {
        if name == "debug" {
            text += "\n";
        }
        text += &format!("{name:16}{verb} {help}\n");
    }
    text + "?               display help information"
}

pub const SEND: [(&str, u8, &str); 23] = [
    ("ao", AO, "Send Telnet Abort output"),
    ("ayt", AYT, "Send Telnet 'Are You There'"),
    ("brk", BRK, "Send Telnet Break"),
    ("ec", EC, "Send Telnet Erase Character"),
    ("el", EL, "Send Telnet Erase Line"),
    ("escape", 0, "Send current escape character"),
    ("ga", GA, "Send Telnet 'Go Ahead' sequence"),
    ("ip", IP, "Send Telnet Interrupt Process"),
    ("nop", NOP, "Send Telnet 'No operation'"),
    ("eor", EOR, "Send Telnet 'End of Record'"),
    ("abort", ABORT, "Send Telnet 'Abort Process'"),
    ("susp", SUSP, "Send Telnet 'Suspend Process'"),
    ("eof", EOF, "Send Telnet End of File Character"),
    ("synch", 0, "Perform Telnet 'Synch operation'"),
    ("getstatus", 0, "Send request for STATUS"),
    // These come in no help, but the manual page has them.
    ("break", BRK, ""),
    ("interrupt", IP, ""),
    ("intp", IP, ""),
    ("intr", IP, ""),
    ("do", DO, ""),
    ("dont", DONT, ""),
    ("will", WILL, ""),
    ("wont", WONT, ""),
];
pub fn send_help() -> String {
    let mut text = String::new();
    for (name, _, help) in SEND.iter().filter(|line| !line.2.is_empty()) {
        text += &format!("{name:16}{help}\n");
    }
    text + "?               Display send options"
}
pub fn options_help(name: &str) -> String {
    let mut text = format!(
        "Usage: send {name} <value|option>\n\"value\" must be from 0 to 255\nValid options are:"
    );
    let mut width = usize::MAX;
    for name in options::NAMES {
        // The names take 57 columns of a line.
        let word = name.len() + 3;
        if width.saturating_add(word) > 57 {
            text += "\n\t";
            width = 0;
        }
        text += &format!(" \"{name}\"");
        width += word;
    }
    text
}
/// An option by its number or by the start of its name.
pub fn option(word: &[u8]) -> Result<u8, &'static str> {
    let digits = word.strip_prefix(b"-").unwrap_or(word);
    if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) {
        let text = std::str::from_utf8(word).unwrap_or_default();
        return text.parse().map_err(|_| "bad value");
    }
    match find(options::NAMES.into_iter(), word) {
        Choice::One(at) => Ok(at as u8),
        Choice::None => Err("unknown argument"),
        Choice::Several => Err("ambiguous argument"),
    }
}

pub const MODE_HELP: &str = "\
format is:  'mode Mode', where 'Mode' is one of:

character       Disable LINEMODE option
                (or disable obsolete line-by-line mode)
line            Enable LINEMODE option
                (or enable obsolete line-by-line mode)

                These require the LINEMODE option to be enabled
isig            Enable signal trapping
-isig           Disable signal trapping
edit            Enable character editing
-edit           Disable character editing
softtabs        Enable tab expansion
-softtabs       Disable tab expansion
litecho         Enable literal character echo
-litecho        Disable literal character echo

?               Print help information";

pub const ENVIRON_HELP: &str = "\
define          Define an environment variable
undefine        Undefine an environment variable
export          Mark an environment variable for automatic export
unexport        Don't mark an environment variable for automatic export
send            Send an environment variable
list            List the current environment variables
?               Print help information";

pub const SLC_HELP: &str = "\
export          Use local special character definitions
import          Use remote special character definitions
check           Verify remote special character definitions
?               Print help information";

pub const AUTH_HELP: &str = "\
status          Display current status of authentication information
disable         Disable an authentication type ('auth disable ?' for more)
enable          Enable an authentication type ('auth enable ?' for more)
?               Print help information";

pub const ENCRYPT_HELP: &str = "\
enable          Enable encryption. ('encrypt enable ?' for more)
disable         Disable encryption. ('encrypt enable ?' for more)
type            Set encryption type. ('encrypt type ?' for more)
start           Start encryption. ('encrypt start ?' for more)
stop            Stop encryption. ('encrypt stop ?' for more)
input           Start encrypting the input stream
-input          Stop encrypting the input stream
output          Start encrypting the output stream
-output         Stop encrypting the output stream
status          Display current status of authentication information
?               Print help information";

/// The commands of a ~/.telnetrc file for a host. An entry begins with the name of a host, or
/// with DEFAULT for all of them. The rest of the line is a command, and so are the lines
/// after it that begin with a space.
pub fn commands_for<'a>(host: &[u8], data: &'a [u8]) -> Vec<&'a [u8]> {
    let mut commands = Vec::new();
    let mut ours = false;
    for line in data.split(|&byte| byte == b'\n') {
        if line.starts_with(b"#") {
            continue;
        }
        let mut command = line;
        if line.first().is_some_and(|byte| !byte.is_ascii_whitespace()) {
            let end = line.iter().position(u8::is_ascii_whitespace);
            let (name, rest) = line.split_at(end.unwrap_or(line.len()));
            ours = name.eq_ignore_ascii_case(host) || name.eq_ignore_ascii_case(b"DEFAULT");
            command = rest;
        }
        let command = command.trim_ascii();
        if ours && !command.is_empty() {
            commands.push(command);
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_is_enough_when_it_is_the_only_one() {
        let names = ["set", "send", "unset", "z"];
        for (word, choice) in [
            ("se", Choice::Several),
            ("SEN", Choice::One(1)),
            ("u", Choice::One(2)),
            ("sett", Choice::None),
            ("", Choice::None),
        ] {
            assert_eq!(find(names.into_iter(), word.as_bytes()), choice, "{word}");
        }
        // The whole name wins over a longer one.
        assert_eq!(find(["eofs", "eof"].into_iter(), b"eof"), Choice::One(1));
    }

    #[test]
    fn options_by_number_and_name() {
        assert_eq!(option(b"255"), Ok(255));
        assert_eq!(option(b"terminal"), Ok(24));
        assert_eq!(option(b"-1"), Err("bad value"));
        assert_eq!(option(b"300"), Err("bad value"));
        assert_eq!(option(b"3x"), Err("unknown argument"));
        assert_eq!(option(b"s"), Err("ambiguous argument"));
    }

    #[test]
    fn a_file_has_entries_for_hosts() {
        let data = b" status\n# x\nh.example one\n\ttwo\n\n # three\nH.EXAMPL four\n five\n\
            default six\nH.example\n seven";
        let commands = commands_for(b"h.example", data);
        assert_eq!(
            commands,
            [&b"one"[..], b"two", b"# three", b"six", b"seven"]
        );
        assert_eq!(commands_for(b"other", data), [b"six"]);
    }
}
