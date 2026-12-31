//! What `list` says of the algorithms. The rows are those of the original for what is here, so a
//! script finds each under the names that it knows.
use super::{
    args::{Any, Args, Asked, Flag, Missing, Rest, Row, SOURCES},
    files::Out,
    info::{cipher_commands, columns, commands, digest_commands, INTERFACE},
    Result,
};
use std::ffi::OsString;

/// Behind [NAME] the rows of each list: the numbers and names of one algorithm, or behind a minus
/// what the older lists call it. A manager of keys has its title and an equals sign in front.
const ROWS: &str = include_str!("lists.txt");
fn rows(list: &str) -> impl Iterator<Item = &'static str> + '_ {
    let mut lines = ROWS.lines();
    lines.find(|own| own.strip_prefix('[') == Some(&format!("{list}]")));
    lines.take_while(|own| !own.starts_with('['))
}

const LIST: &[Row] = &[
    ("1", Flag, "one name on each line, of commands"),
    ("select", Any("NAME"), "only the algorithms of this name"),
    ("commands", Flag, "the commands"),
    ("standard-commands", Flag, "the same"),
    ("digest-commands", Flag, "the digests that are commands"),
    ("cipher-commands", Flag, "the ciphers that are commands"),
    ("objects", Flag, "the object identifiers that have a name"),
    ("all-algorithms", Flag, "each list of algorithms"),
    ("digest-algorithms", Flag, "the digests"),
    ("cipher-algorithms", Flag, "the ciphers"),
    (
        "kdf-algorithms",
        Flag,
        "what makes keys of a secret or a password",
    ),
    ("mac-algorithms", Flag, "the codes with a key"),
    ("signature-algorithms", Flag, "the signatures"),
    (
        "key-exchange-algorithms",
        Flag,
        "how two keys agree on a secret",
    ),
    ("kem-algorithms", Flag, "how a key takes a secret in"),
    ("asymcipher-algorithms", Flag, "what encrypts for a key"),
    ("public-key-algorithms", Flag, "the kinds of keys"),
    ("public-key-methods", Flag, "what they are for"),
    (
        "key-managers",
        Flag,
        "the kinds of keys, and those for TLS alone",
    ),
    ("skey-managers", Flag, "the kinds of secret keys"),
    ("random-generators", Flag, "where random numbers come from"),
    ("random-instances", Flag, "the same for each use"),
    ("tls-groups", Flag, "the groups that TLS has"),
    ("all-tls-groups", Flag, "the same, with each name"),
    ("tls1_2", Flag, "those of TLS 1.2"),
    ("tls1_3", Flag, "those of TLS 1.3, as without this"),
    (
        "tls-signature-algorithms",
        Flag,
        "the signatures that TLS has",
    ),
    ("store-loaders", Flag, "from where keys are read"),
    ("providers", Flag, "who made these algorithms: one alone"),
    ("engines", Flag, "the same for the older kind of modules"),
    ("disabled", Flag, "what is not here"),
    ("verbose", Missing, ""),
    ("encoders", Missing, ""),
    ("decoders", Missing, ""),
    ("options", Missing, ""),
];
/// The lists come in this order, however they are asked for.
const ORDER: [&str; 27] = [
    "all-algorithms",
    "standard-commands",
    "commands",
    "random-instances",
    "random-generators",
    "digest-commands",
    "digest-algorithms",
    "kdf-algorithms",
    "mac-algorithms",
    "cipher-commands",
    "cipher-algorithms",
    "key-managers",
    "skey-managers",
    "signature-algorithms",
    "tls-signature-algorithms",
    "asymcipher-algorithms",
    "key-exchange-algorithms",
    "kem-algorithms",
    "tls-groups",
    "all-tls-groups",
    "public-key-algorithms",
    "public-key-methods",
    "store-loaders",
    "providers",
    "engines",
    "disabled",
    "objects",
];

struct Lists<'a> {
    out: Out,
    chosen: Option<&'a str>,
}
impl Lists<'_> {
    fn is_chosen(&self, names: &str) -> bool {
        self.chosen.is_none_or(|own| {
            let mut names = names.split(", ");
            names.any(|name| name.eq_ignore_ascii_case(own))
        })
    }
    fn rows(&mut self, list: &str) -> bool {
        let mut any = false;
        for row in rows(list).filter(|own| !own.starts_with('-')) {
            if self.is_chosen(row) {
                self.out.line(format!("  {}", provided(row)));
                any = true;
            }
        }
        any
    }
    /// The same, with a minus for a list without a row.
    fn plain(&mut self, list: &str) {
        if !self.rows(list) {
            self.out.line(" -");
        }
    }
    /// First what the older lists have, and then the rest.
    fn both(&mut self, list: &str, space: &str) {
        self.out.line(format!("{space}Legacy:"));
        for own in rows(list).filter_map(|own| own.strip_prefix("- ")) {
            self.out.line(format!("  {own}"));
        }
        self.out.line(format!("{space}Provided:"));
        self.rows(list);
    }
    fn managers(&mut self, list: &str) {
        for row in rows(list) {
            let Some((name, ids)) = row.split_once(" = ") else {
                continue;
            };
            if self.is_chosen(ids) {
                self.out.line(format!("  Name: {name}"));
                self.out.line("    Type: Provider Algorithm");
                self.out.line(format!("    IDs: {}", provided(ids)));
            }
        }
    }
    fn titled(&mut self, title: &str, list: &str) {
        self.out.line(title);
        self.rows(list);
    }
    /// Lists below titles, for what a key is good for.
    fn uses(&mut self, before: &str) {
        for (title, list) in [
            ("Encryption", "asymcipher"),
            ("Key Exchange", "key-exchange"),
            ("Signatures", "signature"),
            ("Key encapsulation", "kem"),
        ] {
            let more = match before != " " && list == "asymcipher" {
                true => "Asymmetric ",
                false => "",
            };
            self.out.line(format!("{before}{more}{title}:"));
            self.plain(list);
        }
    }
    fn all(&mut self) {
        self.out.line("Digests:");
        self.both("digest", " ");
        self.out.line("\nSymmetric Ciphers:");
        self.both("cipher", " ");
        self.titled("\nProvided KDFs and PDFs:", "kdf");
        self.titled("\nProvided MACs:", "mac");
        self.uses("\nProvided ");
        self.out.line("\nProvided Key managers:");
        self.managers("key-managers");
        self.titled("\nProvided STORE LOADERs:", "store-loaders");
    }
    /// One list by the name of its option.
    fn list(&mut self, name: &str, newer: bool) {
        let line = match name {
            "all-algorithms" => return self.all(),
            "digest-algorithms" => return self.both("digest", ""),
            "cipher-algorithms" => return self.both("cipher", ""),
            "kdf-algorithms" => return self.titled("Provided KDFs and PDFs:", "kdf"),
            "mac-algorithms" => return self.titled("Provided MACs:", "mac"),
            "signature-algorithms" => return self.plain("signature"),
            "key-exchange-algorithms" => return self.plain("key-exchange"),
            "kem-algorithms" => return self.plain("kem"),
            "asymcipher-algorithms" => return self.plain("asymcipher"),
            "key-managers" | "skey-managers" => return self.managers(name),
            "public-key-algorithms" => {
                self.out.line("Provided:\n Key Managers:");
                return self.managers("key-managers");
            }
            "public-key-methods" => {
                self.out.line("Provided:");
                return self.uses(" ");
            }
            "store-loaders" => return self.titled("Provided STORE LOADERs:", name),
            "random-generators" => return self.titled("Provided RNGs and seed sources:", name),
            "random-instances" => {
                for own in ["primary", "public", "private"] {
                    self.titled(&format!("{own}:"), "random-generators");
                    self.out.line("  state = ready");
                }
                return;
            }
            "providers" => {
                let version = INTERFACE.trim_start_matches("OpenSSL ");
                format!("Providers:\n  default\n    name: Wonderland\n    version: {version}\n    status: active")
            }
            "engines" => "Engines:\ndynamic".into(),
            "disabled" => format!(
                "Disabled algorithms:\n{}",
                rows(name).collect::<Vec<_>>().join("\n")
            ),
            "tls-groups" if !newer => rows("older-groups").collect(),
            "all-tls-groups" if !newer => rows("all-older-groups").collect(),
            _ => rows(name).collect(),
        };
        self.out.line(line);
    }
}
fn provided(row: &str) -> String {
    match row.contains(", ") {
        true => format!("{{ {row} }} @ default"),
        false => format!("{row} @ default"),
    }
}

pub fn list(args: &[OsString]) -> Result<()> {
    let tables = &[LIST, SOURCES];
    let own = match Args::read("list", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            return super::help("list [OPTION]...", "List what there is.", tables);
        }
    };
    let chosen = own.text("select");
    let mut lists = Lists {
        out: Out::standard(),
        chosen: chosen.as_deref(),
    };
    let newer = own.has("tls1_3") || !own.has("tls1_2");
    if own.given.iter().all(|own| own.0 == "1") {
        return Err(own.usage());
    }
    let groups = |own: &str| own.ends_with("tls-groups");
    let last = own.given.iter().rev().find(|own| groups(own.0));
    let given = ORDER.iter().filter(|name| own.has(name));
    let given = given.filter(|name| !groups(name) || last.is_some_and(|own| own.0 == **name));
    for (at, name) in given.enumerate() {
        if at > 0 {
            lists.out.line("");
        }
        let names = match *name {
            "commands" | "standard-commands" => commands(),
            "digest-commands" => digest_commands(),
            "cipher-commands" => cipher_commands(),
            "objects" => {
                for (number, short, long) in bu_tls::x509::OBJECTS {
                    lists.out.line(match short == long {
                        true => format!("{short} = {number}"),
                        false => format!("{short} = {long}, {number}"),
                    });
                }
                continue;
            }
            name => {
                lists.list(name, newer);
                continue;
            }
        };
        if own.has("1") {
            names.iter().for_each(|own| lists.out.line(own));
        } else {
            lists.out.add(columns(&names));
            lists.out.line("");
        }
    }
    lists.out.close()
}

/// Each older name is one that the commands know, and each digest and cipher of theirs is listed.
#[test]
fn the_lists_are_those_of_the_commands() {
    use super::{ciphers, digests};
    let names = |list| -> Vec<String> {
        let own = rows(list).filter_map(|own| own.strip_prefix("- "));
        let own = own.map(|own| own.split(" => ").next().unwrap());
        own.map(str::to_lowercase).collect()
    };
    let digests = names("digest");
    for name in &digests {
        assert!(super::digests::named(name).is_some(), "{name}");
    }
    for own in digests::ALL {
        assert!(digests.iter().any(|name| name == own.name), "{}", own.name);
    }
    let own = names("cipher");
    for name in ciphers::all() {
        assert!(own.contains(&name), "{name}");
    }
}
