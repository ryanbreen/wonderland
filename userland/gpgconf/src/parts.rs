//! The programs that belong together, and the options of each that can be changed here. The numbers
//! are those of the manual of gpgconf, "Listing options".
use bu_assuan::place::{self, folder, Server};
use std::path::PathBuf;

pub const GROUP: u32 = 1;
pub const LIST: u32 = 4;
/// A running program can take it over.
pub const RUNTIME: u32 = 8;
const DEFAULT: u32 = 16;
const FIXED: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Nothing,
    Text,
    Signed,
    Number,
    File,
    Names,
}
impl Kind {
    /// The number of the type, and that of the plain type which it is a case of.
    pub fn numbers(self) -> (u8, u8) {
        match self {
            Self::Nothing => (0, 0),
            Self::Text => (1, 1),
            Self::Signed => (2, 2),
            Self::Number => (3, 3),
            Self::File => (32, 1),
            Self::Names => (37, 1),
        }
    }
}
#[derive(Debug)]
pub struct Row {
    pub name: &'static str,
    pub flags: u32,
    /// Who should see it: 0 is everybody, and 3 is nobody.
    pub level: u8,
    pub about: &'static str,
    pub kind: Kind,
    /// What its value is called.
    pub value: &'static str,
    /// The value that counts without the option.
    pub usual: &'static str,
}
const fn group(name: &'static str, level: u8, about: &'static str) -> Row {
    Row {
        name,
        flags: GROUP,
        level,
        about,
        kind: Kind::Nothing,
        value: "",
        usual: "",
    }
}
const fn row(
    name: &'static str,
    (flags, level): (u32, u8),
    about: &'static str,
    kind: Kind,
    value: &'static str,
    usual: &'static str,
) -> Row {
    Row {
        name,
        flags: if usual.is_empty() {
            flags
        } else {
            flags | DEFAULT
        },
        level,
        about,
        kind,
        value,
        usual,
    }
}
use Kind::{File, Names, Nothing, Number, Signed, Text};
const GPG: &[Row] = &[
    group("Monitor", 0, "What the program tells"),
    row("verbose", (LIST, 0), "tell more", Nothing, "", ""),
    row("quiet", (0, 0), "tell less", Nothing, "", ""),
    row(
        "log-file",
        (0, 1),
        "write messages to a file",
        File,
        "FILE",
        "",
    ),
    group("Configuration", 0, "Which keys are used, and how"),
    row(
        "default-key",
        (0, 0),
        "sign with this key",
        Text,
        "NAME",
        "",
    ),
    row(
        "encrypt-to",
        (0, 0),
        "encrypt to this key too",
        Text,
        "NAME",
        "",
    ),
    row(
        "group",
        (LIST, 1),
        "a name for several keys",
        Names,
        "SPEC",
        "",
    ),
    row(
        "compliance",
        (0, 2),
        "the rules to follow",
        Text,
        "NAME",
        "\"openpgp",
    ),
    row(
        "default-new-key-algo",
        (0, 3),
        "the kind of a new key",
        Text,
        "ALGO",
        "",
    ),
    row(
        "trust-model",
        (0, 3),
        "how keys become valid",
        Text,
        "NAME",
        "",
    ),
    row("completes-needed", (0, 3), "", Signed, "N", ""),
    row("marginals-needed", (0, 3), "", Signed, "N", ""),
    row("max-cert-depth", (0, 3), "", Signed, "N", ""),
    group("ImportExport", 0, "Where keys come from"),
    row(
        "auto-key-locate",
        (0, 1),
        "how a key for an address is found",
        Text,
        "MECHANISMS",
        "",
    ),
    row(
        "auto-key-import",
        (0, 0),
        "take the key that a signature has with it",
        Nothing,
        "",
        "",
    ),
    row(
        "auto-key-retrieve",
        (0, 2),
        "ask a server for the key of a signature",
        Nothing,
        "",
        "",
    ),
    row(
        "include-key-block",
        (0, 0),
        "put the public key into signatures",
        Nothing,
        "",
        "",
    ),
    row("disable-dirmngr", (0, 2), "ask no servers", Nothing, "", ""),
    row("keyserver", (0, 3), "the server for keys", Text, "URL", ""),
    group("Keylist", 3, "Which keys count as the owner's"),
    row(
        "trusted-key",
        (LIST, 3),
        "a key to trust fully",
        Text,
        "KEYID",
        "",
    ),
    group("Security", 3, "What other programs ask for"),
    row(
        "default_pubkey_algo",
        (FIXED, 3),
        "",
        Text,
        "",
        "\"ed25519/cert,sign+cv25519/encr",
    ),
    row("compliance_de_vs", (FIXED, 3), "", Signed, "", "0"),
    row("use_keyboxd", (FIXED, 3), "", Signed, "", "0"),
];
const AGENT: &[Row] = &[
    group("Monitor", 0, "What the program tells"),
    row("verbose", (LIST | RUNTIME, 0), "tell more", Nothing, "", ""),
    row("quiet", (RUNTIME, 0), "tell less", Nothing, "", ""),
    row(
        "log-file",
        (RUNTIME, 1),
        "write messages to a file",
        File,
        "FILE",
        "",
    ),
    group("Configuration", 0, "What the agent does"),
    row(
        "enable-ssh-support",
        (0, 0),
        "hold the keys of ssh too",
        Nothing,
        "",
        "",
    ),
    row(
        "ssh-fingerprint-digest",
        (RUNTIME, 2),
        "the digest that names a key of ssh",
        Text,
        "ALGO",
        "\"sha256",
    ),
    group("Security", 0, "How long passphrases are remembered"),
    row(
        "default-cache-ttl",
        (RUNTIME, 0),
        "forget a passphrase that was not used for N seconds",
        Number,
        "N",
        "600",
    ),
    row(
        "default-cache-ttl-ssh",
        (RUNTIME, 1),
        "the same for the keys of ssh",
        Number,
        "N",
        "1800",
    ),
    row(
        "max-cache-ttl",
        (RUNTIME, 2),
        "forget every passphrase after N seconds",
        Number,
        "N",
        "7200",
    ),
    row(
        "max-cache-ttl-ssh",
        (RUNTIME, 2),
        "the same for the keys of ssh",
        Number,
        "N",
        "7200",
    ),
    row(
        "ignore-cache-for-signing",
        (RUNTIME, 0),
        "ask for each signature",
        Nothing,
        "",
        "",
    ),
    row(
        "no-allow-mark-trusted",
        (RUNTIME, 1),
        "let no program add to the list of trusted keys",
        Nothing,
        "",
        "",
    ),
    group("Passphrase policy", 1, "What a new passphrase must be like"),
    row(
        "enforce-passphrase-constraints",
        (RUNTIME, 2),
        "refuse a weak passphrase",
        Nothing,
        "",
        "",
    ),
    row(
        "min-passphrase-len",
        (RUNTIME, 1),
        "at least N characters",
        Number,
        "N",
        "8",
    ),
    row(
        "min-passphrase-nonalpha",
        (RUNTIME, 2),
        "at least N of them no letters",
        Number,
        "N",
        "1",
    ),
    row(
        "check-passphrase-pattern",
        (RUNTIME, 2),
        "none of the words and patterns in a file",
        File,
        "FILE",
        "",
    ),
    row(
        "check-sym-passphrase-pattern",
        (RUNTIME, 2),
        "the same for the passphrases of messages",
        File,
        "FILE",
        "",
    ),
    group("Pinentry", 1, "How a passphrase is asked for"),
    row(
        "no-allow-loopback-pinentry",
        (RUNTIME, 2),
        "let no other program ask instead",
        Nothing,
        "",
        "",
    ),
    row(
        "pinentry-timeout",
        (RUNTIME, 1),
        "give up after N seconds",
        Number,
        "N",
        "",
    ),
];
/// What gpg itself reads there for its requests, too.
const SERVERS: &[Row] = &[
    group("Network", 0, "How the servers are reached"),
    row("disable-http", (0, 1), "use no HTTP", Nothing, "", ""),
    row(
        "http-proxy",
        (0, 1),
        "send all requests to this proxy",
        Text,
        "URL",
        "",
    ),
    row(
        "honor-http-proxy",
        (0, 1),
        "use the proxy of the environment",
        Nothing,
        "",
        "",
    ),
    group("Keyserver", 0, "Where keys are found"),
    row(
        "keyserver",
        (0, 0),
        "the server for keys",
        Text,
        "URL",
        "\"hkps%3a//keys.openpgp.org",
    ),
];

pub struct Part {
    pub name: &'static str,
    pub about: &'static str,
    /// It is not where the user's commands are.
    is_hidden: bool,
    /// It is listed also where it is missing.
    pub is_ours: bool,
    pub rows: &'static [Row],
    pub server: Option<&'static Server>,
}
const fn part(name: &'static str, about: &'static str) -> Part {
    Part {
        name,
        about,
        is_hidden: false,
        is_ours: false,
        rows: &[],
        server: None,
    }
}
pub const PARTS: &[Part] = &[
    Part {
        is_ours: true,
        rows: GPG,
        ..part("gpg", "OpenPGP")
    },
    part("gpgsm", "S/MIME"),
    Part {
        is_hidden: true,
        server: Some(&place::KEYBOXD),
        ..part("keyboxd", "Public Keys")
    },
    Part {
        is_ours: true,
        rows: AGENT,
        server: Some(&place::GPG_AGENT),
        ..part("gpg-agent", "Private Keys")
    },
    Part {
        is_hidden: true,
        ..part("scdaemon", "Smartcards")
    },
    Part {
        is_hidden: true,
        ..part("tpm2daemon", "TPM")
    },
    Part {
        is_ours: true,
        rows: SERVERS,
        server: Some(&place::DIRMNGR),
        ..part("dirmngr", "Network")
    },
    Part {
        is_ours: true,
        ..part("pinentry", "Passphrase Entry")
    },
];
impl Part {
    /// Where its program is, or would be.
    pub fn path(&self) -> PathBuf {
        let folder = |name| folder(name).unwrap_or_default().join(self.name);
        match self.is_hidden {
            true => folder("libexecdir"),
            false => place::program(self.name).unwrap_or_else(|| folder("bindir")),
        }
    }
    pub fn row(&self, name: &str) -> Option<&'static Row> {
        let mut all = self.rows.iter().filter(|own| own.flags & GROUP == 0);
        all.find(|own| own.name == name)
    }
}
/// All of ours, and those of other packages that are here.
pub fn present() -> impl Iterator<Item = &'static Part> {
    PARTS
        .iter()
        .filter(|own| own.is_ours || own.path().is_file())
}
