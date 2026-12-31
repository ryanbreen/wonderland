//! The keywords of sshd_config(5): how the value of each is written, what the
//! server does without a line for it, and which values it can carry out.
//!
//! The table is in the order of `-T`. The diagnostics are the original's,
//! except for the values that it can carry out and this server cannot.
use crate::{config::Startups, patterns};
use bu_ssh::{
    algorithms::Family,
    ticket,
    config::{port_number, seconds, shown, timeout},
};
use std::{
    ffi::OsString,
    net::{IpAddr, SocketAddr},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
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
    pub fn first(&self) -> &[u8] {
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
    /// Names out of a set of algorithms.
    Algorithms(&'static Family, Shown),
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
    /// A list of algorithms without any, by the name that the original's message has for it.
    Empty(&'static str),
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
/// What is wrong with a list of algorithms: its kind, and the text for none.
const CIPHER_SPEC: Shown = ("SSH2 cipher spec", "{k} missing argument.");
const MAC_SPEC: Shown = ("SSH2 mac spec", "{k} missing argument.");
const KEX_SPEC: Shown = ("SSH2 KexAlgorithms", "{k} missing argument.");
const KEY_SPEC: Shown = ("key types", "Missing argument.");
const FLAG: Form = Form::Choice(YES_NO, OPTION);

const HOSTBASED: &str = "this server has no host-based logins";


/// The key exchanges with a ticket that the server has without a line.
const TICKETED: &str = "gss-group14-sha256-,gss-group16-sha512-,gss-nistp256-sha256-,\
    gss-curve25519-sha256-,gss-group14-sha1-,gss-gex-sha1-";
/// The algorithms of the server that it offers without a line, in the original's order.
const CIPHERS: &str = "chacha20-poly1305@openssh.com,aes128-gcm@openssh.com,\
    aes256-gcm@openssh.com,aes128-ctr,aes192-ctr,aes256-ctr";
const MACS: &str = "umac-64-etm@openssh.com,umac-128-etm@openssh.com,\
    hmac-sha2-256-etm@openssh.com,hmac-sha2-512-etm@openssh.com,hmac-sha1-etm@openssh.com,\
    umac-64@openssh.com,umac-128@openssh.com,hmac-sha2-256,hmac-sha2-512,hmac-sha1";
const EXCHANGES: &str = "mlkem768x25519-sha256,\
    sntrup761x25519-sha512,sntrup761x25519-sha512@openssh.com,\
    curve25519-sha256,curve25519-sha256@libssh.org,\
    ecdh-sha2-nistp256,ecdh-sha2-nistp384,ecdh-sha2-nistp521";
pub const KEYS: &str = "ssh-ed25519-cert-v01@openssh.com,ecdsa-sha2-nistp256-cert-v01@openssh.com,\
    ecdsa-sha2-nistp384-cert-v01@openssh.com,ecdsa-sha2-nistp521-cert-v01@openssh.com,\
    sk-ssh-ed25519-cert-v01@openssh.com,sk-ecdsa-sha2-nistp256-cert-v01@openssh.com,\
    rsa-sha2-512-cert-v01@openssh.com,rsa-sha2-256-cert-v01@openssh.com,\
    ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,\
    sk-ssh-ed25519@openssh.com,sk-ecdsa-sha2-nistp256@openssh.com,rsa-sha2-512,rsa-sha2-256";
/// Those for the signature of an authority.
const PLAIN: &str = "ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521,\
    sk-ssh-ed25519@openssh.com,sk-ecdsa-sha2-nistp256@openssh.com,rsa-sha2-512,rsa-sha2-256";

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

/// Where the original of FreeBSD has another default. Whoever keeps that system's file, which
/// says these in comments, and closes one of the two ways to a password has closed both here too.
const fn there(freebsd: &'static str, usual: &'static str) -> &'static str {
    if cfg!(target_os = "freebsd") {
        freebsd
    } else {
        usual
    }
}

use Able::{Every, Judge, Only};
use Form::{Algorithms, Choice, Command, File, Number, Own, Rest, Time, TimeOrNone, Word};

pub const TABLE: &[Keyword] = &[
    global("port", Own(port), "22", Every),
    global(
        "addressfamily",
        Choice(
            &[("any", "any"), ("inet", "inet"), ("inet6", "inet6")],
            OPTION,
        ),
        "any",
        Every,
    ),
    global("listenaddress", Own(listen_address), "", Every),
    global(
        "usepam",
        FLAG,
        there("yes", "no"),
        Judge(pam),
    ),
    matched(
        "pamservicename",
        Word("missing argument."),
        "sshd",
        Judge(service),
    ),
    global("logingracetime", Time, "120", Every),
    matched("x11displayoffset", Number(0), "10", Every),
    matched("maxauthtries", Number(0), "6", Every),
    matched("maxsessions", Number(0), "10", Every),
    matched("clientaliveinterval", Time, "0", Every),
    matched("clientalivecountmax", Number(0), "3", Every),
    matched("requiredrsasize", Number(0), "1024", Every),
    matched("streamlocalbindmask", Own(mask), "0177", Every),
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
        there("no", "without-password"),
        Every,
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
    matched("kerberosauthentication", FLAG, "no", Every),
    global("kerberosorlocalpasswd", FLAG, "yes", Every),
    global("kerberosticketcleanup", FLAG, "yes", Every),
    matched("gssapiauthentication", FLAG, "no", Every),
    global("gssapicleanupcredentials", FLAG, "yes", Every),
    global("gssapikeyexchange", FLAG, "no", Every),
    global("gssapistrictacceptorcheck", FLAG, "yes", Every),
    global("gssapistorecredentialsonrekey", FLAG, "no", Every),
    global("gssapikexalgorithms", Own(ticketed), TICKETED, Every),
    matched("passwordauthentication", FLAG, there("no", "yes"), Every),
    matched("kbdinteractiveauthentication", FLAG, "yes", Every),
    global("printmotd", FLAG, "yes", Every),
    global("printlastlog", FLAG, "yes", Every),
    matched("x11forwarding", FLAG, "no", Every),
    matched("x11uselocalhost", FLAG, "yes", Every),
    matched("permittty", FLAG, "yes", Every),
    matched("permituserrc", FLAG, "yes", Every),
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
    matched("permitemptypasswords", FLAG, "no", Every),
    global(
        "compression",
        Choice(&[("yes", "yes"), ("delayed", "yes"), ("no", "no")], OPTION),
        "yes",
        Every,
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
        Every,
    ),
    global("usedns", FLAG, "no", Every),
    matched("allowtcpforwarding", Choice(FORWARD, OPTION), "yes", Every),
    matched("allowagentforwarding", FLAG, "yes", Every),
    matched("disableforwarding", FLAG, "no", Every),
    matched(
        "allowstreamlocalforwarding",
        Choice(FORWARD, OPTION),
        "yes",
        Every,
    ),
    matched("streamlocalbindunlink", FLAG, "no", Every),
    global(
        "fingerprinthash",
        Choice(
            &[("sha256", "SHA256"), ("md5", "MD5")],
            ("Invalid {k} algorithm \"{v}\".", "{k} missing argument."),
        ),
        "SHA256",
        Only(&["SHA256"], "the log has SHA-256 fingerprints only"),
    ),
    matched("exposeauthinfo", FLAG, "no", Every),
    matched("refuseconnection", FLAG, "no", Every),
    global(
        "debianbanner",
        FLAG,
        "no",
        Only(&["no"], "the server's version does not name Debian"),
    ),
    global(
        "useblocklist",
        FLAG,
        "",
        Only(&["no"], "this server says nothing to blocklistd, and has PerSourcePenalties"),
    ),
    global("pidfile", File, there("/var/run/sshd.pid", "/run/sshd.pid"), Every),
    global(
        "modulifile",
        File,
        "",
        Only(&[], "this server has the groups of RFC 7919 for that"),
    ),
    global("xauthlocation", File, there("/usr/local/bin/xauth", "/usr/bin/xauth"), Every),
    global(
        "ciphers",
        Algorithms(&Family::CIPHER, CIPHER_SPEC),
        CIPHERS,
        Every,
    ),
    global("macs", Algorithms(&Family::MAC, MAC_SPEC), MACS, Every),
    matched("banner", File, "none", Every),
    matched("forcecommand", Rest, "none", Judge(force)),
    matched(
        "chrootdirectory",
        Word("{k} missing argument."),
        "none",
        Every,
    ),
    matched("trustedusercakeys", File, "none", Every),
    matched("revokedkeys", File, "none", Every),
    global(
        "securitykeyprovider",
        File,
        "",
        Only(&[], "the key of the server cannot be in a security key"),
    ),
    matched(
        "authorizedprincipalsfile",
        Word("{k} missing argument."),
        "none",
        Every,
    ),
    global("versionaddendum", Rest, "none", Every),
    matched("authorizedkeyscommand", Command, "none", Every),
    matched(
        "authorizedkeyscommanduser",
        Word("missing {k} argument."),
        "none",
        Every,
    ),
    matched("authorizedprincipalscommand", Command, "none", Every),
    matched(
        "authorizedprincipalscommanduser",
        Word("missing {k} argument."),
        "none",
        Every,
    ),
    global(
        "hostkeyagent",
        Word("missing socket name."),
        "none",
        Every,
    ),
    global(
        "kexalgorithms",
        Algorithms(&Family::EXCHANGE, KEX_SPEC),
        EXCHANGES,
        Every,
    ),
    matched(
        "casignaturealgorithms",
        Algorithms(&Family::SIGNATURE, KEY_SPEC),
        PLAIN,
        Every,
    ),
    matched(
        "hostbasedacceptedalgorithms",
        Algorithms(&Family::KEY, KEY_SPEC),
        "",
        Every,
    ),
    global(
        "hostkeyalgorithms",
        Algorithms(&Family::KEY, KEY_SPEC),
        KEYS,
        Judge(host_keys),
    ),
    matched(
        "pubkeyacceptedalgorithms",
        Algorithms(&Family::KEY, KEY_SPEC),
        KEYS,
        Every,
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
    global("persourcepenaltyexemptlist", Own(exempt), "none", Every),
    matched("loglevel", Own(log_level), "INFO", Every),
    global("syslogfacility", Own(log_facility), "AUTH", Every),
    matched(
        "authorizedkeysfile",
        Own(any_words),
        ".ssh/authorized_keys .ssh/authorized_keys2",
        Every,
    ),
    global("hostkey", File, "", Every),
    global("hostcertificate", File, "", Every),
    matched("allowusers", Own(users), "", Every),
    matched("denyusers", Own(users), "", Every),
    matched("allowgroups", Own(groups), "", Every),
    matched("denygroups", Own(groups), "", Every),
    matched("acceptenv", Own(accept_env), "", Every),
    matched("setenv", Own(set_env), "", Every),
    matched("authenticationmethods", Own(methods), "any", Every),
    matched("logverbose", Own(any_words), "", Every),
    matched("channeltimeout", Own(channel_timeout), "none", Every),
    matched(
        "subsystem",
        Own(subsystem),
        "sftp sftp-server",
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
        Every,
    ),
    matched(
        "ipqos",
        Own(quality),
        "none none",
        Only(&["none"], "the system's class of service is used"),
    ),
    matched("rekeylimit", Own(rekey), "0 0", Every),
    matched("permitopen", Own(destinations), "any", Every),
    matched("permitlisten", Own(listeners), "any", Every),
    global(
        "permituserenvironment",
        Word("{k} missing argument."),
        "no",
        Every,
    ),
    matched("pubkeyauthoptions", Own(key_options), "none", Every),
    global("persourcepenalties", Own(penalties), "yes", Every),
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
    ("useblacklist", "useblocklist"),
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
        // Only FreeBSD's has it.
        "useblocklist" if !cfg!(target_os = "freebsd") => return Found::Unknown,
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
            Algorithms(family, (what, missing)) => {
                if words.first().is_empty() {
                    return fatal(said(missing));
                }
                match family.names(words.first()) {
                    Ok(names) => vec![names.join(",").into_bytes()],
                    Err(wrong) => {
                        let kex = *what == KEX_SPEC.0;
                        let named = || format!("Unsupported KEX algorithm \"{}\"", shown(wrong));
                        return Err(Fault {
                            before: kex.then(named),
                            text: Some(format!("Bad {what} '{}'.", shown(words.first()))),
                            counted: false,
                        });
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
        if let Algorithms(Family { ours: [_, ..], .. }, _) = self.form {
            values[0] = self.ours(&values[0]);
        }
        values
    }

    /// The names of a list that the server has, or `none`.
    fn ours(&self, list: &[u8]) -> Vec<u8> {
        let Algorithms(family, _) = &self.form else {
            return list.to_vec();
        };
        let mut left: Vec<&[u8]> = list.split(|b| *b == b',').collect();
        left.retain(|name| family.has(name));
        match left.is_empty() {
            true => b"none".to_vec(),
            false => left.join(&b','),
        }
    }

    pub fn verdict(&self, values: &[Vec<u8>]) -> Verdict {
        if matches!(self.form, Algorithms(..)) && values[0].is_empty() {
            return Verdict::Empty(match self.name {
                "kexalgorithms" => "kex_algorithms",
                "hostbasedacceptedalgorithms" => "hostbased_accepted_algos",
                "pubkeyacceptedalgorithms" => "pubkey_accepted_algos",
                "casignaturealgorithms" => "ca_sign_algorithms",
                name => name,
            });
        }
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

/// Whether this system has rules of pam.d(5) for sshd. Those of FreeBSD have a form and modules of
/// their own.
pub fn governs() -> bool {
    match cfg!(target_os = "freebsd") {
        true => bu_pam::openpam::governs(std::path::Path::new("/")),
        false => bu_login::pam::governs(),
    }
}
/// It takes rules, which not every system has. Whoever writes the line on FreeBSD, whose own sshd
/// asks PAM without it too, counts on them.
fn pam(values: &[Vec<u8>]) -> Verdict {
    if values[0] == b"no" || governs() {
        Verdict::Done
    } else if cfg!(target_os = "freebsd") {
        Verdict::Stop(
            "the system has no rules of pam.d(5). Write UsePAM no in its place, and \
             PasswordAuthentication yes if people log in with passwords"
                .into(),
        )
    } else {
        Verdict::Lacking("the system has no rules of pam.d(5), and sshd makes its own account checks")
    }
}
fn service(_: &[Vec<u8>]) -> Verdict {
    match governs() {
        true => Verdict::Done,
        false => Verdict::Lacking("the system has no rules of pam.d(5)"),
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

/// Stop at a list with none of the names that the server has: no client could connect.
fn host_keys(values: &[Vec<u8>]) -> Verdict {
    let family = Family::KEY;
    match values[0].split(|b| *b == b',').any(|name| family.has(name)) {
        true => Verdict::Done,
        false => Verdict::Stop(format!("this server has only {}", family.ours.join(", "))),
    }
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

/// The host of a line, and then its addresses, each with its port, or with 0 without one.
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
    let own = port_number(port).unwrap_or(0);
    let addresses: Vec<SocketAddr> = match name.parse::<IpAddr>() {
        Ok(address) => vec![(address, own).into()],
        Err(_) if name.is_empty() => return unknown("Name or service not known"),
        Err(_) => match bu_inet::endpoints(host, own) {
            Ok(found) => found,
            Err(_) => return unknown("Name or service not known"),
        },
    };
    let mut found = vec![host.to_vec()];
    for address in addresses {
        let shown = address.to_string().into_bytes();
        if !found[1..].contains(&shown) {
            found.push(shown);
        }
    }
    Ok(found)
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

/// The options after an SFTP server's name.
fn sftp_options(words: &[Vec<u8>]) -> Verdict {
    match sftp_server::read(words, "root") {
        Ok(sftp_server::Task::Serve(_)) => Verdict::Done,
        Ok(_) => Verdict::Stop("the SFTP server would only list its requests".into()),
        Err((why, _)) => {
            let why = why.lines().next().unwrap_or_default();
            Verdict::Stop(format!("the SFTP server refuses its options: {why}"))
        }
    }
}
fn force(values: &[Vec<u8>]) -> Verdict {
    let Some(words) = bu_ssh::config::words(&values[0]) else {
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
/// Whether a command is the SFTP server that is built in, or a program with the usual name, which takes the same options.
pub fn serves_sftp(command: &[u8]) -> bool {
    let words = bu_ssh::config::words(command).unwrap_or_default();
    let name = words
        .first()
        .and_then(|word| word.rsplit(|b| *b == b'/').next());
    name.is_some_and(|name| name == INTERNAL_SFTP || name == b"sftp-server")
}
/// Any other command goes to a shell.
fn sftp(values: &[Vec<u8>]) -> Verdict {
    match serves_sftp(&values[1]) {
        true => sftp_options(&bu_ssh::config::words(&values[1]).unwrap_or_default()[1..]),
        false => Verdict::Done,
    }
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

/// Key exchanges with a ticket. Neither a sign nor a pattern has a meaning here.
fn ticketed(words: &Words) -> Result<Values, Fault> {
    let list = words.first();
    if list.is_empty() {
        return fatal(format!("no argument after keyword \"{}\"", words.typed));
    }
    let Err(odd) = ticket::exchanges(list) else {
        return Ok(words.one());
    };
    let text = format!("Bad GSSAPI KexAlgorithms '{}'.", shown(list));
    match shown(odd) {
        odd if odd.contains("gss-") => after(format!("Unsupported KEX algorithm \"{odd}\""), text),
        _ => fatal(text),
    }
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
            let known: [&[u8]; 7] = [
                b"none",
                b"publickey",
                b"password",
                b"keyboard-interactive",
                b"gssapi-with-mic",
                b"gssapi-keyex",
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
    let mut found = places(words, true)?;
    for place in &mut found {
        if port_number(place).is_some() {
            place.splice(..0, *b"*:");
        }
    }
    Ok(found)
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
    let alone = |word: &Vec<u8>| [&b"yes"[..], b"no"].contains(&&word.to_ascii_lowercase()[..]);
    if let Some(word) = words.all.iter().find(|word| alone(word)) {
        if words.all.len() > 1 {
            return fatal(format!(
                "keyword {typed} \"{}\" argument must appear alone.",
                shown(word)
            ));
        }
        return Ok(vec![word.to_ascii_lowercase()]);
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
            _ if at == word.len() => false,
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
