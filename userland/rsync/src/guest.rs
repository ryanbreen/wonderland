//! A client of the daemon, whom nobody trusts: who it is, and which options it may send. A process serves only one.
use crate::{
    options::{self, Result},
    rules::matches,
    say::{Quit, REFUSED},
};
use std::sync::OnceLock;

/// Who is served, and where.
#[derive(Default)]
pub struct Guest {
    pub module: Vec<u8>,
    /// The folder of the module as its owner wrote it.
    pub path: Vec<u8>,
    pub host: Vec<u8>,
    pub address: Vec<u8>,
    pub user: Vec<u8>,
    pub refused: Vec<Refusal>,
    /// The character set of the module, without which nobody may ask for another one.
    pub charset: Option<Vec<u8>>,
}
static GUEST: OnceLock<Guest> = OnceLock::new();

/// This process serves GUEST from now on.
pub fn serve(guest: Guest) {
    let _ = GUEST.set(guest);
}
pub fn get() -> Option<&'static Guest> {
    GUEST.get()
}

/// A word of `refuse options`. A later one takes back what an earlier one said.
pub struct Refusal {
    allows: bool,
    pattern: String,
    wild: bool,
}
/// Read the words. One that can be no option is an error.
pub fn refusals(text: &[u8]) -> std::result::Result<Vec<Refusal>, String> {
    let text = String::from_utf8_lossy(text);
    let words = text.split_whitespace().map(|word| {
        let (allows, word) = word.strip_prefix('!').map_or((false, word), |word| (true, word));
        let wild = word.contains(['*', '?', '[']);
        let pattern = if wild { word.to_owned() } else { same(&options::named(word).ok_or_else(|| format!("there is no option {word}"))?) };
        Ok(Refusal { allows, pattern, wild })
    });
    words.collect()
}

/// What only the user of a program says to it, and never one side to the other. No configuration lets it in.
const NEVER: &[&str] = &[
    "daemon", "config", "dparam", "detach", "no-detach", "insecure-links", "no-insecure-links", "confine-root", "log-file",
    "log-file-format", "password-file", "early-input", "address", "port", "sockopts", "rsync-path", "remote-option", "write-batch",
    "read-batch", "copy-as", "contimeout", "outbuf", "help", "version",
];
/// What a wildcard does not refuse: without these no client can say what it wants.
const VITAL: &[&str] = &[
    "server", "sender", "rsh", "out-format", "dry-run", "secluded-args", "from0", "iconv",
    "checksum-seed", "write-devices",
];
/// Refused unless a word lets it in by its name.
const DEVICES: &[&str] = &["copy-devices", "write-devices"];
/// Other names of an option.
const SAME: &[(&str, &str)] = &[
    ("del", "delete-during"), ("remove-sent-files", "remove-source-files"), ("zc", "compress-choice"), ("zl", "compress-level"),
    ("zt", "compress-threads"), ("cc", "checksum-choice"), ("ignore-non-existing", "existing"), ("i-r", "inc-recursive"),
    ("old-d", "old-dirs"), ("protect-args", "secluded-args"), ("log-format", "out-format"), ("time-limit", "stop-after"),
    ("i-d", "implied-dirs"),
];
/// The name that the table below has for the option NAME, also behind `no-`.
fn same(name: &str) -> String {
    let (no, bare) = name.strip_prefix("no-").map_or(("", name), |bare| ("no-", bare));
    let bare = SAME.iter().find(|one| one.0 == bare).map_or(bare, |one| one.1);
    format!("{no}{bare}")
}
/// What each of these options stands for or brings with it, however it is written. It is refused with any of them.
const BRINGS: &[(&str, &[&str])] = &[
    ("archive", &["recursive", "links", "perms", "times", "group", "owner", "devices", "specials", "D"]),
    ("delete-before", &["delete"]), ("delete-during", &["delete"]), ("delete-delay", &["delete"]),
    ("delete-after", &["delete"]), ("delete-excluded", &["delete"]), ("delete-missing-args", &["delete"]),
    // Without another word, that is what --delete does.
    ("delete", &["delete-during"]),
    ("D", &["devices", "specials"]), ("no-D", &["no-devices", "no-specials"]), ("P", &["partial", "progress"]), ("F", &["filter"]),
    ("append", &["inplace"]), ("write-devices", &["inplace"]), ("old-dirs", &["dirs"]), ("compress-level", &["compress"]),
    ("append-verify", &["append", "inplace"]), ("backup-dir", &["backup"]), ("partial-dir", &["partial"]),
    ("compress-choice", &["compress"]), ("new-compress", &["compress"]), ("old-compress", &["compress"]),
    ("usermap", &["owner"]), ("groupmap", &["group"]), ("chown", &["owner", "group", "usermap", "groupmap"]), ("acls", &["perms"]),
];
/// A word that is one of these says the same of all that it stands for.
const SEVERAL: &[&str] = &["archive", "D", "P"];
fn brought(name: &str) -> &'static [&'static str] {
    BRINGS.iter().find(|one| one.0 == name).map_or(&[], |one| one.1)
}

impl Guest {
    /// Whether the words refuse the option NAME by itself.
    fn is_refused(&self, name: &str) -> bool {
        let letter = options::letter(name).map(char::from).map(String::from).unwrap_or_default();
        let mut refused = DEVICES.contains(&name) || name == "iconv" && self.charset.is_none();
        for word in &self.refused {
            let pattern = word.pattern.as_bytes();
            let hit = match word.wild {
                true => !VITAL.contains(&name) && !name.starts_with("no-") && (matches(pattern, name.as_bytes()) || matches(pattern, letter.as_bytes())),
                false => word.pattern == name || SEVERAL.contains(&&*word.pattern) && brought(&word.pattern).contains(&name),
            };
            // Nothing but `charset` allows a character set.
            if hit && !(word.allows && name == "iconv") {
                refused = !word.allows;
            }
        }
        refused
    }
    /// What of the option NAME the client may not send: the option, or one that it brings. SENDS says that this side has
    /// the files.
    fn refuses(&self, name: &str, sends: bool) -> Option<String> {
        let name = same(name);
        let of_delete = sends && name == "remove-source-files" && self.is_refused("delete");
        if NEVER.contains(&&*name) || of_delete || self.is_refused(&name) {
            return Some(name);
        }
        brought(&name).iter().find(|name| self.is_refused(name)).map(|name| (*name).to_owned())
    }
}
/// The gate for an option that this program has read: only what the client may send goes through. NAME is its long
/// name, and SENDS says that this side has the files. Those that the program itself was started with all do.
pub fn admit(name: &str, sends: bool) -> Result<()> {
    let Some(name) = get().and_then(|guest| guest.refuses(name, sends)) else { return Ok(()) };
    let letter = options::letter(&name).map_or(String::new(), |letter| format!(" (-{})", char::from(letter)));
    let name = if name.len() == 1 { format!("-{name}") } else { format!("--{name}{letter}") };
    Err(Quit::saying(4, REFUSED, format!("rsync: The server is configured to refuse {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn who_may_send_what() {
        for (words, sends, allowed, refused) in [
            ("", false, "recursive delete server sender rsh", "daemon config log-file copy-devices write-devices iconv insecure-links"),
            ("c delete", true, "recursive", "checksum delete delete-after del remove-source-files"),
            ("c delete", false, "remove-source-files", "checksum delete delete-excluded delete-missing-args"),
            ("delete-* !delete-during", true, "delete delete-during remove-source-files", "delete-after"),
            ("delete-*", true, "remove-source-files", "delete delete-missing-args"),
            ("* !a !v !compress*", false, "recursive verbose times D compress-choice compress-level server dry-run no-iconv from0", "checksum backup delete"),
            ("* !a !delete !delete-during", false, "delete del", "delete-after"),
            ("a", false, "verbose", "recursive D links archive"),
            ("archive*", false, "recursive", "archive"),
            ("!write-devices !iconv !daemon", false, "write-devices", "copy-devices iconv daemon"),
            ("no-iconv backup", false, "suffix", "no-iconv backup-dir backup"),
            ("no-*", false, "no-recursive no-iconv", ""),
            // However a client writes it, each option that it comes to is asked for.
            ("perms", false, "D recursive", "archive acls"),
            ("D", false, "recursive", "archive D devices specials"),
            ("P", false, "compress", "partial progress partial-dir P"),
            ("* !D !D", false, "D devices", "links"),
            ("no-inc-recursive no-devices", false, "inc-recursive no-specials", "no-i-r no-D"),
            ("compress inplace dirs groupmap", false, "owner", "compress-level zl append-verify old-d chown"),
        ] {
            let guest = Guest { refused: refusals(words.as_bytes()).unwrap(), ..Guest::default() };
            for name in allowed.split_whitespace() {
                assert!(guest.refuses(name, sends).is_none(), "{words}: {name}");
            }
            for name in refused.split_whitespace() {
                assert!(guest.refuses(name, sends).is_some(), "{words}: {name}");
            }
        }
        assert!(refusals(b"v bogus").is_err());
        assert!(Guest { charset: Some(b"utf-8".to_vec()), ..Guest::default() }.refuses("iconv", false).is_none());
    }
    #[test]
    fn the_tables_have_only_options() {
        let names = NEVER.iter().chain(VITAL).chain(DEVICES).chain(SEVERAL).chain(SAME.iter().flat_map(|(a, b)| [a, b])).chain(BRINGS.iter().flat_map(|(name, all)| all.iter().chain([name])));
        for name in names {
            assert_eq!(options::named(name).as_deref(), Some(*name));
        }
    }
}
