//! The options of the protocol, and what each side wants and does (RFC 854 and 855).

pub const EOF: u8 = 236;
pub const SUSP: u8 = 237;
pub const ABORT: u8 = 238;
pub const EOR: u8 = 239;
pub const SE: u8 = 240;
pub const NOP: u8 = 241;
pub const DM: u8 = 242;
pub const BRK: u8 = 243;
pub const IP: u8 = 244;
pub const AO: u8 = 245;
pub const AYT: u8 = 246;
pub const EC: u8 = 247;
pub const EL: u8 = 248;
pub const GA: u8 = 249;
pub const SB: u8 = 250;
pub const WILL: u8 = 251;
pub const WONT: u8 = 252;
pub const DO: u8 = 253;
pub const DONT: u8 = 254;
pub const IAC: u8 = 255;

/// The commands from 236 on.
const COMMANDS: [&str; 20] = [
    "EOF", "SUSP", "ABORT", "EOR", "SE", "NOP", "DMARK", "BRK", "IP", "AO", "AYT", "EC", "EL",
    "GA", "SB", "WILL", "WONT", "DO", "DONT", "IAC",
];

pub fn command_name(code: u8) -> String {
    let at = code.checked_sub(EOF).map(usize::from);
    at.map_or_else(|| code.to_string(), |at| COMMANDS[at].to_string())
}

pub const BINARY: u8 = 0;
pub const ECHO: u8 = 1;
pub const AHEAD: u8 = 3;
pub const STATUS: u8 = 5;
pub const MARK: u8 = 6;
pub const LOGOUT: u8 = 18;
pub const TYPE: u8 = 24;
pub const SIZE: u8 = 31;
pub const SPEED: u8 = 32;
pub const FLOW: u8 = 33;
pub const LINEMODE: u8 = 34;
pub const DISPLAY: u8 = 35;
pub const AUTH: u8 = 37;
pub const ENVIRON: u8 = 39;

/// The options from 0 on, as the command send takes them.
pub const NAMES: [&str; 40] = [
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

pub fn name(code: u8) -> String {
    NAMES
        .get(usize::from(code))
        .map_or_else(|| code.to_string(), |name| name.to_string())
}

/// What one side does about one option.
#[derive(Clone, Copy, Default)]
pub struct State {
    /// The two sides agreed on it.
    pub on: bool,
    /// What we asked for last, or agreed to.
    pub want: bool,
    /// Requests of ours without an answer.
    pub asked: u32,
}
impl State {
    /// Take the other side's word. An answer to a request gets none in return, which would
    /// never end. The result says whether this changes what we want: then it was a request,
    /// or a refusal of what we had.
    pub fn heard(&mut self, yes: bool, allowed: bool) -> Heard {
        let answer = self.asked > 0;
        if answer {
            self.asked -= 1;
            if self.asked > 0 && self.on == yes {
                self.asked -= 1;
            }
        }
        let open = self.asked == 0 && self.want != yes;
        if open && yes && (answer || !allowed) {
            self.on = false;
            return if answer {
                Heard::Nothing
            } else {
                Heard::Refuse
            };
        }
        let began = yes && !self.on;
        self.on = yes;
        if !open {
            return if began { Heard::Began } else { Heard::Nothing };
        }
        self.want = yes;
        Heard::Changed { reply: !answer }
    }
}

#[derive(Debug, PartialEq)]
pub enum Heard {
    Nothing,
    /// Say no.
    Refuse,
    /// What we asked for is on now.
    Began,
    /// The option goes on or off.
    Changed {
        reply: bool,
    },
}

pub struct Table {
    /// What this side does: WILL and DO.
    pub ours: [State; 256],
    /// What the server does: DO and WILL.
    pub theirs: [State; 256],
}
impl Default for Table {
    fn default() -> Self {
        Self {
            ours: [State::default(); 256],
            theirs: [State::default(); 256],
        }
    }
}
impl Table {
    pub fn our(&self, code: u8) -> State {
        self.ours[usize::from(code)]
    }
    pub fn their(&self, code: u8) -> State {
        self.theirs[usize::from(code)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_get_no_answer() {
        let mut state = State {
            want: true,
            asked: 1,
            ..State::default()
        };
        assert_eq!(state.heard(true, true), Heard::Began);
        assert!(state.on);
        assert_eq!(state.heard(true, true), Heard::Nothing);
        assert_eq!(state.heard(false, true), Heard::Changed { reply: true });
        assert_eq!(state.heard(false, true), Heard::Nothing);
        assert_eq!(state.heard(true, true), Heard::Changed { reply: true });
        assert_eq!(state.heard(true, true), Heard::Nothing);
    }

    #[test]
    fn a_refusal_ends_a_request() {
        let mut state = State {
            want: true,
            asked: 1,
            ..State::default()
        };
        assert_eq!(state.heard(false, true), Heard::Changed { reply: false });
        assert!(!state.want && !state.on);
        // What we do not have is refused each time, and a server that does not stop when
        // asked is not asked again.
        assert_eq!(state.heard(true, false), Heard::Refuse);
        assert_eq!(state.heard(true, false), Heard::Refuse);
        state.asked = 1;
        assert_eq!(state.heard(true, true), Heard::Nothing);
        assert!(!state.on);
    }
}
