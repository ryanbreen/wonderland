//! The keywords of sshd_config(5): how the value of each is written, what the
//! server does without a line for it, and which values it can carry out.
//!
//! The table is in the order of `-T`. The diagnostics are the original's,
//! except for the values that it can carry out and this server cannot.
use crate::{
    config::{seconds, shown, Startups},
    patterns,
};
use std::{
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, ToSocketAddrs},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub type Values = Vec<Vec<u8>>;

/// The words of a line after its keyword.
pub struct Words<'a> {
    /// The keyword as the file has it, which the diagnostics repeat.
    pub typed: &'a str,
    pub all: &'a [Vec<u8>],
    /// The rest of the line as it is.
    pub raw: &'a [u8],
}
impl Words<'_> {
    fn first(&self) -> &[u8] {
        self.all.first().map_or(b"", |word| word)
    }
    fn one(&self) -> Values {
        vec![self.first().to_vec()]
    }
}

/// What is wrong with a line.
#[derive(Debug, PartialEq)]
pub struct Fault {
    /// A diagnostic of its own, before the one that names the line.
    pub before: Option<String>,
    pub text: Option<String>,
    /// Whether the rest of the file is read, for its faults.
    pub counted: bool,
}
fn fatal<T>(text: impl Into<String>) -> Result<T, Fault> {
    Err(Fault {
        before: None,
        text: Some(text.into()),
        counted: false,
    })
}
fn counted<T>(text: String) -> Result<T, Fault> {
    let text = Some(text);
    Err(Fault {
        before: None,
        text,
        counted: true,
    })
}
fn after<T>(before: String, text: String) -> Result<T, Fault> {
    Err(Fault {
        before: Some(before),
        text: Some(text),
        counted: false,
    })
}

type Read = fn(&Words) -> Result<Values, Fault>;
type Shown = (&'static str, &'static str);

/// How the value of a keyword is written.
pub enum Form {
    /// One of these words, in any case, beside the one that -T shows. The two
    /// texts say what is wrong with another word, and with none.
    Choice(&'static [Shown], Shown),
    /// A number from this one on.
    Number(i64),
    Time,
    TimeOrNone,
    /// A file, or `none`. A relative one is in the working directory.
    File,
    /// One word, and what is said when it is empty.
    Word(&'static str),
    /// The rest of the line.
    Rest,
    /// A command with an absolute path, or `none`.
    Command,
    /// One word that nothing here reads.
    Unread,
    /// Names out of a set of algorithms.
    Algorithms(&'static Family),
    /// Several words, or a form of its own. The function reads all words.
    Own(Read),
}

/// Which values the server can carry out.
pub enum Able {
    Every,
    /// These, which are what it does anyway. Any other one asks for a comfort
    /// that the server lacks, for this reason: it is left out with a warning.
    Only(&'static [&'static str], &'static str),
    /// As the function says.
    Judge(fn(&[Vec<u8>]) -> Verdict),
}
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Done,
    /// The line is left out, with a warning that gives the reason.
    Lacking(&'static str),
    /// The line counts, but for a part of it that is a comfort.
    Partly(&'static str),
    /// The line restricts or protects something, and the server cannot do it.
    Stop(String),
}

pub struct Keyword {
    pub name: &'static str,
    /// Whether the line may stand in a Match block.
    pub matched: bool,
    pub form: Form,
    /// What the server does without a line, as -T shows it. Empty for one that
    /// only shapes a feature that is not there.
    pub usual: &'static str,
    pub able: Able,
}

const YES_NO: &[Shown] = &[("yes", "yes"), ("no", "no")];
const FORWARD: &[Shown] = &[
    ("yes", "yes"),
    ("all", "yes"),
    ("no", "no"),
    ("remote", "remote"),
    ("local", "local"),
];
const OPTION: Shown = ("unsupported option \"{v}\".", "missing argument.");
const FLAG: Form = Form::Choice(YES_NO, OPTION);

const FORWARDING: &str = "this server forwards nothing";
const PASSWORDS: &str = "logins use public keys only";
const CERTIFICATES: &str = "this server has no certificates";
const KERBEROS: &str = "this server has no Kerberos";
const HOSTBASED: &str = "this server has no host-based logins";
const X11: &str = "this server has no X11 forwarding";
const LOG: &str = "the log goes to standard error, with one level of detail";

/// The algorithms of the server's SSH transport, in its order.
const CIPHERS: &str = "chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes128-ctr";
const MACS: &str = "hmac-sha2-256";
const EXCHANGES: &str = "mlkem768x25519-sha256,curve25519-sha256";
const HOST_KEYS: &str = "ssh-ed25519";
const LOGIN_KEYS: &str = "ssh-ed25519,rsa-sha2-256,rsa-sha2-512";

const fn global(name: &'static str, form: Form, usual: &'static str, able: Able) -> Keyword {
    Keyword {
        name,
        matched: false,
        form,
        usual,
        able,
    }
}
const fn matched(name: &'static str, form: Form, usual: &'static str, able: Able) -> Keyword {
    Keyword {
        matched: true,
        ..global(name, form, usual, able)
    }
}

use Able::{Every, Judge, Only};
use Form::{Algorithms, Choice, Command, File, Number, Own, Rest, Time, TimeOrNone, Unread, Word};

pub const TABLE: &[Keyword] = &[
    global("port", Own(port), "22", Every),
    global(
        "addressfamily",
        Choice(
            &[("any", "any"), ("inet", "inet"), ("inet6", "inet6")],
            OPTION,
        ),
        "inet",
        Judge(family),
    ),
    global("listenaddress", Own(listen_address), "", Every),
    global(
        "usepam",
        FLAG,
        "no",
        Only(
            &["no"],
            "there is no PAM, and sshd makes its own account checks",
        ),
    ),
    matched(
        "pamservicename",
        Word("missing argument."),
        "",
        Only(&[], "there is no PAM"),
    ),
    global("logingracetime", Time, "120", Every),
    matched("x11displayoffset", Number(0), "", Only(&[], X11)),
    matched("maxauthtries", Number(0), "6", Every),
    matched("maxsessions", Number(0), "1", Judge(sessions)),
    matched("clientaliveinterval", Time, "0", Every),
    matched("clientalivecountmax", Number(0), "3", Every),
    matched("requiredrsasize", Number(0), "1024", Every),
    matched("streamlocalbindmask", Own(mask), "", Only(&[], FORWARDING)),
    matched("unusedconnectiontimeout", TimeOrNone, "none", Every),
    matched(
        "permitrootlogin",
        Choice(
            &[
                ("without-password", "without-password"),
                ("prohibit-password", "without-password"),
                ("forced-commands-only", "forced-commands-only"),
                ("yes", "yes"),
                ("no", "no"),
            ],
            OPTION,
        ),
        "no",
        Only(&["no"], "root never logs in"),
    ),
    matched(
        "ignorerhosts",
        Choice(
            &[("yes", "yes"), ("no", "no"), ("shosts-only", "shosts-only")],
            OPTION,
        ),
        "yes",
        Only(&["yes"], HOSTBASED),
    ),
    global("ignoreuserknownhosts", FLAG, "", Only(&[], HOSTBASED)),
    matched(
        "hostbasedauthentication",
        FLAG,
        "no",
        Only(&["no"], HOSTBASED),
    ),
    matched(
        "hostbasedusesnamefrompacketonly",
        FLAG,
        "",
        Only(&[], HOSTBASED),
    ),
    matched("pubkeyauthentication", FLAG, "yes", Every),
    matched(
        "kerberosauthentication",
        FLAG,
        "no",
        Only(&["no"], KERBEROS),
    ),
    global("kerberosorlocalpasswd", FLAG, "", Only(&[], KERBEROS)),
    global("kerberosticketcleanup", FLAG, "", Only(&[], KERBEROS)),
    matched("gssapiauthentication", FLAG, "no", Only(&["no"], KERBEROS)),
    global("gssapicleanupcredentials", FLAG, "", Only(&[], KERBEROS)),
    global("gssapikeyexchange", FLAG, "no", Only(&["no"], KERBEROS)),
    global("gssapistrictacceptorcheck", FLAG, "", Only(&[], KERBEROS)),
    global(
        "gssapistorecredentialsonrekey",
        FLAG,
        "",
        Only(&[], KERBEROS),
    ),
    global("gssapikexalgorithms", Unread, "", Only(&[], KERBEROS)),
    matched(
        "passwordauthentication",
        FLAG,
        "no",
        Only(&["no"], PASSWORDS),
    ),
    matched(
        "kbdinteractiveauthentication",
        FLAG,
        "no",
        Only(&["no"], PASSWORDS),
    ),
    global("printmotd", FLAG, "yes", Every),
    global("printlastlog", FLAG, "yes", Every),
    matched("x11forwarding", FLAG, "no", Only(&["no"], X11)),
    matched("x11uselocalhost", FLAG, "", Only(&[], X11)),
    matched("permittty", FLAG, "yes", Every),
    matched(
        "permituserrc",
        FLAG,
        "no",
        Only(&["no"], "this server does not run ~/.ssh/rc"),
    ),
    global(
        "strictmodes",
        FLAG,
        "yes",
        Only(
            &["yes"],
            "the modes and owners of key files are always checked",
        ),
    ),
    global("tcpkeepalive", FLAG, "yes", Every),
    matched("permitemptypasswords", FLAG, "no", Only(&["no"], PASSWORDS)),
    global(
        "compression",
        Choice(&[("yes", "yes"), ("delayed", "yes"), ("no", "no")], OPTION),
        "no",
        Only(&["no"], "this server does not compress"),
    ),
    matched(
        "gatewayports",
        Choice(
            &[
                ("yes", "yes"),
                ("no", "no"),
                ("clientspecified", "clientspecified"),
            ],
            OPTION,
        ),
        "no",
        Only(&["no"], FORWARDING),
    ),
    global(
        "usedns",
        FLAG,
        "no",
        Only(&["no"], "this server knows clients by address only"),
    ),
    matched(
        "allowtcpforwarding",
        Choice(FORWARD, OPTION),
        "no",
        Only(&["no"], FORWARDING),
    ),
    matched(
        "allowagentforwarding",
        FLAG,
        "no",
        Only(&["no"], FORWARDING),
    ),
    matched("disableforwarding", FLAG, "yes", Only(&["yes"], FORWARDING)),
    matched(
        "allowstreamlocalforwarding",
        Choice(FORWARD, OPTION),
        "no",
        Only(&["no"], FORWARDING),
    ),
    matched("streamlocalbindunlink", FLAG, "", Only(&[], FORWARDING)),
    global(
        "fingerprinthash",
        Choice(
            &[("sha256", "SHA256"), ("md5", "MD5")],
            ("Invalid {k} algorithm \"{v}\".", "{k} missing argument."),
        ),
        "SHA256",
        Only(&["SHA256"], "the log has SHA-256 fingerprints only"),
    ),
    matched(
        "exposeauthinfo",
        FLAG,
        "no",
        Only(&["no"], "sessions are not told how they logged in"),
    ),
    matched("refuseconnection", FLAG, "no", Every),
    global(
        "debianbanner",
        FLAG,
        "no",
        Only(&["no"], "the server's version has no addition"),
    ),
    global(
        "pidfile",
        File,
        "none",
        Only(&["none"], "this server writes no such file"),
    ),
    global(
        "modulifile",
        File,
        "",
        Only(&[], "this server has no Diffie-Hellman group exchange"),
    ),
    global("xauthlocation", File, "", Only(&[], X11)),
    global(
        "ciphers",
        Algorithms(&Family::CIPHER),
        CIPHERS,
        Judge(ciphers),
    ),
    global("macs", Algorithms(&Family::MAC), MACS, Judge(macs)),
    matched(
        "banner",
        File,
        "none",
        Only(&["none"], "this server sends no text before the login"),
    ),
    matched("forcecommand", Rest, "none", Judge(force)),
    matched(
        "chrootdirectory",
        Word("{k} missing argument."),
        "none",
        Every,
    ),
    matched(
        "trustedusercakeys",
        File,
        "none",
        Only(&["none"], CERTIFICATES),
    ),
    matched("revokedkeys", File, "none", Judge(revoked)),
    global(
        "securitykeyprovider",
        File,
        "",
        Only(&[], "this server has no security keys"),
    ),
    matched(
        "authorizedprincipalsfile",
        Word("{k} missing argument."),
        "none",
        Only(&["none"], CERTIFICATES),
    ),
    global(
        "versionaddendum",
        Rest,
        "none",
        Only(&["none"], "the server's version has no addition"),
    ),
    matched(
        "authorizedkeyscommand",
        Command,
        "none",
        Only(&["none"], "this server reads keys from files only"),
    ),
    matched(
        "authorizedkeyscommanduser",
        Word("missing {k} argument."),
        "none",
        Only(&["none"], "this server reads keys from files only"),
    ),
    matched(
        "authorizedprincipalscommand",
        Command,
        "none",
        Only(&["none"], CERTIFICATES),
    ),
    matched(
        "authorizedprincipalscommanduser",
        Word("missing {k} argument."),
        "none",
        Only(&["none"], CERTIFICATES),
    ),
    global(
        "hostkeyagent",
        Word("missing socket name."),
        "none",
        Only(&["none"], "this server reads host keys from files only"),
    ),
    global(
        "kexalgorithms",
        Algorithms(&Family::EXCHANGE),
        EXCHANGES,
        Judge(exchanges),
    ),
    matched(
        "casignaturealgorithms",
        Algorithms(&Family::SIGNATURE),
        "",
        Every,
    ),
    matched(
        "hostbasedacceptedalgorithms",
        Algorithms(&Family::KEY),
        "",
        Every,
    ),
    global(
        "hostkeyalgorithms",
        Algorithms(&Family::KEY),
        HOST_KEYS,
        Judge(host_keys),
    ),
    matched(
        "pubkeyacceptedalgorithms",
        Algorithms(&Family::KEY),
        LOGIN_KEYS,
        Judge(login_keys),
    ),
    global(
        "sshdsessionpath",
        File,
        "",
        Only(&[], "this server is one program"),
    ),
    global(
        "sshdauthpath",
        File,
        "",
        Only(&[], "this server is one program"),
    ),
    global("persourcepenaltyexemptlist", Own(exempt), "", Every),
    matched("loglevel", Own(log_level), "INFO", Only(&["INFO"], LOG)),
    global("syslogfacility", Own(log_facility), "", Only(&[], LOG)),
    matched(
        "authorizedkeysfile",
        Own(any_words),
        ".ssh/authorized_keys .ssh/authorized_keys2",
        Every,
    ),
    global("hostkey", File, "", Every),
    global("hostcertificate", File, "", Only(&["none"], CERTIFICATES)),
    matched("allowusers", Own(users), "", Every),
    matched("denyusers", Own(users), "", Every),
    matched("allowgroups", Own(groups), "", Every),
    matched("denygroups", Own(groups), "", Every),
    matched(
        "acceptenv",
        Own(accept_env),
        "",
        Only(&[], "this server does not keep the client's variables"),
    ),
    matched("setenv", Own(set_env), "", Every),
    matched(
        "authenticationmethods",
        Own(methods),
        "any",
        Judge(can_authenticate),
    ),
    matched("logverbose", Own(any_words), "", Only(&[], LOG)),
    matched("channeltimeout", Own(channel_timeout), "none", Judge(idle)),
    matched(
        "subsystem",
        Own(subsystem),
        "sftp internal-sftp",
        Judge(sftp),
    ),
    global("maxstartups", Own(startups), "10:30:100", Every),
    global("persourcemaxstartups", Own(source_startups), "none", Every),
    global("persourcenetblocksize", Own(block_size), "32:128", Every),
    matched(
        "permittunnel",
        Choice(
            &[
                ("yes", "yes"),
                ("point-to-point", "point-to-point"),
                ("ethernet", "ethernet"),
                ("no", "no"),
            ],
            ("bad {k} argument {v}", "{k} missing argument."),
        ),
        "no",
        Only(&["no"], FORWARDING),
    ),
    matched(
        "ipqos",
        Own(quality),
        "none none",
        Only(&["none"], "the system's class of service is used"),
    ),
    matched("rekeylimit", Own(rekey), "0 0", Judge(renews)),
    matched(
        "permitopen",
        Own(destinations),
        "none",
        Only(&["none"], FORWARDING),
    ),
    matched(
        "permitlisten",
        Own(listeners),
        "none",
        Only(&["none"], FORWARDING),
    ),
    global(
        "permituserenvironment",
        Word("{k} missing argument."),
        "no",
        Only(&["no"], "this server does not read an account's variables"),
    ),
    matched("pubkeyauthoptions", Own(key_options), "", Every),
    global(
        "persourcepenalties",
        Own(penalties),
        "no",
        Judge(no_penalties),
    ),
];

/// Older names of a keyword, which the original still reads.
const ALIASES: &[Shown] = &[
    (
        "challengeresponseauthentication",
        "kbdinteractiveauthentication",
    ),
    ("dsaauthentication", "pubkeyauthentication"),
    ("hostbasedacceptedkeytypes", "hostbasedacceptedalgorithms"),
    ("keepalive", "tcpkeepalive"),
    ("pubkeyacceptedkeytypes", "pubkeyacceptedalgorithms"),
    ("skeyauthentication", "kbdinteractiveauthentication"),
];
/// Keywords that the original warns about and leaves out, with its word for
/// them, or without one for `protocol`.
const LEFT_OUT: &[(&str, &str)] = &[
    ("afstokenpassing", "Unsupported"),
    ("authorizedkeysfile2", "Deprecated"),
    ("checkmail", "Deprecated"),
    ("gssapiusesessioncredcache", "Unsupported"),
    ("kerberosgetafstoken", "Unsupported"),
    ("kerberostgtpassing", "Unsupported"),
    ("keyregenerationinterval", "Deprecated"),
    ("pamauthenticationviakbdint", "Deprecated"),
    ("permitblacklistedkeys", "Deprecated"),
    ("protocol", ""),
    ("reversemappingcheck", "Deprecated"),
    ("rhostsrsaauthentication", "Deprecated"),
    ("rsaauthentication", "Deprecated"),
    ("serverkeybits", "Deprecated"),
    ("uselogin", "Deprecated"),
    ("useprivilegeseparation", "Deprecated"),
    ("verifyreversemapping", "Deprecated"),
];

pub enum Found {
    Keyword(&'static Keyword),
    /// The original leaves the line out, and says this word about it.
    LeftOut(&'static str),
    Include,
    Match,
    Unknown,
}
pub fn find(typed: &[u8]) -> Found {
    let lower = String::from_utf8_lossy(typed).to_ascii_lowercase();
    let name = match ALIASES.iter().find(|(old, _)| *old == lower) {
        Some((_, name)) => name,
        None => lower.as_str(),
    };
    match name {
        "include" => return Found::Include,
        "match" => return Found::Match,
        _ => {}
    }
    if let Some((_, word)) = LEFT_OUT.iter().find(|(old, _)| *old == name) {
        return Found::LeftOut(word);
    }
    match TABLE.iter().find(|keyword| keyword.name == name) {
        Some(keyword) => Found::Keyword(keyword),
        None => Found::Unknown,
    }
}
/// A keyword of the table, by its name there.
#[cfg(any(target_os = "breenix", test))]
pub fn named(name: &str) -> &'static Keyword {
    match find(name.as_bytes()) {
        Found::Keyword(keyword) => keyword,
        _ => unreachable!("{name} is not in the table"),
    }
}

impl Keyword {
    /// The values of a line, as -T shows them.
    pub fn read(&self, words: &Words) -> Result<Values, Fault> {
        let typed = words.typed;
        let said = |text: &str| {
            text.replace("{k}", typed)
                .replace("{v}", &shown(words.first()))
        };
        let values = match &self.form {
            Own(read) => return read(words),
            Rest => {
                let none = words.raw.eq_ignore_ascii_case(b"none");
                return Ok(if none {
                    vec![b"none".to_vec()]
                } else {
                    vec![words.raw.to_vec()]
                });
            }
            Command => {
                let first = words.first();
                if first.eq_ignore_ascii_case(b"none") && words.all.len() == 1 {
                    vec![b"none".to_vec()]
                } else if first.starts_with(b"/") {
                    return Ok(vec![words.raw.to_vec()]);
                } else {
                    return fatal(format!("{typed} must be an absolute path"));
                }
            }
            Choice(table, (wrong, missing)) => {
                let first = words.first().to_ascii_lowercase();
                match table.iter().find(|(word, _)| word.as_bytes() == first) {
                    Some((_, shown)) => vec![shown.as_bytes().to_vec()],
                    None if first.is_empty() => return fatal(said(missing)),
                    None => return fatal(said(wrong)),
                }
            }
            Number(least) => vec![number(words, *least)?.to_string().into_bytes()],
            Time | TimeOrNone => match words.first() {
                b"" => return fatal("missing time value."),
                b"none" if matches!(self.form, TimeOrNone) => words.one(),
                value => match seconds(value) {
                    Some(0) if matches!(self.form, TimeOrNone) => vec![b"none".to_vec()],
                    Some(time) => vec![time.to_string().into_bytes()],
                    None => return fatal("invalid time value."),
                },
            },
            File => match words.first() {
                b"" if self.name == "securitykeyprovider" => {
                    return fatal(format!("{typed} missing argument."))
                }
                b"" => return fatal("missing file name."),
                value if value.eq_ignore_ascii_case(b"none") => vec![b"none".to_vec()],
                value => vec![absolute(value)],
            },
            Word(missing) => match words.first() {
                b"" => return fatal(said(missing)),
                _ => words.one(),
            },
            Unread => match words.first() {
                b"" => return fatal("Missing argument."),
                _ => words.one(),
            },
            Algorithms(family) => {
                if words.first().is_empty() {
                    return fatal(said(family.missing));
                }
                match family.names(words.first()) {
                    Ok(names) => vec![names.join(",").into_bytes()],
                    Err(wrong) => {
                        return Err(Fault {
                            before: wrong,
                            text: Some(format!("Bad {} '{}'.", family.what, shown(words.first()))),
                            counted: false,
                        })
                    }
                }
            }
        };
        if words.all.len() > 1 {
            return counted(format!("keyword {typed} extra arguments at end of line"));
        }
        Ok(values)
    }

    /// What the server does with these values. Of names that a client can
    /// choose from, those that the server has are left.
    pub fn done(&self, mut values: Values) -> Values {
        if matches!(self.form, Algorithms(_)) && !self.usual.is_empty() {
            let ours = self.usual.split(',');
            let left: Vec<&str> = ours
                .filter(|name| patterns::list(&values[0], name.as_bytes()))
                .collect();
            let none = left.is_empty();
            values[0] = if none {
                "none".into()
            } else {
                left.join(",").into()
            };
        } else if self.name == "authenticationmethods" && values.iter().any(one_key) {
            values.retain(one_key);
        }
        values
    }

    pub fn verdict(&self, values: &[Vec<u8>]) -> Verdict {
        match self.able {
            Every => Verdict::Done,
            Judge(judge) => judge(values),
            Only(same, why) => {
                let has = |value: &Vec<u8>| same.iter().any(|word| word.as_bytes() == *value);
                if values.iter().all(has) {
                    Verdict::Done
                } else {
                    Verdict::Lacking(why)
                }
            }
        }
    }
}

fn number(words: &Words, least: i64) -> Result<i64, Fault> {
    let typed = words.typed;
    let wrong = |what: &str| fatal(format!("{typed} integer value {what}."));
    let text = std::str::from_utf8(words.first()).unwrap_or("x");
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if text.is_empty() {
        return wrong("missing");
    }
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return wrong("invalid");
    }
    match text.parse::<i64>() {
        Ok(n) if n < least => wrong("too small"),
        Ok(n) if n <= i32::MAX.into() => Ok(n),
        _ if text.starts_with('-') => wrong("too small"),
        _ => wrong("too large"),
    }
}

/// A file's name with `~/` as the home directory of the one who runs sshd.
fn absolute(value: &[u8]) -> Vec<u8> {
    let path = PathBuf::from(OsString::from_vec(value.to_vec()));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let full = match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => std::env::current_dir().unwrap_or_default().join(path),
    };
    full.into_os_string().into_vec()
}

/// The names of one kind of algorithm.
pub struct Family {
    /// Those that a line may name.
    known: &'static [&'static str],
    /// Those that `+`, `-`, and `^` start from: the original's defaults.
    usual: &'static [&'static str],
    /// Whether a list may have wildcards.
    wild: bool,
    what: &'static str,
    missing: &'static str,
}

const PLAIN_KEYS: &[&str] = &[
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
    "rsa-sha2-512",
    "rsa-sha2-256",
];

impl Family {
    const CIPHER: Self = Self {
        known: &[
            "3des-cbc",
            "aes128-cbc",
            "aes192-cbc",
            "aes256-cbc",
            "aes128-ctr",
            "aes192-ctr",
            "aes256-ctr",
            "aes128-gcm@openssh.com",
            "aes256-gcm@openssh.com",
            "chacha20-poly1305@openssh.com",
        ],
        usual: &[
            "chacha20-poly1305@openssh.com",
            "aes128-gcm@openssh.com",
            "aes256-gcm@openssh.com",
            "aes128-ctr",
            "aes192-ctr",
            "aes256-ctr",
        ],
        wild: false,
        what: "SSH2 cipher spec",
        missing: "{k} missing argument.",
    };
    const MAC: Self = Self {
        known: &[
            "hmac-sha1",
            "hmac-sha1-96",
            "hmac-sha2-256",
            "hmac-sha2-512",
            "hmac-md5",
            "hmac-md5-96",
            "umac-64@openssh.com",
            "umac-128@openssh.com",
            "hmac-sha1-etm@openssh.com",
            "hmac-sha1-96-etm@openssh.com",
            "hmac-sha2-256-etm@openssh.com",
            "hmac-sha2-512-etm@openssh.com",
            "hmac-md5-etm@openssh.com",
            "hmac-md5-96-etm@openssh.com",
            "umac-64-etm@openssh.com",
            "umac-128-etm@openssh.com",
        ],
        usual: &[
            "umac-64-etm@openssh.com",
            "umac-128-etm@openssh.com",
            "hmac-sha2-256-etm@openssh.com",
            "hmac-sha2-512-etm@openssh.com",
            "hmac-sha1-etm@openssh.com",
            "umac-64@openssh.com",
            "umac-128@openssh.com",
            "hmac-sha2-256",
            "hmac-sha2-512",
            "hmac-sha1",
        ],
        wild: false,
        what: "SSH2 mac spec",
        missing: "{k} missing argument.",
    };
    const EXCHANGE: Self = Self {
        known: &[
            "diffie-hellman-group1-sha1",
            "diffie-hellman-group14-sha1",
            "diffie-hellman-group14-sha256",
            "diffie-hellman-group16-sha512",
            "diffie-hellman-group18-sha512",
            "diffie-hellman-group-exchange-sha1",
            "diffie-hellman-group-exchange-sha256",
            "ecdh-sha2-nistp256",
            "ecdh-sha2-nistp384",
            "ecdh-sha2-nistp521",
            "curve25519-sha256",
            "curve25519-sha256@libssh.org",
            "sntrup761x25519-sha512",
            "sntrup761x25519-sha512@openssh.com",
            "mlkem768x25519-sha256",
        ],
        usual: &[
            "mlkem768x25519-sha256",
            "sntrup761x25519-sha512",
            "sntrup761x25519-sha512@openssh.com",
            "curve25519-sha256",
            "curve25519-sha256@libssh.org",
            "ecdh-sha2-nistp256",
            "ecdh-sha2-nistp384",
            "ecdh-sha2-nistp521",
        ],
        wild: false,
        what: "SSH2 KexAlgorithms",
        missing: "{k} missing argument.",
    };
    const KEY: Self = Self {
        known: &[
            "ssh-ed25519",
            "ssh-ed25519-cert-v01@openssh.com",
            "sk-ssh-ed25519@openssh.com",
            "sk-ssh-ed25519-cert-v01@openssh.com",
            "ecdsa-sha2-nistp256",
            "ecdsa-sha2-nistp256-cert-v01@openssh.com",
            "ecdsa-sha2-nistp384",
            "ecdsa-sha2-nistp384-cert-v01@openssh.com",
            "ecdsa-sha2-nistp521",
            "ecdsa-sha2-nistp521-cert-v01@openssh.com",
            "sk-ecdsa-sha2-nistp256@openssh.com",
            "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com",
            "webauthn-sk-ecdsa-sha2-nistp256@openssh.com",
            "ssh-rsa",
            "ssh-rsa-cert-v01@openssh.com",
            "rsa-sha2-256",
            "rsa-sha2-256-cert-v01@openssh.com",
            "rsa-sha2-512",
            "rsa-sha2-512-cert-v01@openssh.com",
        ],
        usual: &[
            "ssh-ed25519-cert-v01@openssh.com",
            "ecdsa-sha2-nistp256-cert-v01@openssh.com",
            "ecdsa-sha2-nistp384-cert-v01@openssh.com",
            "ecdsa-sha2-nistp521-cert-v01@openssh.com",
            "sk-ssh-ed25519-cert-v01@openssh.com",
            "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com",
            "rsa-sha2-512-cert-v01@openssh.com",
            "rsa-sha2-256-cert-v01@openssh.com",
            "ssh-ed25519",
            "ecdsa-sha2-nistp256",
            "ecdsa-sha2-nistp384",
            "ecdsa-sha2-nistp521",
            "sk-ssh-ed25519@openssh.com",
            "sk-ecdsa-sha2-nistp256@openssh.com",
            "rsa-sha2-512",
            "rsa-sha2-256",
        ],
        wild: true,
        what: "key types",
        missing: "Missing argument.",
    };
    const SIGNATURE: Self = Self {
        usual: PLAIN_KEYS,
        ..Self::KEY
    };

    /// The names that LIST comes to, or the one that is not known where the
    /// original names it.
    fn names(&self, list: &[u8]) -> Result<Vec<&'static str>, Option<String>> {
        let (sign, rest) = match list {
            [sign @ (b'+' | b'-' | b'^'), rest @ ..] => (*sign, rest),
            _ => (0, list),
        };
        if sign == b'-' {
            let kept = |name: &&&str| !patterns::list(rest, name.as_bytes());
            let left: Vec<&'static str> = self.usual.iter().filter(kept).copied().collect();
            // The original goes on with its defaults when nothing is left.
            return Ok(if left.is_empty() {
                self.usual.to_vec()
            } else {
                left
            });
        }
        let mut found: Vec<&'static str> = Vec::new();
        for entry in rest.split(|b| *b == b',').filter(|entry| !entry.is_empty()) {
            let fits = |name: &&&str| match self.wild {
                true => patterns::matches(entry, name.as_bytes()),
                false => name.as_bytes() == entry,
            };
            let mut any = false;
            for name in self.known.iter().filter(fits) {
                any = true;
                if !found.contains(name) {
                    found.push(name);
                }
            }
            if !any {
                let named = self.what == Self::EXCHANGE.what;
                return Err(
                    named.then(|| format!("Unsupported KEX algorithm \"{}\"", shown(entry)))
                );
            }
        }
        let rest = |found: &[&str]| -> Vec<&'static str> {
            let new = self.usual.iter().filter(|name| !found.contains(name));
            new.copied().collect()
        };
        match sign {
            b'+' => {
                let added: Vec<_> = found
                    .into_iter()
                    .filter(|name| !self.usual.contains(name))
                    .collect();
                Ok([self.usual, &added].concat())
            }
            b'^' => Ok([&found[..], &rest(&found)].concat()),
            _ => Ok(found),
        }
    }
}

/// Stop at a list that leaves out an algorithm of the server's, which it
/// offers to every client.
fn leaves_out(values: &[Vec<u8>], ours: &str) -> Verdict {
    let missing: Vec<&str> = ours
        .split(',')
        .filter(|name| !patterns::list(&values[0], name.as_bytes()))
        .collect();
    if missing.is_empty() {
        return Verdict::Done;
    }
    Verdict::Stop(format!(
        "leaves out {}, which this server cannot stop offering",
        missing.join(" and ")
    ))
}
fn ciphers(values: &[Vec<u8>]) -> Verdict {
    leaves_out(values, CIPHERS)
}
fn macs(values: &[Vec<u8>]) -> Verdict {
    leaves_out(values, MACS)
}
fn exchanges(values: &[Vec<u8>]) -> Verdict {
    leaves_out(values, EXCHANGES)
}
fn host_keys(values: &[Vec<u8>]) -> Verdict {
    leaves_out(values, HOST_KEYS)
}
/// The transport tells the server a key, not the signature that goes with it.
fn login_keys(values: &[Vec<u8>]) -> Verdict {
    let has = |name: &str| patterns::list(&values[0], name.as_bytes());
    if has("rsa-sha2-256") == has("rsa-sha2-512") {
        Verdict::Done
    } else {
        Verdict::Stop("this server takes rsa-sha2-256 and rsa-sha2-512, or neither".into())
    }
}

pub fn port_number(value: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(value).ok()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok().filter(|&port| port != 0)
}
fn port(words: &Words) -> Result<Values, Fault> {
    if words.first().is_empty() {
        return fatal("missing port number.");
    }
    match port_number(words.first()) {
        None => fatal("Badly formatted port number."),
        Some(_) if words.all.len() > 1 => counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        )),
        Some(port) => Ok(vec![port.to_string().into_bytes()]),
    }
}

fn family(values: &[Vec<u8>]) -> Verdict {
    match &values[0][..] {
        b"inet" => Verdict::Done,
        b"any" => Verdict::Lacking("this server listens on IPv4 addresses only"),
        _ => Verdict::Stop("this server listens on IPv4 addresses only".into()),
    }
}

/// The IPv4 addresses of a line, each with its port or without one. A line
/// with IPv6 addresses only has none.
fn listen_address(words: &Words) -> Result<Values, Fault> {
    match words.all {
        [first, ..] if first.is_empty() => return fatal("missing address"),
        [_] => {}
        [_, word, _] if word.eq_ignore_ascii_case(b"rdomain") => {
            return fatal("bad routing domain")
        }
        _ => return fatal("bad ListenAddress syntax"),
    }
    let value = words.first();
    let colons = value.iter().filter(|b| **b == b':').count();
    let last = value.iter().rposition(|b| *b == b':').unwrap_or(0);
    let (host, port): (&[u8], &[u8]) = match value.strip_prefix(b"[") {
        Some(rest) => match rest.iter().position(|b| *b == b']') {
            Some(end) => match &rest[end + 1..] {
                b"" => (&rest[..end], b""),
                [b':', port @ ..] => (&rest[..end], port),
                _ => return fatal("bad address:port usage"),
            },
            None => return fatal("bad address:port usage"),
        },
        None if colons == 1 => (&value[..last], &value[last + 1..]),
        None => (value, b""),
    };
    if !port.is_empty() && port_number(port).is_none() || value.ends_with(b":") && colons == 1 {
        return fatal("bad port number");
    }
    let unknown = |why: &str| {
        Err(Fault {
            before: Some(format!("bad addr or host: {} ({why})", shown(host))),
            text: None,
            counted: false,
        })
    };
    let Ok(name) = std::str::from_utf8(host) else {
        return unknown("Name or service not known");
    };
    let addresses: Vec<IpAddr> = match name.parse() {
        Ok(address) => vec![address],
        Err(_) if name.is_empty() => return unknown("Name or service not known"),
        Err(_) => match (name, 0u16).to_socket_addrs() {
            Ok(found) => found.map(|address| address.ip()).collect(),
            Err(_) => return unknown("Name or service not known"),
        },
    };
    let mut found: Vec<Ipv4Addr> = Vec::new();
    for address in addresses {
        match address {
            IpAddr::V4(address) if !found.contains(&address) => found.push(address),
            _ => {}
        }
    }
    let shown = found.iter().map(|address| match port {
        b"" => address.to_string().into_bytes(),
        port => [address.to_string().as_bytes(), b":", port].concat(),
    });
    Ok(shown.collect())
}

fn sessions(values: &[Vec<u8>]) -> Verdict {
    match &values[0][..] {
        b"0" => Verdict::Stop("this server always gives a login its session".into()),
        b"1" => Verdict::Done,
        _ => Verdict::Lacking("a connection has one session at a time"),
    }
}

fn mask(words: &Words) -> Result<Values, Fault> {
    let first = words.first();
    let octal = |b: &u8| (b'0'..=b'7').contains(b);
    let value = std::str::from_utf8(first)
        .ok()
        .filter(|_| first.iter().all(octal))
        .and_then(|text| u32::from_str_radix(text, 8).ok());
    match value {
        _ if first.is_empty() => fatal(format!("{} missing argument.", words.typed)),
        Some(mask) if mask <= 0o777 => Ok(vec![format!("0{mask:o}").into_bytes()]),
        _ => fatal(format!("Invalid {}.", words.typed)),
    }
}

/// The first word of a command that means the server's own SFTP server.
pub const INTERNAL_SFTP: &[u8] = b"internal-sftp";

/// The options after an SFTP server's name, of which only those for its log
/// can be left out.
fn sftp_options(words: &[Vec<u8>]) -> Verdict {
    let mut words = words.iter();
    let mut verdict = Verdict::Done;
    while let Some(word) = words.next() {
        match &word[..] {
            b"-e" => {}
            b"-l" | b"-f" => {
                words.next();
            }
            [b'-', b'l' | b'f', _, ..] => {}
            other => {
                return Verdict::Stop(format!(
                    "this server's SFTP server has no option \"{}\"",
                    shown(other)
                ))
            }
        }
        verdict = Verdict::Partly("the SFTP server keeps no log of its own");
    }
    verdict
}
fn force(values: &[Vec<u8>]) -> Verdict {
    let Some(words) = crate::config::words(&values[0]) else {
        return Verdict::Done;
    };
    match words.split_first() {
        Some((first, options)) if first == INTERNAL_SFTP => sftp_options(options),
        _ => Verdict::Done,
    }
}
/// The name of the subsystem, and its command as the line has it.
fn subsystem(words: &Words) -> Result<Values, Fault> {
    let name = words.first();
    if name.is_empty() {
        return fatal(format!("{} missing argument.", words.typed));
    }
    if words.all.len() < 2 {
        return fatal("Missing subsystem command.");
    }
    let mut values = words.all.to_vec();
    let quoted = words.raw.first().is_some_and(|b| b"\"'".contains(b));
    // The command is the rest of the line, with its quotes.
    let rest = match quoted {
        true => words.all[1..].join(&b' '),
        false => words.raw[name.len().min(words.raw.len())..]
            .trim_ascii()
            .to_vec(),
    };
    values.insert(1, rest);
    Ok(values)
}
/// The SFTP server is built in, and does what the usual ones do.
fn sftp(values: &[Vec<u8>]) -> Verdict {
    if !values[0].eq_ignore_ascii_case(b"sftp") {
        return Verdict::Lacking("sftp is the only subsystem of this server");
    }
    // Quotes can hold the command together, and a shell takes it apart.
    let command = crate::config::words(&values[2..].join(&b' ')).unwrap_or_default();
    let usual = |name: &[u8]| name == INTERNAL_SFTP || name.ends_with(b"sftp-server");
    match command.split_first() {
        Some((name, options)) if usual(name) => sftp_options(options),
        _ => Verdict::Stop("this server has its own SFTP server, and runs no other".into()),
    }
}

/// A file of public keys is read at each login. The original's other kind of
/// file, a key revocation list, has a format that this server does not read.
fn revoked(values: &[Vec<u8>]) -> Verdict {
    use std::io::Read;
    let mut start = Vec::new();
    let path = Path::new(std::ffi::OsStr::from_bytes(&values[0]));
    if path.is_file() {
        if let Ok(file) = std::fs::File::open(path) {
            let _ = file.take(8).read_to_end(&mut start);
        }
    }
    if start.starts_with(b"SSHKRL\n") {
        return Verdict::Stop(
            "this server reads a list of public keys, and not a key revocation list".into(),
        );
    }
    Verdict::Done
}

fn exempt(words: &Words) -> Result<Values, Fault> {
    let first = words.first();
    if first.is_empty() {
        return fatal("missing argument.");
    }
    if !patterns::networks_hold(first) {
        return fatal(format!("keyword {} invalid address argument.", words.typed));
    }
    if words.all.len() > 1 {
        return counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        ));
    }
    Ok(words.one())
}

fn one_of(words: &Words, names: &[&str], what: &str) -> Result<Values, Fault> {
    let upper = words.first().to_ascii_uppercase();
    if !names.iter().any(|name| name.as_bytes() == upper) {
        return fatal(format!("unsupported log {what} '{}'", shown(words.first())));
    }
    if words.all.len() > 1 {
        return counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        ));
    }
    Ok(vec![match &upper[..] {
        b"DEBUG1" => b"DEBUG".to_vec(),
        _ => upper,
    }])
}
fn log_level(words: &Words) -> Result<Values, Fault> {
    let names = [
        "SILENT", "QUIET", "FATAL", "ERROR", "INFO", "VERBOSE", "DEBUG", "DEBUG1", "DEBUG2",
        "DEBUG3",
    ];
    one_of(words, &names, "level")
}
fn log_facility(words: &Words) -> Result<Values, Fault> {
    let names = [
        "DAEMON", "USER", "AUTH", "AUTHPRIV", "LOCAL0", "LOCAL1", "LOCAL2", "LOCAL3", "LOCAL4",
        "LOCAL5", "LOCAL6", "LOCAL7",
    ];
    one_of(words, &names, "facility")
}

fn any_words(words: &Words) -> Result<Values, Fault> {
    if words.all.iter().any(Vec::is_empty) {
        return counted(format!("keyword {} empty argument", words.typed));
    }
    Ok(words.all.to_vec())
}

fn users(words: &Words) -> Result<Values, Fault> {
    let wrong = |entry: &Vec<u8>| {
        entry.is_empty()
            || patterns::split(entry)
                .1
                .is_some_and(|host| !patterns::networks_hold(host))
    };
    if let Some(entry) = words.all.iter().find(|entry| wrong(entry)) {
        return fatal(format!(
            "invalid {} pattern: \"{}\"",
            words.typed,
            shown(entry)
        ));
    }
    Ok(words.all.to_vec())
}
fn groups(words: &Words) -> Result<Values, Fault> {
    if words.all.iter().any(Vec::is_empty) {
        return fatal(format!("empty {} pattern", words.typed));
    }
    Ok(words.all.to_vec())
}

fn accept_env(words: &Words) -> Result<Values, Fault> {
    let wrong = |name: &Vec<u8>| name.is_empty() || name.contains(&b'=');
    if words.all.iter().any(wrong) {
        return fatal("Invalid environment name.");
    }
    Ok(words.all.to_vec())
}
/// Of several values for one name, the first counts.
fn set_env(words: &Words) -> Result<Values, Fault> {
    let mut found: Values = Vec::new();
    for entry in words.all {
        let name = match entry.iter().position(|b| *b == b'=') {
            None | Some(0) => return fatal("Invalid environment."),
            Some(at) => &entry[..=at],
        };
        if !found.iter().any(|other| other.starts_with(name)) {
            found.push(entry.clone());
        }
    }
    Ok(found)
}

fn methods(words: &Words) -> Result<Values, Fault> {
    let typed = words.typed;
    let invalid = |before: String| after(before, format!("invalid {typed} method list."));
    if words.all.len() > 1 && words.all.iter().any(|list| list == b"any") {
        return fatal(format!("\"any\" must appear alone in {typed}"));
    }
    if words.all == [b"any"] {
        return Ok(words.one());
    }
    if words.all.iter().any(Vec::is_empty) {
        return invalid("empty authentication method list".into());
    }
    for list in words.all {
        for method in list.split(|b| *b == b',') {
            let name = method.split(|b| *b == b':').next().unwrap_or(method);
            let known: [&[u8]; 6] = [
                b"none",
                b"publickey",
                b"password",
                b"keyboard-interactive",
                b"gssapi-with-mic",
                b"hostbased",
            ];
            if !known.contains(&name) {
                return invalid(format!(
                    "Unknown authentication method \"{}\" in list",
                    shown(method)
                ));
            }
        }
    }
    Ok(words.all.to_vec())
}
fn one_key(list: &Vec<u8>) -> bool {
    list == b"any" || list == b"publickey"
}
fn can_authenticate(values: &[Vec<u8>]) -> Verdict {
    if values.iter().any(one_key) {
        Verdict::Done
    } else {
        Verdict::Stop("this server can ask for one public key, and for nothing else".into())
    }
}

fn channel_timeout(words: &Words) -> Result<Values, Fault> {
    let none = |word: &Vec<u8>| word == b"none";
    if words.all.len() > 1 && words.all.iter().any(none) {
        return counted(format!(
            "keyword {} \"none\" argument must appear alone.",
            words.typed
        ));
    }
    for pair in words.all.iter().filter(|word| !none(word)) {
        if timeout(pair).is_none() {
            return fatal(format!("invalid channel timeout {}", shown(pair)));
        }
    }
    Ok(words.all.to_vec())
}
fn timeout(pair: &[u8]) -> Option<(&[u8], u32)> {
    let at = pair.iter().position(|b| *b == b'=').filter(|at| *at > 0)?;
    Some((&pair[..at], seconds(&pair[at + 1..])?))
}
/// Of the channels that can have a limit, the server has sessions.
fn idle(values: &[Vec<u8>]) -> Verdict {
    let ours = |(kind, time): (&[u8], u32)| {
        // session:shell and the like are kinds of a session.
        let kind = kind.split(|b| *b == b':').next().unwrap_or(kind);
        time > 0 && (kind == b"global" || patterns::matches(kind, b"session"))
    };
    if values.iter().filter_map(|pair| timeout(pair)).any(ours) {
        Verdict::Stop("this server cannot end a session for being idle".into())
    } else {
        Verdict::Done
    }
}

fn startups(words: &Words) -> Result<Values, Fault> {
    match Startups::parse(words.first()) {
        _ if words.first().is_empty() => fatal(format!("{} missing argument.", words.typed)),
        None => fatal(format!("Invalid {} spec.", words.typed)),
        Some(_) if words.all.len() > 1 => counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        )),
        Some(Startups { start, rate, full }) => {
            Ok(vec![format!("{start}:{rate}:{full}").into_bytes()])
        }
    }
}
fn source_startups(words: &Words) -> Result<Values, Fault> {
    let value = match words.first() {
        b"" => return fatal(format!("{} missing argument.", words.typed)),
        b"none" => words.one(),
        _ => vec![number(words, 0)?.to_string().into_bytes()],
    };
    if words.all.len() > 1 {
        return counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        ));
    }
    Ok(value)
}
/// Bits of IPv4 and of IPv6 addresses, where `none` or no number is 0.
fn block_size(words: &Words) -> Result<Values, Fault> {
    let mut parts = words.first().splitn(2, |b| *b == b':');
    let mut bits = |most: u32| match parts.next() {
        None | Some(b"none") => Some(0),
        Some(part) => std::str::from_utf8(part)
            .ok()?
            .parse::<u32>()
            .ok()
            .filter(|bits| *bits <= most),
    };
    match (bits(32), bits(128)) {
        _ if words.first().is_empty() => fatal(format!("{} missing argument.", words.typed)),
        _ if words.first() == b"none" => fatal(format!("Invalid {} spec.", words.typed)),
        (Some(four), Some(six)) => Ok(vec![format!("{four}:{six}").into_bytes()]),
        _ => fatal(format!("Invalid {} spec.", words.typed)),
    }
}

fn quality(words: &Words) -> Result<Values, Fault> {
    let known = |word: &[u8]| {
        let name = String::from_utf8_lossy(word).to_ascii_lowercase();
        let class = match name.as_bytes() {
            [b'a', b'f', b'1'..=b'4', b'1'..=b'3'] | [b'c', b's', b'0'..=b'7'] => true,
            b"ef" | b"le" => true,
            _ => name.parse::<u8>().is_ok(),
        };
        let none = ["none", "lowdelay", "throughput", "reliability"].contains(&name.as_str());
        (class || none).then(|| {
            if none {
                b"none".to_vec()
            } else {
                name.into_bytes()
            }
        })
    };
    if words.first().is_empty() {
        return fatal(format!("{} missing argument.", words.typed));
    }
    let mut found: Values = Vec::new();
    for word in words.all.iter().take(2) {
        match known(word) {
            Some(class) => found.push(class),
            None => return fatal(format!("Bad {} value: {}", words.typed, shown(word))),
        }
    }
    if words.all.len() > 2 {
        return counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        ));
    }
    if found.len() == 1 {
        found.push(found[0].clone());
    }
    Ok(found)
}

/// An amount with K, M, G, or T, and a time, or `none` for a line without one.
fn rekey(words: &Words) -> Result<Values, Fault> {
    let first = words.first();
    let wrong = |why: &str| {
        fatal(format!(
            "Bad {} number '{}': {why}",
            words.typed,
            shown(first)
        ))
    };
    let amount = if first.is_empty() {
        return fatal(format!("{} missing argument.", words.typed));
    } else if first == b"default" {
        0
    } else {
        let digits = first.iter().take_while(|b| b.is_ascii_digit()).count();
        let shift = match first[digits..].to_ascii_uppercase()[..] {
            [] | [b'B'] => 0,
            [b'K'] => 10,
            [b'M'] => 20,
            [b'G'] => 30,
            [b'T'] => 40,
            _ => return wrong("Invalid argument"),
        };
        let Ok(text) = std::str::from_utf8(&first[..digits]) else {
            return wrong("Invalid argument");
        };
        let number = match text.parse::<u64>() {
            Ok(number) if number.leading_zeros() > shift + 1 => number << shift,
            _ if digits == 0 => return wrong("Invalid argument"),
            _ => return wrong("Numerical result out of range"),
        };
        if number != 0 && number < 16 {
            return fatal(format!("{} too small", words.typed));
        }
        number
    };
    let time = match words.all.get(1).map(Vec::as_slice) {
        None | Some(b"none") => "none".into(),
        Some(time) => match seconds(time) {
            Some(time) => time.to_string(),
            None => return fatal("invalid time value."),
        },
    };
    if words.all.len() > 2 {
        return counted(format!(
            "keyword {} extra arguments at end of line",
            words.typed
        ));
    }
    Ok(vec![amount.to_string().into_bytes(), time.into_bytes()])
}
fn renews(values: &[Vec<u8>]) -> Verdict {
    if values.iter().all(|value| value == b"0" || value == b"none") {
        Verdict::Done
    } else {
        Verdict::Stop("only the client can renew the keys of a connection".into())
    }
}

/// The places that a forwarding may go to: HOST:PORT, or a word alone.
fn places(words: &Words, port_alone: bool) -> Result<Values, Fault> {
    let bad_port = || fatal(format!("{} bad port number", words.typed));
    if let [b"any" | b"none"] = words.all.iter().map(Vec::as_slice).collect::<Vec<_>>()[..] {
        return Ok(words.one());
    }
    for place in words.all.iter().filter(|place| *place != b"none") {
        let port = match place.iter().rposition(|b| *b == b':') {
            Some(at) => &place[at + 1..],
            None if port_alone => &place[..],
            None => return bad_port(),
        };
        if port != b"*" && port_number(port).is_none() {
            return bad_port();
        }
    }
    Ok(words.all.to_vec())
}
fn destinations(words: &Words) -> Result<Values, Fault> {
    places(words, false)
}
fn listeners(words: &Words) -> Result<Values, Fault> {
    places(words, true)
}

/// Options for keys on a security key, which this server does not accept.
fn key_options(words: &Words) -> Result<Values, Fault> {
    let known: [&[u8]; 3] = [b"none", b"touch-required", b"verify-required"];
    match words.all.iter().find(|word| !known.contains(&&word[..])) {
        Some(word) => counted(format!(
            "unsupported {} option {}",
            words.typed,
            shown(word)
        )),
        None => Ok(words.all.to_vec()),
    }
}

fn penalties(words: &Words) -> Result<Values, Fault> {
    let typed = words.typed;
    let alone = |word: &Vec<u8>| word == b"yes" || word == b"no";
    if let Some(word) = words.all.iter().find(|word| alone(word)) {
        if words.all.len() > 1 {
            return fatal(format!(
                "keyword {typed} \"{}\" argument must appear alone.",
                shown(word)
            ));
        }
        return Ok(words.one());
    }
    let times: [&[u8]; 7] = [
        b"crash",
        b"authfail",
        b"noauth",
        b"refuseconnection",
        b"grace-exceeded",
        b"max",
        b"min",
    ];
    for word in words.all {
        let at = word.iter().position(|b| *b == b':').unwrap_or(word.len());
        let (name, value) = (&word[..at], word.get(at + 1..).unwrap_or_default());
        let modes: [&[u8]; 2] = [b"deny-all", b"permissive"];
        let count = |b: &[u8]| !b.is_empty() && b.iter().all(u8::is_ascii_digit);
        let fits = match name {
            _ if times.contains(&name) => match seconds(value) {
                Some(_) => true,
                None => return fatal(format!("invalid {typed} time value.")),
            },
            b"max-sources4" | b"max-sources6" if !count(value) => {
                return fatal(format!("{typed} value invalid."))
            }
            b"max-sources4" | b"max-sources6" => true,
            b"overflow" | b"overflow6" => modes.contains(&value),
            _ => false,
        };
        if !fits {
            return fatal(format!("unsupported {typed} keyword {}", shown(word)));
        }
    }
    Ok(words.all.to_vec())
}
fn no_penalties(values: &[Vec<u8>]) -> Verdict {
    if values == [b"no"] {
        Verdict::Done
    } else {
        Verdict::Stop("this server does not hold failed logins against an address".into())
    }
}
