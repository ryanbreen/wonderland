//! The options of the command line and of gpg.conf, and what they set.
use crate::{encrypt::For, generate, pass::Mode, signing::Note};
use bu_pgp::{
    algorithm::Hash,
    cipher::Cipher,
    files,
    options::{command, file, flag, number, parse_into, value, Given, Known},
    say::{shown, Console},
    trust::Model,
    verify::Shows,
};
use bu_secret::Secret;
use std::{ffi::OsString, path::PathBuf};

/// What this program does, and the options that change it.
const OWN: &[Known] = &[
    command("verify"),
    command("verify-files"),
    command("decrypt").or('d'),
    command("decrypt-files"),
    command("list-packets"),
    command("dearmor"),
    command("dearmour"),
    command("enarmor"),
    command("enarmour"),
    command("import"),
    command("fast-import"),
    command("show-keys"),
    command("show-key"),
    command("list-keys").or('k'),
    command("list-key"),
    command("list-public-keys"),
    command("list-sigs"),
    command("list-sig"),
    command("list-signatures"),
    command("check-sigs"),
    command("check-sig"),
    command("check-signatures"),
    command("list-secret-keys").or('K'),
    command("symmetric").or('c'),
    command("encrypt").or('e'),
    command("encrypt-files"),
    command("sign").or('s'),
    command("clear-sign"),
    command("clearsign"),
    command("detach-sign").or('b'),
    command("store"),
    command("quick-revoke-sig"),
    command("quick-sign-key"),
    command("quick-lsign-key"),
    command("sign-key"),
    command("lsign-key"),
    command("fingerprint"),
    command("export"),
    command("export-secret-keys"),
    command("export-secret-subkeys"),
    command("generate-key"),
    command("gen-key"),
    command("full-generate-key"),
    command("full-gen-key"),
    command("quick-generate-key"),
    command("quick-gen-key"),
    command("quick-add-key"),
    command("quick-add-adsk"),
    command("generate-designated-revocation"),
    command("desig-revoke"),
    command("export-secret-ssh-key"),
    command("quick-addkey"),
    command("quick-add-uid"),
    command("quick-adduid"),
    command("quick-revoke-uid"),
    command("quick-revuid"),
    command("quick-set-expire"),
    command("quick-set-primary-uid"),
    command("quick-update-pref"),
    command("generate-revocation"),
    command("gen-revoke"),
    command("change-passphrase"),
    command("passwd"),
    command("delete-keys"),
    command("delete-secret-keys"),
    command("delete-secret-and-public-keys"),
    command("import-ownertrust"),
    command("export-ownertrust"),
    command("export-ssh-key"),
    command("check-trustdb"),
    command("list-trustdb"),
    command("fix-trustdb"),
    command("rebuild-keydb-caches"),
    command("list-gcrypt-config"),
    command("update-trustdb"),
    command("quick-set-ownertrust"),
    command("edit-key"),
    command("key-edit"),
    command("card-status"),
    command("card-edit"),
    command("edit-card"),
    command("change-pin"),
    command("print-md"),
    command("print-mds"),
    command("gen-random"),
    command("list-config"),
    command("gpgconf-list"),
    command("gpgconf-test"),
    command("help").or('h'),
    command("version"),
    command("warranty"),
    command("dump-options"),
    command("dump-option-table"),
    flag("allow-non-selfsigned-uid"),
    flag("no-allow-non-selfsigned-uid"),
    flag("allow-weak-digest-algos"),
    flag("allow-weak-key-signatures"),
    flag("always-trust"),
    flag("armor").or('a'),
    flag("armour"),
    flag("no-armor"),
    flag("no-armour"),
    value("assert-pubkey-algo"),
    value("assert-signer"),
    flag("auto-check-trustdb"),
    flag("no-auto-check-trustdb"),
    flag("batch"),
    flag("no-batch"),
    value("command-fd"),
    value("command-file"),
    value("comment"),
    flag("no-comments"),
    value("completes-needed"),
    value("marginals-needed"),
    value("max-cert-depth"),
    flag("dry-run").or('n'),
    flag("emit-version"),
    flag("no-emit-version"),
    flag("no-version"),
    flag("enable-special-filenames"),
    value("export-filter"),
    value("import-filter"),
    value("export-options"),
    value("import-options"),
    value("faked-system-time"),
    flag("fixed-list-mode"),
    value("homedir"),
    flag("ignore-time-conflict"),
    value("keyid-format"),
    value("keyring"),
    value("primary-keyring"),
    flag("no-keyring"),
    flag("no-default-keyring"),
    value("known-notation"),
    value("list-options"),
    value("log-file"),
    value("logger-file"),
    value("logger-fd"),
    value("status-fd"),
    value("status-file"),
    flag("multifile"),
    flag("unwrap"),
    flag("no"),
    flag("yes"),
    flag("no-options"),
    value("options"),
    flag("no-permission-warning"),
    flag("no-tty"),
    value("output").or('o'),
    flag("quiet").or('q'),
    flag("verbose").or('v'),
    flag("no-verbose"),
    flag("require-cross-certification"),
    flag("no-require-cross-certification"),
    flag("require-backsigs"),
    flag("no-require-backsigs"),
    flag("show-keyring"),
    flag("show-notation"),
    flag("no-show-notation"),
    flag("show-policy-url"),
    flag("no-show-policy-url"),
    flag("skip-verify"),
    value("trust-model"),
    value("trustdb-name"),
    value("trusted-key"),
    value("verify-options"),
    value("weak-digest"),
    flag("with-colons"),
    flag("with-fingerprint"),
    flag("with-subkey-fingerprint"),
    flag("with-subkey-fingerprints"),
    flag("with-key-data"),
    flag("with-keygrip"),
    flag("with-secret"),
    flag("with-sig-list"),
    flag("with-sig-check"),
    flag("force-ocb"),
    flag("force-aead"),
    flag("ignore-mdc-error"),
    flag("rfc2440"),
    flag("rfc4880"),
    flag("rfc4880bis"),
    flag("openpgp"),
    flag("gnupg"),
    flag("pgp6"),
    flag("pgp7"),
    flag("pgp8"),
    flag("no-compress"),
    flag("for-your-eyes-only"),
    flag("no-for-your-eyes-only"),
    flag("allow-old-cipher-algos"),
    flag("textmode").or('t'),
    flag("no-textmode"),
    value("bzip2-compress-level"),
    value("chunk-size"),
    value("max-output"),
    value("cipher-algo"),
    value("compliance"),
    value("compress-algo"),
    value("compression-algo"),
    value("compress-level").or('z'),
    value("passphrase"),
    value("passphrase-fd"),
    value("passphrase-file"),
    value("passphrase-repeat"),
    value("personal-cipher-preferences"),
    value("personal-compress-preferences"),
    value("pinentry-mode"),
    value("agent-program"),
    flag("no-autostart"),
    flag("no-symkey-cache"),
    value("display"),
    value("lc-ctype"),
    value("lc-messages"),
    value("ttyname"),
    value("ttytype"),
    value("xauthority"),
    value("s2k-cipher-algo"),
    value("s2k-count"),
    value("s2k-digest-algo"),
    value("s2k-mode"),
    value("set-filename"),
    value("cert-digest-algo"),
    value("default-keyserver-url"),
    value("default-new-key-algo"),
    value("default-preference-list"),
    value("recipient").or('r'),
    value("hidden-recipient").or('R'),
    value("recipient-file").or('f'),
    value("hidden-recipient-file").or('F'),
    value("encrypt-to"),
    value("hidden-encrypt-to"),
    flag("no-encrypt-to"),
    flag("encrypt-to-default-key"),
    value("default-recipient"),
    flag("default-recipient-self"),
    flag("no-default-recipient"),
    value("default-key"),
    value("group"),
    value("ungroup"),
    flag("no-groups"),
    flag("throw-keyids"),
    flag("no-throw-keyids"),
    value("try-secret-key"),
    flag("try-all-secrets"),
    flag("skip-hidden-recipients"),
    flag("no-skip-hidden-recipients"),
    flag("show-session-key"),
    value("override-session-key"),
    value("override-session-key-fd"),
    flag("list-only"),
    flag("ask-cert-expire"),
    flag("no-ask-cert-expire"),
    flag("ask-cert-level"),
    flag("no-ask-cert-level"),
    flag("ask-sig-expire"),
    flag("no-ask-sig-expire"),
    flag("disable-signer-uid"),
    flag("no-escape-from-lines"),
    flag("escape-from-lines"),
    flag("not-dash-escaped"),
    flag("dash-escaped"),
    flag("force-sign-key"),
    value("cert-notation"),
    value("cert-policy-url"),
    value("default-cert-expire"),
    value("default-cert-level"),
    value("default-sig-expire"),
    value("digest-algo"),
    value("local-user").or('u'),
    value("personal-digest-preferences"),
    value("sender"),
    value("set-notation").or('N'),
    value("set-policy-url"),
    value("sig-keyserver-url"),
    value("sig-notation"),
    value("sig-policy-url"),
];
/// What asks a server, and what about it is up to the user.
const NET: &[Known] = &[
    command("receive-keys"),
    command("recv-keys"),
    command("send-keys"),
    command("search-keys"),
    command("refresh-keys"),
    command("fetch-keys"),
    command("locate-keys"),
    command("locate-external-keys"),
    flag("auto-key-import"),
    flag("no-auto-key-import"),
    value("auto-key-locate"),
    flag("no-auto-key-locate"),
    flag("auto-key-retrieve"),
    flag("no-auto-key-retrieve"),
    flag("disable-dirmngr"),
    flag("include-key-block"),
    flag("no-include-key-block"),
    value("keyserver"),
    value("keyserver-options"),
    flag("with-wkd-hash"),
];
/// The rest that others have.
const REST: &[Known] = &[
    command("server"),
    command("tofu-policy"),
];
/// Options for agents and the like, and old ones without any effect. A gpg.conf that has them is
/// fine.
const IDLE: &[&str] = &[
    "allow-freeform-uid",
    "no-allow-freeform-uid",
    "allow-secret-key-import",
    "bzip2-decompress-lowmem",
    "compress-keys",
    "compress-sigs",
    "disable-ccid",
    "disable-mdc",
    "no-disable-mdc",
    "exit-on-status-write-error",
    "expert",
    "no-expert",
    "force-mdc",
    "no-force-mdc",
    "force-v3-sigs",
    "no-force-v3-sigs",
    "force-v4-certs",
    "no-force-v4-certs",
    "full-timestrings",
    "no-greeting",
    "ignore-crc-error",
    "ignore-valid-from",
    "legacy-list-mode",
    "interactive",
    "lock-multiple",
    "lock-never",
    "lock-once",
    "no-mdc-warning",
    "preserve-permissions",
    "no-random-seed-file",
    "require-secmem",
    "no-require-secmem",
    "no-secmem-warning",
    "no-show-photos",
    "no-sig-cache",
    "use-agent",
    "no-use-agent",
    "no-use-embedded-filename",
    "utf8-strings",
    "no-utf8-strings",
    "no-mangle-dos-filenames",
];
const IDLE_WITH: &[&str] = &[
    "aead-algo",
    "charset",
    "compatibility-flags",
    "debug",
    "debug-level",
    "dirmngr-program",
    "display-charset",
    "input-size-hint",
    "key-origin",
    "personal-aead-preferences",
    "photo-viewer",
    "request-origin",
    "secret-keyring",
    "temp-directory",
];
/// All that the program knows.
fn table() -> Vec<Known> {
    let mut all = [OWN, NET, REST].concat();
    all.extend(IDLE.iter().map(|own| {
        let own = flag(own);
        match own.name {
            "interactive" => own.or('i'),
            _ => own,
        }
    }));
    all.extend(IDLE_WITH.iter().map(|own| value(own)));
    all
}
/// Why a command is not here. Nothing for one that is.
pub fn why(name: &str) -> &'static str {
    let has = |all: &[Known]| all.iter().any(|own| own.name == name);
    match () {
        () if has(REST) => "but it has no more than that yet",
        () => "",
    }
}
/// The names of a command that mean the same.
fn plain(name: &'static str) -> &'static str {
    match name {
        "list-key" | "list-public-keys" | "fingerprint" => "list-keys",
        "list-sig" | "list-signatures" => "list-sigs",
        "check-sig" | "check-signatures" => "check-sigs",
        "show-key" => "show-keys",
        "dearmour" => "dearmor",
        "enarmour" => "enarmor",
        "key-edit" => "edit-key",
        "card-edit" => "edit-card",
        "fast-import" => "import",
        "verify-files" => "verify",
        "decrypt-files" => "decrypt",
        "encrypt-files" => "encrypt",
        "clearsign" => "clear-sign",
        "gen-key" => "generate-key",
        "full-gen-key" => "full-generate-key",
        "quick-gen-key" => "quick-generate-key",
        "quick-addkey" => "quick-add-key",
        "quick-adduid" => "quick-add-uid",
        "quick-revuid" => "quick-revoke-uid",
        "desig-revoke" => "generate-designated-revocation",
        "gen-revoke" => "generate-revocation",
        "passwd" => "change-passphrase",
        "receive-keys" => "recv-keys",
        own => own,
    }
}

/// A way to the key of somebody whose address is known.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// The keyrings, which come first unless the list names them, or says that nothing does.
    Local,
    NoLocal,
    Cert,
    Dane,
    Directory,
    /// Those that are asked for all keys, and one for this.
    Servers,
    Server(String),
    /// The servers of the domain that speak LDAP, and the directory of another system.
    Ldap,
    Ntds,
}
impl Way {
    fn read(name: &str) -> Option<Self> {
        Some(match &name.to_ascii_lowercase()[..] {
            "local" => Self::Local,
            "nodefault" => Self::NoLocal,
            "cert" => Self::Cert,
            "dane" => Self::Dane,
            "wkd" => Self::Directory,
            "keyserver" => Self::Servers,
            "ldap" => Self::Ldap,
            "ntds" => Self::Ntds,
            _ if name.contains("://") => Self::Server(name.to_owned()),
            _ => return None,
        })
    }
}
/// How key IDs are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Ids {
    #[default]
    None,
    Short,
    Long,
}
/// What a listing shows.
#[derive(Clone, Debug)]
pub struct Lists {
    pub usage: bool,
    pub validity: bool,
    pub users: bool,
    pub subkeys: bool,
    pub ring: bool,
    pub ends: bool,
    pub policy: bool,
    pub standard: bool,
    pub others: bool,
    pub keyserver: bool,
    pub mailboxes: bool,
    /// The kinds of the subpackets that a program gets to see.
    pub subs: Vec<u8>,
}
impl Default for Lists {
    fn default() -> Self {
        Self {
            usage: true,
            validity: true,
            users: false,
            subkeys: false,
            ring: false,
            ends: false,
            policy: false,
            standard: false,
            others: false,
            keyserver: false,
            mailboxes: false,
            subs: Vec::new(),
        }
    }
}
/// What is taken from a file with keys.
#[derive(Clone, Debug, Default)]
pub struct Imports {
    pub local: bool,
    pub keep_owner: bool,
    pub show: bool,
    pub only_show: bool,
    pub merge_only: bool,
    pub clean: bool,
    pub minimal: bool,
    pub own_sigs: bool,
    pub export: bool,
    pub fast: bool,
}
impl Imports {
    fn rows(&mut self) -> Vec<Switch<'_>> {
        vec![
            (
                "import-local-sigs",
                "take signatures that are for one place only",
                Some(&mut self.local),
            ),
            (
                "keep-ownertrust",
                "keep the ownertrust of keys that are new",
                Some(&mut self.keep_owner),
            ),
            (
                "fast-import",
                "do not check the trustdb at the end",
                Some(&mut self.fast),
            ),
            (
                "import-show",
                "show the keys that are imported",
                Some(&mut self.show),
            ),
            (
                "show-only",
                "show the keys and import none",
                Some(&mut self.only_show),
            ),
            (
                "merge-only",
                "import only what is about keys that are there",
                Some(&mut self.merge_only),
            ),
            (
                "import-clean",
                "leave out what is of no use",
                Some(&mut self.clean),
            ),
            (
                "import-minimal",
                "leave out all that a key can do without",
                Some(&mut self.minimal),
            ),
            (
                "self-sigs-only",
                "leave out the signatures of others",
                Some(&mut self.own_sigs),
            ),
            (
                "import-export",
                "write the keys out and import none",
                Some(&mut self.export),
            ),
            ("repair-keys", "", None),
            ("repair-pks-subkey-bug", "", None),
            ("bulk-import", "", None),
            ("restore", "", None),
            ("import-restore", "", None),
        ]
    }
}
#[derive(Clone, Debug)]
pub struct Exports {
    pub local: bool,
    pub pictures: bool,
    pub clean: bool,
    pub minimal: bool,
    pub dane: bool,
    pub sensitive: bool,
}
impl Default for Exports {
    fn default() -> Self {
        Self {
            local: false,
            pictures: true,
            clean: false,
            minimal: false,
            dane: false,
            sensitive: false,
        }
    }
}
impl Exports {
    fn rows(&mut self) -> Vec<Switch<'_>> {
        vec![
            (
                "export-local-sigs",
                "write signatures that are for one place only",
                Some(&mut self.local),
            ),
            (
                "export-attributes",
                "write pictures and the like",
                Some(&mut self.pictures),
            ),
            (
                "export-sensitive-revkeys",
                "write who may revoke, even if this is a secret",
                Some(&mut self.sensitive),
            ),
            (
                "export-clean",
                "leave out what is of no use",
                Some(&mut self.clean),
            ),
            (
                "export-minimal",
                "leave out all that a key can do without",
                Some(&mut self.minimal),
            ),
            (
                "export-dane",
                "write records for the domain name system",
                Some(&mut self.dane),
            ),
            ("backup", "", None),
            ("export-backup", "", None),
        ]
    }
}

/// One whom a message is for: a key by its name, or the first one in a file.
#[derive(Clone, Debug)]
pub struct To {
    pub name: OsString,
    pub file: bool,
    pub hidden: bool,
}
#[derive(Default)]
pub struct Settings {
    pub command: &'static str,
    /// Each operand is a file of its own.
    pub many: bool,
    /// --decrypt takes the encryption away, and nothing else.
    pub unwraps: bool,
    pub armor: Option<bool>,
    pub output: Option<OsString>,
    pub yes: bool,
    pub no: bool,
    pub no_tty: bool,
    pub dry_run: bool,
    pub commands: Option<OsString>,
    pub comments: Vec<String>,
    pub version: u8,
    pub special: bool,
    /// The home folder, and whether it is the usual one, which is made where it is missing.
    pub home: PathBuf,
    pub usual_home: bool,
    /// The keyrings by their names, and which of them gets new keys.
    pub rings: Vec<OsString>,
    pub primary: Option<OsString>,
    pub no_default: bool,
    pub no_rings: bool,
    pub no_warning: bool,
    pub model: Option<Model>,
    pub trust_file: Option<OsString>,
    pub trusted: Vec<OsString>,
    /// How many of these stand in the file with options.
    pub always_trusted: usize,
    pub marginals: Option<u8>,
    pub completes: Option<u8>,
    pub depth: Option<u8>,
    pub checks_trust: bool,
    pub any_time: bool,
    pub any_digest: bool,
    pub weak_vouchers: bool,
    pub crossed: bool,
    pub weak: Vec<Hash>,
    pub known: Vec<String>,
    pub no_own_word: bool,
    pub skip_verify: bool,
    pub signers: Vec<Vec<u8>>,
    pub kinds: Vec<String>,
    pub verify: Shows,
    pub ids: Ids,
    /// `0x` in front of key IDs.
    pub hex_ids: bool,
    pub prints: u8,
    pub sub_prints: bool,
    pub colons: bool,
    pub grips: bool,
    pub key_data: bool,
    /// Whether a listing says which keys have a private part here.
    pub with_secret: bool,
    pub sig_list: bool,
    pub sig_check: bool,
    pub lists: Lists,
    pub imports: Imports,
    pub exports: Exports,
    pub import_filters: Vec<String>,
    pub export_filters: Vec<String>,
    pub passphrase: Option<Secret>,
    pub pinentry: Mode,
    pub repeat: u8,
    pub agent: crate::agent::Options,
    pub standard: For,
    pub cipher: Option<Cipher>,
    pub ciphers: Vec<Cipher>,
    pub allows_old: bool,
    pub s2k_mode: u8,
    pub s2k_count: u8,
    pub s2k_hash: Option<Hash>,
    pub s2k_cipher: Option<Cipher>,
    /// How data are compressed: by the number of the algorithm, and how hard.
    pub packing: Option<u8>,
    pub packings: Vec<u8>,
    pub level: Option<u8>,
    pub bzip2_level: Option<u8>,
    /// Data in parts with a tag each, and how large these are.
    pub parts: bool,
    pub part_size: u8,
    /// How many bytes the text of a message may have.
    pub most: Option<u64>,
    pub text: bool,
    pub set_name: Option<OsString>,
    pub eyes_only: bool,
    pub takes_unprotected: bool,
    /// The hash for signatures over keys, and what a new key is like.
    pub cert_hash: Option<Hash>,
    pub server: Option<String>,
    /// Who is asked for keys in the place of those that dirmngr.conf names, and whether anybody is.
    pub keyserver: Option<String>,
    pub no_servers: bool,
    pub honors_server: bool,
    pub net_imports: Imports,
    pub net_exports: Exports,
    /// The ways to the key of somebody whom a person names.
    pub locate: Option<Vec<Way>>,
    /// Whether the key of a signature is taken out of it, or from others, and is put into it.
    pub key_import: bool,
    pub key_retrieve: bool,
    pub key_block: bool,
    pub wkd_hash: bool,
    pub new_algorithm: Option<String>,
    pub likes: Option<String>,
    /// Whom messages are for, who else always gets them, hidden or not, and who gets those that
    /// nobody was named for.
    pub to: Vec<To>,
    pub always_to: Vec<(OsString, bool)>,
    pub no_always_to: bool,
    pub to_own_key: bool,
    pub usual_to: Option<OsString>,
    pub to_self: bool,
    pub hides: bool,
    pub groups: Vec<(String, Vec<OsString>)>,
    /// The keys that are one's own where there are several.
    pub own_keys: Vec<OsString>,
    /// Which private keys are tried first, whether all are, and whether a hidden key is searched.
    pub tries: Vec<OsString>,
    pub tries_all: bool,
    pub skips_hidden: bool,
    pub shows_key: bool,
    pub message_key: Option<(Cipher, Secret)>,
    pub only_lists: bool,
    /// Whose keys sign, and by which addresses, if a signature has one at all.
    pub users: Vec<OsString>,
    pub senders: Vec<Vec<u8>>,
    pub no_signer: bool,
    /// Signatures stand in a file of their own.
    pub detached: bool,
    pub digest: Option<Hash>,
    pub hashes: Vec<Hash>,
    /// What is said in signatures over data, and in those over keys.
    pub sig_notes: Vec<Note>,
    pub sig_pages: Vec<Note>,
    pub sig_servers: Vec<Note>,
    pub sig_expires: Option<String>,
    pub asks_sig_end: bool,
    pub cert_notes: Vec<Note>,
    pub cert_pages: Vec<Note>,
    pub cert_expires: Option<String>,
    pub asks_cert_end: bool,
    /// How well the owner of a key is known.
    pub cert_level: u8,
    pub asks_level: bool,
    /// A key is signed once more by the same one.
    pub signs_again: bool,
    /// How a clear text is written.
    pub not_escaped: bool,
    pub leaves_from: bool,
    /// Why the options cannot stand as they are.
    pub wrong: Option<&'static str>,
}

type Told<T> = Result<T, String>;
pub const CONFLICT: &str = "conflicting commands";
/// What a message can be, where the first bit is for its signatures, the second one for the owners
/// of keys, and the third one for a passphrase.
const MESSAGE: [&str; 8] = [
    "",
    "sign",
    "encrypt",
    "sign-encrypt",
    "symmetric",
    "sign-symmetric",
    "encrypt-symmetric",
    "sign-encrypt-symmetric",
];
fn message(own: &str) -> Option<usize> {
    let at = MESSAGE.iter().position(|one| *one == own);
    at.filter(|at| *at > 0)
}
/// Something like `!name@example.org=text`, where `!` asks for a reader who knows what it means.
pub fn notation(raw: &[u8]) -> Result<Note, &'static str> {
    let (critical, raw) = match raw.strip_prefix(b"!") {
        Some(own) => (true, own),
        None => (false, raw),
    };
    let odd = "a notation name must have only printable characters or spaces, and end with an '='";
    let at = raw.iter().position(|b| *b == b'=').ok_or(odd)?;
    let (name, text) = (&raw[..at], &raw[at + 1..]);
    if !name.iter().all(|b| matches!(b, b' '..=b'~')) {
        return Err(odd);
    }
    match name.iter().filter(|b| **b == b'@').count() {
        0 => return Err("a user notation name must contain the '@' character"),
        1 => {}
        _ => return Err("a notation name must not contain more than one '@' character"),
    }
    if text.iter().any(u8::is_ascii_control) || std::str::from_utf8(text).is_err() {
        return Err("a notation value must not use any control characters");
    }
    if name.len().max(text.len()) > 8192 {
        return Err("a notation is too long");
    }
    let (name, text) = (name.to_vec(), text.to_vec());
    Ok(Note {
        critical,
        name,
        text,
    })
}
/// The address of a page, with `!` in front as above.
fn page(raw: &[u8]) -> Note {
    let own = raw.strip_prefix(b"!");
    Note {
        critical: own.is_some(),
        name: Vec::new(),
        text: own.unwrap_or(raw).to_vec(),
    }
}
pub fn packing_name(own: u8) -> &'static str {
    ["Uncompressed", "ZIP", "ZLIB", "BZIP2"]
        .get(usize::from(own))
        .copied()
        .unwrap_or("?")
}
/// An error that is told before the word for a script, so that nobody tells it again.
fn told(con: &Console, text: impl std::fmt::Display) -> String {
    con.log(text);
    String::new()
}
/// The key of a message as `9:` and its bytes.
fn message_key(raw: &[u8]) -> Option<(Cipher, Secret)> {
    let at = raw.iter().position(|b| *b == b':')?;
    let number = std::str::from_utf8(&raw[..at]).ok()?.parse().ok()?;
    let own = Secret(bu_pgp::say::unhex(&raw[at + 1..])?);
    Some((Cipher(number), own))
}
/// How data are compressed, by its name or as `Z1`.
pub fn packing(own: &str) -> Option<u8> {
    let own = own.to_ascii_lowercase();
    let names = [
        ["none", "uncompressed", "z0"],
        ["zip", "z1", "zip"],
        ["zlib", "z2", "zlib"],
        ["bzip2", "z3", "bzip2"],
    ];
    names
        .iter()
        .position(|all| all.contains(&&own[..]))
        .map(|own| own as u8)
}
/// A name of an option within a list, what it does, and its switch.
type Switch<'a> = (&'static str, &'static str, Option<&'a mut bool>);
/// Set the switches that a list names. True where it asks for help instead.
/// Take the kinds of subpackets out of the options of a list: `show-sig-subpackets="2,27"`.
fn subpackets(list: &str) -> Option<(String, Option<Vec<u8>>)> {
    const NAME: &str = "show-sig-subpackets";
    let (mut rest, mut own) = (String::new(), None);
    let mut left = list;
    while let Some(at) = left.find(NAME) {
        let (front, behind) = left.split_at(at);
        let behind = &behind[NAME.len()..];
        let (front, on) = match front.strip_suffix("no-") {
            Some(own) => (own, false),
            None => (front, true),
        };
        rest.push_str(front);
        let (value, behind) = match behind.strip_prefix("=\"") {
            Some(own) => own.split_once('"').unwrap_or((own, "")),
            None => match behind.strip_prefix('=') {
                Some(own) => own.split_at(own.find([',', ' ']).unwrap_or(own.len())),
                None => {
                    let end = behind.find([',', ' ']).unwrap_or(behind.len());
                    if end > 0 {
                        // Another option, whose name only begins this way.
                        rest.push_str(NAME);
                        left = behind;
                        continue;
                    }
                    own = Some(if on { (1..=127).collect() } else { Vec::new() });
                    left = behind;
                    continue;
                }
            },
        };
        let words = value.split([',', ' ']).filter(|own| !own.is_empty());
        let kinds = words.map(|own| own.parse().ok().filter(|own| (1..=127).contains(own)));
        own = Some(kinds.collect::<Option<Vec<u8>>>()?);
        if !on {
            own = Some(Vec::new());
        }
        left = behind;
    }
    rest.push_str(left);
    Some((rest, own))
}
fn switches(what: &str, list: &str, mut table: Vec<Switch<'_>>, con: &Console) -> Told<bool> {
    if list == "help" {
        let width = table.iter().map(|own| own.0.len()).max().unwrap_or(0);
        for (name, text, _) in table.iter().filter(|own| !own.1.is_empty()) {
            con.line(format!("{name:width$}  {text}"));
        }
        return Ok(true);
    }
    for word in list.split([',', ' ']).filter(|own| !own.is_empty()) {
        let name = word.split('=').next().unwrap_or(word);
        let (on, name) = match name.strip_prefix("no-") {
            Some(own) => (false, own),
            None => (true, name),
        };
        let whole = table.iter().position(|own| own.0 == name);
        let mut fits = (0..table.len()).filter(|at| table[*at].0.starts_with(name));
        let at = whole.or_else(|| match (fits.next(), fits.next()) {
            (own, None) => own,
            _ => None,
        });
        let Some(at) = at else {
            con.log(format_args!("unknown option '{}'", shown(word.as_bytes())));
            return Err(format!("invalid {what} options"));
        };
        if let Some(own) = &mut table[at].2 {
            **own = on;
        }
    }
    Ok(false)
}

/// What the words of the command line and the files with options say.
pub fn read(
    args: impl Iterator<Item = OsString>,
    con: &Console,
) -> Told<(Settings, Vec<OsString>)> {
    let table = table();
    let mut given = Vec::new();
    let operands = parse_into(&table, args, &mut given);
    // A script learns of a mistake wherever it is.
    let tells = |own: &&Given| {
        matches!(
            own.name,
            "status-fd" | "status-file" | "logger-fd" | "logger-file" | "log-file"
        )
    };
    for own in given.iter().filter(tells) {
        files::channel(own.name, &own.value, con)?;
    }
    let operands = operands?;
    let mut set = Settings {
        checks_trust: true,
        crossed: true,
        repeat: 1,
        s2k_mode: 3,
        s2k_count: 255,
        part_size: 16,
        // Anybody may add signatures to a key that is in a key server.
        net_imports: Imports {
            own_sigs: true,
            ..Imports::default()
        },
        ..Settings::default()
    };
    let of = |name: &str| given.iter().rev().find(|own| own.name == name);
    let folder = of("homedir").map(|own| &own.value[..]);
    set.home = files::folder(folder);
    let named = folder.is_some_and(|own| !own.is_empty())
        || std::env::var_os("GNUPGHOME").is_some_and(|own| !own.is_empty());
    set.usual_home = !named || set.home == files::home().join(".gnupg");
    // The file comes first, so that the command line has the last word.
    let asked = of("options").map(|own| files::expanded(&own.value));
    let usual = set.home.join("gpg.conf");
    let path = match (&asked, of("no-options")) {
        (Some(own), _) => Some(own),
        (None, None) => Some(&usual),
        _ => None,
    };
    let mut from_file = Vec::new();
    if let Some(path) = path {
        let name = shown(path.as_os_str().as_encoded_bytes());
        match std::fs::read(path) {
            Ok(raw) => {
                let own = file(&table, &raw);
                from_file = own.map_err(|(line, why)| format!("{name}:{line}: {why}"))?;
            }
            Err(e) if asked.is_some() => {
                return Err(format!("option file '{name}': {}", bu_diag::file_error(&e)));
            }
            Err(_) => {}
        }
    }
    for own in from_file
        .iter()
        .filter(|own| own.name != "homedir" && own.name != "options")
    {
        if tells(&own) && !given.iter().any(|own| tells(&own)) {
            files::channel(own.name, &own.value, con)?;
        }
        set.take(own, con)?;
    }
    set.always_trusted = set.trusted.len();
    for own in &given {
        if table
            .iter()
            .any(|one| one.name == own.name && one.is_command)
        {
            set.choose(own.name)?;
        } else if set.take(own, con)? {
            set.command = "help-shown";
        }
    }
    if of("fingerprint").is_some() {
        let count = given.iter().filter(|own| own.name == "fingerprint").count();
        set.prints = set.prints.saturating_add(count.min(9) as u8);
    }
    let signs = set.command.starts_with("sign") || set.command == "clear-sign";
    if set.many && signs {
        set.wrong = Some("--multifile has no signatures: each file needs a run of its own");
    } else if set.detached && set.command.starts_with("sign-encrypt") {
        set.wrong =
            Some("a signature of its own cannot be encrypted here: use --sign with --encrypt");
    }
    Ok((set, operands))
}
impl Settings {
    /// Keep the first value that is not one, which is told when all options are known.
    fn takes_right<T>(&mut self, own: Option<T>, text: &'static str) {
        if own.is_none() {
            self.wrong.get_or_insert(text);
        }
    }
    /// Take a command. There is only one for each run.
    fn choose(&mut self, name: &'static str) -> Told<()> {
        let own = plain(name);
        let lists = [
            "list-keys",
            "list-sigs",
            "check-sigs",
            "list-secret-keys",
            "show-keys",
        ];
        self.many |= name.ends_with("-files");
        self.detached |= own == "detach-sign";
        let own = if own == "detach-sign" { "sign" } else { own };
        let both = (message(self.command), message(own));
        if let (Some(old), Some(more)) = both {
            self.command = MESSAGE[old | more];
            return Ok(());
        }
        match self.command {
            "" => self.command = own,
            now if now == own => {}
            "sign" if own == "clear-sign" => self.command = own,
            "clear-sign" if own == "sign" => {}
            // A listing with fingerprints.
            now if name == "fingerprint" && lists.contains(&now) => {}
            _ => return Err(CONFLICT.into()),
        }
        Ok(())
    }
    /// One option. True where it asked for help about itself.
    fn take(&mut self, own: &Given, con: &Console) -> Told<bool> {
        let value = &own.value;
        let text = || value.to_string_lossy().into_owned();
        let small = || number(value).clamp(0, 255) as u8;
        match own.name {
            "armor" | "armour" => self.armor = Some(true),
            "no-armor" | "no-armour" => self.armor = Some(false),
            "output" => self.output = Some(value.clone()),
            "batch" => con.batch.set(true),
            "no-batch" => con.batch.set(false),
            "yes" => self.yes = true,
            "no" => self.no = true,
            "no-tty" => self.no_tty = true,
            "dry-run" => self.dry_run = true,
            "quiet" => con.quiet.set(true),
            "verbose" => con.verbose.set(con.verbose.get().saturating_add(1)),
            "no-verbose" => con.verbose.set(0),
            "command-fd" | "command-file" => {
                let bad = || format!("{} is invalid: Bad file descriptor", own.name);
                let by_number = own.name == "command-fd";
                let number = number(value);
                if by_number && number >= 0 {
                    files::descriptor(number).map_err(|_| bad())?;
                    let raw = format!("-&{number}");
                    self.commands = Some(raw.into());
                } else if !by_number {
                    self.commands = Some(value.clone());
                }
            }
            "comment" => self.comments.push(shown(value.as_encoded_bytes())),
            "no-comments" => self.comments.clear(),
            "emit-version" => self.version = 1,
            "no-emit-version" | "no-version" => self.version = 0,
            "enable-special-filenames" => self.special = true,
            "multifile" => self.many = true,
            "unwrap" => self.unwraps = true,
            "keyring" => self.rings.push(value.clone()),
            "primary-keyring" => {
                self.rings.push(value.clone());
                self.primary = Some(value.clone());
            }
            "no-default-keyring" => self.no_default = true,
            "no-keyring" => self.no_rings = true,
            "no-permission-warning" => self.no_warning = true,
            "always-trust" => self.model = Some(Model::Always),
            "trust-model" => {
                self.model = match &text().to_ascii_lowercase()[..] {
                    "pgp" => Some(Model::Pgp),
                    "classic" => Some(Model::Classic),
                    "direct" => Some(Model::Direct),
                    "always" => Some(Model::Always),
                    "auto" => None,
                    "tofu" | "tofu+pgp" => {
                        return Err(format!("the trust model '{}' is not here", text()));
                    }
                    _ => {
                        let own = shown(value.as_encoded_bytes());
                        return Err(format!("unknown trust model '{own}'"));
                    }
                }
            }
            "trustdb-name" => self.trust_file = Some(value.clone()),
            "trusted-key" => self.trusted.push(value.clone()),
            "marginals-needed" => match number(value) {
                own @ 2..=255 => self.marginals = Some(own as u8),
                _ => return Err("marginals-needed must be greater than 1".into()),
            },
            "completes-needed" => match number(value) {
                own @ 1..=255 => self.completes = Some(own as u8),
                _ => return Err("completes-needed must be greater than 0".into()),
            },
            "max-cert-depth" => match small() {
                own @ 1..=255 => self.depth = Some(own),
                0 => return Err("max-cert-depth must be in the range from 1 to 255".into()),
            },
            "auto-check-trustdb" => self.checks_trust = true,
            "no-auto-check-trustdb" => self.checks_trust = false,
            "ignore-time-conflict" => self.any_time = true,
            "allow-weak-digest-algos" => self.any_digest = true,
            "allow-weak-key-signatures" => self.weak_vouchers = true,
            "require-cross-certification" | "require-backsigs" => self.crossed = true,
            "no-require-cross-certification" | "no-require-backsigs" => self.crossed = false,
            "weak-digest" => self.weak.push(files::weak(value)?),
            "known-notation" => self.known.push(text()),
            "allow-non-selfsigned-uid" => self.no_own_word = false,
            "no-allow-non-selfsigned-uid" => self.no_own_word = true,
            "skip-verify" => self.skip_verify = true,
            "assert-signer" => {
                let own = value.as_encoded_bytes();
                if bu_pgp::say::unhex(own).is_some_and(|own| own.len() >= 20) {
                    self.signers.push(own.to_vec());
                } else {
                    let read = std::fs::read(files::expanded(value));
                    let raw = read.map_err(|e| {
                        let name = shown(own);
                        format!("can't open '{name}': {}", bu_diag::file_error(&e))
                    })?;
                    let lines = raw.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
                    let lines = lines.filter(|own| !own.is_empty() && own[0] != b'#');
                    self.signers.extend(lines.map(<[u8]>::to_vec));
                    // A list without anybody asserts nothing, so nobody fits it.
                    self.signers.push(Vec::new());
                }
            }
            "assert-pubkey-algo" => {
                let list = text();
                let list = list.split([',', ' ']).filter(|own| !own.is_empty());
                self.kinds.extend(list.map(String::from));
            }
            "faked-system-time" => self.fake(value, con)?,
            "keyid-format" => {
                (self.ids, self.hex_ids) = match &text().to_ascii_lowercase()[..] {
                    "none" => (Ids::None, false),
                    "short" => (Ids::Short, false),
                    "long" => (Ids::Long, false),
                    "0xshort" => (Ids::Short, true),
                    "0xlong" => (Ids::Long, true),
                    _ => {
                        let own = shown(value.as_encoded_bytes());
                        return Err(format!("unknown keyid-format '{own}'"));
                    }
                }
            }
            "with-colons" => self.colons = true,
            "with-fingerprint" => self.prints = self.prints.saturating_add(1),
            "with-subkey-fingerprint" | "with-subkey-fingerprints" => self.sub_prints = true,
            "with-keygrip" => self.grips = true,
            "with-key-data" => (self.key_data, self.grips) = (true, true),
            "with-secret" => self.with_secret = true,
            "with-wkd-hash" => self.wkd_hash = true,
            "with-sig-list" => self.sig_list = true,
            "with-sig-check" => self.sig_check = true,
            "show-keyring" => self.lists.ring = true,
            "show-notation" | "no-show-notation" => {
                let on = own.name == "show-notation";
                (self.verify.standard, self.verify.others) = (on, on);
                (self.lists.standard, self.lists.others) = (on, on);
            }
            "show-policy-url" | "no-show-policy-url" => {
                let on = own.name == "show-policy-url";
                (self.verify.policy, self.lists.policy) = (on, on);
            }
            "verify-options" => return self.verify_options(&text(), con),
            "list-options" => return self.list_options(&text(), con),
            "import-options" => return self.import_options(&text(), con),
            "export-options" => return self.export_options(&text(), con),
            "keyserver-options" => return Ok(self.server_options(&text(), con)),
            "keyserver" => self.keyserver = Some(text()),
            "disable-dirmngr" => self.no_servers = true,
            "auto-key-locate" => {
                if !self.way(&text()) {
                    return Err(told(con, "invalid auto-key-locate list"));
                }
            }
            "no-auto-key-locate" => self.locate = Some(Vec::new()),
            "auto-key-import" => self.key_import = true,
            "no-auto-key-import" => self.key_import = false,
            "auto-key-retrieve" => self.key_retrieve = true,
            "no-auto-key-retrieve" => self.key_retrieve = false,
            "include-key-block" => self.key_block = true,
            "no-include-key-block" => self.key_block = false,
            "import-filter" => self.import_filters.push(text()),
            "export-filter" => self.export_filters.push(text()),
            "passphrase" => self.passphrase = Some(Secret(value.as_encoded_bytes().to_vec())),
            "passphrase-fd" => {
                let own = crate::pass::first_line(format!("-&{}", number(value)).as_ref(), true);
                let bad = |_| "Fatal: passphrase-fd is invalid: Bad file descriptor".to_owned();
                self.passphrase = Some(own.map_err(bad)?);
            }
            "passphrase-file" => {
                let name = files::expanded(value);
                let own = crate::pass::first_line(name.as_os_str(), false);
                self.passphrase = Some(own.map_err(|e| {
                    let name = shown(value.as_encoded_bytes());
                    format!("can't open '{name}': {}", e.text)
                })?);
            }
            "passphrase-repeat" => self.repeat = small(),
            "agent-program" => self.agent.program = Some(files::expanded(value)),
            "no-autostart" => self.agent.no_start = true,
            "no-symkey-cache" => self.agent.no_memory = true,
            "display" | "lc-ctype" | "lc-messages" | "ttyname" | "ttytype" | "xauthority" => {
                self.agent.around.push((own.name, text()));
            }
            "pinentry-mode" => {
                self.pinentry = match &text()[..] {
                    "ask" | "default" => Mode::Ask,
                    "loopback" => Mode::Loopback,
                    "cancel" => Mode::Cancel,
                    "error" => Mode::Error,
                    _ => {
                        let own = shown(value.as_encoded_bytes());
                        return Err(format!("invalid pinentry mode '{own}'"));
                    }
                }
            }
            "gnupg" | "openpgp" | "rfc4880bis" => self.standard = For::All,
            "rfc4880" => self.standard = For::Rfc4880,
            "rfc2440" => self.standard = For::Rfc2440,
            "pgp6" | "pgp7" => self.standard = For::Pgp7,
            "pgp8" => self.standard = For::Pgp8,
            "compliance" => {
                self.standard = match &text()[..] {
                    "gnupg" | "openpgp" | "rfc4880bis" => For::All,
                    "rfc4880" => For::Rfc4880,
                    "rfc2440" => For::Rfc2440,
                    "pgp6" | "pgp7" => For::Pgp7,
                    "pgp8" => For::Pgp8,
                    _ => {
                        let own = shown(value.as_encoded_bytes());
                        return Err(format!("invalid value for option '--compliance': '{own}'"));
                    }
                }
            }
            "cipher-algo" | "s2k-cipher-algo" => {
                let cipher = Cipher::named(value.as_encoded_bytes());
                self.takes_right(cipher, "selected cipher algorithm is invalid");
                match own.name {
                    "cipher-algo" => self.cipher = cipher,
                    _ => self.s2k_cipher = cipher,
                }
            }
            "s2k-digest-algo" => {
                let own = Hash::named(value.as_encoded_bytes()).filter(|own| own.0 != 3);
                self.takes_right(own, "selected digest algorithm is invalid");
                self.s2k_hash = own;
            }
            "cert-digest-algo" => {
                let own = Hash::named(value.as_encoded_bytes()).filter(|own| own.0 != 3);
                self.takes_right(own, "selected certification digest algorithm is invalid");
                self.cert_hash = own;
            }
            "digest-algo" => {
                self.digest = Hash::named(value.as_encoded_bytes());
                self.takes_right(self.digest, "selected digest algorithm is invalid");
            }
            "personal-digest-preferences" => {
                let words = text();
                let words = words.split([',', ' ']).filter(|own| !own.is_empty());
                let all: Option<Vec<_>> = words.map(|own| Hash::named(own.as_bytes())).collect();
                self.takes_right(all.as_ref(), "invalid personal digest preferences");
                self.hashes = all.unwrap_or_default();
            }
            "local-user" => self.users.push(value.clone()),
            "sender" => match bu_pgp::signature::mailbox(value.as_encoded_bytes()) {
                Some(own) => self.senders.push(own),
                None => {
                    return Err(told(
                        con,
                        format!("\"{}\" is not a proper mail address", text()),
                    ))
                }
            },
            "disable-signer-uid" => self.no_signer = true,
            "sig-notation" | "cert-notation" | "set-notation" => {
                let raw = value.as_encoded_bytes();
                let word = own.name;
                // This one takes back what a gpg.conf says.
                let gone = raw.strip_prefix(b"-");
                let own = notation(gone.unwrap_or(raw)).map_err(|own| told(con, own))?;
                let lists = [&mut self.sig_notes, &mut self.cert_notes];
                for (list, other) in lists.into_iter().zip(["cert-notation", "sig-notation"]) {
                    match gone {
                        _ if word == other => {}
                        Some(_) => list.retain(|one| one.name != own.name),
                        None => list.push(own.clone()),
                    }
                }
            }
            "sig-policy-url" => self.sig_pages.push(page(value.as_encoded_bytes())),
            "cert-policy-url" => self.cert_pages.push(page(value.as_encoded_bytes())),
            "set-policy-url" => {
                self.sig_pages.push(page(value.as_encoded_bytes()));
                self.cert_pages.push(page(value.as_encoded_bytes()));
            }
            "sig-keyserver-url" => self.sig_servers.push(page(value.as_encoded_bytes())),
            "default-sig-expire" | "default-cert-expire" => {
                let is_sig = own.name == "default-sig-expire";
                let own = text();
                if generate::end(&own, generate::time()).is_err() {
                    let text = format!("'{own}' is not a valid signature expiration");
                    return Err(told(con, text));
                }
                match is_sig {
                    true => self.sig_expires = Some(own),
                    false => self.cert_expires = Some(own),
                }
            }
            "ask-sig-expire" => self.asks_sig_end = true,
            "no-ask-sig-expire" => self.asks_sig_end = false,
            "ask-cert-expire" => self.asks_cert_end = true,
            "no-ask-cert-expire" => self.asks_cert_end = false,
            "ask-cert-level" => self.asks_level = true,
            "no-ask-cert-level" => self.asks_level = false,
            "default-cert-level" => {
                self.cert_level = small();
                let own = Some(()).filter(|()| self.cert_level < 4);
                self.takes_right(own, "invalid default-cert-level; must be 0, 1, 2, or 3");
            }
            "force-sign-key" => self.signs_again = true,
            "not-dash-escaped" => self.not_escaped = true,
            "dash-escaped" => self.not_escaped = false,
            "escape-from-lines" => self.leaves_from = false,
            "no-escape-from-lines" => self.leaves_from = true,
            "default-keyserver-url" => self.server = Some(text()),
            "default-new-key-algo" => self.new_algorithm = Some(text()),
            "default-preference-list" => self.likes = Some(text()),
            "s2k-mode" => {
                self.s2k_mode = small();
                match self.s2k_mode {
                    0 => con.info("Note: simple S2K mode (0) is strongly discouraged"),
                    1 | 3 => {}
                    _ => self.takes_right(None::<u8>, "invalid S2K mode; must be 0, 1 or 3"),
                }
            }
            "s2k-count" => {
                let own = u32::try_from(number(value)).ok();
                let own = own.filter(|own| *own <= bu_pgp::cipher::bytes(255));
                let own = own.ok_or("invalid argument for option \"--s2k-count\"")?;
                // The least and what is below it stand for nothing better than the usual one.
                self.s2k_count = match own {
                    0..=1024 => 255,
                    own => bu_pgp::cipher::count(own),
                };
            }
            "personal-cipher-preferences" => {
                let words = text();
                let words = words.split([',', ' ']).filter(|own| !own.is_empty());
                let all: Option<Vec<_>> = words.map(|own| Cipher::named(own.as_bytes())).collect();
                self.takes_right(all.as_ref(), "invalid personal cipher preferences");
                self.ciphers = all.unwrap_or_default();
                self.ciphers.retain(|own| own.key().is_some());
            }
            "personal-compress-preferences" => {
                let words = text();
                let words = words.split([',', ' ']).filter(|own| !own.is_empty());
                let all: Option<Vec<_>> = words.map(packing).collect();
                self.takes_right(all.as_ref(), "invalid personal compress preferences");
                self.packings = all.unwrap_or_default();
            }
            "compress-algo" | "compression-algo" => {
                self.packing = packing(&text());
                self.takes_right(self.packing, "selected compression algorithm is invalid");
            }
            "no-compress" => self.packing = Some(0),
            "compress-level" => {
                self.level = (number(value) >= 0).then(small);
                self.bzip2_level = self.level;
            }
            "bzip2-compress-level" => self.bzip2_level = (number(value) >= 0).then(small),
            "force-ocb" | "force-aead" => self.parts = true,
            "chunk-size" => {
                let own = number(value).clamp(6, 22);
                if own != number(value) {
                    con.log(format_args!("chunk size invalid - using {own}"));
                }
                self.part_size = own as u8 - 6;
            }
            "max-output" => {
                let own = text().trim().parse().ok();
                let bad = || {
                    format!(
                        "'{}' is not a number of bytes",
                        shown(value.as_encoded_bytes())
                    )
                };
                self.most = Some(own.ok_or_else(bad)?).filter(|own| *own > 0);
            }
            "textmode" => self.text = true,
            "no-textmode" => self.text = false,
            "set-filename" => self.set_name = Some(value.clone()),
            "for-your-eyes-only" => self.eyes_only = true,
            "no-for-your-eyes-only" => self.eyes_only = false,
            "allow-old-cipher-algos" => self.allows_old = true,
            "ignore-mdc-error" => self.takes_unprotected = true,
            "recipient" | "hidden-recipient" | "recipient-file" | "hidden-recipient-file" => {
                self.to.push(To {
                    name: value.clone(),
                    file: own.name.ends_with("file"),
                    hidden: own.name.starts_with("hidden"),
                });
            }
            "encrypt-to" => self.always_to.push((value.clone(), false)),
            "hidden-encrypt-to" => self.always_to.push((value.clone(), true)),
            "no-encrypt-to" => self.no_always_to = true,
            "encrypt-to-default-key" => self.to_own_key = true,
            "default-recipient" => {
                self.usual_to = Some(value.clone()).filter(|own| !own.is_empty());
                self.to_self = false;
            }
            "default-recipient-self" => (self.usual_to, self.to_self) = (None, true),
            "no-default-recipient" => (self.usual_to, self.to_self) = (None, false),
            "default-key" => self.own_keys.push(value.clone()),
            "group" => {
                let own = text();
                let Some((name, all)) = own.split_once('=') else {
                    let own = shown(own.as_bytes());
                    let text = format!("no = sign found in group definition '{own}'");
                    return Err(told(con, text));
                };
                let all = all.split_whitespace().map(OsString::from);
                self.groups.push((name.trim().to_owned(), all.collect()));
            }
            "ungroup" => {
                let name = text();
                self.groups
                    .retain(|own| !own.0.eq_ignore_ascii_case(name.trim()));
            }
            "no-groups" => self.groups.clear(),
            "throw-keyids" => self.hides = true,
            "no-throw-keyids" => self.hides = false,
            "try-secret-key" => self.tries.push(value.clone()),
            "try-all-secrets" => self.tries_all = true,
            "skip-hidden-recipients" => self.skips_hidden = true,
            "no-skip-hidden-recipients" => self.skips_hidden = false,
            "show-session-key" => self.shows_key = true,
            "override-session-key" | "override-session-key-fd" => {
                let own = match own.name.ends_with("fd") {
                    true => {
                        let from = format!("-&{}", number(value));
                        let own = crate::pass::first_line(from.as_ref(), true);
                        own.map_err(|e| format!("can't read the session key: {}", e.text))?
                    }
                    false => Secret(value.as_encoded_bytes().to_vec()),
                };
                let key = message_key(&own);
                self.message_key = Some(key.ok_or("the session key has no such form as 9:0A1B")?);
            }
            "list-only" => self.only_lists = true,
            _ => {}
        }
        Ok(false)
    }
    fn verify_options(&mut self, list: &str, con: &Console) -> Told<bool> {
        let own = &mut self.verify;
        let mut notes = own.standard && own.others;
        let before = notes;
        let told = switches(
            "verify",
            list,
            vec![
                ("show-photos", "", None),
                (
                    "show-policy-urls",
                    "show the policy that a signature points to",
                    Some(&mut own.policy),
                ),
                (
                    "show-notations",
                    "show all remarks in a signature",
                    Some(&mut notes),
                ),
                (
                    "show-std-notations",
                    "show the remarks with a standard name",
                    Some(&mut own.standard),
                ),
                (
                    "show-user-notations",
                    "show the remarks with other names",
                    Some(&mut own.others),
                ),
                (
                    "show-keyserver-urls",
                    "show the keyserver that the signer likes",
                    Some(&mut own.keyserver),
                ),
                (
                    "show-uid-validity",
                    "show how far each name can be believed",
                    Some(&mut own.validity),
                ),
                (
                    "show-unusable-uids",
                    "show revoked and expired names as well",
                    Some(&mut own.unusable),
                ),
                (
                    "show-primary-uid-only",
                    "show only the first name",
                    Some(&mut own.primary_only),
                ),
                ("pka-lookups", "", None),
                ("pka-trust-increase", "", None),
            ],
            con,
        );
        if notes != before {
            (own.standard, own.others) = (notes, notes);
        }
        told
    }
    fn list_options(&mut self, list: &str, con: &Console) -> Told<bool> {
        let own = &mut self.lists;
        let (list, subs) = subpackets(list).ok_or("invalid list options")?;
        let list = &list[..];
        if let Some(subs) = subs {
            own.subs = subs;
        }
        let mut notes = own.standard && own.others;
        let before = notes;
        let told = switches(
            "list",
            list,
            vec![
                ("show-photos", "", None),
                (
                    "show-usage",
                    "show what each key is for",
                    Some(&mut own.usage),
                ),
                (
                    "show-policy-urls",
                    "show the policies that signatures point to",
                    Some(&mut own.policy),
                ),
                (
                    "show-notations",
                    "show all remarks in signatures",
                    Some(&mut notes),
                ),
                (
                    "show-std-notations",
                    "show the remarks with a standard name",
                    Some(&mut own.standard),
                ),
                (
                    "show-user-notations",
                    "show the remarks with other names",
                    Some(&mut own.others),
                ),
                (
                    "show-keyserver-urls",
                    "show the keyservers that signers like",
                    Some(&mut own.keyserver),
                ),
                (
                    "show-uid-validity",
                    "show how far each name can be believed",
                    Some(&mut own.validity),
                ),
                (
                    "show-unusable-uids",
                    "show revoked and expired names as well",
                    Some(&mut own.users),
                ),
                (
                    "show-unusable-subkeys",
                    "show revoked and expired subkeys as well",
                    Some(&mut own.subkeys),
                ),
                ("show-unusable-sigs", "", None),
                (
                    "show-keyring",
                    "show the keyring that a key is in",
                    Some(&mut own.ring),
                ),
                (
                    "show-sig-expire",
                    "show when signatures expire",
                    Some(&mut own.ends),
                ),
                (
                    "show-sig-subpackets",
                    "show the parts of signatures to a program, or those of some kinds",
                    None,
                ),
                (
                    "show-only-fpr-mbox",
                    "show only fingerprints and mail addresses",
                    Some(&mut own.mailboxes),
                ),
            ],
            con,
        );
        if notes != before {
            (own.standard, own.others) = (notes, notes);
        }
        told
    }
    fn import_options(&mut self, list: &str, con: &Console) -> Told<bool> {
        switches("import", list, self.imports.rows(), con)
    }
    fn export_options(&mut self, list: &str, con: &Console) -> Told<bool> {
        switches("export", list, self.exports.rows(), con)
    }
    /// What is asked of key servers. An unknown word may be of an older time, so it stops nobody.
    fn server_options(&mut self, list: &str, con: &Console) -> bool {
        let own = [
            (
                "honor-keyserver-url",
                "ask the keyserver that a key names",
                Some(&mut self.honors_server),
            ),
            (
                "auto-key-retrieve",
                "get keys that a signature needs",
                Some(&mut self.key_retrieve),
            ),
            ("include-revoked", "", None),
            ("include-subkeys", "", None),
            ("timeout", "", None),
            ("refresh-add-fake-v3-keyids", "", None),
            ("check-cert", "", None),
            ("http-proxy", "", None),
            ("max-cert-size", "", None),
        ];
        let mut rows: Vec<Switch<'_>> = Vec::from(own);
        rows.extend(self.net_imports.rows());
        rows.extend(self.net_exports.rows());
        if list == "help" {
            return switches("keyserver", list, rows, con).is_ok();
        }
        for word in list.split([',', ' ']).filter(|own| !own.is_empty()) {
            let name = word.split('=').next().unwrap_or(word);
            let (on, name) = match name.strip_prefix("no-") {
                Some(own) => (false, own),
                None => (true, name),
            };
            match rows.iter_mut().find(|own| own.0 == name) {
                Some(own) => own.2.iter_mut().for_each(|own| **own = on),
                None => {
                    let word = shown(word.as_bytes());
                    con.log(format_args!("keyserver option '{word}' is unknown"));
                }
            }
        }
        false
    }
    fn way(&mut self, list: &str) -> bool {
        let own = self.locate.get_or_insert_default();
        for word in list.split([',', ' ']).filter(|own| !own.is_empty()) {
            match word {
                "clear" => own.clear(),
                // It was a way once.
                "pka" => {}
                _ => match Way::read(word) {
                    Some(way) => own.push(way),
                    None => return false,
                },
            }
        }
        true
    }
    /// Take another time for the one of the system.
    fn fake(&mut self, value: &OsString, con: &Console) -> Told<()> {
        let text = value.to_string_lossy();
        let (text, stands) = match text.strip_suffix('!') {
            Some(own) => (own, true),
            None => (&text[..], false),
        };
        let digits = |own: &str| !own.is_empty() && own.bytes().all(|b| b.is_ascii_digit());
        let time = match text.split_once('T') {
            Some((day, clock))
                if day.len() == 8 && clock.len() == 6 && digits(day) && digits(clock) =>
            {
                bu_pgp::say::seconds(day, clock)
            }
            _ if digits(text) => text.parse().ok(),
            _ => None,
        };
        let Some(time) = time else {
            let own = shown(value.as_encoded_bytes());
            return Err(format!("the time '{own}' is invalid"));
        };
        bu_pgp::say::set_now(time, stands);
        let told = bu_pgp::say::moment(time);
        con.log(format_args!(
            "WARNING: running with faked system time: {told}"
        ));
        Ok(())
    }
    /// Tell about the program itself. True where this was all to do.
    pub fn about(&self, con: &Console) -> bool {
        match self.command {
            "help-shown" => {}
            "help" => con.out(HELP),
            "version" => con.line(format!(
                "{}\n\n{}",
                bu_diag::version_line("gpg", env!("CARGO_PKG_VERSION")),
                bu_diag::LICENSE.trim_end()
            )),
            "warranty" => con.out(bu_diag::LICENSE),
            // Whoever comes here had no fault in the options.
            "gpgconf-test" => {}
            "gpgconf-list" => {
                let algorithm = self.new_algorithm.as_deref();
                let algorithm = algorithm.unwrap_or("ed25519/cert,sign+cv25519/encr");
                con.line("compliance:16:\"openpgp:");
                con.line(format!("default_pubkey_algo:16:\"{algorithm}:"));
                con.line("compliance_de_vs:16:0:");
                con.line("use_keyboxd:16:0:");
            }
            "dump-options" | "dump-option-table" => {
                for own in table().iter().filter(|own| why(own.name).is_empty()) {
                    con.line(format!("--{}", own.name));
                }
            }
            _ => return false,
        }
        true
    }
}

const HELP: &str = "\
Usage: gpg [OPTION]... [COMMAND] [WORD]...
Encrypt, sign, and check files with OpenPGP keys, and keep these keys.

Commands that write a message:
  -e, --encrypt [FILE]          encrypt to the keys that --recipient names
  -c, --symmetric [FILE]        encrypt with a passphrase; -e -c takes both
  -s, --sign [FILE]             sign; -s -e and -s -c encrypt it as well
      --clear-sign [FILE]       sign a text that stays readable
  -b, --detach-sign [FILE...]   write a signature into a file of its own
      --store [FILE]            put a file into a message as it is

Commands that check and read:
  -d, --decrypt [FILE]          open and check a message and write its text
      --unwrap [FILE]           take only the encryption away
      --verify [FILE [DATA...]]
                                check a signed message, or a signature of DATA
      --list-packets [FILE]     show the packets that a file is made of
      --dearmor [FILE]          turn armor into bytes
      --enarmor [FILE]          turn bytes into armor
      --print-md HASH [FILE...] write the digests of files
      --print-mds [FILE...]     write them for every hash

Commands for keys:
      --import [FILE...]        put keys into the keyring
      --show-keys [FILE...]     show the keys in files
  -k, --list-keys [KEY...]      show the keys in the keyrings
  -K, --list-secret-keys [KEY...]
                                show those with a private key
      --fingerprint [KEY...]    show them with their fingerprints
      --list-signatures [KEY...]
                                show who signed them
      --check-signatures [KEY...]
                                show whether these signatures hold
      --export [KEY...]         write keys to standard output or a file
      --export-secret-keys [KEY...]
                                write private keys, locked as they are here
      --delete-keys KEY...      take keys out of the keyring
      --delete-secret-keys KEY...
                                take private keys away
      --sign-key KEY            say with a signature whose key it is
      --lsign-key KEY           the same, for you alone
      --quick-sign-key FINGERPRINT [NAME...]
                                the same in one step; also --quick-lsign-key
      --quick-revoke-sig KEY SIGNER [NAME...]
                                take such a signature back
      --edit-key KEY [WORD...]  change a key, sign it, or say how far its owner is
                                trusted
      --quick-set-ownertrust KEY LEVEL
                                say so in one step
      --import-ownertrust [FILE]
                                read how far owners are trusted
      --export-ownertrust       write it
      --check-trustdb           find out which keys can be believed
      --list-trustdb            show the records about that
      --export-ssh-key KEY      write a public key as a line for ssh
      --export-secret-ssh-key KEY
                                write its private key for ssh

Commands that ask others:
      --receive-keys KEY...     get keys from a keyserver by their fingerprints
      --search-keys WORD...     search a keyserver, and get those that you choose
      --send-keys KEY...        give keys to a keyserver
      --refresh-keys [KEY...]   get what is new of keys that are here
      --fetch-keys ADDRESS...   get keys from web pages
      --locate-keys WORD...     show keys, and get those of mail addresses that are
                                not here; --locate-external-keys always gets them

Commands for keys of your own:
      --quick-generate-key NAME [KIND [USE [END]]]
                                make a key in one step
      --generate-key            make a key after a few questions
      --full-generate-key       make one after all questions
      --quick-add-key FINGERPRINT [KIND [USE [END]]]
                                add a subkey
      --quick-add-uid KEY NAME  add a name
      --quick-set-primary-uid KEY NAME
                                show this name first
      --quick-revoke-uid KEY NAME
                                take a name back
      --quick-set-expire FINGERPRINT END [SUBKEY...]
                                change when it ends
      --quick-update-pref KEY   write what it can read into it again
      --change-passphrase KEY   lock it with another passphrase
      --generate-revocation KEY make a certificate that takes it back
      --generate-designated-revocation KEY
                                the same for one who named you for that
      --quick-add-adsk FINGERPRINT SUBKEY
                                let a subkey of somebody else decrypt as well

Commands for smart cards:
      --card-status             show the card, and take notice of its keys
      --edit-card [WORD...]     change the card, or make keys in it
      --change-pin              change a PIN

Options for a message:
  -r, --recipient KEY           encrypt to KEY; -R does so without its name
  -u, --local-user KEY          sign with KEY
      --default-key KEY         the same where no other key is named
      --encrypt-to KEY          encrypt to KEY as well
      --cipher-algo NAME        AES256, AES192, AES, 3DES, CAMELLIA256, ...
      --digest-algo NAME        SHA512, SHA384, SHA256, SHA224, ...
      --compress-algo NAME      zip, zlib, bzip2, or none
  -z N                          compress so much, from 0 to 9
      --textmode                sign or pack a text, with any ends of lines
      --force-ocb               protect it with OCB, which few programs read
      --s2k-count N             how much work a passphrase is, in bytes

Options for passphrases:
      --pinentry-mode MODE      ask, loopback, cancel, or error
      --passphrase-file FILE    take the first line of FILE, with --batch
      --passphrase-fd N         take it from descriptor N

Options for what is written:
  -a, --armor                   write armor
  -o, --output FILE             write to FILE
      --yes                     write over a file, and delete, without a question
      --no                      answer no to these questions; --yes counts more
      --comment TEXT            write a comment into the armor
      --with-colons             list for a program
      --with-fingerprint        list fingerprints in groups
      --with-subkey-fingerprint list those of the subkeys as well
      --with-keygrip            list keygrips
      --keyid-format FORMAT     none, short, long, 0xshort, or 0xlong
      --list-options LIST       what a listing has; help shows the names
      --verify-options LIST     what is told about a good signature

Options for keys:
      --homedir FOLDER          the folder with the keys (default: ~/.gnupg)
      --keyring FILE            look into FILE as well
      --primary-keyring FILE    put new keys into FILE
      --no-default-keyring      do not look into the usual keyring
      --import-options LIST     what is imported
      --export-options LIST     what is written of a key
      --import-filter NAME=EXPR which names and signatures are imported
      --export-filter NAME=EXPR which names and subkeys are written
      --trust-model MODEL       pgp, classic, direct, always, or auto
      --trusted-key KEY         trust KEY as one's own

Options for asking others:
      --keyserver SERVER        ask SERVER, such as hkps://keys.example.org or
                                ldap://ldap.example.org
      --keyserver-options LIST  what is taken and given; help shows the names
      --auto-key-locate LIST    ways to a missing key: local, wkd, keyserver, dane,
                                cert, or a server (default: local,wkd)
      --auto-key-retrieve       get the key that a signature needs
      --auto-key-import         take it out of the signature
      --include-key-block       put it into signatures
      --disable-dirmngr         ask nobody

Other options:
      --batch                   ask nothing
      --no-tty                  do not use the terminal
      --status-fd N             write lines for a program to descriptor N
      --command-fd N            read answers from descriptor N
      --logger-fd N             write messages to descriptor N
      --log-file FILE           write messages to FILE, with their time
      --options FILE            read options from FILE, not from gpg.conf
      --no-options              read no such file
  -n, --dry-run                 change nothing
  -q, --quiet                   say less
  -v, --verbose                 say more
      --help                    show this help and exit
      --version                 show the version and exit

Keyservers and proxies are set in dirmngr.conf, and readers of cards in
scdaemon.conf.
";

#[test]
fn every_name_is_there_once() {
    let mut all: Vec<&str> = table().iter().map(|own| own.name).collect();
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(count, all.len());
}
