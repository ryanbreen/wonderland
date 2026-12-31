//! What went wrong, as a number that has the program it happened in above bit 24.
use std::{borrow::Cow, fmt, io};

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub code: u32,
    /// More about it, for a person.
    pub extra: Cow<'static, str>,
}
pub type Result<T> = std::result::Result<T, Fault>;

pub const GNUPG: u32 = 2;
pub const AGENT: u32 = 4;
pub const PINENTRY: u32 = 5;
pub const CARD: u32 = 6;
pub const ASSUAN: u32 = 15;
/// The number of a system's own errors begins here.
const SYSTEM: u32 = 1 << 15;

macro_rules! faults {
    ($($name:ident = $code:expr, $text:expr;)*) => {
        $(pub const $name: u32 = $code;)*
        const WORDS: &[(u32, &str)] = &[$(($code, $text)),*];
    };
}
faults! {
    GENERAL = 1, "General error";
    NO_PUBLIC_ALGORITHM = 4, "Invalid public key algorithm";
    NO_HASH = 5, "Invalid digest algorithm";
    BAD_KEY = 7, "Bad secret key";
    NO_PUBLIC = 9, "No public key";
    CHECKSUM = 10, "Checksum error";
    BAD_WORD = 11, "Bad passphrase";
    NO_CIPHER = 12, "Invalid cipher algorithm";
    NO_SECRET = 17, "No secret key";
    NOT_FOUND = 27, "Not found";
    INVALID_WORD = 31, "Invalid passphrase";
    EXISTS = 32803, "File exists";
    UNEXPECTED = 38, "Unexpected error";
    WRONG_KIND = 41, "Wrong public key algorithm";
    UNUSABLE = 54, "Unusable secret key";
    INVALID_VALUE = 55, "Invalid value";
    NO_DATA = 58, "No data";
    NOT_SUPPORTED = 60, "Not supported";
    TIMEOUT = 62, "Timeout";
    INTERNAL = 63, "Internal error";
    INVALID_OBJECT = 65, "Invalid object";
    TOO_LARGE = 67, "Provided object is too large";
    MISSING_ITEM = 68, "Missing item in object";
    NOT_IMPLEMENTED = 69, "Not implemented";
    CONFLICT = 70, "Conflicting use";
    TRUNCATED = 74, "Result truncated";
    NO_AGENT = 77, "No agent running";
    AGENT_ERROR = 78, "Agent error";
    INVALID_DATA = 79, "Invalid data";
    INVALID_LIST = 83, "Invalid S-expression";
    NO_ALGORITHM = 84, "Unsupported algorithm";
    NO_PINENTRY = 85, "No pinentry";
    BAD_PIN = 87, "Bad PIN";
    INVALID_NAME = 88, "Invalid name";
    BAD_DATA = 89, "Bad data";
    PARAMETER = 90, "Invalid parameter";
    NOT_TRUSTED = 98, "Not trusted";
    CANCELLED = 99, "Operation cancelled";
    UNKNOWN_LIST = 104, "Unknown S-expression";
    CARD_ERROR = 108, "Card error";
    CARD_REMOVED = 110, "Card removed";
    INVALID_CARD = 111, "Invalid card";
    NO_CARD = 112, "Card not present";
    NOT_CONFIRMED = 114, "Not confirmed";
    INVALID_ID = 118, "Invalid ID";
    NO_CARDS = 119, "No SmartCard daemon";
    MISSING_VALUE = 128, "Missing value";
    PIN_BLOCKED = 130, "PIN blocked";
    CONDITIONS = 131, "Conditions of use not satisfied";
    INVALID_LENGTH = 139, "Invalid length";
    UNKNOWN_OPTION = 174, "Unknown option";
    UNKNOWN_COMMAND = 175, "Unknown command";
    MISSING_KEY = 181, "Missing key";
    NO_CURVE = 188, "Unknown elliptic curve";
    FULLY_CANCELLED = 198, "Operation fully cancelled";
    NOT_CANONICAL = 204, "S-expression not canonical";
    FORBIDDEN = 251, "Forbidden";
    FALSE = 256, "False";
    BROKEN = 257, "General IPC error";
    NO_CONNECTION = 259, "IPC connect call failed";
    INVALID_RESPONSE = 260, "Invalid IPC response";
    LINE_TOO_LONG = 263, "Line passed to IPC too long";
    READ = 270, "IPC read error";
    WRITE = 271, "IPC write error";
    TOO_MUCH = 273, "Too much data for IPC layer";
    UNKNOWN = 275, "Unknown IPC command";
    SYNTAX = 276, "IPC syntax error";
    CALL_CANCELLED = 277, "IPC call has been cancelled";
    ARGUMENT = 280, "IPC parameter error";
    NO_INQUIRY = 281, "Unknown IPC inquire";
    BAD_RESET_CODE = 322, "Bad reset code";
    NO_PERMISSION = 32769, "Permission denied";
    IN_USE = 32770, "Address already in use";
    BUSY = 32787, "Device or resource busy";
    NO_DEVICE = 32848, "No such device";
    NO_FILE = 32849, "No such file or directory";
    NO_TERMINAL = 32870, "Inappropriate ioctl for device";
}

/// The words for a number, whichever program it comes from.
pub fn text(code: u32) -> &'static str {
    let own = code & 0xffff;
    if own == 0 {
        return "Success";
    }
    let row = WORDS.iter().find(|row| row.0 == own);
    row.map_or("Unknown error code", |row| row.1)
}
/// The name of the program that a number comes from.
pub fn source(code: u32) -> &'static str {
    match code >> 24 & 0x7f {
        1 => "gcrypt",
        2 => "GnuPG",
        3 => "GpgSM",
        4 => "GPG Agent",
        5 => "Pinentry",
        6 => "SCD",
        7 => "GPGME",
        8 => "Keybox",
        9 => "KSBA",
        10 => "Dirmngr",
        15 => "Assuan",
        16 => "TPM2d",
        17 => "TLS",
        32 => "User defined source 1",
        33 => "User defined source 2",
        _ => "Unspecified source",
    }
}

impl Fault {
    pub fn new(source: u32, code: u32) -> Self {
        Self {
            code: source << 24 | code,
            extra: Cow::Borrowed(""),
        }
    }
    pub fn with(self, extra: impl Into<Cow<'static, str>>) -> Self {
        Self {
            extra: extra.into(),
            ..self
        }
    }
    /// The number without the program.
    pub fn kind(&self) -> u32 {
        self.code & 0xffff
    }
    pub fn text(&self) -> &'static str {
        text(self.code)
    }
    /// The error of a system call in this program.
    pub fn system(source: u32, e: &io::Error) -> Self {
        let own = match e.kind() {
            io::ErrorKind::NotFound => NO_FILE,
            io::ErrorKind::PermissionDenied => NO_PERMISSION,
            io::ErrorKind::AlreadyExists => EXISTS,
            io::ErrorKind::AddrInUse => IN_USE,
            _ => return Self::new(source, GENERAL).with(e.to_string()),
        };
        Self::new(source, own)
    }
    /// What an ERR line has behind its first word.
    pub fn read(raw: &[u8]) -> Self {
        let end = raw.iter().position(|b| !b.is_ascii_digit());
        let (number, rest) = raw.split_at(end.unwrap_or(raw.len()));
        let number = std::str::from_utf8(number)
            .ok()
            .and_then(|n| n.parse().ok());
        // An error that says it is none is one still.
        let code = number.filter(|own| own & 0xffff != 0);
        let rest = String::from_utf8_lossy(rest);
        let extra = rest.split_once("> - ").map_or("", |own| own.1);
        Self {
            code: code.unwrap_or(ASSUAN << 24 | INVALID_RESPONSE),
            extra: Cow::Owned(extra.trim_end().into()),
        }
    }
    pub fn is_system(&self) -> bool {
        self.kind() >= SYSTEM
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} <{}>", self.text(), source(self.code))
    }
}

#[test]
fn a_fault_goes_through_a_line() {
    let own = Fault::new(AGENT, ARGUMENT).with("invalid length of keygrip");
    assert_eq!(own.code, 67_109_144);
    assert_eq!(own.to_string(), "IPC parameter error <GPG Agent>");
    let line = b"67109144 IPC parameter error <GPG Agent> - invalid length of keygrip";
    assert_eq!(Fault::read(line), own);
    for bad in [&b""[..], b"x", b"0", b"99999999999999", b"67108864"] {
        assert_eq!(Fault::read(bad).kind(), INVALID_RESPONSE);
    }
}
